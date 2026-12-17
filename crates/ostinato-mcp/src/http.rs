//! MCP's Streamable HTTP transport, the JSON-response form: each POST carries one message and
//! gets its answer as `application/json` (or 202 for a notification). Bound to 127.0.0.1 only, and requests
//! from web pages (any `Origin` that isn't localhost) are refused, so a browser tab can't drive
//! the studio (DNS rebinding).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ostinato_core::Studio;

use serde_json::Value;

use crate::{Connection, LEGACY_VERSIONS, Reply, code, meta_version};

/// Default port. `OSTINATO_MCP_PORT` changes it; 0 picks any free port.
pub const DEFAULT_PORT: u16 = 7768;
const MAX_BODY: usize = 8 << 20;

struct Shared {
    studio: Arc<Studio>,
    sessions: Mutex<HashMap<String, Connection>>,
    next: AtomicU64,
}

/// Start serving on a background thread. Returns the address it is listening on.
pub fn serve(studio: Arc<Studio>, port: u16) -> std::io::Result<SocketAddr> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let addr = listener.local_addr()?;
    let shared = Arc::new(Shared { studio, sessions: Mutex::new(HashMap::new()), next: AtomicU64::new(1) });
    std::thread::Builder::new().name("ostinato-mcp".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let _ = handle_stream(stream, &shared);
            });
        }
    })?;
    Ok(addr)
}

/// The port from `OSTINATO_MCP_PORT`, or the default.
pub fn port_from_env() -> u16 {
    std::env::var("OSTINATO_MCP_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_PORT)
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_request(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<Request>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 {
            return Ok(None);
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Err(std::io::Error::other("body too large"));
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body)?;
    Ok(Some(Request { method, path, headers, body }))
}

fn respond(stream: &mut TcpStream, status: &str, headers: &[(&str, String)], body: &str) -> std::io::Result<()> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

fn local_origin(origin: &str) -> bool {
    let rest = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")).unwrap_or("");
    let host = rest.rsplit_once(':').map_or(rest, |(h, _)| h);
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

fn handle_stream(stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    while let Some(req) = read_request(&mut reader)? {
        let keep = !req.headers.get("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
        handle_request(&mut writer, shared, req)?;
        if !keep {
            break;
        }
    }
    Ok(())
}

fn json_reply(out: &mut TcpStream, reply: Reply, extra: &[(&str, String)]) -> std::io::Result<()> {
    match reply.body {
        Some(v) => {
            let status = match reply.status {
                400 => "400 Bad Request",
                _ => "200 OK",
            };
            let mut headers = vec![("Content-Type", "application/json".to_string())];
            headers.extend(extra.iter().cloned());
            respond(out, status, &headers, &v.to_string())
        }
        None => respond(out, "202 Accepted", extra, ""),
    }
}

fn header_mismatch(message: &str) -> Reply {
    Reply::error(Value::Null, code::HEADER_MISMATCH, message, None, 400)
}

fn handle_request(out: &mut TcpStream, shared: &Shared, req: Request) -> std::io::Result<()> {
    // Web pages can reach localhost; only requests that aren't from one (no Origin) or are from
    // a local page get in.
    if req.headers.get("origin").is_some_and(|o| !local_origin(o)) {
        return respond(out, "403 Forbidden", &[], "");
    }
    if req.path.split('?').next() != Some("/mcp") {
        return respond(out, "404 Not Found", &[], "");
    }
    let session = req.headers.get("mcp-session-id").cloned();
    match req.method.as_str() {
        "POST" => {}
        // A 2025-era client ending its session.
        "DELETE" if session.as_ref().is_some_and(|id| shared.sessions.lock().unwrap().remove(id).is_some()) => {
            return respond(out, "204 No Content", &[], "");
        }
        // No server-to-client stream: every message is the answer to a POST.
        _ => return respond(out, "405 Method Not Allowed", &[("Allow", "POST".into())], ""),
    }
    if let Some(accept) = req.headers.get("accept") {
        if !(accept.contains("application/json") || accept.contains("*/*")) {
            return respond(out, "406 Not Acceptable", &[], "");
        }
    }
    let msg: Value = match serde_json::from_slice(&req.body) {
        Ok(Value::Array(_)) => {
            return json_reply(out, Reply::error(Value::Null, code::INVALID_REQUEST, "JSON-RPC batches are not supported", None, 400), &[]);
        }
        Ok(v) => v,
        Err(e) => return json_reply(out, Reply::error(Value::Null, code::PARSE_ERROR, format!("parse error: {e}"), None, 400), &[]),
    };
    let header_version = req.headers.get("mcp-protocol-version").cloned();

    // Revision 2026-07-28: stateless. The header must repeat the body's version; session ids
    // are ignored and never issued.
    if let Some(version) = meta_version(&msg) {
        let body_version = version.as_str().unwrap_or_default();
        match header_version.as_deref() {
            None => return json_reply(out, header_mismatch("the MCP-Protocol-Version header is required"), &[]),
            Some(h) if h != body_version => {
                return json_reply(out, header_mismatch(&format!("MCP-Protocol-Version header {h} does not match _meta {body_version}")), &[]);
            }
            _ => {}
        }
        let mut conn = Connection::new(shared.studio.clone());
        return json_reply(out, conn.handle(&msg), &[]);
    }

    // 2025 era: initialize opens a session; everything after it names the session.
    if msg.get("method").and_then(Value::as_str) == Some("initialize") {
        let id = format!("ost-{}-{}", std::process::id(), shared.next.fetch_add(1, Ordering::Relaxed));
        let mut conn = Connection::new(shared.studio.clone());
        let reply = conn.handle(&msg);
        shared.sessions.lock().unwrap().insert(id.clone(), conn);
        return json_reply(out, reply, &[("Mcp-Session-Id", id)]);
    }
    let Some(id) = session else {
        return json_reply(
            out,
            Reply::error(Value::Null, code::INVALID_REQUEST, "send _meta with the protocol version on every request, or initialize first and send its Mcp-Session-Id", None, 400),
            &[],
        );
    };
    let mut sessions = shared.sessions.lock().unwrap();
    let Some(conn) = sessions.get_mut(&id) else {
        // Ended or never existed: the client must initialize again.
        return respond(out, "404 Not Found", &[], "");
    };
    // Missing means 2025-03-26 or a client that negotiated it; a version it didn't agree is an error.
    if let Some(h) = header_version.as_deref() {
        if !LEGACY_VERSIONS.contains(&h) {
            drop(sessions);
            return json_reply(out, header_mismatch(&format!("unsupported MCP-Protocol-Version {h}")), &[]);
        }
    }
    let reply = conn.handle(&msg);
    drop(sessions);
    json_reply(out, reply, &[("Mcp-Session-Id", id)])
}
