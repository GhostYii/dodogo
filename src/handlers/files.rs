//! 附件与头像上传/下载接口

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderName, HeaderValue};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::error::{AppError, AppResult};
use crate::middleware::RequireAuth;
use crate::models::STATUS_DELETED;
use crate::permission;
use crate::repos;
use crate::response::ok;
use crate::state::AppState;

pub fn routes() -> axum::Router<AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/cards/{id}/attachments", post(upload_attachment))
        .route("/attachments/{id}", axum::routing::delete(delete_attachment))
        .route("/attachments/{id}/download", get(download_attachment))
        .route("/avatars/{user_id}", get(serve_avatar))
        .route("/project-icons/{project_id}", get(serve_project_icon))
}

/// 项目自定义图标（无需登录，随项目列表/工作台展示）。
async fn serve_project_icon(State(state): State<AppState>, Path(project_id): Path<i64>) -> AppResult<Response> {
    let p = repos::get_project_by_id(&state.pool, project_id).await?.ok_or(AppError::NotFound)?;
    if p.icon_path.is_empty() {
        return Ok(Response::builder().status(404).body(Body::from("no icon")).unwrap());
    }
    let abs = state.config.uploads_dir().join(&p.icon_path);
    match tokio::fs::read(&abs).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&p.icon_path).first_or_octet_stream().to_string();
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap_or_else(|_| HeaderValue::from_static("image/png")));
            resp.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            Ok(resp)
        }
        Err(_) => Ok(Response::builder().status(404).body(Body::from("no icon")).unwrap()),
    }
}

async fn upload_attachment(
    State(state): State<AppState>,
    user: RequireAuth,
    Path(id): Path<i64>,
    mut multipart: Multipart,
) -> AppResult<impl IntoResponse> {
    let card = repos::get_card(&state.pool, id).await?.ok_or(AppError::NotFound)?;
    if card.status == STATUS_DELETED {
        return Err(AppError::NotFound);
    }
    let project = repos::get_project_by_id(&state.pool, card.project_id).await?.ok_or(AppError::NotFound)?;
    permission::require_role(&state.pool, &project, &user.0, permission::ROLE_MEMBER).await?;

    while let Some(field) = multipart.next_field().await.map_err(|e| AppError::Param(e.to_string()))? {
        if field.name() == Some("file") {
            let file_name = field.file_name().unwrap_or("file").to_string();
            let content_type = field.content_type().map(|s| s.to_string()).unwrap_or_default();
            let data = field.bytes().await.map_err(|e| AppError::Param(e.to_string()))?;
            let max = state.config.upload.max_file_mb * 1024 * 1024;
            if data.len() > max {
                return Err(AppError::Param("文件超过大小限制".into()));
            }
            let ext = file_name.rsplit('.').next().unwrap_or("bin").to_lowercase();
            let safe_ext: String = ext.chars().filter(|c| c.is_alphanumeric()).take(10).collect();
            let hash = crate::crypto::sha256_hex_bytes(&data);
            // 以内容哈希命名（无日期前缀），同一份内容始终映射到同一路径，磁盘全局去重
            let rel = format!("uploads/{}.{}", hash, safe_ext);
            // 数据库去重：同一卡片内已存在相同内容则复用，不再建副本
            if let Some(existing) = sqlx::query_as::<_, crate::models::Attachment>(
                "SELECT * FROM attachments WHERE card_id = ? AND file_path = ? LIMIT 1",
            )
            .bind(id)
            .bind(&rel)
            .fetch_optional(&state.pool)
            .await?
            {
                return Ok(ok(json!({ "id": existing.id, "fileName": existing.file_name, "fileSize": existing.file_size, "dedup": true })));
            }
            let abs = state.config.uploads_dir().join(&rel);
            if let Some(parent) = abs.parent() {
                tokio::fs::create_dir_all(parent).await.map_err(|e| AppError::Internal(e.into()))?;
            }
            // 磁盘去重：文件已存在则跳过写入
            if !tokio::fs::metadata(&abs).await.is_ok() {
                tokio::fs::write(&abs, &data).await.map_err(|e| AppError::Internal(e.into()))?;
            }
            let aid = repos::create_attachment(&state.pool, id, &file_name, &rel, data.len() as i64, &content_type, user.0.id).await?;
            return Ok(ok(json!({ "id": aid, "fileName": file_name, "fileSize": data.len() })));
        }
    }
    Err(AppError::Param("缺少文件字段".into()))
}

async fn delete_attachment(State(state): State<AppState>, user: RequireAuth, Path(id): Path<i64>) -> AppResult<impl IntoResponse> {
    let a = repos::get_attachment(&state.pool, id).await?.ok_or(AppError::NotFound)?;
    let card = repos::get_card(&state.pool, a.card_id).await?.ok_or(AppError::NotFound)?;
    let project = repos::get_project_by_id(&state.pool, card.project_id).await?.ok_or(AppError::NotFound)?;
    let role = permission::require_member(&state.pool, &project, &user.0).await?;
    if a.uploader_id != user.0.id && !permission::role_at_least(&role, permission::ROLE_ADMIN) {
        return Err(AppError::Forbidden);
    }
    repos::delete_attachment(&state.pool, id).await?;
    let abs = state.config.uploads_dir().join(&a.file_path);
    let _ = tokio::fs::remove_file(&abs).await;
    Ok(crate::response::ok_empty())
}

/// 下载接口的查询参数：`?inline=1` 表示「在浏览器里预览」而不是下载。
#[derive(Debug, Default, serde::Deserialize)]
struct DownloadQuery {
    #[serde(default)]
    inline: Option<String>,
}

/// 允许直接在浏览器内渲染的 MIME 白名单。
/// 注意刻意排除 text/html、image/svg+xml 等可携带脚本的类型，避免预览变成存储型 XSS。
fn inline_safe(mime: &str) -> bool {
    const SAFE: [&str; 9] = [
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "image/bmp",
        "image/avif",
        "image/x-icon",
        "application/pdf",
        "text/plain",
    ];
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    SAFE.contains(&base.as_str()) || base.starts_with("video/") || base.starts_with("audio/")
}

async fn download_attachment(
    State(state): State<AppState>,
    user: RequireAuth,
    Path(id): Path<i64>,
    Query(q): Query<DownloadQuery>,
) -> AppResult<Response> {
    let a = repos::get_attachment(&state.pool, id).await?.ok_or(AppError::NotFound)?;
    let card = repos::get_card(&state.pool, a.card_id).await?.ok_or(AppError::NotFound)?;
    let project = repos::get_project_by_id(&state.pool, card.project_id).await?.ok_or(AppError::NotFound)?;
    permission::require_member(&state.pool, &project, &user.0).await?;
    let abs = state.config.uploads_dir().join(&a.file_path);
    let bytes = tokio::fs::read(&abs).await.map_err(|e| AppError::Internal(e.into()))?;
    let mime = if a.mime_type.is_empty() {
        mime_guess::from_path(&a.file_name).first_or_octet_stream().to_string()
    } else {
        a.mime_type.clone()
    };
    // 附件默认下载；带 ?inline=1 且类型安全时改为浏览器内联预览（新窗口打开）
    let want_inline = matches!(q.inline.as_deref(), Some("1") | Some("true") | Some("yes"));
    let preview = want_inline && inline_safe(&mime);
    let kind = if preview { "inline" } else { "attachment" };
    let mut resp = Response::new(Body::from(bytes));
    resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")));
    let disp = format!("{}; filename=\"{}\"", kind, a.file_name.replace('"', ""));
    if let Ok(v) = HeaderValue::from_str(&disp) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, v);
    }
    // 上传内容可能被 MIME 嗅探成 HTML 执行，统一禁止嗅探
    resp.headers_mut().insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    Ok(resp)
}

async fn serve_avatar(State(state): State<AppState>, Path(user_id): Path<i64>) -> AppResult<Response> {
    let u = repos::get_user_by_id(&state.pool, user_id).await?.ok_or(AppError::NotFound)?;
    let Some(rel) = u.avatar_path else {
        return Ok(Response::builder().status(404).body(Body::from("no avatar")).unwrap());
    };
    let abs = state.config.uploads_dir().join(&rel);
    match tokio::fs::read(&abs).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&rel).first_or_octet_stream().to_string();
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap_or_else(|_| HeaderValue::from_static("image/png")));
            // 头像更新后需立即同步到所有位置，禁止缓存
            resp.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            Ok(resp)
        }
        Err(_) => Ok(Response::builder().status(404).body(Body::from("no avatar")).unwrap()),
    }
}
