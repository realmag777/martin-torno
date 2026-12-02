//! Phone intake: the local API (queue, QR code, assigning to a member) and
//! the separate, minimal server that phones on the local network reach.

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{ApiError, ApiResult, Ui};
use crate::app::{now_string, AppState};
use crate::db::audit;
use crate::intake::{self, AssignError, Kind};
use crate::media;

// ------------------------------------------------------------- local API

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/intake", get(list))
        .route("/api/intake/token", post(token))
        .route("/api/intake/{id}/assign", post(assign))
        .route("/api/intake/{id}/discard", post(discard))
        .route("/api/intake/{id}/{kind}", get(picture))
}

async fn list(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    Ok(Json(json!({
        "enabled": app.settings.intake.lan_upload_enabled && !app.demo,
        "pending": intake::list_pending(&conn)?,
    })))
}

/// A fresh upload link with its QR code.
async fn token(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    if !app.settings.intake.lan_upload_enabled || app.demo {
        return Err(ApiError::bad_request(app.dict.t("intake.disabled")));
    }
    let Some(ip) = intake::lan_ip() else {
        return Err(ApiError::bad_request(app.dict.t("intake.no_network")));
    };
    let token = app.intake.new_token()?;
    let url = intake::upload_url(ip, app.settings.intake.lan_port, &token);
    let qr = intake::qr_svg(&url)?;
    Ok(Json(json!({
        "url": url,
        "qr_svg": qr,
        "minutes": intake::TOKEN_TTL.as_secs() / 60,
    })))
}

async fn picture(State(app): State<AppState>, Path((id, kind)): Path<(i64, String)>) -> Response {
    let Some(kind) = Kind::parse(&kind) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = intake::file_path(&app.paths, id, kind);
    if !intake::is_intake_file(&app.paths, &path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct AssignBody {
    member_id: i64,
}

async fn assign(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<AssignBody>,
) -> ApiResult<Json<Value>> {
    let from_mcp = headers.get("x-sparta-actor").and_then(|v| v.to_str().ok()) == Some("mcp");
    let actor = if from_mcp { "mcp" } else { "ui" };
    let task_app = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        let conn = task_app.db.lock();
        let outcome = intake::assign(&conn, &task_app.paths, id, body.member_id);
        if outcome.is_ok() {
            let _ = audit::record(&conn, &now_string(), actor, "member", Some(body.member_id), "photo", None, Some(&json!({ "intake": id })));
        }
        outcome
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    match result {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(AssignError::NoSuchIntake) => Err(ApiError::not_found(app.dict.t("intake.not_found"))),
        Err(AssignError::NoSuchMember) => Err(ApiError::not_found(app.dict.t("error.member_not_found"))),
        Err(AssignError::Other(err)) => Err(err.into()),
    }
}

async fn discard(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    if !intake::discard(&conn, &app.paths, id)? {
        return Err(ApiError::not_found(app.dict.t("intake.not_found")));
    }
    Ok(Json(json!({ "ok": true })))
}

// ----------------------------------------------- server for the phones

/// The only things reachable from the local network: the upload page and
/// its two actions, each of which needs a valid token.
pub fn lan_router(state: AppState) -> Router {
    Router::new()
        .route("/alta", get(lan_page))
        .route("/alta/upload", post(lan_upload))
        .route("/alta/finish", post(lan_finish))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(DefaultBodyLimit::max(media::MAX_UPLOAD_BYTES + 1024))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct TokenQuery {
    #[serde(default)]
    t: String,
    #[serde(default)]
    kind: String,
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Fill `{{key}}` placeholders of an embedded page with dictionary texts.
fn render_page(app: &AppState, name: &str) -> String {
    let template = Ui::get(name)
        .map(|file| String::from_utf8_lossy(&file.data).into_owned())
        .unwrap_or_default();
    let mut out = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("}}") {
            Some(end) => {
                let key = rest[start + 2..start + 2 + end].trim();
                let text = match key {
                    "gym_name" => app.settings.gym_name.clone(),
                    "lang" => app.dict.language().to_string(),
                    _ => app.dict.t(key),
                };
                out.push_str(&html_escape(&text));
                rest = &rest[start + 2 + end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn page_response(status: StatusCode, html: String) -> Response {
    let mut response = (status, Html(html)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

async fn lan_page(State(app): State<AppState>, Query(query): Query<TokenQuery>) -> Response {
    if !app.intake.is_valid(&query.t) {
        return page_response(StatusCode::FORBIDDEN, render_page(&app, "alta-expired.html"));
    }
    page_response(StatusCode::OK, render_page(&app, "alta.html"))
}

async fn lan_upload(State(app): State<AppState>, Query(query): Query<TokenQuery>, body: Bytes) -> Response {
    let Some(kind) = Kind::parse(&query.kind) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "kind" }))).into_response();
    };
    if !app.intake.is_valid(&query.t) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": app.dict.t("alta.expired") }))).into_response();
    }
    let task_app = app.clone();
    let token = query.t.clone();
    let result = tokio::task::spawn_blocking(move || {
        intake::save_upload(&task_app.intake, &task_app.db, &task_app.paths, &token, kind, &body)
    })
    .await;
    match result {
        Ok(Ok(id)) => {
            log::info!("intake {id}: picture received from a phone ({})", query.kind);
            Json(json!({ "ok": true })).into_response()
        }
        Ok(Err(err)) => {
            log::warn!("intake upload rejected: {err:#}");
            (StatusCode::BAD_REQUEST, Json(json!({ "error": app.dict.t("error.image_invalid") }))).into_response()
        }
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": err.to_string() }))).into_response(),
    }
}

async fn lan_finish(State(app): State<AppState>, Query(query): Query<TokenQuery>) -> Response {
    app.intake.finish(&query.t);
    Json(json!({ "ok": true })).into_response()
}
