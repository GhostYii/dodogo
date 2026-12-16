//! 全局表格视图接口（仅项目所有者 / 管理员可见）
//!
//! `GET /api/projects/{key}/table` 返回项目下所有未删除卡片的完整状态信息，
//! 以及分类维度（看板 / 列（状态） / 成员 / 标签 / 里程碑 / 版本）。

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::response::IntoResponse;

use crate::error::{AppError, AppResult};
use crate::middleware::RequireAuth;
use crate::models::{
    AssigneeDto, BoardDto, LabelDto, MetaRefDto, ProjectTableDto, TableCardDto, TableColumnDto,
};
use crate::permission;
use crate::repos;
use crate::response::ok;
use crate::state::AppState;

pub fn routes() -> axum::Router<AppState> {
    use axum::routing::get;
    axum::Router::new().route("/projects/{key}/table", get(project_table))
}

async fn project_table(
    State(state): State<AppState>,
    user: RequireAuth,
    Path(key): Path<String>,
) -> AppResult<impl IntoResponse> {
    let project = repos::get_project_by_key(&state.pool, &key)
        .await?
        .ok_or(AppError::NotFound)?;
    // 仅所有者 / 管理员（系统管理员在 require_member 中按所有者处理）
    permission::require_role(&state.pool, &project, &user.0, permission::ROLE_ADMIN).await?;

    let boards = repos::list_boards(&state.pool, project.id).await?;
    let board_name: HashMap<i64, String> =
        boards.iter().map(|b| (b.id, b.name.clone())).collect();

    // 所有列（状态），带所属看板名
    let mut columns: Vec<TableColumnDto> = Vec::new();
    let mut column_map: HashMap<i64, TableColumnDto> = HashMap::new();
    for board in &boards {
        for col in repos::list_columns(&state.pool, board.id).await? {
            let dto = TableColumnDto {
                id: col.id,
                board_id: board.id,
                board_name: board.name.clone(),
                name: col.name,
                position: col.position,
                color: col.color,
                is_done: col.is_done,
            };
            column_map.insert(dto.id, dto.clone());
            columns.push(dto);
        }
    }

    // 成员（指派人显示）
    let members = repos::list_members(&state.pool, project.id).await?;
    let mut member_map: HashMap<i64, AssigneeDto> = HashMap::new();
    for m in &members {
        member_map.insert(
            m.user_id,
            AssigneeDto {
                id: m.user_id,
                username: m.username.clone(),
                display_name: m.display_name.clone(),
                avatar_path: m.avatar_path.clone(),
            },
        );
    }
    let member_dtos: Vec<AssigneeDto> = members
        .iter()
        .map(|m| AssigneeDto {
            id: m.user_id,
            username: m.username.clone(),
            display_name: m.display_name.clone(),
            avatar_path: m.avatar_path.clone(),
        })
        .collect();

    // 标签
    let labels = repos::list_labels(&state.pool, project.id).await?;
    let label_map: HashMap<i64, LabelDto> =
        labels.iter().map(|l| (l.id, LabelDto::from(l.clone()))).collect();
    let mut card_labels: HashMap<i64, Vec<i64>> = HashMap::new();
    let cl_rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT cl.card_id, cl.label_id FROM card_labels cl \
         JOIN cards c ON c.id = cl.card_id \
         WHERE c.project_id = ? AND c.status <> 'deleted'",
    )
    .bind(project.id)
    .fetch_all(&state.pool)
    .await?;
    for (card_id, label_id) in cl_rows {
        if label_map.contains_key(&label_id) {
            card_labels.entry(card_id).or_default().push(label_id);
        }
    }

    // 里程碑 / 版本（名称映射 + 分类维度）
    let milestones = repos::list_milestones(&state.pool, project.id).await?;
    let versions = repos::list_versions(&state.pool, project.id).await?;
    let milestone_name: HashMap<i64, String> =
        milestones.iter().map(|m| (m.id, m.name.clone())).collect();
    let version_name: HashMap<i64, String> =
        versions.iter().map(|v| (v.id, v.name.clone())).collect();

    // 卡片
    let cards = repos::list_cards_by_project(&state.pool, project.id).await?;
    let card_dtos: Vec<TableCardDto> = cards
        .into_iter()
        .map(|c| {
            let col = column_map.get(&c.column_id);
            TableCardDto {
                id: c.id,
                no: c.no,
                number: c.number(&project.key),
                title: c.title,
                board_id: c.board_id,
                board_name: board_name.get(&c.board_id).cloned().unwrap_or_default(),
                column_id: c.column_id,
                column_name: col.map(|x| x.name.clone()).unwrap_or_default(),
                column_color: col.map(|x| x.color.clone()).unwrap_or_default(),
                column_is_done: col.map(|x| x.is_done).unwrap_or(false),
                priority: c.priority,
                assignee: c.assignee_id.and_then(|aid| member_map.get(&aid).cloned()),
                label_ids: card_labels.get(&c.id).cloned().unwrap_or_default(),
                start_date: c.start_date,
                due_date: c.due_date,
                estimate_hours: c.estimate_hours,
                milestone_id: c.milestone_id,
                milestone_name: c
                    .milestone_id
                    .and_then(|mid| milestone_name.get(&mid).cloned()),
                version_id: c.version_id,
                version_name: c.version_id.and_then(|vid| version_name.get(&vid).cloned()),
                status: c.status,
                created_at: c.created_at,
                updated_at: c.updated_at,
            }
        })
        .collect();

    let dto = ProjectTableDto {
        project_key: project.key.clone(),
        project_name: project.name.clone(),
        boards: boards.into_iter().map(BoardDto::from).collect(),
        columns,
        cards: card_dtos,
        members: member_dtos,
        labels: labels.iter().map(|l| LabelDto::from(l.clone())).collect(),
        milestones: milestones
            .iter()
            .map(|m| MetaRefDto { id: m.id, name: m.name.clone() })
            .collect(),
        versions: versions
            .iter()
            .map(|v| MetaRefDto { id: v.id, name: v.name.clone() })
            .collect(),
    };

    Ok(ok(dto))
}
