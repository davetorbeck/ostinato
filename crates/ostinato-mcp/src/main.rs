//! `ostinato-mcp`: a headless Ostinato for agents, over stdio (the default) or HTTP.
//!
//! ```text
//! ostinato-mcp [--http [PORT]] [--audio] [--rate HZ] [SESSION.ostinato | AUDIO... | FOLDER]
//! ```
//!
//! To drive the open window instead, point the client at the app's own server,
//! `http://127.0.0.1:7768/mcp`, which the app starts on launch.

use std::path::PathBuf;
use std::sync::Arc;

use ostinato_core::{Command, Origin, Studio};

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let mut http: Option<u16> = None;
    let mut audio = false;
    let mut rate = 48_000;
    let mut inputs = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--http" => {
                let port = args.peek().and_then(|p| p.parse().ok());
                if port.is_some() {
                    args.next();
                }
                http = Some(port.unwrap_or_else(ostinato_mcp::http::port_from_env));
            }
            "--audio" => audio = true,
            "--rate" => rate = args.next().and_then(|r| r.parse().ok()).unwrap_or(rate),
            "-h" | "--help" => {
                eprintln!("usage: ostinato-mcp [--http [PORT]] [--audio] [--rate HZ] [SESSION.ostinato | AUDIO... | FOLDER]");
                return;
            }
            _ => inputs.push(PathBuf::from(a)),
        }
    }

    let studio: Arc<Studio> = Studio::new(rate);
    for path in expand(&inputs) {
        let p = path.to_string_lossy().to_string();
        let cmd = if path.extension().is_some_and(|e| e == "ostinato") {
            Command::Open { path: p }
        } else {
            Command::ImportAudio { path: p, track: None, at: None, name: None }
        };
        if let Err(e) = studio.apply(cmd, Origin::System) {
            eprintln!("ostinato-mcp: {}: {e}", path.display());
        }
    }
    // Playback needs a sound device; off by default, so a server for analysis and export
    // makes no noise.
    let _engine = audio.then(|| ostinato_engine::Engine::start(studio.clone()));

    match http {
        Some(port) => match ostinato_mcp::http::serve(studio, port) {
            Ok(addr) => {
                eprintln!("ostinato-mcp: listening on http://{addr}/mcp");
                loop {
                    std::thread::park();
                }
            }
            Err(e) => {
                eprintln!("ostinato-mcp: can't listen on port {port}: {e}");
                std::process::exit(1);
            }
        },
        None => {
            if let Err(e) = ostinato_mcp::serve_stdio(studio) {
                eprintln!("ostinato-mcp: {e}");
                std::process::exit(1);
            }
        }
    }
}

/// Folders become the audio files in them, sorted by name.
fn expand(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(p)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|f| f.is_file() && ostinato_core::source::is_audio(f))
                .collect();
            files.sort();
            out.extend(files);
        } else {
            out.push(p.clone());
        }
    }
    out
}
