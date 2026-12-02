//! Export endpoints: CSV files for Excel.

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Datelike;
use serde::Deserialize;

use super::{ApiError, ApiResult};
use crate::app::{today, AppState};
use crate::export::{self, Which};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/export/members.csv", get(members))
        .route("/api/export/payments.csv", get(payments))
        .route("/api/export/list.pdf", post(list_pdf))
}

/// A CSV download with a file name the browser will offer.
fn csv_response(text: String, file_name: &str) -> Response {
    let mut response = Response::new(Body::from(text));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv; charset=utf-8"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{file_name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

#[derive(Debug, Deserialize)]
struct MembersQuery {
    #[serde(default)]
    which: String,
}

async fn members(State(app): State<AppState>, Query(query): Query<MembersQuery>) -> ApiResult<Response> {
    let day = today();
    let conn = app.db.lock();
    let text = export::members_csv(&conn, &app.settings, &app.dict, day, Which::parse(&query.which))?;
    let suffix = match Which::parse(&query.which) {
        Which::All => "",
        Which::Active => "-activos",
        Which::Debtors => "-deudores",
        Which::Blocked => "-bloqueados",
        Which::Left => "-bajas",
    };
    Ok(csv_response(text, &format!("socios{suffix}-{}.csv", day.format("%Y-%m-%d"))))
}

#[derive(Debug, Deserialize)]
struct PaymentsQuery {
    year: Option<i32>,
}

async fn payments(State(app): State<AppState>, Query(query): Query<PaymentsQuery>) -> ApiResult<Response> {
    let year = query.year.filter(|y| (2000..=2100).contains(y)).unwrap_or_else(|| today().year());
    let conn = app.db.lock();
    let text = export::payments_csv(&conn, &app.dict, year)?;
    Ok(csv_response(text, &format!("pagos-{year}.csv")))
}

#[derive(Debug, Deserialize)]
struct ListBody {
    /// What the list is: the filter and the search text, as shown on screen.
    #[serde(default)]
    title: String,
    /// The members of the list, in the order of the screen.
    ids: Vec<i64>,
}

/// The list the operator is looking at, as a PDF file.
async fn list_pdf(State(app): State<AppState>, Json(body): Json<ListBody>) -> ApiResult<Response> {
    if body.ids.is_empty() || body.ids.len() > 50_000 {
        return Err(ApiError::bad_request(app.dict.t("list.empty")));
    }
    let day = today();
    let table = {
        let conn = app.db.lock();
        export::list_table(&conn, &app.settings, &app.dict, day, &body.title, &body.ids)?
    };
    let bytes = tokio::task::spawn_blocking(move || crate::pdf::render(&table))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"socios-{}.pdf\"", day.format("%Y-%m-%d"))) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}
