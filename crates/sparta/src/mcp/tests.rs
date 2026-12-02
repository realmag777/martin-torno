//! MCP server tests with a scripted stand-in for the program's local API.

use super::*;
use std::cell::RefCell;

/// Records every request and answers from a small routing function.
struct Fake {
    calls: RefCell<Vec<(String, String, Option<String>)>>,
}

impl Fake {
    fn new() -> Fake {
        Fake { calls: RefCell::new(Vec::new()) }
    }

    fn body_of(&self, method: &str, path: &str) -> Value {
        let calls = self.calls.borrow();
        let found = calls.iter().find(|(m, p, _)| m == method && p == path).expect("request was made");
        serde_json::from_str(found.2.as_deref().unwrap_or("null")).unwrap()
    }

    fn made(&self, method: &str, path: &str) -> bool {
        self.calls.borrow().iter().any(|(m, p, _)| m == method && p == path)
    }
}

impl Backend for Fake {
    fn request(&self, method: &str, path: &str, body: Option<(&str, &[u8])>) -> Result<(u16, Vec<u8>), String> {
        let text = body.map(|(_, bytes)| String::from_utf8_lossy(bytes).to_string());
        self.calls.borrow_mut().push((method.to_string(), path.to_string(), text));
        let answer = match (method, path) {
            ("GET", "/api/overview") => json!({ "members": [
                { "id": 2101, "nombre": "Íñigo", "apellidos": "Muñoz Peña", "nif": "11111111H", "tlf": "600100200", "telefono2": "", "activo": true, "access_allowed": true, "access_reason": "ok", "debt_cents": 0 },
                { "id": 1107, "nombre": "Ana", "apellidos": "Roma Girbes", "nif": "", "tlf": "", "telefono2": "", "activo": true, "access_allowed": false, "access_reason": "impago", "debt_cents": 7000 },
                { "id": 900, "nombre": "Ana", "apellidos": "Antigua Baja", "nif": "", "tlf": "", "telefono2": "", "activo": false, "access_allowed": false, "access_reason": "baja", "debt_cents": 0 },
            ] }),
            ("GET", "/api/catalogs") => json!({ "tariffs": [
                { "id": 1, "name": "Sala Fitness", "price_cents": 3500 },
                { "id": 2, "name": "Cuota menor", "price_cents": 2500 },
            ] }),
            ("POST", "/api/members") => json!({ "member": { "id": 61, "nombre": "Eva", "apellidos": "Nueva Socia" } }),
            ("GET", "/api/members/2") => json!({ "member": {
                "id": 2, "nombre": "Ana", "apellidos": "Roma Girbes", "activo": true, "acceso_denegado": false,
                "rfid_card": "3101480", "tlf": "", "tariff_id": 1, "dia_pago": 5,
            }, "docs": ["20261118-101500.jpg"] }),
            ("PUT", "/api/members/2") => json!({ "member": { "id": 2 } }),
            ("GET", "/api/members/2/debt") => json!({ "total_cents": 7000, "lines": [
                { "year": 2026, "month": 10, "owed_cents": 3500 }, { "year": 2026, "month": 11, "owed_cents": 3500 },
            ] }),
            ("GET", "/api/members/2/payments?year=2026") => json!({ "price_cents": 3500, "months": [] }),
            ("PUT", "/api/members/2/payments") => json!({
                "grid": { "months": [{ "month": 11, "state": "pagado" }] },
                "view": { "member": { "access_allowed": true } },
            }),
            ("POST", "/api/intake/7/assign") => json!({ "ok": true }),
            ("GET", "/api/intake") => json!({ "enabled": true, "pending": [{ "id": 7, "created_at": "2026-11-18 10:00:00", "has_photo": true, "has_form": true }] }),
            ("GET", "/api/intake/7/form") => return Ok((200, vec![0xFF, 0xD8, 0xFF, 0xE0])),
            ("GET", "/api/intake/7/photo") => return Ok((404, Vec::new())),
            ("GET", "/api/stats") => json!({ "debt_total_cents": 7000, "debtors": [
                { "id": 1107, "nombre": "Ana", "apellidos": "Roma Girbes", "activo": true, "debt_months": 2, "debt_cents": 7000 },
            ] }),
            ("GET", "/api/members/99") => return Ok((404, json!({ "error": "El socio no existe." }).to_string().into_bytes())),
            _ => return Ok((404, json!({ "error": "not found" }).to_string().into_bytes())),
        };
        Ok((200, answer.to_string().into_bytes()))
    }
}

fn rpc(fake: &Fake, method: &str, params: Value) -> Value {
    let line = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    serde_json::from_str(&handle_line(&line, fake).expect("a request gets an answer")).unwrap()
}

/// Call a tool and return (is_error, parsed text of the first block).
fn call(fake: &Fake, name: &str, args: Value) -> (bool, Value) {
    let answer = rpc(fake, "tools/call", json!({ "name": name, "arguments": args }));
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or("");
    let parsed = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()));
    (result["isError"].as_bool().unwrap(), parsed)
}

// --------------------------------------------------------------- protocol

#[test]
fn initialize_negotiates_the_protocol_version() {
    let fake = Fake::new();
    let answer = rpc(&fake, "initialize", json!({ "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
    assert_eq!(answer["jsonrpc"], "2.0");
    assert_eq!(answer["id"], 1);
    assert_eq!(answer["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(answer["result"]["serverInfo"]["name"], "sparta-gym");
    assert!(answer["result"]["capabilities"]["tools"].is_object());
    // An unknown revision is answered with the newest one this server knows.
    let answer = rpc(&fake, "initialize", json!({ "protocolVersion": "2099-01-01" }));
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    // Nothing was asked of the program yet.
    assert!(fake.calls.borrow().is_empty());
}

#[test]
fn notifications_get_no_answer_and_errors_use_json_rpc_codes() {
    let fake = Fake::new();
    assert_eq!(handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, &fake), None);
    assert_eq!(handle_line("   ", &fake), None);
    let parse: Value = serde_json::from_str(&handle_line("{not json", &fake).unwrap()).unwrap();
    assert_eq!(parse["error"]["code"], -32700);
    assert_eq!(rpc(&fake, "resources/list", json!({}))["error"]["code"], -32601);
    assert_eq!(rpc(&fake, "tools/call", json!({ "name": "delete_member", "arguments": {} }))["error"]["code"], -32602);
    assert_eq!(rpc(&fake, "ping", json!({}))["result"], json!({}));
    // String ids are echoed as they came.
    let answer: Value = serde_json::from_str(&handle_line(r#"{"jsonrpc":"2.0","id":"abc","method":"ping"}"#, &fake).unwrap()).unwrap();
    assert_eq!(answer["id"], "abc");
}

#[test]
fn tool_list_has_the_nine_tools_and_no_way_to_delete_or_open_the_door() {
    let fake = Fake::new();
    let answer = rpc(&fake, "tools/list", json!({}));
    let tools = answer["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec![
        "search_member", "get_member", "create_member", "update_member", "attach_photo",
        "list_pending_intakes", "get_intake_images", "mark_payment", "list_debtors",
    ]);
    assert!(!names.iter().any(|n| n.contains("delete") || n.contains("remove")));
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(tool["description"].as_str().unwrap().len() > 20);
    }
    let update = tools.iter().find(|t| t["name"] == "update_member").unwrap();
    let properties = update["inputSchema"]["properties"].as_object().unwrap();
    for forbidden in ["activo", "acceso_denegado", "rfid_card", "device_user_id"] {
        assert!(!properties.contains_key(forbidden), "{forbidden}");
    }
    assert!(properties.contains_key("nombre") && properties.contains_key("cuota"));
}

// ------------------------------------------------------------------ tools

#[test]
fn search_ignores_accents_and_skips_inactive_members() {
    let fake = Fake::new();
    let (error, found) = call(&fake, "search_member", json!({ "query": "munoz PENA" }));
    assert!(!error);
    assert_eq!(found["count"], 1);
    assert_eq!(found["members"][0]["id"], 2101);

    let (_, found) = call(&fake, "search_member", json!({ "query": "ana" }));
    assert_eq!(found["count"], 1);
    assert_eq!(found["members"][0]["debt_eur"], 70.0);
    let (_, found) = call(&fake, "search_member", json!({ "query": "ana", "include_inactive": true }));
    assert_eq!(found["count"], 2);
    let (_, found) = call(&fake, "search_member", json!({ "query": "1107" }));
    assert_eq!(found["members"][0]["apellidos"], "Roma Girbes");
    let (error, _) = call(&fake, "search_member", json!({ "query": "  " }));
    assert!(error);
}

#[test]
fn create_member_resolves_the_fee_and_attaches_the_intake() {
    let fake = Fake::new();
    let (error, result) = call(&fake, "create_member", json!({
        "nombre": "Eva", "apellidos": "Nueva Socia", "cuota": "sala fitness", "f_nac": "1990-05-20",
        "intake_id": 7, "activo": false, "acceso_denegado": true, "rfid_card": "123",
    }));
    assert!(!error, "{result}");
    assert_eq!(result["id"], 61);
    assert_eq!(result["intake_attached"], true);
    let body = fake.body_of("POST", "/api/members");
    assert_eq!(body["tariff_id"], 1);
    assert_eq!(body["f_nac"], "1990-05-20");
    // Door-related fields cannot be set through the tool.
    assert_eq!(body["activo"], true);
    assert!(body.get("acceso_denegado").is_none());
    assert!(body.get("rfid_card").is_none());
    assert!(body.get("cuota").is_none() && body.get("intake_id").is_none());
    assert_eq!(fake.body_of("POST", "/api/intake/7/assign"), json!({ "member_id": 61 }));
}

#[test]
fn unknown_fee_is_explained_and_nothing_is_created() {
    let fake = Fake::new();
    let (error, message) = call(&fake, "create_member", json!({ "nombre": "Eva", "cuota": "Tarifa plana" }));
    assert!(error);
    let message = message.as_str().unwrap();
    assert!(message.contains("Sala Fitness") && message.contains("Cuota menor"));
    assert!(!fake.made("POST", "/api/members"));
}

#[test]
fn update_member_changes_only_allowed_fields() {
    let fake = Fake::new();
    let (error, result) = call(&fake, "update_member", json!({ "id": 2, "tlf": "600111222", "cuota": "Cuota menor", "activo": false, "rfid_card": "999" }));
    assert!(!error, "{result}");
    assert_eq!(result["fields"], json!(["tlf", "cuota"]));
    let body = fake.body_of("PUT", "/api/members/2");
    assert_eq!(body["tlf"], "600111222");
    assert_eq!(body["tariff_id"], 2);
    // The rest of the card is sent back as it was.
    assert_eq!(body["apellidos"], "Roma Girbes");
    assert_eq!(body["activo"], true);
    assert_eq!(body["rfid_card"], "3101480");

    let (error, _) = call(&fake, "update_member", json!({ "id": 2, "activo": false }));
    assert!(error, "a call that changes nothing allowed is refused");
    let (error, message) = call(&fake, "update_member", json!({ "id": 99, "tlf": "1" }));
    assert!(error);
    assert_eq!(message, "El socio no existe.");
}

#[test]
fn get_member_adds_the_debt() {
    let fake = Fake::new();
    let (error, result) = call(&fake, "get_member", json!({ "id": 2 }));
    assert!(!error);
    assert_eq!(result["debt_eur"], 70.0);
    assert_eq!(result["unpaid_months"].as_array().unwrap().len(), 2);
    assert_eq!(result["documents"][0], "20261118-101500.jpg");
    assert!(call(&fake, "get_member", json!({})).0);
}

#[test]
fn mark_payment_uses_the_fee_price_or_the_given_amount() {
    let fake = Fake::new();
    let (error, result) = call(&fake, "mark_payment", json!({ "member_id": 2, "year": 2026, "month": 11 }));
    assert!(!error, "{result}");
    assert_eq!(result["amount_eur"], 35.0);
    assert_eq!(result["month_state"], "pagado");
    assert_eq!(result["access_allowed"], true);
    assert_eq!(
        fake.body_of("PUT", "/api/members/2/payments"),
        json!({ "year": 2026, "changes": [{ "year": 2026, "month": 11, "cuota_cents": 3500 }] })
    );

    let fake = Fake::new();
    call(&fake, "mark_payment", json!({ "member_id": 2, "year": 2026, "month": 11, "amount": 19.99 }));
    assert_eq!(
        fake.body_of("PUT", "/api/members/2/payments")["changes"][0],
        json!({ "year": 2026, "month": 11, "cuota_cents": 1999 })
    );
    assert!(!fake.made("GET", "/api/members/2/payments?year=2026"));

    assert!(call(&fake, "mark_payment", json!({ "member_id": 2, "year": 2026, "month": 13 })).0);
    assert!(call(&fake, "mark_payment", json!({ "member_id": 2, "year": 2026, "month": 5, "amount": -1 })).0);
}

#[test]
fn intake_tools_list_the_queue_and_return_images() {
    let fake = Fake::new();
    let (_, queue) = call(&fake, "list_pending_intakes", json!({}));
    assert_eq!(queue["pending"][0]["id"], 7);

    let answer = rpc(&fake, "tools/call", json!({ "name": "get_intake_images", "arguments": { "intake_id": 7 } }));
    let content = answer["result"]["content"].as_array().unwrap();
    // Only the form exists in this intake: a caption and one image.
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/jpeg");
    assert_eq!(content[1]["data"], "/9j/4A==");
    assert!(call(&fake, "get_intake_images", json!({ "intake_id": 8 })).0);
}

#[test]
fn debtors_and_file_attachment() {
    let fake = Fake::new();
    let (_, debtors) = call(&fake, "list_debtors", json!({}));
    assert_eq!(debtors["total_debt_eur"], 70.0);
    assert_eq!(debtors["debtors"][0]["months"], 2);

    let (error, message) = call(&fake, "attach_photo", json!({ "member_id": 2, "path": "Z:\\no\\such\\file.jpg" }));
    assert!(error);
    assert!(message.as_str().unwrap().contains("cannot read"));
    assert!(call(&fake, "attach_photo", json!({ "member_id": 2, "path": "x", "kind": "video" })).0);

    let file = std::env::temp_dir().join(format!("sparta-mcp-test-{}.jpg", std::process::id()));
    std::fs::write(&file, b"JPEGBYTES").unwrap();
    let (error, _) = call(&fake, "attach_photo", json!({ "member_id": 2, "path": file.to_string_lossy(), "kind": "document" }));
    std::fs::remove_file(&file).unwrap();
    // The stand-in has no such endpoint, so the program's refusal is passed on.
    assert!(error);
    assert!(fake.made("POST", "/api/members/2/docs"));
}

// ---------------------------------------------------------------- helpers

#[test]
fn base64_matches_the_rfc_examples() {
    for (plain, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
        assert_eq!(base64(plain.as_bytes()), encoded);
    }
}

#[test]
fn http_responses_with_and_without_chunking() {
    let plain = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
    assert_eq!(parse_http_response(plain), Some((200, b"{}".to_vec())));
    let chunked = b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
    assert_eq!(parse_http_response(chunked), Some((404, b"Wikipedia".to_vec())));
    assert_eq!(parse_http_response(b"garbage"), None);
}

#[test]
fn fields_hidden_from_the_card_are_not_offered_to_claude() {
    // The operator cannot see these on the card, so a tool must not set them.
    for hidden in ["id", "n_tarjeta", "titular_id", "device_user_id", "forma_pago", "iban", "receipt"] {
        assert!(MEMBER_FIELDS.iter().all(|(name, _, _)| *name != hidden), "{hidden} is still offered");
    }
}
