use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use ostinato_core::wav::{BitDepth, write_stereo};
use serde_json::{Value, json};

use super::*;

static N: AtomicUsize = AtomicUsize::new(0);

/// A 2-second 440 Hz tone at 0.5 peak, in its own folder.
fn tone() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ostinato-mcp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tone.wav");
    let s: Vec<f32> = (0..96_000).map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin()).collect();
    write_stereo(&path, &s, &s, 48_000, BitDepth::Float32).unwrap();
    path
}

fn rpc(conn: &mut Connection, id: u64, method: &str, params: Value) -> Value {
    rpc_reply(conn, id, method, params).body.unwrap()
}

fn rpc_reply(conn: &mut Connection, id: u64, method: &str, params: Value) -> Reply {
    conn.handle(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
}

/// The `_meta` every 2026-era request carries.
fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "modern-agent", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

fn modern(conn: &mut Connection, method: &str, mut params: Value) -> Reply {
    params["_meta"] = meta();
    rpc_reply(conn, 7, method, params)
}

fn call(conn: &mut Connection, name: &str, args: Value) -> Value {
    let r = rpc(conn, 9, "tools/call", json!({ "name": name, "arguments": args }));
    assert_eq!(r["result"]["isError"], false, "{name} failed: {}", r["result"]["content"][0]["text"]);
    r["result"]["structuredContent"].clone()
}

fn call_err(conn: &mut Connection, name: &str, args: Value) -> String {
    let r = rpc(conn, 9, "tools/call", json!({ "name": name, "arguments": args }));
    assert_eq!(r["result"]["isError"], true, "{name} should have failed");
    r["result"]["content"][0]["text"].as_str().unwrap().to_string()
}

fn connected() -> Connection {
    let mut conn = Connection::new(Studio::new(48_000));
    let r = rpc(&mut conn, 1, "initialize", json!({
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test-agent", "version": "1" }
    }));
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert!(conn.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).body.is_none());
    conn
}

#[test]
fn every_command_is_a_tool_and_every_tool_is_documented() {
    let names = tools::names();
    for c in Command::NAMES {
        assert!(names.contains(c), "no tool for command {c}");
    }
    let extras = ["get_session", "get_transport", "get_activity", "get_view", "analyze", "render", "set_view"];
    for n in &names {
        assert!(Command::NAMES.contains(n) || extras.contains(n), "tool {n} has no handler");
    }
    for t in tools::list() {
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        let n = t["name"].as_str().unwrap();
        assert!(n.len() <= 128 && n.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)), "{n}");
        for r in schema["required"].as_array().into_iter().flatten() {
            assert!(schema["properties"].get(r.as_str().unwrap()).is_some(), "{}: required {r} isn't a property", t["name"]);
        }
        assert!(t["description"].as_str().unwrap().len() > 10);
    }
}

/// Each tool's schema lists exactly the fields its command accepts: a call with every listed
/// property must parse, so the schema can't drift from the command.
#[test]
fn schemas_match_the_commands() {
    for t in tools::list() {
        let name = t["name"].as_str().unwrap();
        if !Command::NAMES.contains(&name) {
            continue;
        }
        let mut obj = serde_json::Map::new();
        obj.insert("op".into(), json!(name));
        for (k, p) in t["inputSchema"]["properties"].as_object().into_iter().flatten() {
            let v = match p["type"].as_str() {
                Some("string") => json!("x"),
                Some("boolean") => json!(true),
                Some("integer") => json!(1),
                _ => json!(1.0),
            };
            obj.insert(k.clone(), v);
        }
        serde_json::from_value::<Command>(Value::Object(obj)).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

#[test]
fn an_agent_mixes_measures_undoes_and_exports() {
    let mut conn = connected();
    let tools = rpc(&mut conn, 2, "tools/list", json!({}));
    assert!(tools["result"]["tools"].as_array().unwrap().len() >= 30);

    let wav = tone();
    let r = call(&mut conn, "import_audio", json!({ "path": wav, "name": "Tone" }));
    let (track, region) = (r["track"].as_u64().unwrap(), r["region"].as_u64().unwrap());
    call(&mut conn, "add_track", json!({ "name": "Empty" }));
    let s = call(&mut conn, "get_session", json!({}));
    assert_eq!(s["tracks"].as_array().unwrap().len(), 2);

    let before = call(&mut conn, "analyze", json!({}))["peak_dbfs"].as_f64().unwrap();
    assert!((before - -6.02).abs() < 0.05, "{before}");
    call(&mut conn, "update_track", json!({ "track": track, "gain_db": -6.0, "pan": 0.0 }));
    let after = call(&mut conn, "analyze", json!({}))["peak_dbfs"].as_f64().unwrap();
    assert!((after - -12.04).abs() < 0.05, "{after}");

    // The same edits the right-click menus make.
    call(&mut conn, "split_region", json!({ "region": region, "at": 1.0 }));
    call(&mut conn, "normalize_region", json!({ "region": region }));
    call(&mut conn, "duplicate_track", json!({ "track": track }));
    call(&mut conn, "move_track", json!({ "track": track, "index": 2 }));
    call(&mut conn, "set_loop", json!({ "start": 0.5, "end": 1.5 }));
    call(&mut conn, "add_marker", json!({ "name": "Drop", "at": 1.0 }));
    call(&mut conn, "seek", json!({ "at": 0.75 }));
    let t = call(&mut conn, "get_transport", json!({}));
    assert!((t["position"].as_f64().unwrap() - 0.75).abs() < 1e-3, "{t}");

    call(&mut conn, "undo", json!({}));
    let s = conn.studio.session();
    assert!(s.markers.is_empty(), "undo took the marker back");

    let out = wav.with_file_name("mix.wav");
    let r = call(&mut conn, "render", json!({ "path": out, "bit_depth": "16" }));
    assert!(out.exists() && r["analysis"].is_object(), "{r}");

    let log = call(&mut conn, "get_activity", json!({ "limit": 100 }));
    let entries = log["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e["origin"].to_string().contains("test-agent")), "{log}");
}

#[test]
fn protocol_errors_and_tool_errors_are_told_apart() {
    let mut conn = connected();
    // The tool ran and failed: a result the model can read.
    assert!(call_err(&mut conn, "update_track", json!({ "track": 99, "mute": true })).contains("99"));
    assert!(call_err(&mut conn, "render", json!({ "path": "relative.wav" })).contains("absolute"));
    // The call didn't fit the schema: JSON-RPC Invalid params.
    for (name, args, needle) in [
        ("make_coffee", json!({}), "Unknown tool"),
        ("set_tempo", json!({ "bpm": 120, "swing": 0.5 }), "swing"),
        ("set_tempo", json!({}), "bpm"),
        ("set_tempo", json!({ "bpm": "fast" }), "number"),
        ("render", json!({ "path": "/tmp/x.wav", "bit_depth": "8" }), "one of"),
        ("update_track", json!({ "track": -1 }), "integer"),
    ] {
        let r = rpc(&mut conn, 3, "tools/call", json!({ "name": name, "arguments": args }));
        assert_eq!(r["error"]["code"], code::INVALID_PARAMS, "{name}: {r}");
        assert!(r["error"]["message"].as_str().unwrap().contains(needle), "{name}: {r}");
    }
    let r = rpc(&mut conn, 3, "nope/nope", json!({}));
    assert_eq!(r["error"]["code"], code::METHOD_NOT_FOUND);
    assert_eq!(handle_body(&mut conn, "{not json").body.unwrap()["error"]["code"], code::PARSE_ERROR);
    let batch = handle_body(&mut conn, r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#);
    assert_eq!(batch.body.unwrap()["error"]["code"], code::INVALID_REQUEST, "no batches since 2025-06-18");
    assert_eq!(rpc(&mut conn, 4, "ping", json!({}))["result"], json!({}));
}

#[test]
fn legacy_initialize_negotiates_the_version() {
    let mut conn = Connection::new(Studio::new(48_000));
    let r = rpc(&mut conn, 1, "initialize", json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "old", "version": "1" } }));
    assert_eq!(r["result"]["protocolVersion"], "2025-03-26", "a version we support comes back as asked");
    let mut conn = Connection::new(Studio::new(48_000));
    let r = rpc(&mut conn, 1, "initialize", json!({ "protocolVersion": "1999-01-01", "capabilities": {}, "clientInfo": { "name": "old", "version": "1" } }));
    assert_eq!(r["result"]["protocolVersion"], LEGACY_VERSIONS[0], "otherwise our newest");
    // Before initialize, a request with no _meta is refused (pings excepted).
    let mut conn = Connection::new(Studio::new(48_000));
    let r = rpc_reply(&mut conn, 2, "tools/list", json!({}));
    assert_eq!((r.status, r.body.unwrap()["error"]["code"].clone()), (400, json!(code::INVALID_PARAMS)));
}

#[test]
fn modern_requests_are_stateless_with_meta() {
    let studio = Studio::new(48_000);
    let mut conn = Connection::new(studio.clone());
    let d = modern(&mut conn, "server/discover", json!({})).body.unwrap()["result"].clone();
    assert_eq!(d["resultType"], "complete");
    assert_eq!(d["supportedVersions"], json!(["2026-07-28"]));
    assert!(d["capabilities"]["tools"].is_object());
    assert_eq!(d["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "ostinato");
    assert!(d["ttlMs"].as_u64().is_some() && d["cacheScope"] == "public");

    let l = modern(&mut conn, "tools/list", json!({})).body.unwrap()["result"].clone();
    assert_eq!(l["resultType"], "complete");
    assert!(l["ttlMs"].is_u64() && l["cacheScope"] == "public");
    assert!(l["tools"].as_array().unwrap().len() >= 30);

    let c = modern(&mut conn, "tools/call", json!({ "name": "add_track", "arguments": { "name": "Modern" } })).body.unwrap();
    assert_eq!(c["result"]["resultType"], "complete");
    assert_eq!(c["result"]["isError"], false);
    assert!(studio.log(1)[0].origin.label().contains("modern-agent"), "clientInfo from _meta names the change");

    // A version we don't serve: -32022 with the list, so the client can retry.
    let mut params = json!({ "_meta": meta() });
    params["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
    let r = rpc_reply(&mut conn, 8, "tools/list", params);
    let body = r.body.unwrap();
    assert_eq!((r.status, body["error"]["code"].clone()), (400, json!(code::UNSUPPORTED_PROTOCOL_VERSION)));
    assert_eq!(body["error"]["data"]["supported"], json!(["2026-07-28"]));
    assert_eq!(body["error"]["data"]["requested"], "2099-01-01");

    // Client capabilities are required.
    let mut params = json!({ "_meta": meta() });
    params["_meta"].as_object_mut().unwrap().remove("io.modelcontextprotocol/clientCapabilities");
    let r = rpc_reply(&mut conn, 8, "tools/list", params);
    assert_eq!((r.status, r.body.unwrap()["error"]["code"].clone()), (400, json!(code::INVALID_PARAMS)));

    // ping is gone in this revision.
    let r = modern(&mut conn, "ping", json!({})).body.unwrap();
    assert_eq!(r["error"]["code"], code::METHOD_NOT_FOUND);
}

#[test]
fn set_view_asks_the_window_to_select_and_zoom() {
    let mut conn = connected();
    let r = call(&mut conn, "import_audio", json!({ "path": tone() }));
    let before = conn.studio.view_requests();
    let v = call(&mut conn, "set_view", json!({ "select_region": r["region"], "zoom": 120.0, "scroll": 0.5 }));
    assert_eq!(v["selected_region"], r["region"]);
    assert_eq!(v["zoom"], 120.0);
    assert_eq!(conn.studio.view_requests(), before + 1);
    let v = call(&mut conn, "set_view", json!({ "select_track": r["track"] }));
    assert_eq!(v["selected_region"], Value::Null, "selecting a track clears the region");
    assert!(call_err(&mut conn, "set_view", json!({ "select_region": 4242 })).contains("4242"));
    let v = call(&mut conn, "set_view", json!({ "show_mixer": false, "show_inspector": false }));
    assert_eq!((v["show_mixer"].clone(), v["show_inspector"].clone()), (json!(false), json!(false)));
}

struct Http {
    status: u16,
    session: Option<String>,
    body: String,
}

fn send(addr: std::net::SocketAddr, method: &str, headers: &[(&str, &str)], body: &str) -> Http {
    let mut s = TcpStream::connect(addr).unwrap();
    let mut req = format!("{method} /mcp HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let session = head.lines().find_map(|l| l.strip_prefix("Mcp-Session-Id: ")).map(str::to_string);
    Http { status, session, body: body.to_string() }
}

const ACCEPT: (&str, &str) = ("Accept", "application/json, text/event-stream");
const JSON: (&str, &str) = ("Content-Type", "application/json");

#[test]
fn http_serves_2026_requests_statelessly() {
    let studio = Studio::new(48_000);
    let addr = http::serve(studio.clone(), 0).unwrap();
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "add_track", "arguments": { "name": "From HTTP" }, "_meta": meta() } }).to_string();
    let version = ("MCP-Protocol-Version", "2026-07-28");

    let r = send(addr, "POST", &[ACCEPT, JSON, version], &call);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.session, None, "no session ids in this revision");
    assert_eq!(studio.session().tracks[0].name, "From HTTP");

    // The header must be there and agree with _meta.
    let r = send(addr, "POST", &[ACCEPT, JSON], &call);
    assert_eq!(r.status, 400);
    assert!(r.body.contains(&code::HEADER_MISMATCH.to_string()), "{}", r.body);
    let r = send(addr, "POST", &[ACCEPT, JSON, ("MCP-Protocol-Version", "2025-11-25")], &call);
    assert_eq!(r.status, 400);
    assert!(r.body.contains(&code::HEADER_MISMATCH.to_string()));

    // A session id from somewhere else is ignored, not an error.
    let r = send(addr, "POST", &[ACCEPT, JSON, version, ("Mcp-Session-Id", "stale")], &call);
    assert_eq!(r.status, 200);

    // Notifications: 202, no body. GET and DELETE: 405.
    let note = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 1, "_meta": meta() } }).to_string();
    let r = send(addr, "POST", &[ACCEPT, JSON, version], &note);
    assert_eq!((r.status, r.body.as_str()), (202, ""));
    assert_eq!(send(addr, "GET", &[("Accept", "text/event-stream")], "").status, 405);
    assert_eq!(send(addr, "DELETE", &[], "").status, 405);

    // Web pages are refused; local tools aren't.
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, version, ("Origin", "https://evil.example")], &call).status, 403);
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, version, ("Origin", "http://localhost:5173")], &call).status, 200);
    // A client that won't take JSON can't be answered.
    assert_eq!(send(addr, "POST", &[("Accept", "text/html"), JSON, version], &call).status, 406);
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, version], &format!("[{call}]")).status, 400, "no batches");
}

#[test]
fn http_serves_2025_clients_in_sessions() {
    let studio = Studio::new(48_000);
    let addr = http::serve(studio.clone(), 0).unwrap();
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"http-agent","version":"1"}}}"#;
    let r = send(addr, "POST", &[ACCEPT, JSON], init);
    assert_eq!(r.status, 200, "{}", r.body);
    let session = r.session.expect("initialize issues a session id");
    let sid = ("Mcp-Session-Id", session.as_str());
    let version = ("MCP-Protocol-Version", "2025-11-25");

    let r = send(addr, "POST", &[ACCEPT, JSON, sid, version], r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert_eq!(r.status, 202);
    let call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_track","arguments":{"name":"Legacy"}}}"#;
    let r = send(addr, "POST", &[ACCEPT, JSON, sid, version], call);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(studio.log(1)[0].origin.label().contains("http-agent"), "the session keeps the client's name");

    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, version], call).status, 400, "no session id");
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, ("Mcp-Session-Id", "ost-unknown"), version], call).status, 404);
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, sid, ("MCP-Protocol-Version", "1999-01-01")], call).status, 400);
    // Without the header, the server assumes an older client and carries on.
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, sid], call).status, 200);

    assert_eq!(send(addr, "DELETE", &[sid], "").status, 204);
    assert_eq!(send(addr, "POST", &[ACCEPT, JSON, sid, version], call).status, 404, "an ended session is gone");
}
