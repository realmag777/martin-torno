//! JSON API used by the embedded interface (and by the MCP bridge).

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{ApiError, ApiResult};
use crate::access;
use crate::app::{now_string, today, App, AppState};
use crate::billing::Ym;
use crate::db::{audit, catalogs, members, payments};
use crate::media;
use crate::stats;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/overview", get(overview))
        .route("/api/members", post(member_create))
        .route("/api/members/{id}", get(member_get).put(member_update))
        .route("/api/members/{id}/payments", get(payments_get).put(payments_put))
        .route("/api/members/{id}/debt", get(member_debt))
        .route("/api/members/{id}/audit", get(member_audit))
        .route(
            "/api/members/{id}/photo",
            get(photo_get).post(photo_post).delete(photo_delete),
        )
        .route("/api/members/{id}/docs", get(docs_list).post(doc_post))
        .route("/api/members/{id}/docs/{name}", get(doc_get).delete(doc_delete))
        .route("/api/catalogs", get(catalogs_get))
        .route("/api/tariffs", post(tariff_create))
        .route("/api/tariffs/{id}", put(tariff_update).delete(tariff_delete))
        .route("/api/lookups", post(lookup_create))
        .route("/api/lookups/{id}", delete(lookup_delete))
        .route("/api/stats", get(stats_get))
        .layer(DefaultBodyLimit::max(media::MAX_UPLOAD_BYTES + 1024))
}

/// Who made the change, for the audit log.
fn actor(headers: &HeaderMap) -> &'static str {
    match headers.get("x-sparta-actor").and_then(|v| v.to_str().ok()) {
        Some("mcp") => "mcp",
        Some("import") => "import",
        _ => "ui",
    }
}

fn today_string() -> String {
    today().format("%Y-%m-%d").to_string()
}

fn not_found(app: &App) -> ApiError {
    ApiError::not_found(app.dict.t("error.member_not_found"))
}

// ---------------------------------------------------------------- members

async fn overview(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let overview = access::overview(&conn, &app.settings, today())?;
    Ok(Json(json!(overview)))
}

/// A member card plus what the interface shows around it.
fn member_view(app: &App, conn: &rusqlite::Connection, id: i64) -> ApiResult<Value> {
    let member = members::get(conn, id)?.ok_or_else(|| not_found(app))?;
    Ok(json!({
        "member": member,
        "docs": media::list_docs(&app.paths.docs, id),
    }))
}

async fn member_get(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    Ok(Json(member_view(&app, &conn, id)?))
}

/// Checks that need the database: referenced rows exist, reader ids are free.
fn check_references(app: &App, conn: &rusqlite::Connection, id: i64, m: &members::Member) -> ApiResult<()> {
    if let Some(tariff_id) = m.tariff_id {
        let exists: i64 = conn.query_row(
            "SELECT count(*) FROM tariffs WHERE id = ?1",
            [tariff_id],
            |row| row.get(0),
        )?;
        if exists == 0 {
            return Err(ApiError::bad_request(app.dict.t("error.tariff_not_found")));
        }
    }
    if members::reader_binding_conflict(conn, id, m)? {
        return Err(ApiError::bad_request(app.dict.t("error.reader_binding_taken")));
    }
    Ok(())
}

async fn member_create(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<members::Member>,
) -> ApiResult<Json<Value>> {
    let mut clean = members::validate(&input).map_err(|e| ApiError::bad_request(app.dict.t(e.code)))?;
    let mut conn = app.db.lock();
    // The number of a new member is given by the program, never by the form.
    clean.id = 0;
    members::resolve_reader_user(&conn, None, &mut clean)?;
    check_references(&app, &conn, 0, &clean)?;
    let now = now_string();
    let tx = conn.transaction()?;
    let id = members::create(&tx, &clean, actor(&headers), &now, &today_string())?;
    access::recompute(&tx, &app.settings, today(), &now, Some(id))?;
    tx.commit()?;
    app.access_changed();
    Ok(Json(member_view(&app, &conn, id)?))
}

async fn member_update(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Json(input): Json<members::Member>,
) -> ApiResult<Json<Value>> {
    let mut clean = members::validate(&input).map_err(|e| ApiError::bad_request(app.dict.t(e.code)))?;
    let mut conn = app.db.lock();
    let stored = members::get(&conn, id)?.ok_or_else(|| not_found(&app))?;
    members::resolve_reader_user(&conn, Some(&stored), &mut clean)?;
    check_references(&app, &conn, id, &clean)?;
    let now = now_string();
    let tx = conn.transaction()?;
    if !members::update(&tx, id, &clean, actor(&headers), &now, &today_string())? {
        return Err(not_found(&app));
    }
    // A fee or payer change can affect other cards only through their own
    // data, so recomputing this member is enough.
    access::recompute(&tx, &app.settings, today(), &now, Some(id))?;
    tx.commit()?;
    app.access_changed();
    Ok(Json(member_view(&app, &conn, id)?))
}

async fn member_debt(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let report = access::debt_report(&conn, today(), id)?.ok_or_else(|| not_found(&app))?;
    Ok(Json(json!(report)))
}

async fn member_audit(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    Ok(Json(json!({ "entries": audit::for_member(&conn, id, 200)? })))
}

// --------------------------------------------------------------- payments

#[derive(Debug, Deserialize)]
struct YearQuery {
    year: Option<i32>,
}

async fn payments_get(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<YearQuery>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let year = query.year.unwrap_or_else(|| Ym::of(today()).year);
    let grid = access::grid(&conn, today(), id, year)?.ok_or_else(|| not_found(&app))?;
    Ok(Json(json!(grid)))
}

#[derive(Debug, Deserialize)]
struct PaymentsBody {
    /// Year to return after saving.
    year: i32,
    changes: Vec<payments::CellChange>,
}

async fn payments_put(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<PaymentsBody>,
) -> ApiResult<Json<Value>> {
    const MAX_CENTS: i64 = 100_000_00;
    for change in &body.changes {
        if change.cuota_cents.map(|cents| !(0..=MAX_CENTS).contains(&cents)).unwrap_or(false)
            || !(1..=12).contains(&change.month)
            || !(1990..=2200).contains(&change.year)
        {
            return Err(ApiError::bad_request(app.dict.t("error.amount_invalid")));
        }
    }
    let mut conn = app.db.lock();
    if members::get(&conn, id)?.is_none() {
        return Err(not_found(&app));
    }
    let now = now_string();
    let tx = conn.transaction()?;
    let changed = payments::apply_changes(&tx, id, &body.changes, actor(&headers), &now)?;
    access::recompute(&tx, &app.settings, today(), &now, Some(id))?;
    tx.commit()?;
    if changed > 0 {
        app.access_changed();
    }
    let grid = access::grid(&conn, today(), id, body.year)?.ok_or_else(|| not_found(&app))?;
    Ok(Json(json!({ "changed": changed, "grid": grid, "view": member_view(&app, &conn, id)? })))
}

// --------------------------------------------------------------- catalogs

async fn catalogs_get(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    Ok(Json(json!({
        "tariffs": catalogs::tariffs(&conn)?,
        "profesion": catalogs::lookups(&conn, "profesion")?,
        "motivo_alta": catalogs::lookups(&conn, "motivo_alta")?,
    })))
}

#[derive(Debug, Deserialize)]
struct TariffBody {
    name: String,
    price_cents: i64,
}

fn check_tariff(app: &App, body: &TariffBody) -> ApiResult<String> {
    let name = body.name.trim().to_string();
    if name.is_empty() || !(0..=100_000_00).contains(&body.price_cents) {
        return Err(ApiError::bad_request(app.dict.t("error.tariff_invalid")));
    }
    Ok(name)
}

/// Map a UNIQUE violation to a readable message.
fn duplicate_or(app: &App, err: rusqlite::Error) -> ApiError {
    match &err {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            ApiError::bad_request(app.dict.t("error.duplicate"))
        }
        _ => err.into(),
    }
}

async fn tariff_create(State(app): State<AppState>, Json(body): Json<TariffBody>) -> ApiResult<Json<Value>> {
    let name = check_tariff(&app, &body)?;
    let conn = app.db.lock();
    let id = catalogs::tariff_create(&conn, &name, body.price_cents).map_err(|e| duplicate_or(&app, e))?;
    Ok(Json(json!({ "id": id })))
}

async fn tariff_update(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<TariffBody>,
) -> ApiResult<Json<Value>> {
    let name = check_tariff(&app, &body)?;
    let mut conn = app.db.lock();
    let now = now_string();
    let tx = conn.transaction()?;
    let found = catalogs::tariff_update(&tx, id, &name, body.price_cents).map_err(|e| duplicate_or(&app, e))?;
    if !found {
        return Err(ApiError::not_found(app.dict.t("error.tariff_not_found")));
    }
    // A new price changes what "paid in full" means for every member on it.
    access::recompute(&tx, &app.settings, today(), &now, None)?;
    tx.commit()?;
    app.access_changed();
    Ok(Json(json!({ "ok": true })))
}

async fn tariff_delete(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let usage = catalogs::tariff_usage(&conn, id)?;
    if usage > 0 {
        return Err(ApiError::bad_request(
            app.dict.tf("error.tariff_in_use", &[("n", &usage.to_string())]),
        ));
    }
    catalogs::tariff_delete(&conn, id)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
struct LookupBody {
    kind: String,
    value: String,
}

async fn lookup_create(State(app): State<AppState>, Json(body): Json<LookupBody>) -> ApiResult<Json<Value>> {
    let value = body.value.trim();
    if value.is_empty() || !catalogs::LOOKUP_KINDS.contains(&body.kind.as_str()) {
        return Err(ApiError::bad_request(app.dict.t("error.value_required")));
    }
    let conn = app.db.lock();
    catalogs::lookup_create(&conn, &body.kind, value)?;
    Ok(Json(json!({ "ok": true })))
}

async fn lookup_delete(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    catalogs::lookup_delete(&conn, id)?;
    Ok(Json(json!({ "ok": true })))
}

async fn stats_get(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    Ok(Json(json!(stats::build(&conn, &app.settings, today())?)))
}

// ------------------------------------------------------- photos and scans

fn jpeg_response(bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn require_member(app: &App, id: i64) -> ApiResult<()> {
    let conn = app.db.lock();
    if members::get(&conn, id)?.is_none() {
        return Err(not_found(app));
    }
    Ok(())
}

async fn photo_get(State(app): State<AppState>, Path(id): Path<i64>) -> Response {
    match std::fs::read(media::photo_path(&app.paths.photos, id)) {
        Ok(bytes) => jpeg_response(bytes),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn photo_post(State(app): State<AppState>, Path(id): Path<i64>, body: Bytes) -> ApiResult<Json<Value>> {
    require_member(&app, id)?;
    let photos = app.paths.photos.clone();
    let result = tokio::task::spawn_blocking(move || media::save_photo(&photos, id, &body))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    if let Err(err) = result {
        log::warn!("photo of member {id} rejected: {err:#}");
        return Err(ApiError::bad_request(app.dict.t("error.image_invalid")));
    }
    let conn = app.db.lock();
    conn.execute(
        "UPDATE members SET photo_version = photo_version + 1 WHERE id = ?1",
        [id],
    )?;
    let version: i64 = conn.query_row(
        "SELECT photo_version FROM members WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?;
    audit::record(&conn, &now_string(), "ui", "member", Some(id), "photo", None, None)?;
    Ok(Json(json!({ "photo_version": version })))
}

async fn photo_delete(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    require_member(&app, id)?;
    let path = media::photo_path(&app.paths.photos, id);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| ApiError::internal(e.to_string()))?;
    }
    let conn = app.db.lock();
    conn.execute("UPDATE members SET photo_version = 0 WHERE id = ?1", [id])?;
    audit::record(&conn, &now_string(), "ui", "member", Some(id), "photo_delete", None, None)?;
    Ok(Json(json!({ "photo_version": 0 })))
}

async fn docs_list(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "docs": media::list_docs(&app.paths.docs, id) })))
}

async fn doc_post(State(app): State<AppState>, Path(id): Path<i64>, body: Bytes) -> ApiResult<Json<Value>> {
    require_member(&app, id)?;
    let docs = app.paths.docs.clone();
    let result = tokio::task::spawn_blocking(move || media::save_doc(&docs, id, &body))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    match result {
        Ok(name) => {
            let conn = app.db.lock();
            audit::record(
                &conn,
                &now_string(),
                "ui",
                "member",
                Some(id),
                "doc_add",
                None,
                Some(&Value::String(name)),
            )?;
            Ok(Json(json!({ "docs": media::list_docs(&app.paths.docs, id) })))
        }
        Err(err) => {
            log::warn!("scan of member {id} rejected: {err:#}");
            Err(ApiError::bad_request(app.dict.t("error.image_invalid")))
        }
    }
}

async fn doc_get(State(app): State<AppState>, Path((id, name)): Path<(i64, String)>) -> Response {
    let Some(path) = media::doc_path(&app.paths.docs, id, &name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match std::fs::read(path) {
        Ok(bytes) => jpeg_response(bytes),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn doc_delete(
    State(app): State<AppState>,
    Path((id, name)): Path<(i64, String)>,
) -> ApiResult<Json<Value>> {
    let path = media::doc_path(&app.paths.docs, id, &name)
        .ok_or_else(|| ApiError::not_found(app.dict.t("error.file_not_found")))?;
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| ApiError::internal(e.to_string()))?;
        let conn = app.db.lock();
        audit::record(
            &conn,
            &now_string(),
            "ui",
            "member",
            Some(id),
            "doc_delete",
            Some(&Value::String(name)),
            None,
        )?;
    }
    Ok(Json(json!({ "docs": media::list_docs(&app.paths.docs, id) })))
}
