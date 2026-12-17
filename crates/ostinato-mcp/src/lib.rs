//! Ostinato's MCP server. Tools map one to one onto the studio's command bus, so an agent can
//! do anything the window can, and the window shows what the agent did as it happens.
//!
//! Follows the Model Context Protocol specification, revision 2026-07-28, and serves older
//! clients too, as the spec's backward-compatibility section describes (a "dual-era" server):
//!
//! - A request whose `params._meta` names a protocol version is served statelessly, by
//!   revision 2026-07-28: `server/discover`, `tools/list`, `tools/call`.
//! - An `initialize` request selects the 2025-era lifecycle (2025-11-25 and earlier) for the
//!   rest of the stdio process, or for the HTTP session it opens.
//!
//! Transports: newline-delimited JSON-RPC on stdio ([`serve_stdio`]) and Streamable HTTP on
//! localhost ([`http::serve`]), which the desktop app runs so agents can drive the open window.

pub mod http;
pub mod tools;

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;

use ostinato_core::wav::BitDepth;
use ostinato_core::{Command, Origin, Studio, Target};
use serde_json::{Map, Value, json};

pub const SERVER_NAME: &str = "ostinato";
/// Revisions served statelessly, with per-request `_meta`.
pub const MODERN_VERSIONS: &[&str] = &["2026-07-28"];
/// Revisions served after an `initialize` handshake, newest first.
pub const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
const META_CLIENT_CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// JSON-RPC and MCP error codes.
pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const HEADER_MISMATCH: i64 = -32020;
    pub const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;
}

/// Tools never change while the server runs, so clients may cache the list for an hour.
const TTL_MS: u64 = 3_600_000;

const INSTRUCTIONS: &str = "Ostinato is a DAW. Call get_session first: it lists tracks and regions with their ids, in seconds. \
Edits go through the same command bus as the window, show in its activity log under your client name, and can be undone with undo. \
Use analyze to measure the mix (peak, RMS, LUFS) before and after changes, and render to export a WAV.";

fn server_info() -> Value {
    json!({ "name": SERVER_NAME, "title": "Ostinato DAW", "version": env!("CARGO_PKG_VERSION") })
}

/// The protocol version a request's `_meta` names, if it has one (a 2026-era request).
pub fn meta_version(msg: &Value) -> Option<&Value> {
    msg.get("params")?.get("_meta")?.get(META_VERSION)
}

/// A reply to one incoming message, and the HTTP status to send it with.
#[derive(Debug)]
pub struct Reply {
    /// `None` for a notification or a client's response: nothing to send back.
    pub body: Option<Value>,
    pub status: u16,
}

impl Reply {
    fn ok(id: Value, result: Value) -> Self {
        Self { body: Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })), status: 200 }
    }
    fn none() -> Self {
        Self { body: None, status: 202 }
    }
    pub fn error(id: Value, code: i64, message: impl Into<String>, data: Option<Value>, status: u16) -> Self {
        let mut err = json!({ "code": code, "message": message.into() });
        if let Some(d) = data {
            err["data"] = d;
        }
        Self { body: Some(json!({ "jsonrpc": "2.0", "id": id, "error": err })), status }
    }
}

/// One client: the studio, the name the client gave (for the activity log) and, after an
/// `initialize`, the 2025-era revision it agreed.
pub struct Connection {
    pub studio: Arc<Studio>,
    pub client: String,
    pub legacy: Option<String>,
}

impl Connection {
    pub fn new(studio: Arc<Studio>) -> Self {
        Self { studio, client: "agent".into(), legacy: None }
    }

    fn origin(&self) -> Origin {
        Origin::Agent { client: self.client.clone() }
    }

    /// Handle one JSON-RPC message (not a batch: the spec allows none).
    pub fn handle(&mut self, msg: &Value) -> Reply {
        let Some(obj) = msg.as_object() else {
            return Reply::error(Value::Null, code::INVALID_REQUEST, "expected a JSON-RPC message object", None, 400);
        };
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Reply::error(Value::Null, code::INVALID_REQUEST, "jsonrpc must be \"2.0\"", None, 400);
        }
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            // A response to a request of ours; this server sends none, so nothing to do.
            return Reply::none();
        };
        let Some(id) = obj.get("id").cloned() else {
            // Notifications (initialized, cancelled) need no answer.
            return Reply::none();
        };
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Reply::error(Value::Null, code::INVALID_REQUEST, "id must be a string or an integer", None, 400);
        }
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        if method == "initialize" {
            return Reply::ok(id, self.initialize(&params));
        }
        if let Some(version) = meta_version(msg) {
            return self.modern(id, method, &params, version);
        }
        if self.legacy.is_some() || method == "ping" {
            return self.legacy(id, method, &params);
        }
        Reply::error(
            id,
            code::INVALID_PARAMS,
            format!("missing params._meta[\"{META_VERSION}\"]: send it on every request (revision {}), or initialize first", MODERN_VERSIONS[0]),
            None,
            400,
        )
    }

    // -----------------------------------------------------------------------------------------
    // Revision 2026-07-28: stateless, metadata on every request.

    fn modern(&mut self, id: Value, method: &str, params: &Value, version: &Value) -> Reply {
        let meta = &params["_meta"];
        let requested = version.as_str().unwrap_or_default();
        if !MODERN_VERSIONS.contains(&requested) {
            return Reply::error(
                id,
                code::UNSUPPORTED_PROTOCOL_VERSION,
                format!("unsupported protocol version {version}"),
                Some(json!({ "supported": MODERN_VERSIONS, "requested": version })),
                400,
            );
        }
        if !meta.get(META_CLIENT_CAPS).is_some_and(Value::is_object) {
            return Reply::error(id, code::INVALID_PARAMS, format!("missing params._meta[\"{META_CLIENT_CAPS}\"]"), None, 400);
        }
        self.client = meta
            .get(META_CLIENT_INFO)
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
            .map_or_else(|| "agent".into(), |n| n.chars().take(40).collect());

        let complete = |mut result: Value| {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({ META_SERVER_INFO: server_info() });
            result
        };
        match method {
            "server/discover" => Reply::ok(id, complete(json!({
                "supportedVersions": MODERN_VERSIONS,
                "capabilities": { "tools": {} },
                "instructions": INSTRUCTIONS,
                "ttlMs": TTL_MS,
                "cacheScope": "public",
            }))),
            "tools/list" => Reply::ok(id, complete(json!({ "tools": tools::list(), "ttlMs": TTL_MS, "cacheScope": "public" }))),
            "tools/call" => match self.call_tool(params) {
                Ok(result) => Reply::ok(id, complete(result)),
                Err((c, m)) => Reply::error(id, c, m, None, 200),
            },
            _ => Reply::error(id, code::METHOD_NOT_FOUND, format!("method not found: {method}"), None, 200),
        }
    }

    // -----------------------------------------------------------------------------------------
    // 2025-era lifecycle: initialize, then requests on that connection.

    fn initialize(&mut self, params: &Value) -> Value {
        if let Some(name) = params.pointer("/clientInfo/name").and_then(Value::as_str) {
            self.client = name.chars().take(40).collect();
        }
        // The same version when we support it, otherwise the newest we do.
        let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
        let version = LEGACY_VERSIONS.iter().find(|v| **v == asked).unwrap_or(&LEGACY_VERSIONS[0]);
        self.legacy = Some((*version).to_string());
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        })
    }

    fn legacy(&mut self, id: Value, method: &str, params: &Value) -> Reply {
        match method {
            "ping" => Reply::ok(id, json!({})),
            "tools/list" => Reply::ok(id, json!({ "tools": tools::list() })),
            "tools/call" => match self.call_tool(params) {
                Ok(result) => Reply::ok(id, result),
                Err((c, m)) => Reply::error(id, c, m, None, 200),
            },
            _ => Reply::error(id, code::METHOD_NOT_FOUND, format!("method not found: {method}"), None, 200),
        }
    }

    // -----------------------------------------------------------------------------------------

    /// `tools/call`. Protocol errors (an unknown tool, arguments that don't match the tool's
    /// schema) are JSON-RPC errors; a tool that runs and fails returns `isError: true`, so the
    /// model sees why.
    fn call_tool(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params.get("name").and_then(Value::as_str).ok_or((code::INVALID_PARAMS, "params.name must be a string".to_string()))?;
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err((code::INVALID_PARAMS, "params.arguments must be an object".into())),
        };
        tools::validate(name, &args).map_err(|e| (code::INVALID_PARAMS, e))?;
        Ok(match self.run_tool(name, args) {
            Ok(v) => {
                let structured = if v.is_object() { v.clone() } else { json!({ "result": v }) };
                json!({
                    // Structured results, with the same JSON as text for clients that read only text.
                    "content": [{ "type": "text", "text": serde_json::to_string(&v).unwrap_or_default() }],
                    "structuredContent": structured,
                    "isError": false,
                })
            }
            Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
        })
    }

    /// Run one tool by name, with arguments already checked against its schema. Public so
    /// other front ends (and tests) can share it.
    pub fn run_tool(&mut self, name: &str, args: Map<String, Value>) -> Result<Value, String> {
        let studio = &self.studio;
        let f64_arg = |k: &str| args.get(k).and_then(Value::as_f64);
        let id_arg = |k: &str| args.get(k).and_then(Value::as_u64).map(|v| v as u32);
        match name {
            "get_session" => Ok(studio.describe()),
            "get_transport" => Ok(studio.transport_state()),
            "get_activity" => {
                let n = args.get("limit").and_then(Value::as_u64).unwrap_or(30).min(200) as usize;
                Ok(json!({ "entries": studio.log(n) }))
            }
            "get_view" => Ok(serde_json::to_value(studio.view()).unwrap()),
            "analyze" => {
                let target = id_arg("track").map_or(Target::Master, Target::Track);
                let a = studio.analyze(target, f64_arg("start"), f64_arg("end"))?;
                Ok(serde_json::to_value(a).unwrap())
            }
            "render" => {
                let path = args.get("path").and_then(Value::as_str).ok_or("path is required")?;
                if !Path::new(path).is_absolute() {
                    return Err("path must be absolute".into());
                }
                let depth = match args.get("bit_depth").and_then(Value::as_str) {
                    Some(d) => BitDepth::parse(d).ok_or("bit_depth must be 16, 24 or 32f")?,
                    None => BitDepth::Pcm24,
                };
                let target = id_arg("track").map_or(Target::Master, Target::Track);
                studio.render_to_file(target, Path::new(path), f64_arg("start"), f64_arg("end"), depth, self.origin())
            }
            "set_view" => {
                let session = studio.session();
                let region = id_arg("select_region");
                let track = id_arg("select_track");
                if let Some(r) = region.filter(|r| session.region(*r).is_none()) {
                    return Err(format!("no region {r}"));
                }
                if let Some(t) = track.filter(|t| session.track(*t).is_none()) {
                    return Err(format!("no track {t}"));
                }
                let clear = args.get("clear_selection").and_then(Value::as_bool).unwrap_or(false);
                let zoom = f64_arg("zoom").map(|z| (z as f32).clamp(2.0, 2000.0));
                let scroll = f64_arg("scroll").map(|v| v.max(0.0));
                let fit = args.get("fit").and_then(Value::as_bool).unwrap_or(false);
                let mixer = args.get("show_mixer").and_then(Value::as_bool);
                let inspector = args.get("show_inspector").and_then(Value::as_bool);
                let v = studio.request_view(
                    |v| {
                        if clear {
                            v.selected_region = None;
                            v.selected_track = None;
                        }
                        if region.is_some() {
                            v.selected_region = region;
                            v.selected_track = None;
                        }
                        if track.is_some() {
                            v.selected_track = track;
                            v.selected_region = None;
                        }
                        if zoom.is_some() {
                            v.zoom = zoom;
                        }
                        if let Some(s) = scroll {
                            v.scroll = s;
                        }
                        if let Some(m) = mixer {
                            v.show_mixer = m;
                        }
                        if let Some(i) = inspector {
                            v.show_inspector = i;
                        }
                        v.fit = fit;
                    },
                    self.origin(),
                );
                Ok(serde_json::to_value(v).unwrap())
            }
            _ if Command::NAMES.contains(&name) => {
                let mut obj = args;
                obj.insert("op".into(), Value::String(name.into()));
                let cmd: Command = serde_json::from_value(Value::Object(obj)).map_err(|e| format!("bad arguments: {e}"))?;
                studio.apply(cmd, self.origin())
            }
            _ => Err(format!("Unknown tool: {name}")),
        }
    }
}

/// Parse and handle one message body. Batches (JSON arrays) are refused: since revision
/// 2025-06-18 each message travels alone.
pub fn handle_body(conn: &mut Connection, body: &str) -> Reply {
    match serde_json::from_str::<Value>(body) {
        Err(e) => Reply::error(Value::Null, code::PARSE_ERROR, format!("parse error: {e}"), None, 400),
        Ok(Value::Array(_)) => Reply::error(Value::Null, code::INVALID_REQUEST, "JSON-RPC batches are not supported", None, 400),
        Ok(msg) => conn.handle(&msg),
    }
}

/// Serve MCP over stdio until stdin closes, then return. stdout carries only protocol
/// messages, one per line; logs go to stderr.
pub fn serve_stdio(studio: Arc<Studio>) -> std::io::Result<()> {
    let mut conn = Connection::new(studio);
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_body(&mut conn, &line).body {
            // serde_json escapes newlines inside strings, so each message stays on one line.
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
