//! `sparta.exe --mcp`: a Model Context Protocol server on stdin/stdout, so
//! that Claude Desktop on the same computer can register new members.
//!
//! This process holds no data. Every tool call goes to the running program
//! through its local HTTP API, which keeps one owner of the database and one
//! place where rules and the audit log are applied. Members cannot be
//! deleted through these tools, and the tools cannot change the fields that
//! control the door directly ("Activo", "Acceso denegado", reader binding).

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{json, Map, Value};

const SERVER_NAME: &str = "sparta-gym";
/// Protocol revisions this server can speak; the newest is offered when the
/// client asks for something else.
const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_ATTACH_BYTES: u64 = 25 * 1024 * 1024;

/// Access to the local API of the running program.
pub trait Backend {
    /// Returns the HTTP status and the response body.
    fn request(&self, method: &str, path: &str, body: Option<(&str, &[u8])>) -> Result<(u16, Vec<u8>), String>;
}

/// Plain HTTP/1.1 over a loopback socket; enough for the local API.
pub struct LocalApi {
    pub port: u16,
}

impl Backend for LocalApi {
    fn request(&self, method: &str, path: &str, body: Option<(&str, &[u8])>) -> Result<(u16, Vec<u8>), String> {
        let not_running = "Sparta Gym is not running on this computer. Start sparta.exe first.".to_string();
        let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_secs(3))
            .map_err(|_| not_running.clone())?;
        stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(60))).ok();
        let (content_type, payload) = body.unwrap_or(("application/json", &[]));
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Sparta-Actor: mcp\r\nConnection: close\r\nAccept: */*\r\n",
            self.port
        );
        if body.is_some() {
            head.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", payload.len()));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
        stream.write_all(payload).map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        parse_http_response(&raw).ok_or_else(|| "unexpected answer from the program".to_string())
    }
}

/// Split a raw HTTP response into status and body (chunked bodies included).
pub fn parse_http_response(raw: &[u8]) -> Option<(u16, Vec<u8>)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = &raw[split + 4..];
    let status: u16 = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    let chunked = head
        .lines()
        .any(|line| line.to_ascii_lowercase().starts_with("transfer-encoding:") && line.to_ascii_lowercase().contains("chunked"));
    if !chunked {
        return Some((status, body.to_vec()));
    }
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]).to_string();
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            return None;
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest.get(size + 2..)?;
    }
    Some((status, out))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        out.push(ALPHABET[(b[0] >> 2) as usize] as char);
        out.push(ALPHABET[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(((b[1] & 0x0F) << 2) | (b[2] >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(b[2] & 0x3F) as usize] as char } else { '=' });
    }
    out
}

// ------------------------------------------------------------------ tools

/// Card fields a tool may set. Door-related fields are deliberately absent.
const MEMBER_FIELDS: &[(&str, &str, &str)] = &[
    ("nombre", "string", "First name"),
    ("apellidos", "string", "Surnames"),
    ("nif", "string", "Spanish NIF/NIE"),
    ("f_alta", "string", "Sign-up date, YYYY-MM-DD (defaults to today)"),
    ("tlf", "string", "Phone"),
    ("telefono2", "string", "Second phone"),
    ("email", "string", "E-mail"),
    ("f_nac", "string", "Date of birth, YYYY-MM-DD"),
    ("sexo", "string", "M or F"),
    ("profesion", "string", "Profession"),
    ("direccion", "string", "Street address"),
    ("poblacion", "string", "Town"),
    ("provincia", "string", "Province"),
    ("cp", "string", "Postal code"),
    ("motivo_alta", "string", "Reason for signing up"),
    ("observaciones", "string", "Free notes"),
    ("cuota", "string", "Name of the fee, exactly as in the program's fee list"),
    ("dia_pago", "integer", "Day of the month the fee is due, 1-28"),
];

fn member_properties() -> Map<String, Value> {
    MEMBER_FIELDS
        .iter()
        .map(|(name, kind, description)| (name.to_string(), json!({ "type": kind, "description": description })))
        .collect()
}

fn tool(name: &str, description: &str, properties: Map<String, Value>, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
    })
}

fn props(items: &[(&str, &str, &str)]) -> Map<String, Value> {
    items
        .iter()
        .map(|(name, kind, description)| (name.to_string(), json!({ "type": kind, "description": description })))
        .collect()
}

pub fn tool_list() -> Vec<Value> {
    let mut create = member_properties();
    create.insert(
        "intake_id".to_string(),
        json!({ "type": "integer", "description": "Pending intake whose pictures become the member's photo and document" }),
    );
    let mut update = member_properties();
    update.insert("id".to_string(), json!({ "type": "integer", "description": "Member id (\"Código\")" }));
    vec![
        tool(
            "search_member",
            "Find gym members by name, surnames, member number, NIF or phone. Returns short records with the access state and the debt.",
            props(&[
                ("query", "string", "Words to look for; accents and case are ignored"),
                ("limit", "integer", "Maximum number of results (default 20)"),
                ("include_inactive", "boolean", "Also return members who left (default false)"),
            ]),
            &["query"],
        ),
        tool(
            "get_member",
            "Read the full card of one member, with unpaid months and attached documents.",
            props(&[("id", "integer", "Member id (\"Código\")")]),
            &["id"],
        ),
        tool(
            "create_member",
            "Register a new member. Give at least the name or the surnames. Search first to avoid creating a duplicate. Returns the new member id.",
            create,
            &[],
        ),
        tool(
            "update_member",
            "Change fields of an existing member's card. Only the given fields change.",
            update,
            &["id"],
        ),
        tool(
            "attach_photo",
            "Attach an image file from this computer to a member: as the member photo or as a scanned document.",
            props(&[
                ("member_id", "integer", "Member id"),
                ("path", "string", "Full path of an image file on this computer"),
                ("kind", "string", "\"photo\" (default) or \"document\""),
            ]),
            &["member_id", "path"],
        ),
        tool(
            "list_pending_intakes",
            "List intakes sent from a phone that are waiting to become members.",
            Map::new(),
            &[],
        ),
        tool(
            "get_intake_images",
            "Return the pictures of a pending intake (the person and the filled paper form) so the form can be read.",
            props(&[("intake_id", "integer", "Intake id from list_pending_intakes")]),
            &["intake_id"],
        ),
        tool(
            "mark_payment",
            "Record the fee payment of one month for a member. Without an amount the member's fee price is used.",
            props(&[
                ("member_id", "integer", "Member id"),
                ("year", "integer", "Year, e.g. 2026"),
                ("month", "integer", "Month 1-12"),
                ("amount", "number", "Amount paid in euros (optional)"),
            ]),
            &["member_id", "year", "month"],
        ),
        tool(
            "list_debtors",
            "List members who owe fees, largest debt first.",
            props(&[("limit", "integer", "Maximum number of results (default 50)")]),
            &[],
        ),
    ]
}

/// Outcome of a tool call: content blocks, or an error text for the model.
type ToolResult = Result<Vec<Value>, String>;

fn text(value: &Value) -> Vec<Value> {
    vec![json!({ "type": "text", "text": serde_json::to_string_pretty(value).unwrap_or_default() })]
}

fn api_json(backend: &dyn Backend, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let encoded = body.map(|b| b.to_string());
    let payload = encoded.as_ref().map(|text| ("application/json", text.as_bytes()));
    let (status, bytes) = backend.request(method, path, payload)?;
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(value)
    } else {
        Err(value["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("HTTP {status}")))
    }
}

fn int_arg(args: &Value, name: &str) -> Result<i64, String> {
    args[name].as_i64().ok_or_else(|| format!("argument \"{name}\" must be an integer"))
}

fn fold(text: &str) -> String {
    crate::import::normalize(text)
}

fn euros(cents: i64) -> f64 {
    cents as f64 / 100.0
}

fn search_member(backend: &dyn Backend, args: &Value) -> ToolResult {
    let query = fold(args["query"].as_str().unwrap_or(""));
    let tokens: Vec<&str> = query.split(' ').filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return Err("argument \"query\" must not be empty".to_string());
    }
    let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
    let include_inactive = args["include_inactive"].as_bool().unwrap_or(false);
    let overview = api_json(backend, "GET", "/api/overview", None)?;
    let empty = Vec::new();
    let found: Vec<Value> = overview["members"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter(|m| include_inactive || m["activo"].as_bool().unwrap_or(false))
        .filter(|m| {
            let haystack = fold(&format!(
                "{} {} {} {} {} {}",
                m["nombre"].as_str().unwrap_or(""),
                m["apellidos"].as_str().unwrap_or(""),
                m["id"].as_i64().unwrap_or(0),
                m["nif"].as_str().unwrap_or(""),
                m["tlf"].as_str().unwrap_or(""),
                m["telefono2"].as_str().unwrap_or("")
            ));
            tokens.iter().all(|token| haystack.contains(token))
        })
        .take(limit)
        .map(|m| {
            json!({
                "id": m["id"], "nombre": m["nombre"], "apellidos": m["apellidos"],
                "activo": m["activo"], "access_allowed": m["access_allowed"], "access_reason": m["access_reason"],
                "debt_eur": euros(m["debt_cents"].as_i64().unwrap_or(0)),
            })
        })
        .collect();
    Ok(text(&json!({ "count": found.len(), "members": found })))
}

fn get_member(backend: &dyn Backend, args: &Value) -> ToolResult {
    let id = int_arg(args, "id")?;
    let view = api_json(backend, "GET", &format!("/api/members/{id}"), None)?;
    let debt = api_json(backend, "GET", &format!("/api/members/{id}/debt"), None)?;
    let empty = Vec::new();
    let unpaid: Vec<Value> = debt["lines"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .map(|l| json!({ "year": l["year"], "month": l["month"], "owed_eur": euros(l["owed_cents"].as_i64().unwrap_or(0)) }))
        .collect();
    Ok(text(&json!({
        "member": view["member"],
        "documents": view["docs"],
        "debt_eur": euros(debt["total_cents"].as_i64().unwrap_or(0)),
        "unpaid_months": unpaid,
    })))
}

/// Copy the allowed arguments onto a card; resolve the fee name to its id.
fn apply_member_args(backend: &dyn Backend, card: &mut Map<String, Value>, args: &Value) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    for (name, _, _) in MEMBER_FIELDS {
        let Some(value) = args.get(*name) else { continue };
        if value.is_null() {
            continue;
        }
        if *name == "cuota" {
            let wanted = fold(value.as_str().unwrap_or(""));
            let catalogs = api_json(backend, "GET", "/api/catalogs", None)?;
            let empty = Vec::new();
            let tariffs = catalogs["tariffs"].as_array().unwrap_or(&empty);
            let Some(found) = tariffs.iter().find(|t| fold(t["name"].as_str().unwrap_or("")) == wanted) else {
                let names: Vec<&str> = tariffs.iter().filter_map(|t| t["name"].as_str()).collect();
                return Err(format!("unknown fee \"{}\". Available fees: {}", value.as_str().unwrap_or(""), names.join(", ")));
            };
            card.insert("tariff_id".to_string(), found["id"].clone());
        } else {
            card.insert(name.to_string(), value.clone());
        }
        changed.push(name.to_string());
    }
    Ok(changed)
}

fn create_member(backend: &dyn Backend, args: &Value) -> ToolResult {
    let mut card = Map::new();
    card.insert("activo".to_string(), json!(true));
    card.insert("dia_pago".to_string(), json!(1));
    apply_member_args(backend, &mut card, args)?;
    let view = api_json(backend, "POST", "/api/members", Some(&Value::Object(card)))?;
    let id = view["member"]["id"].as_i64().unwrap_or(0);
    let mut result = json!({
        "created": true, "id": id,
        "nombre": view["member"]["nombre"], "apellidos": view["member"]["apellidos"],
    });
    if let Some(intake_id) = args["intake_id"].as_i64() {
        match api_json(backend, "POST", &format!("/api/intake/{intake_id}/assign"), Some(&json!({ "member_id": id }))) {
            Ok(_) => result["intake_attached"] = json!(true),
            Err(err) => result["intake_error"] = json!(err),
        }
    }
    Ok(text(&result))
}

fn update_member(backend: &dyn Backend, args: &Value) -> ToolResult {
    let id = int_arg(args, "id")?;
    let view = api_json(backend, "GET", &format!("/api/members/{id}"), None)?;
    let mut card = view["member"].as_object().cloned().ok_or("member not found")?;
    let changed = apply_member_args(backend, &mut card, args)?;
    if changed.is_empty() {
        return Err("no field to change was given".to_string());
    }
    api_json(backend, "PUT", &format!("/api/members/{id}"), Some(&Value::Object(card)))?;
    Ok(text(&json!({ "updated": true, "id": id, "fields": changed })))
}

fn attach_photo(backend: &dyn Backend, args: &Value) -> ToolResult {
    let member_id = int_arg(args, "member_id")?;
    let path = args["path"].as_str().ok_or("argument \"path\" must be a string")?;
    let kind = args["kind"].as_str().unwrap_or("photo");
    let endpoint = match kind {
        "photo" => "photo",
        "document" => "docs",
        _ => return Err("argument \"kind\" must be \"photo\" or \"document\"".to_string()),
    };
    let size = std::fs::metadata(path).map_err(|e| format!("cannot read {path}: {e}"))?.len();
    if size > MAX_ATTACH_BYTES {
        return Err("the file is larger than 25 MB".to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let (status, body) = backend.request(
        "POST",
        &format!("/api/members/{member_id}/{endpoint}"),
        Some(("application/octet-stream", &bytes)),
    )?;
    if !(200..300).contains(&status) {
        let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        return Err(value["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("HTTP {status}")));
    }
    Ok(text(&json!({ "attached": true, "member_id": member_id, "kind": kind })))
}

fn list_pending_intakes(backend: &dyn Backend) -> ToolResult {
    let data = api_json(backend, "GET", "/api/intake", None)?;
    Ok(text(&json!({ "pending": data["pending"] })))
}

fn get_intake_images(backend: &dyn Backend, args: &Value) -> ToolResult {
    let id = int_arg(args, "intake_id")?;
    let mut content = Vec::new();
    for (kind, label) in [("form", "Filled paper form"), ("photo", "Photo of the person")] {
        let (status, bytes) = backend.request("GET", &format!("/api/intake/{id}/{kind}"), None)?;
        if status == 200 && !bytes.is_empty() {
            content.push(json!({ "type": "text", "text": format!("{label} (intake {id}):") }));
            content.push(json!({ "type": "image", "data": base64(&bytes), "mimeType": "image/jpeg" }));
        }
    }
    if content.is_empty() {
        return Err(format!("intake {id} has no pictures or does not exist"));
    }
    Ok(content)
}

fn mark_payment(backend: &dyn Backend, args: &Value) -> ToolResult {
    let member_id = int_arg(args, "member_id")?;
    let year = int_arg(args, "year")?;
    let month = int_arg(args, "month")?;
    if !(1..=12).contains(&month) {
        return Err("argument \"month\" must be between 1 and 12".to_string());
    }
    let cents = match args["amount"].as_f64() {
        Some(amount) if amount > 0.0 => (amount * 100.0).round() as i64,
        Some(_) => return Err("argument \"amount\" must be greater than zero".to_string()),
        None => {
            let grid = api_json(backend, "GET", &format!("/api/members/{member_id}/payments?year={year}"), None)?;
            let price = grid["price_cents"].as_i64().unwrap_or(0);
            if price <= 0 {
                return Err("this member has no fee with a price; give the amount".to_string());
            }
            price
        }
    };
    let change = json!({ "year": year, "month": month, "cuota_cents": cents });
    let result = api_json(
        backend,
        "PUT",
        &format!("/api/members/{member_id}/payments"),
        Some(&json!({ "year": year, "changes": [change] })),
    )?;
    let empty = Vec::new();
    let state = result["grid"]["months"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .find(|m| m["month"].as_i64() == Some(month))
        .map(|m| m["state"].clone())
        .unwrap_or(Value::Null);
    Ok(text(&json!({
        "recorded": true, "member_id": member_id, "year": year, "month": month,
        "amount_eur": euros(cents), "month_state": state,
        "access_allowed": result["view"]["member"]["access_allowed"],
    })))
}

fn list_debtors(backend: &dyn Backend, args: &Value) -> ToolResult {
    let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 500) as usize;
    let stats = api_json(backend, "GET", "/api/stats", None)?;
    let empty = Vec::new();
    let debtors: Vec<Value> = stats["debtors"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .take(limit)
        .map(|d| {
            json!({
                "id": d["id"], "nombre": d["nombre"], "apellidos": d["apellidos"],
                "activo": d["activo"], "months": d["debt_months"], "debt_eur": euros(d["debt_cents"].as_i64().unwrap_or(0)),
            })
        })
        .collect();
    Ok(text(&json!({
        "total_debt_eur": euros(stats["debt_total_cents"].as_i64().unwrap_or(0)),
        "count": debtors.len(),
        "debtors": debtors,
    })))
}

fn call_tool(backend: &dyn Backend, name: &str, args: &Value) -> Option<ToolResult> {
    Some(match name {
        "search_member" => search_member(backend, args),
        "get_member" => get_member(backend, args),
        "create_member" => create_member(backend, args),
        "update_member" => update_member(backend, args),
        "attach_photo" => attach_photo(backend, args),
        "list_pending_intakes" => list_pending_intakes(backend),
        "get_intake_images" => get_intake_images(backend, args),
        "mark_payment" => mark_payment(backend, args),
        "list_debtors" => list_debtors(backend, args),
        _ => return None,
    })
}

// --------------------------------------------------------------- JSON-RPC

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Handle one line from the client. Notifications give no answer.
pub fn handle_line(line: &str, backend: &dyn Backend) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => return Some(rpc_error(&Value::Null, -32700, "Parse error").to_string()),
    };
    let method = message["method"].as_str().unwrap_or("");
    let id = message.get("id").cloned();
    let params = &message["params"];
    // No id: a notification (for example "notifications/initialized").
    let id = id?;
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Tools of the Sparta Gym program on this computer. Search before creating a member. Dates are YYYY-MM-DD, amounts are in euros. Members cannot be deleted.",
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tool_list() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let empty = json!({});
            let args = if params["arguments"].is_object() { &params["arguments"] } else { &empty };
            match call_tool(backend, name, args) {
                None => return Some(rpc_error(&id, -32602, &format!("Unknown tool: {name}")).to_string()),
                Some(Ok(content)) => json!({ "content": content, "isError": false }),
                Some(Err(text)) => json!({ "content": [{ "type": "text", "text": text }], "isError": true }),
            }
        }
        _ => return Some(rpc_error(&id, -32601, &format!("Method not found: {method}")).to_string()),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string())
}

/// Serve until stdin closes.
pub fn run(port: u16) {
    let backend = LocalApi { port };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if let Some(answer) = handle_line(&line, &backend) {
            if writeln!(stdout, "{answer}").and_then(|_| stdout.flush()).is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests;
