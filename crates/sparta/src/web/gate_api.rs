//! Access reader endpoints: status, connection test, user list refresh,
//! synchronization and confirmation of pending changes.

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::{ApiError, ApiResult};
use crate::app::AppState;
use crate::gate::sync::{self, Ctx, BULK_CONFIRM_FROM};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/gate/status", get(status))
        .route("/api/gate/test", post(test))
        .route("/api/gate/refresh-users", post(refresh_users))
        .route("/api/gate/sync", post(sync_now))
        .route("/api/gate/apply", post(apply))
}

async fn status(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let gate = &app.settings.gate;
    let events = {
        let conn = app.db.lock();
        sync::recent_events(&conn, 60)?
    };
    Ok(Json(json!({
        "enabled": gate.enabled,
        "dry_run": gate.dry_run,
        "driver": gate.driver,
        "address": format!("{}:{}", gate.ip, gate.port),
        "sync_interval_min": gate.sync_interval_min,
        "bulk_confirm_from": BULK_CONFIRM_FROM,
        "status": app.gate.snapshot(),
        "events": events,
    })))
}

/// Run a blocking reader operation off the async threads.
async fn blocking<T, F>(app: &AppState, work: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&crate::app::App) -> T + Send + 'static,
{
    let task_app = app.clone();
    tokio::task::spawn_blocking(move || work(&task_app))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))
}

async fn test(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let result = blocking(&app, |app| sync::test(&Ctx::of(app))).await?;
    match result {
        Ok(info) => Ok(Json(json!({ "ok": true, "device": info }))),
        Err(err) => {
            log::warn!("reader connection test failed: {err}");
            Ok(Json(json!({ "ok": false, "error": err.to_string() })))
        }
    }
}

async fn refresh_users(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let result = blocking(&app, |app| sync::refresh_users(&Ctx::of(app))).await?;
    match result {
        Ok(count) => Ok(Json(json!({ "ok": true, "users": count }))),
        Err(err) => {
            log::warn!("reading the reader user list failed: {err}");
            Ok(Json(json!({ "ok": false, "error": err.to_string() })))
        }
    }
}

async fn sync_now(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let report = blocking(&app, |app| sync::sync_once(&Ctx::of(app), false)).await?;
    Ok(Json(json!(report)))
}

/// "Aplicar": the user confirmed a change of many members at once.
async fn apply(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let report = blocking(&app, |app| sync::sync_once(&Ctx::of(app), true)).await?;
    Ok(Json(json!(report)))
}
