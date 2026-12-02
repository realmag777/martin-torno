//! Import endpoints: upload, preview, apply.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{ApiError, ApiResult};
use crate::access;
use crate::app::{now_string, today, AppState};
use crate::import::{self, PlanRequest, Session, Summary};

/// Spreadsheets with a few thousand members are well below this.
const MAX_IMPORT_BYTES: usize = 20 * 1024 * 1024;
/// Rows sent to the preview table; the totals always cover the whole file.
const PREVIEW_ROWS: usize = 500;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/import/upload", post(upload))
        .route("/api/import/preview", post(preview))
        .route("/api/import/apply", post(apply))
        .layer(DefaultBodyLimit::max(MAX_IMPORT_BYTES))
}

#[derive(Debug, Deserialize)]
struct UploadQuery {
    kind: String,
    name: Option<String>,
}

fn new_session_id() -> String {
    let mut bytes = [0u8; 12];
    // A failure here only makes the id predictable; the id is not a secret.
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Read the uploaded file and answer with its columns and a guessed mapping.
async fn upload(
    State(app): State<AppState>,
    Query(query): Query<UploadQuery>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let importer = import::importer(&query.kind)
        .ok_or_else(|| ApiError::bad_request(app.dict.t("error.import_kind")))?;
    let file_name = query.name.unwrap_or_default();
    let table = match import::read_table(&body, &file_name) {
        Ok(table) => table,
        Err(err) => {
            log::warn!("import file rejected ({file_name}): {err:#}");
            return Err(ApiError::bad_request(app.dict.t("error.import_file")));
        }
    };
    let mapping = importer.guess_mapping(&table.headers);
    let sample: Vec<&Vec<String>> = table.rows.iter().take(5).collect();
    let response = json!({
        "kind": importer.kind(),
        "file_name": file_name,
        "headers": table.headers,
        "sample": sample,
        "rows": table.rows.len(),
        "fields": importer.fields(),
        "mapping": mapping,
    });
    let session = Session {
        id: new_session_id(),
        kind: importer.kind().to_string(),
        file_name,
        table,
    };
    let id = session.id.clone();
    *app.import_session.lock().unwrap_or_else(|p| p.into_inner()) = Some(session);
    let mut response = response;
    response["session"] = json!(id);
    Ok(Json(response))
}

/// The stored upload, when the id still matches.
fn session(app: &AppState, id: &str) -> ApiResult<Session> {
    app.import_session
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .filter(|session| session.id == id)
        .ok_or_else(|| ApiError::bad_request(app.dict.t("error.import_session")))
}

/// Columns must exist in the file; unknown target fields are ignored.
fn check_mapping(app: &AppState, session: &Session, request: &PlanRequest) -> ApiResult<()> {
    let width = session.table.headers.len();
    if request.mapping.values().any(|column| *column >= width) {
        return Err(ApiError::bad_request(app.dict.t("error.import_mapping")));
    }
    Ok(())
}

async fn preview(State(app): State<AppState>, Json(request): Json<PlanRequest>) -> ApiResult<Json<Value>> {
    let session = session(&app, &request.session)?;
    check_mapping(&app, &session, &request)?;
    let importer = import::importer(&session.kind)
        .ok_or_else(|| ApiError::bad_request(app.dict.t("error.import_kind")))?;
    let plans = {
        let conn = app.db.lock();
        importer.plan(&conn, &session.table, &request.mapping)?
    };
    let summary = Summary::of(&plans);
    let truncated = plans.len() > PREVIEW_ROWS;
    let rows: Vec<_> = plans.into_iter().take(PREVIEW_ROWS).collect();
    Ok(Json(json!({ "summary": summary, "rows": rows, "truncated": truncated })))
}

async fn apply(State(app): State<AppState>, Json(request): Json<PlanRequest>) -> ApiResult<Json<Value>> {
    let session = session(&app, &request.session)?;
    check_mapping(&app, &session, &request)?;
    let importer = import::importer(&session.kind)
        .ok_or_else(|| ApiError::bad_request(app.dict.t("error.import_kind")))?;
    let now = now_string();
    let today_text = today().format("%Y-%m-%d").to_string();
    let summary = {
        let mut conn = app.db.lock();
        let tx = conn.transaction()?;
        let summary = importer.apply(&tx, &session.table, &request.mapping, &now, &today_text)?;
        crate::db::audit::record(
            &tx,
            &now,
            "import",
            "import",
            None,
            importer.kind(),
            None,
            Some(&json!({
                "file": session.file_name,
                "created": summary.created,
                "updated": summary.updated,
                "skipped": summary.skipped,
            })),
        )?;
        access::recompute(&tx, &app.settings, today(), &now, None)?;
        tx.commit()?;
        summary
    };
    log::info!(
        "import {} from {}: {} created, {} updated, {} skipped",
        importer.kind(),
        session.file_name,
        summary.created,
        summary.updated,
        summary.skipped
    );
    *app.import_session.lock().unwrap_or_else(|p| p.into_inner()) = None;
    app.access_changed();
    Ok(Json(json!(summary)))
}
