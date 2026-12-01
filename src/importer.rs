//! Focalboard 导入：把 Focalboard 的看板迁移成 DoDoGo 的项目与看板。
//!
//! 只读打开 Focalboard 的 SQLite 数据库，按看板视图的分组属性生成列、卡片、描述、
//! 清单（Focalboard 的 checkbox 块）、评论与图片附件，并保留原始的创建/完成时间。
//!
//! ```text
//! dodogo import-focalboard --source <focalboard.db> --board <看板名或ID> \
//!        --project NEW:<项目名> [--project-key KEY] [--files <附件目录>] \
//!        [--owner <用户名>] [--dry-run] [--list]
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde_json::Value;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Row, SqlitePool};

use crate::crypto;
use crate::permission;
use crate::repos::{self, NewCard};
use crate::services;

const USAGE: &str = "\
用法: dodogo import-focalboard --source <focalboard.db> --board <看板名或ID> --project <NEW:项目名|项目Key>

选项:
  --source <FILE>      Focalboard 的 SQLite 数据库（focalboard.db）
  --board <NAME|ID>    要导入的看板名称或 ID
  --project <TARGET>   NEW:<项目名> 新建项目；或已存在项目的 Key
  --project-key <KEY>  新建项目时指定 Key（2-6 位大写字母/数字，默认自动生成）
  --files <DIR>        Focalboard 附件目录（默认取数据库同级的 files/）
  --owner <USERNAME>   导入数据的归属用户（默认 admin）
  --dry-run, -n        只打印映射结果，不写入数据库
  --force              目标项目里已有同名看板时仍然继续（会多出一份重复卡片）
  --list               列出数据库中的所有看板后退出
";

// ============ 命令行参数 ============

pub struct Args {
    pub source: PathBuf,
    pub board: String,
    pub project: String,
    pub project_key: Option<String>,
    pub files: Option<PathBuf>,
    pub owner: Option<String>,
    pub dry_run: bool,
    pub list: bool,
    pub force: bool,
}

impl Args {
    pub fn parse(argv: &[String]) -> anyhow::Result<Self> {
        let mut args = Args {
            source: PathBuf::new(),
            board: String::new(),
            project: String::new(),
            project_key: None,
            files: None,
            owner: None,
            dry_run: false,
            list: false,
            force: false,
        };
        let mut i = 0;
        while i < argv.len() {
            let flag = argv[i].as_str();
            match flag {
                "--source" => {
                    args.source = PathBuf::from(take_value(argv, i, flag)?);
                    i += 2;
                }
                "--board" => {
                    args.board = take_value(argv, i, flag)?;
                    i += 2;
                }
                "--project" => {
                    args.project = take_value(argv, i, flag)?;
                    i += 2;
                }
                "--project-key" => {
                    args.project_key = Some(take_value(argv, i, flag)?);
                    i += 2;
                }
                "--files" => {
                    args.files = Some(PathBuf::from(take_value(argv, i, flag)?));
                    i += 2;
                }
                "--owner" => {
                    args.owner = Some(take_value(argv, i, flag)?);
                    i += 2;
                }
                "--dry-run" | "-n" => {
                    args.dry_run = true;
                    i += 1;
                }
                "--list" => {
                    args.list = true;
                    i += 1;
                }
                "--force" => {
                    args.force = true;
                    i += 1;
                }
                "--help" | "-h" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                other => anyhow::bail!("未知参数 {other}\n\n{USAGE}"),
            }
        }
        Ok(args)
    }
}

fn take_value(argv: &[String], i: usize, flag: &str) -> anyhow::Result<String> {
    argv.get(i + 1)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("参数 {flag} 缺少取值"))
}

// ============ 源数据模型 ============

struct FbBoard {
    id: String,
    title: String,
    description: String,
    icon: String,
    props: Vec<FbProp>,
}

struct FbProp {
    id: String,
    name: String,
    kind: String,
    options: Vec<FbOption>,
}

struct FbOption {
    id: String,
    value: String,
    color: String,
}

struct FbBlock {
    id: String,
    parent_id: String,
    kind: String,
    title: String,
    fields: Value,
    create_at: i64,
    update_at: i64,
}

// ============ 导入执行 ============

pub async fn run(pool: &SqlitePool, uploads_dir: &Path, args: &Args) -> anyhow::Result<()> {
    if args.source.as_os_str().is_empty() {
        anyhow::bail!("缺少 --source 参数\n\n{USAGE}");
    }
    if !args.source.is_file() {
        anyhow::bail!("找不到 Focalboard 数据库：{}", args.source.display());
    }
    let src = open_source(&args.source).await?;
    let boards = load_boards(&src).await?;

    if args.list || args.board.is_empty() {
        println!("Focalboard 中的看板：");
        for b in &boards {
            println!("  {:<32} {}", b.id, b.title);
        }
        if args.list {
            return Ok(());
        }
        anyhow::bail!("请用 --board 指定要导入的看板（名称或 ID）");
    }

    let board = boards
        .into_iter()
        .find(|b| b.id == args.board || b.title == args.board)
        .ok_or_else(|| anyhow::anyhow!("未找到看板：{}", args.board))?;
    if args.project.is_empty() {
        anyhow::bail!("请用 --project 指定目标项目（NEW:项目名 或已存在的项目 Key）");
    }

    let files_dir = args.files.clone().unwrap_or_else(|| {
        args.source
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("files")
    });

    let blocks = load_blocks(&src, &board.id).await?;
    let (status_prop, card_order) = load_view(&src, &board.id, &board).await?;

    let plan = build_plan(&src, &board, &blocks, status_prop.as_deref(), &card_order, &files_dir).await?;
    print_plan(&board, &plan, args.dry_run);

    if args.dry_run {
        println!("\n[dry-run] 未写入数据库。");
        return Ok(());
    }

    let owner_id = resolve_owner(pool, args.owner.as_deref()).await?;
    let (project_id, project_key) = resolve_project(pool, &board, &plan, args, owner_id).await?;
    println!("\n目标项目：{}（id={}）", project_key, project_id);

    if !args.force {
        for b in repos::list_boards(pool, project_id).await? {
            if b.name == board.title {
                anyhow::bail!(
                    "项目 {project_key} 里已经有同名看板《{}》（id={}），看起来已经导入过了。\n\
                     确实要再导入一份请加 --force，否则请先删除旧看板。",
                    b.name,
                    b.id
                );
            }
        }
    }

    let board_id = repos::create_board(pool, project_id, &board.title, "#3B82F6", 0).await?;
    let mut column_ids = Vec::with_capacity(plan.columns.len());
    for (idx, col) in plan.columns.iter().enumerate() {
        let id = repos::create_column(pool, board_id, &col.name, idx as i32, &col.color, 0, col.is_done).await?;
        column_ids.push(id);
    }

    let mut cards = 0;
    let mut checklist_items = 0;
    let mut comments = 0;
    let mut attachments = 0;
    let mut missing_files = 0;

    for (idx, card) in plan.cards.iter().enumerate() {
        let no = repos::next_card_no(pool, project_id).await?;
        let column_id = column_ids[card.column_index];
        let card_id = repos::create_card(
            pool,
            &NewCard {
                project_id,
                board_id,
                column_id,
                no,
                title: card.title.clone(),
                description: card.description.clone(),
                assignee_id: None,
                priority: card.priority.clone(),
                start_date: None,
                due_date: card.due_date,
                estimate_hours: None,
                milestone_id: None,
                version_id: None,
                position: card.position,
                created_by: owner_id,
            },
        )
        .await?;
        // create_card 固定写入当前时间，这里还原 Focalboard 的原始创建时间
        sqlx::query("UPDATE cards SET created_at = ?, updated_at = ? WHERE id = ?")
            .bind(card.created_at)
            .bind(card.updated_at)
            .bind(card_id)
            .execute(pool)
            .await?;

        if !card.checklist.is_empty() {
            let checklist_id = repos::create_checklist(pool, card_id, "清单", 0).await?;
            for (pos, (title, done)) in card.checklist.iter().enumerate() {
                let item_id = repos::create_checklist_item(pool, checklist_id, title, pos as i32).await?;
                if *done {
                    repos::update_checklist_item(pool, item_id, None, Some(true)).await?;
                }
                checklist_items += 1;
            }
        }

        let mut image_links: HashMap<String, String> = HashMap::new();
        for img in &card.images {
            let Ok(bytes) = tokio::fs::read(&img.source).await else {
                missing_files += 1;
                continue;
            };
            let rel = format!("uploads/{}.{}", crypto::sha256_hex_bytes(&bytes), img.ext);
            let abs = uploads_dir.join(&rel);
            if let Some(parent) = abs.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            if tokio::fs::metadata(&abs).await.is_err() {
                tokio::fs::write(&abs, &bytes).await?;
            }
            let aid = repos::create_attachment(
                pool,
                card_id,
                &img.file_name,
                &rel,
                bytes.len() as i64,
                &img.mime,
                owner_id,
            )
            .await?;
            sqlx::query("UPDATE attachments SET created_at = ? WHERE id = ?")
                .bind(img.created_at)
                .bind(aid)
                .execute(pool)
                .await?;
            image_links.insert(
                img.block_id.clone(),
                format!("![{}](/api/attachments/{aid}/download?inline=1)", img.file_name),
            );
            attachments += 1;
        }

        // 把描述里的图片占位符换成真正的 Markdown 图片（位置与 Focalboard 一致）
        if card.description.contains("{{img:") {
            let rendered = fill_images(&card.description, &image_links);
            sqlx::query("UPDATE cards SET description = ? WHERE id = ?")
                .bind(&rendered)
                .bind(card_id)
                .execute(pool)
                .await?;
        }

        for c in &card.comments {
            let cid = repos::create_comment(pool, card_id, owner_id, &c.content, None, None).await?;
            sqlx::query("UPDATE comments SET created_at = ?, updated_at = ? WHERE id = ?")
                .bind(c.created_at)
                .bind(c.created_at)
                .bind(cid)
                .execute(pool)
                .await?;
            comments += 1;
        }

        cards += 1;
        if (idx + 1) % 20 == 0 {
            println!("  已导入 {}/{} 张卡片…", idx + 1, plan.cards.len());
        }
    }

    println!(
        "\n导入完成：{} 列 / {} 张卡片 / {} 个清单项 / {} 条评论 / {} 张图片附件{}",
        plan.columns.len(),
        cards,
        checklist_items,
        comments,
        attachments,
        if missing_files > 0 {
            format!("（{missing_files} 个附件文件缺失已跳过）")
        } else {
            String::new()
        }
    );
    Ok(())
}

// ============ 读取 Focalboard ============

async fn open_source(path: &Path) -> anyhow::Result<SqlitePool> {
    let opts = SqliteConnectOptions::new().filename(path).read_only(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(opts)
        .await?;
    Ok(pool)
}

async fn load_boards(pool: &SqlitePool) -> anyhow::Result<Vec<FbBoard>> {
    let rows = sqlx::query(
        "SELECT id, title, description, icon, CAST(card_properties AS TEXT) AS card_properties \
         FROM boards WHERE delete_at = 0 ORDER BY title",
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let raw: String = r.try_get("card_properties")?;
        out.push(FbBoard {
            id: r.try_get("id")?,
            title: r.try_get("title")?,
            description: r.try_get::<String, _>("description").unwrap_or_default(),
            icon: r.try_get::<String, _>("icon").unwrap_or_default(),
            props: parse_props(&raw),
        });
    }
    Ok(out)
}

async fn load_blocks(pool: &SqlitePool, board_id: &str) -> anyhow::Result<Vec<FbBlock>> {
    let rows = sqlx::query(
        "SELECT id, parent_id, type, title, CAST(fields AS TEXT) AS fields, create_at, update_at \
         FROM blocks WHERE board_id = ? AND delete_at = 0 ORDER BY create_at",
    )
    .bind(board_id)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let raw: String = r.try_get("fields").unwrap_or_else(|_| "{}".into());
        out.push(FbBlock {
            id: r.try_get("id")?,
            parent_id: r.try_get::<String, _>("parent_id").unwrap_or_default(),
            kind: r.try_get("type")?,
            title: r.try_get::<String, _>("title").unwrap_or_default(),
            fields: serde_json::from_str(&raw).unwrap_or(Value::Null),
            create_at: r.try_get("create_at").unwrap_or(0),
            update_at: r.try_get("update_at").unwrap_or(0),
        });
    }
    Ok(out)
}

/// 取自看板视图的分组属性（生成列）与卡片顺序。
async fn load_view(pool: &SqlitePool, board_id: &str, board: &FbBoard) -> anyhow::Result<(Option<String>, Vec<String>)> {
    let rows = sqlx::query(
        "SELECT CAST(fields AS TEXT) AS fields FROM blocks \
         WHERE board_id = ? AND type = 'view' AND delete_at = 0",
    )
    .bind(board_id)
    .fetch_all(pool)
    .await?;
    for r in rows {
        let raw: String = r.try_get("fields").unwrap_or_else(|_| "{}".into());
        let f: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let is_board = f.get("viewType").and_then(Value::as_str) == Some("board");
        let group_by = f.get("groupById").and_then(Value::as_str).map(str::to_string);
        if is_board && group_by.is_some() {
            let order = f
                .get("cardOrder")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            return Ok((group_by, order));
        }
    }
    // 兼容：没有看板视图时，回退到名为「状态」的选择属性
    let fallback = board
        .props
        .iter()
        .find(|p| p.kind == "select" && (p.name == "状态" || p.name.eq_ignore_ascii_case("status")))
        .map(|p| p.id.clone());
    Ok((fallback, Vec::new()))
}

fn parse_props(raw: &str) -> Vec<FbProp> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    list.iter()
        .map(|p| FbProp {
            id: p.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
            name: p.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            kind: p.get("type").and_then(Value::as_str).unwrap_or_default().to_string(),
            options: p
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .map(|o| FbOption {
                            id: o.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
                            value: o.get("value").and_then(Value::as_str).unwrap_or_default().to_string(),
                            color: o.get("color").and_then(Value::as_str).unwrap_or_default().to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

// ============ 映射计划 ============

struct ImportPlan {
    columns: Vec<ColumnPlan>,
    cards: Vec<CardPlan>,
}

struct ColumnPlan {
    name: String,
    color: String,
    is_done: bool,
}

struct CardPlan {
    title: String,
    description: String,
    priority: String,
    due_date: Option<NaiveDate>,
    column_index: usize,
    position: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    checklist: Vec<(String, bool)>,
    comments: Vec<CommentPlan>,
    images: Vec<ImagePlan>,
}

struct CommentPlan {
    content: String,
    created_at: DateTime<Utc>,
}

struct ImagePlan {
    /// Focalboard 里对应的 image 块 id，用于在描述 Markdown 中回填图片位置。
    block_id: String,
    file_name: String,
    source: PathBuf,
    ext: String,
    mime: String,
    created_at: DateTime<Utc>,
}

async fn build_plan(
    pool: &SqlitePool,
    board: &FbBoard,
    blocks: &[FbBlock],
    status_prop_id: Option<&str>,
    card_order: &[String],
    files_dir: &Path,
) -> anyhow::Result<ImportPlan> {
    let index: HashMap<&str, &FbBlock> = blocks.iter().map(|b| (b.id.as_str(), b)).collect();
    let mut children: HashMap<&str, Vec<&FbBlock>> = HashMap::new();
    let mut comments: HashMap<&str, Vec<&FbBlock>> = HashMap::new();
    for b in blocks {
        if b.kind == "comment" {
            comments.entry(b.parent_id.as_str()).or_default().push(b);
        } else if !b.parent_id.is_empty() {
            children.entry(b.parent_id.as_str()).or_default().push(b);
        }
    }

    // 列：分组属性的选项顺序即列顺序
    let status_prop = status_prop_id
        .and_then(|id| board.props.iter().find(|p| p.id == id))
        .or_else(|| board.props.iter().find(|p| p.kind == "select" && p.name == "状态"));
    let mut columns: Vec<ColumnPlan> = status_prop
        .map(|p| {
            p.options
                .iter()
                .map(|o| ColumnPlan {
                    name: o.value.clone(),
                    color: color_of(&o.color),
                    is_done: is_done_column(&o.value),
                })
                .collect()
        })
        .unwrap_or_default();
    if columns.is_empty() {
        columns.push(ColumnPlan {
            name: "待办".into(),
            color: "#94A3B8".into(),
            is_done: false,
        });
        columns.push(ColumnPlan {
            name: "已完成".into(),
            color: "#22C55E".into(),
            is_done: true,
        });
    }

    let priority_prop = board
        .props
        .iter()
        .find(|p| p.kind == "select" && (p.name.contains("优先级") || p.name.eq_ignore_ascii_case("priority")));
    let date_prop = board
        .props
        .iter()
        .find(|p| p.kind == "date" && ["完成", "截止", "due", "deadline", "end"].iter().any(|k| p.name.to_lowercase().contains(k)))
        .or_else(|| board.props.iter().find(|p| p.kind == "date"));

    // 卡片顺序：看板视图的 cardOrder 优先，其余按创建时间
    let mut cards: Vec<&FbBlock> = blocks.iter().filter(|b| b.kind == "card").collect();
    if !card_order.is_empty() {
        let rank: HashMap<&str, usize> = card_order
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        cards.sort_by_key(|c| rank.get(c.id.as_str()).copied().unwrap_or(usize::MAX));
    }

    let mut plans = Vec::with_capacity(cards.len());
    for (pos, card) in cards.iter().enumerate() {
        let props = card.fields.get("properties").and_then(Value::as_object);
        let prop_value = |id: &str| -> Option<&Value> { props.and_then(|m| m.get(id)) };

        let status_raw = status_prop
            .and_then(|p| prop_value(&p.id))
            .and_then(value_text);
        let column_index = status_raw
            .as_deref()
            .and_then(|raw| {
                status_prop.and_then(|p| {
                    p.options
                        .iter()
                        .position(|o| o.id == raw || o.value == raw)
                        .or_else(|| columns.iter().position(|c| c.name == raw))
                })
            })
            .unwrap_or(0)
            .min(columns.len().saturating_sub(1));

        let priority = priority_prop
            .and_then(|p| prop_value(&p.id))
            .and_then(value_text)
            .map(|raw| {
                let label = priority_prop
                    .and_then(|p| p.options.iter().find(|o| o.id == raw || o.value == raw))
                    .map(|o| o.value.clone())
                    .unwrap_or(raw);
                priority_of(&label)
            })
            .unwrap_or_else(|| "p2".to_string());

        let due_date = date_prop.and_then(|p| prop_value(&p.id)).and_then(parse_date_value);

        let (description, checklist, image_ids) = build_content(card, &children, &index);

        let mut images = Vec::new();
        for iid in image_ids {
            if let Some(img) = resolve_image(pool, &index, &iid, files_dir).await? {
                images.push(img);
            }
        }

        let mut card_comments: Vec<CommentPlan> = comments
            .get(card.id.as_str())
            .map(|list| {
                list.iter()
                    .map(|c| CommentPlan {
                        content: hard_breaks(&c.title),
                        created_at: ms_to_time(c.create_at),
                    })
                    .collect()
            })
            .unwrap_or_default();
        card_comments.sort_by_key(|c| c.created_at);

        plans.push(CardPlan {
            title: card.title.clone(),
            description,
            priority,
            due_date,
            column_index,
            position: pos as i64,
            created_at: ms_to_time(card.create_at),
            updated_at: ms_to_time(if card.update_at > 0 { card.update_at } else { card.create_at }),
            checklist,
            comments: card_comments,
            images,
        });
    }

    Ok(ImportPlan {
        columns,
        cards: plans,
    })
}

fn print_plan(board: &FbBoard, plan: &ImportPlan, dry_run: bool) {
    let mut counts = vec![0usize; plan.columns.len()];
    let last = plan.columns.len().saturating_sub(1);
    for c in &plan.cards {
        counts[c.column_index.min(last)] += 1;
    }
    println!("源看板：{}（{}）", board.title, board.id);
    if !board.description.is_empty() {
        println!("  描述：{}", board.description.replace('\n', " "));
    }
    println!("  列（{}）：", plan.columns.len());
    for (i, c) in plan.columns.iter().enumerate() {
        println!(
            "    {:<10} {:<8} {}{}",
            c.name,
            counts[i],
            c.color,
            if c.is_done { "  [完成列]" } else { "" }
        );
    }
    let with_desc = plan.cards.iter().filter(|c| !c.description.is_empty()).count();
    let checks: usize = plan.cards.iter().map(|c| c.checklist.len()).sum();
    let cmts: usize = plan.cards.iter().map(|c| c.comments.len()).sum();
    let imgs: usize = plan.cards.iter().map(|c| c.images.len()).sum();
    let dued = plan.cards.iter().filter(|c| c.due_date.is_some()).count();
    println!(
        "  卡片 {} 张｜描述 {} 段｜清单项 {}｜评论 {}｜图片 {}｜完成时间 {}",
        plan.cards.len(),
        with_desc,
        checks,
        cmts,
        imgs,
        dued
    );
    if dry_run {
        println!("\n卡片预览（前 20 张）：");
        for c in plan.cards.iter().take(20) {
            println!(
                "  [{:<8}] {:<24} {:<4} 清单{} 评论{} 图{}",
                plan.columns[c.column_index].name,
                truncate(&c.title, 24),
                c.priority,
                c.checklist.len(),
                c.comments.len(),
                c.images.len()
            );
        }
    }
}

// ============ 卡片内容 ============

/// 组装卡片的 Markdown 描述、清单条目与图片块 ID。
fn build_content(
    card: &FbBlock,
    children: &HashMap<&str, Vec<&FbBlock>>,
    index: &HashMap<&str, &FbBlock>,
) -> (String, Vec<(String, bool)>, Vec<String>) {
    let mut ordered: Vec<String> = Vec::new();
    if let Some(order) = card.fields.get("contentOrder") {
        flatten_order(order, &mut ordered);
    }
    if ordered.is_empty() {
        // 老数据没有 contentOrder：按创建顺序
        if let Some(list) = children.get(card.id.as_str()) {
            ordered = list.iter().map(|b| b.id.clone()).collect();
        }
    }

    let mut blocks: Vec<String> = Vec::new();
    let mut checklist: Vec<(String, bool)> = Vec::new();
    let mut images: Vec<String> = Vec::new();

    for id in ordered {
        let Some(b) = index.get(id.as_str()) else { continue };
        match b.kind.as_str() {
            "checkbox" => {
                let done = b.fields.get("value").and_then(Value::as_bool).unwrap_or(false);
                checklist.push((b.title.clone(), done));
            }
            // 图片先占位，落库拿到附件 id 后再回填成 Markdown 图片
            "image" | "attachment" | "video" | "audio" => {
                images.push(b.id.clone());
                blocks.push(format!("{{{{img:{}}}}}", b.id));
            }
            "divider" => blocks.push("---".into()),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = b.kind[1..].parse::<usize>().unwrap_or(1).clamp(1, 6);
                blocks.push(format!("{} {}", "#".repeat(level), hard_breaks(&b.title)));
            }
            "quote" => {
                let quoted = hard_breaks(&b.title)
                    .lines()
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                blocks.push(quoted);
            }
            "code" => blocks.push(format!("```\n{}\n```", b.title.trim_end())),
            "list" | "bullet" | "listItem" => {
                blocks.push(format!("- {}", hard_breaks(&b.title)));
            }
            _ => {
                let text = hard_breaks(&b.title);
                if !text.is_empty() {
                    blocks.push(text);
                }
            }
        }
    }

    (blocks.join("\n\n"), checklist, images)
}

/// 把描述里的 `{{img:<block_id>}}` 占位符替换成真正的 Markdown 图片。
/// 找不到对应附件（源文件缺失）的占位符整段丢弃，并压掉多余空行。
fn fill_images(description: &str, links: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(description.len());
    let mut rest = description;
    while let Some(start) = rest.find("{{img:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "{{img:".len()..];
        match after.find("}}") {
            Some(end) => {
                if let Some(md) = links.get(after[..end].trim()) {
                    out.push_str(md);
                }
                rest = &after[end + 2..];
            }
            None => {
                rest = after;
            }
        }
    }
    out.push_str(rest);

    // 丢弃占位符后可能留下连续空行，压回标准段落间距
    let mut cleaned = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.split('\n') {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !cleaned.is_empty() {
            let keep = blank.min(1);
            for _ in 0..keep {
                cleaned.push('\n');
            }
        }
        cleaned.push_str(line);
        cleaned.push('\n');
        blank = 0;
    }
    cleaned.trim_end().to_string()
}

fn flatten_order(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => {
            for item in items {
                flatten_order(item, out);
            }
        }
        _ => {}
    }
}

/// Focalboard 的换行在 Markdown 里是软换行，这里转成硬换行（行尾两个空格）以保持原样。
fn hard_breaks(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("  \n")
        .trim_end()
        .to_string()
}

async fn resolve_image(
    pool: &SqlitePool,
    index: &HashMap<&str, &FbBlock>,
    block_id: &str,
    files_dir: &Path,
) -> anyhow::Result<Option<ImagePlan>> {
    let Some(b) = index.get(block_id) else { return Ok(None) };
    let Some(file_id) = b.fields.get("fileId").and_then(Value::as_str) else {
        return Ok(None);
    };
    let stem = file_id.rsplit_once('.').map(|(s, _)| s).unwrap_or(file_id);
    let ext = file_id
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_else(|| "bin".into());

    // Focalboard 的 file_info.id 不带磁盘文件名前缀 7
    let mut row = sqlx::query("SELECT name, path FROM file_info WHERE id = ?")
        .bind(stem)
        .fetch_optional(pool)
        .await?;
    if row.is_none()
        && let Some(stripped) = stem.strip_prefix('7')
    {
        row = sqlx::query("SELECT name, path FROM file_info WHERE id = ?")
            .bind(stripped)
            .fetch_optional(pool)
            .await?;
    }
    let Some(row) = row else { return Ok(None) };
    let rel: String = row.try_get("path").unwrap_or_default();
    let name: String = row
        .try_get::<String, _>("name")
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| file_id.to_string());
    let source = files_dir.join(rel.replace('\\', "/"));
    if !source.is_file() {
        return Ok(None);
    }
    Ok(Some(ImagePlan {
        block_id: b.id.clone(),
        ext: if ext.is_empty() { "png".into() } else { ext },
        mime: mime_guess::from_path(&name).first_or_octet_stream().to_string(),
        file_name: name,
        source,
        created_at: ms_to_time(b.create_at),
    }))
}

// ============ 工具函数 ============

async fn resolve_owner(pool: &SqlitePool, username: Option<&str>) -> anyhow::Result<i64> {
    let name = username.unwrap_or("admin");
    if let Some(u) = repos::get_user_by_username(pool, name).await? {
        return Ok(u.id);
    }
    let users = repos::list_users(pool, 0, 1, None).await?;
    match users.first() {
        Some(u) => {
            println!("未找到用户 {name}，改用用户 {}", u.username);
            Ok(u.id)
        }
        None => anyhow::bail!("数据库里没有用户，请先启动服务并注册账号"),
    }
}

async fn resolve_project(
    pool: &SqlitePool,
    board: &FbBoard,
    plan: &ImportPlan,
    args: &Args,
    owner_id: i64,
) -> anyhow::Result<(i64, String)> {
    if let Some(name) = args.project.strip_prefix("NEW:") {
        let name = name.trim();
        if name.is_empty() {
            anyhow::bail!("--project NEW: 后需要项目名称");
        }
        let key = match &args.project_key {
            Some(k) => {
                services::validate_project_key(k)?;
                k.clone()
            }
            None => suggest_key(pool).await?,
        };
        let icon_text = decode_icon(&board.icon);
        if repos::get_project_by_key(pool, &key).await?.is_some() {
            anyhow::bail!("项目 Key {key} 已被占用，请用 --project-key 换一个");
        }
        // 项目描述沿用看板描述；没有描述时用列名兜底
        let description = if board.description.trim().is_empty() {
            plan.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" / ")
        } else {
            board.description.trim().to_string()
        };
        let project_id = repos::create_project(pool, &key, name, &description, "#22C55E", &icon_text, owner_id).await?;
        repos::add_member(pool, project_id, owner_id, permission::ROLE_OWNER).await?;
        return Ok((project_id, key));
    }

    let project = repos::get_project_by_key(pool, &args.project)
        .await?
        .ok_or_else(|| anyhow::anyhow!("项目 {} 不存在（新建请用 --project \"NEW:项目名\"）", args.project))?;
    Ok((project.id, project.key))
}

/// 生成一个未被占用的项目 Key（FB1、FB2 …）。
async fn suggest_key(pool: &SqlitePool) -> anyhow::Result<String> {
    for n in 1..100 {
        let key = format!("FB{n}");
        if repos::get_project_by_key(pool, &key).await?.is_none() {
            println!("未指定 --project-key，自动使用项目 Key：{key}");
            return Ok(key);
        }
    }
    anyhow::bail!("无法自动生成项目 Key，请用 --project-key 指定")
}

fn value_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Focalboard 的日期属性值是 `{"from":<毫秒>}`（字符串形式），毫秒按 UTC 当天中午取值。
fn parse_date_value(v: &Value) -> Option<NaiveDate> {
    match v {
        Value::Number(n) => ms_to_date(n.as_i64()?),
        Value::String(s) => {
            let s = s.trim();
            if let Ok(n) = s.parse::<i64>() {
                return ms_to_date(n);
            }
            if s.starts_with('{') {
                let parsed: Value = serde_json::from_str(s).ok()?;
                return parsed.get("from").and_then(|f| match f {
                    Value::Number(n) => n.as_i64().and_then(ms_to_date),
                    Value::String(t) => t.parse::<i64>().ok().and_then(ms_to_date),
                    _ => None,
                });
            }
            NaiveDate::parse_from_str(s.get(..10).unwrap_or(s), "%Y-%m-%d").ok()
        }
        Value::Object(m) => m.get("from").and_then(|f| match f {
            Value::Number(n) => n.as_i64().and_then(ms_to_date),
            Value::String(t) => t.parse::<i64>().ok().and_then(ms_to_date),
            _ => None,
        }),
        _ => None,
    }
}

fn ms_to_date(ms: i64) -> Option<NaiveDate> {
    Utc.timestamp_millis_opt(ms).single().map(|t| t.date_naive())
}

fn ms_to_time(ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms).single().unwrap_or_else(Utc::now)
}

fn priority_of(label: &str) -> String {
    let l = label.trim();
    if l.contains("紧急") || l.contains("最高") || l.eq_ignore_ascii_case("urgent") {
        "p0".into()
    } else if l.contains("高") || l.eq_ignore_ascii_case("high") {
        "p1".into()
    } else if l.contains("低") || l.eq_ignore_ascii_case("low") {
        "p3".into()
    } else {
        "p2".into()
    }
}

fn is_done_column(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    n.contains("完成") || n.contains("done") || n.contains("complete") || n.contains("closed")
}

/// Focalboard 的 propColor* 转 DoDoGo 的十六进制色值。
fn color_of(color: &str) -> String {
    match color {
        "propColorGray" => "#94A3B8",
        "propColorBrown" => "#B08968",
        "propColorOrange" => "#F59E0B",
        "propColorYellow" => "#EAB308",
        "propColorGreen" => "#22C55E",
        "propColorBlue" => "#3B82F6",
        "propColorPurple" => "#8B5CF6",
        "propColorPink" => "#EC4899",
        "propColorRed" => "#EF4444",
        "propColorSky" => "#0EA5E9",
        "propColorTeal" => "#14B8A6",
        _ => "#94A3B8",
    }
    .to_string()
}

/// 看板图标在 Focalboard 里是 emoji 的十六进制字节。
fn decode_icon(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    // 旧版 Focalboard 存十六进制字节；新版直接存 emoji 文本
    let looks_hex = raw.len().is_multiple_of(2) && raw.chars().all(|c| c.is_ascii_hexdigit());
    if !looks_hex {
        return raw.to_string();
    }
    let bytes: Option<Vec<u8>> = (0..raw.len() / 2)
        .map(|i| u8::from_str_radix(raw.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect();
    bytes
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| raw.to_string())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}
