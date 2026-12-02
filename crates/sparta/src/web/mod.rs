//! Local web server: embedded interface plus the JSON API.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde_json::json;

use crate::app::{today, AppState};

/// Interface files compiled into the executable.
#[derive(RustEmbed)]
#[folder = "ui/"]
pub struct Ui;

/// JSON error returned by API handlers.
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(err: rusqlite::Error) -> Self {
        log::error!("database error: {err}");
        // A dictionary key: the interface shows it in its language.
        ApiError::internal("error.database")
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        log::error!("internal error: {err:#}");
        ApiError::internal(err.to_string())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

mod api;
mod backup_api;
mod export_api;
mod gate_api;
mod import_api;
mod intake_api;

pub use intake_api::lan_router;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/status", get(status))
        .route("/api/language", put(language_put))
        .route("/logo", get(logo))
        .merge(api::routes())
        .merge(backup_api::routes())
        .merge(export_api::routes())
        .merge(import_api::routes())
        .merge(gate_api::routes())
        .merge(intake_api::routes())
        .fallback(static_file)
        .layer(middleware::from_fn_with_state(state.clone(), local_only))
        .with_state(state)
}

/// Reject requests that do not come from the local interface itself.
///
/// The server listens on 127.0.0.1 only, but a web page opened in the same
/// browser could still try to call it. Checking `Host` stops DNS rebinding,
/// checking `Origin` stops cross-site requests.
async fn local_only(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let port = state.settings.port;
    let allowed_hosts = [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    let host_ok = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(|host| allowed_hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(host)))
        .unwrap_or(false);
    if !host_ok {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    if let Some(origin) = request.headers().get(header::ORIGIN) {
        let origin = origin.to_str().unwrap_or("");
        let origin_ok = allowed_hosts
            .iter()
            .any(|allowed| origin.eq_ignore_ascii_case(&format!("http://{allowed}")));
        if !origin_ok {
            return (StatusCode::FORBIDDEN, "forbidden").into_response();
        }
    }
    // Calls made on behalf of Claude Desktop are accepted only when the MCP
    // bridge is switched on in settings.json.
    let from_mcp = request
        .headers()
        .get("x-sparta-actor")
        .and_then(|value| value.to_str().ok())
        .map(|value| value == "mcp")
        .unwrap_or(false);
    if from_mcp && !state.settings.mcp.enabled {
        return ApiError {
            status: StatusCode::FORBIDDEN,
            message: state.dict.t("mcp.disabled"),
        }
        .into_response();
    }
    next.run(request).await
}

/// Serve an embedded interface file. Nothing is cached by the browser, so a
/// new exe always shows its own interface.
async fn static_file(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if path.starts_with("api/") {
        return ApiError::not_found("not found").into_response();
    }
    match Ui::get(path) {
        Some(file) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let mut response = Response::new(Body::from(file.data.into_owned()));
            let headers = response.headers_mut();
            if let Ok(value) = HeaderValue::from_str(mime.as_ref()) {
                headers.insert(header::CONTENT_TYPE, value);
            }
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            response
        }
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// Everything the interface needs to draw its first screen.
async fn bootstrap(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(json!({
        "gym_name": state.settings.gym_name,
        "logo_path": state.settings.logo_path,
        "currency": state.settings.currency,
        "version": env!("CARGO_PKG_VERSION"),
        "today": today().format("%Y-%m-%d").to_string(),
        "demo": state.demo,
        "billing": {
            "grace_days": state.settings.billing.grace_days,
            "lookback_months": state.settings.billing.lookback_months,
            "auto_block": state.settings.billing.auto_block,
        },
        "language": state.dict.language(),
        "languages": state.dict.languages(),
        "dict": state.dict.as_json(),
    })))
}

#[derive(Debug, serde::Deserialize)]
struct LanguageBody {
    code: String,
}

/// Switch the interface language and remember it in the database.
async fn language_put(
    State(state): State<AppState>,
    Json(body): Json<LanguageBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock();
    if !state.dict.set_language(&body.code) {
        return Err(ApiError::bad_request(state.dict.t("error.language_unknown")));
    }
    crate::db::meta_set(&conn, crate::i18n::META_KEY, state.dict.language())?;
    log::info!("interface language set to {}", state.dict.language());
    Ok(Json(json!({ "language": state.dict.language() })))
}

/// The logo of the top bar, read from its file on every request so that a
/// replaced file shows up after a page reload.
async fn logo(State(state): State<AppState>) -> Response {
    let (bytes, mime) = crate::logo::load(&state.paths.base, &state.settings.logo_path);
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // The file comes from outside the exe: an SVG opened on its own must not
    // be able to run scripts on the origin of the program.
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
    response
}

/// Live indicators of the top bar: access reader and backups.
async fn status(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let task_state = state.clone();
    let backup = tokio::task::spawn_blocking(move || crate::backup::indicator(&task_state))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let gate = &state.settings.gate;
    let live = state.gate.snapshot();
    let gate_state = if !gate.enabled {
        "disabled".to_string()
    } else if gate.dry_run {
        "dry_run".to_string()
    } else if live.state.is_empty() {
        // The first synchronization has not finished yet.
        "offline".to_string()
    } else {
        live.state.clone()
    };
    Ok(Json(json!({
        "gate": {
            "state": gate_state,
            "pending": live.pending.len(),
            "awaiting_confirmation": live.awaiting_confirmation,
        },
        "backup": backup,
    })))
}
