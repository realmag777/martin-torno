//! Backup endpoints: run now, status, restore from an uploaded zip, export.

use std::io::Write;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum::extract::Query;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};

use super::{ApiError, ApiResult};
use crate::access;
use crate::app::{now_string, AppState};
use crate::backup::{self, RestoreError};
use crate::db::audit;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/backup/status", get(status))
        .route("/api/backup/run", post(run))
        .route("/api/backup/restore", post(restore))
        .route("/api/backup/export-json", get(export_json))
        .route("/api/backup/settings", put(settings_put))
        .route("/api/fs/dirs", get(fs_dirs))
        .route("/api/fs/mkdir", post(fs_mkdir))
}

async fn status(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let task_app = app.clone();
    let value = tokio::task::spawn_blocking(move || backup::status(&task_app))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(value))
}

/// Save the backup folders and the schedule chosen in the settings screen.
async fn settings_put(
    State(app): State<AppState>,
    Json(input): Json<backup::ConfigInput>,
) -> ApiResult<Json<Value>> {
    let task_app = app.clone();
    let saved = tokio::task::spawn_blocking(move || {
        let before = backup::config(&task_app);
        backup::save_config(&task_app, &input)?;
        let after = backup::config(&task_app);
        let conn = task_app.db.lock();
        let _ = audit::record(
            &conn,
            &now_string(),
            "ui",
            "settings",
            None,
            "backup",
            Some(&json!({ "dirs": before.dirs, "hour": before.hour, "keep_daily": before.keep_daily, "keep_monthly": before.keep_monthly })),
            Some(&json!({ "dirs": after.dirs, "hour": after.hour, "keep_daily": after.keep_daily, "keep_monthly": after.keep_monthly })),
        );
        Ok::<(), &'static str>(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    saved.map_err(|key| ApiError::bad_request(app.dict.t(key)))?;
    status(State(app)).await
}

#[derive(Debug, serde::Deserialize)]
struct DirsQuery {
    #[serde(default)]
    path: String,
}

/// Folders for the folder chooser: the drives, or the sub-folders of a path.
async fn fs_dirs(State(app): State<AppState>, Query(query): Query<DirsQuery>) -> ApiResult<Json<Value>> {
    let listing = tokio::task::spawn_blocking(move || {
        if query.path.trim().is_empty() {
            Some(crate::fsbrowse::roots())
        } else {
            crate::fsbrowse::list(&query.path)
        }
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    match listing {
        Some(listing) => Ok(Json(json!(listing))),
        None => Err(ApiError::bad_request(app.dict.t("error.dir_invalid"))),
    }
}

#[derive(Debug, serde::Deserialize)]
struct MkdirBody {
    path: String,
    name: String,
}

/// Create a folder from the folder chooser.
async fn fs_mkdir(State(app): State<AppState>, Json(body): Json<MkdirBody>) -> ApiResult<Json<Value>> {
    let made = tokio::task::spawn_blocking(move || crate::fsbrowse::make_dir(&body.path, &body.name))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    match made {
        Ok(path) => Ok(Json(json!({ "path": path }))),
        Err(key) => Err(ApiError::bad_request(app.dict.t(key))),
    }
}

async fn run(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    if backup::config(&app).dirs.is_empty() {
        return Err(ApiError::bad_request(app.dict.t("backup.not_configured")));
    }
    let task_app = app.clone();
    let outcome = tokio::task::spawn_blocking(move || backup::run(&task_app))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    match outcome {
        Ok(outcome) => Ok(Json(json!(outcome))),
        Err(err) => {
            log::error!("manual backup failed: {err:#}");
            Err(ApiError::internal(app.dict.t("error.backup_failed")))
        }
    }
}

/// Receive a backup zip (streamed to disk, it may be large) and restore it.
async fn restore(State(app): State<AppState>, body: Body) -> ApiResult<Json<Value>> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let work = app.paths.data.join(format!("restore-work-{stamp}"));
    std::fs::create_dir_all(&work).map_err(|e| ApiError::internal(e.to_string()))?;
    let upload = work.join("upload.zip");

    let received = async {
        let mut file = std::fs::File::create(&upload)?;
        let mut body = body;
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
            if let Some(chunk) = frame.data_ref() {
                file.write_all(chunk)?;
            }
        }
        file.sync_all()
    }
    .await;
    if let Err(err) = received {
        let _ = std::fs::remove_dir_all(&work);
        log::error!("restore upload failed: {err}");
        return Err(ApiError::internal(app.dict.t("error.restore_failed")));
    }

    let task_app = app.clone();
    let task_work = work.clone();
    let result = tokio::task::spawn_blocking(move || {
        backup::restore_archive(
            &task_app.db,
            &task_app.paths,
            &backup::config(&task_app).password,
            &task_work.join("upload.zip"),
            &task_work,
        )
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    let _ = std::fs::remove_dir_all(&work);

    match result {
        Ok(summary) => {
            log::info!(
                "restored from an uploaded backup: {} members, {} photos, {} documents; previous state kept as {}",
                summary.members,
                summary.photos,
                summary.docs,
                summary.safety_copy
            );
            {
                let conn = app.db.lock();
                audit::record(
                    &conn,
                    &now_string(),
                    "ui",
                    "settings",
                    None,
                    "restore",
                    None,
                    Some(&json!({ "safety_copy": summary.safety_copy })),
                )?;
            }
            // The restored database carries its own interface language.
            app.dict.apply_saved(&app.db.lock());
            access::recompute_all(&app, "restore");
            app.access_changed();
            Ok(Json(json!(summary)))
        }
        Err(RestoreError::Password) => Err(ApiError::bad_request(app.dict.t("error.restore_password"))),
        Err(RestoreError::NotOurs(detail)) => {
            log::warn!("restore rejected: {detail}");
            Err(ApiError::bad_request(app.dict.t("error.restore_not_ours")))
        }
        Err(RestoreError::Other(err)) => {
            log::error!("restore failed: {err:#}");
            Err(ApiError::internal(app.dict.t("error.restore_failed")))
        }
    }
}

/// Plain JSON export of the whole database. This is the only place where
/// readable data leaves the program, and only on the user's explicit request.
async fn export_json(State(app): State<AppState>) -> ApiResult<Response> {
    let export = {
        let conn = app.db.lock();
        backup::export_json(&conn)?
    };
    let bytes = serde_json::to_vec_pretty(&export).map_err(|e| ApiError::internal(e.to_string()))?;
    {
        let conn = app.db.lock();
        audit::record(&conn, &now_string(), "ui", "settings", None, "export_json", None, None)?;
    }
    let name = format!("sparta-export-{}.json", chrono::Local::now().format("%Y-%m-%d"));
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}
