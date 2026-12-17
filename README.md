# Ostinato

An open-source digital audio workstation written in Rust, with a native GPU-rendered UI built on
[Rune](https://github.com/anomalyco/rune).

![Ostinato playing a nine-stem session](docs/screenshot.png)

Ostinato is early. Today it arranges and mixes audio: import stems, move, split, repeat,
normalize and fade regions, set gain, pan, mute and solo, play through your audio device, and
export a WAV with a loudness report. Right-click regions, tracks, empty lanes, the ruler and the
master strip for their menus.

It is also built for agents: the app runs an [MCP](https://modelcontextprotocol.io) server, and
anything you can do in the window, an agent can do through it, live, in the same undo history.

## Why

Ostinato is a project for fun. I'm using it to teach myself music production by building the
tools, and to play with [Rune](https://github.com/anomalyco/rune) from
[Anomaly](https://github.com/anomalyco), because I really like their tools. Don't expect a
replacement for a commercial DAW.

**Platforms:** I build and test it on macOS (Apple silicon). Rune and the audio stack are
cross-platform, so Linux and Windows should work in theory, but I don't test them and can't
promise they do.

## Run it

```sh
cargo run --release -p ostinato -- path/to/stems/        # a folder: one track per audio file
cargo run --release -p ostinato -- song.ostinato         # a saved session
cargo run --release -p ostinato                          # empty; drop files on the timeline
```

Reads WAV, AIFF, FLAC, MP3, Ogg Vorbis, Opus and M4A/AAC, using Rune's pure-Rust decoder.

Shortcuts follow Logic Pro's defaults, since this is a Mac app first.

| Key | Action |
| --- | --- |
| Space | Play / stop |
| Return | Go to beginning |
| End | Go to end |
| , | Back one bar |
| . | Forward one bar |
| C | Cycle (loop) on / off |
| ⌘U | Cycle the selected region |
| ⌥, | Previous marker |
| ⌥. | Next marker |
| ⌥' | Create marker at playhead |
| ← | Select previous region |
| → | Select next region |
| ↑ | Select previous track |
| ↓ | Select next track |
| ⌥← | Nudge region left a beat (⇧ a bar) |
| ⌥→ | Nudge region right a beat (⇧ a bar) |
| ⌘T | Split region at playhead |
| ⌘R | Repeat region |
| ⌃N | Normalize region |
| ⌫ | Delete region |
| ⌘X | Cut region |
| ⌘C | Copy region |
| ⌘V | Paste at playhead |
| Esc | Deselect |
| M | Mute track |
| S | Solo track |
| ⌥⌘N | New track |
| ⌘D | Duplicate track |
| ⌘⌫ | Delete track |
| ⇧⌘I | Import audio file |
| ⌘→ | Zoom in |
| ⌘← | Zoom out |
| Z | Zoom to fit selection or all |
| X | Show / hide mixer |
| I | Show / hide inspector |
| ⌘Z | Undo |
| ⇧⌘Z | Redo |
| ⌘N | New session |
| ⌘O | Open session |
| ⌘S | Save |
| ⇧⌘S | Save as |
| ⌘B | Bounce (export mix) |
| ⌘-scroll, ⌘+ ⌘− | Zoom |
| ⇧-scroll or a horizontal swipe | Scroll the timeline |

Drag regions to move them in time (snapping to beats) or to another track. Drag faders, pan
sliders and the ruler. One drag is one undo step.

## How it's built

```
crates/
  ostinato-core     session model, command bus, mixer, loudness analysis, WAV export
  ostinato-engine   realtime playback on the system audio device (cpal)
  ostinato-mcp      MCP server: the command bus as tools, over stdio and HTTP
  ostinato          the Rune app
```

**One command bus.** Every change to a session is a `Command`, a serde value such as
`{"op": "update_track", "track": 3, "gain_db": -4.5}`. It is applied through
`Studio::apply(command, origin)`. The UI owns no session data. It reads the studio's latest
snapshot and sends commands like any other client would, so scripts, tests and the MCP server
all use the UI's own API. Each command is checked
(unknown fields are rejected) and undoable, and it is recorded in the activity log with who
sent it.

**One mixer.** `mix::render_block` is a pure function from a frozen `MixSnapshot` to a block of
audio. Both the realtime engine and offline export call it, so the exported file matches what
you heard. The audio callback takes the newest snapshot with `try_lock`, never waits, and
mixes into preallocated buffers.

**Measured, not guessed.** Exports and `Studio::analyze` report sample peak, RMS, clipped
samples and integrated loudness (ITU-R BS.1770-4 with gating).

## Agents (MCP)

The app serves MCP on `http://127.0.0.1:7768/mcp` while it runs (`OSTINATO_MCP_PORT` changes the
port), so an agent drives the open window: its edits appear as it makes them, in the activity
log under its client name, and ⌘Z undoes them. For Claude Code:

```sh
claude mcp add --transport http ostinato http://127.0.0.1:7768/mcp
```

Or run Ostinato headless for an agent, over stdio, with no window and no sound unless you ask:

```sh
cargo build --release -p ostinato-mcp
claude mcp add ostinato -- /path/to/ostinato/target/release/ostinato-mcp path/to/stems/
#   options: --http [PORT]  serve HTTP instead · --audio  play through the sound device
```

There are 33 tools. Every edit command is a tool with the same name and arguments
(`import_audio`, `update_track`, `split_region`, `add_region`, `normalize_region`,
`set_loop`, `undo`, `play`, `seek`…). There are also tools to read the session, transport,
meters and activity log, `analyze` (peak, RMS, LUFS), `render` (export a WAV), and
`get_view`/`set_view` (selection, zoom, scroll, mixer and inspector, as in the window). A test
fails if a command has no tool.

The server follows MCP revision 2026-07-28 (stateless: `server/discover`, `_meta` on every
request, caching hints) and also serves 2025-era clients that `initialize` (2025-11-25 back to
2024-11-05, in sessions over HTTP). Arguments are checked against each tool's schema. Calls that
don't fit the schema are JSON-RPC errors, and tools that run and fail return `isError` with the
reason. The HTTP server listens on 127.0.0.1 only and refuses requests from web pages (an
`Origin` that isn't localhost). It has no authentication, so any program on your Mac can drive
it while the app is open.

## Develop

```sh
cargo test                       # core, engine (uses your audio device if present) and UI
cargo run -p ostinato -- stems/ --snap shot.png --settle --scene playing   # headless render
cargo run --release -p ostinato-core --example render -- stems/ mix.wav     # headless mixdown
```

Rune's headless tooling (`--snap`, `--tree`, `--script`) works on debug builds. The UI tests in
`crates/ostinato/src/tests.rs` click, drag and type against the real layout without opening a
window.

Rune is pinned to one `dev` revision in the workspace `Cargo.toml`, and `.cargo/config.toml`
fetches git dependencies with the git CLI.

## Roadmap

- Lighter memory: decoded audio is kept as 32-bit float (about 23 MB per stereo minute)
- Plugins (CLAP), per-track inserts and sends, automation
- Recording, MIDI, tempo maps
- Windowed-sinc sample-rate conversion (imports and device rates use linear interpolation today)

## License

MIT
