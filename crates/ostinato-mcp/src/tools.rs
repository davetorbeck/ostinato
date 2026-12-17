//! The tool catalogue. Edit tools are named after commands and take the command's fields as
//! arguments, so a tool call is a [`Command`](ostinato_core::Command) with `op` set to the
//! tool's name. Times are in seconds, gains in dB, ids are the numbers `get_session` returns.

use serde_json::{Value, json};

fn num(desc: &str) -> Value {
    json!({ "type": "number", "description": desc })
}
fn int(desc: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "description": desc })
}
fn string(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}
fn boolean(desc: &str) -> Value {
    json!({ "type": "boolean", "description": desc })
}

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    properties: Value,
    required: &'static [&'static str],
    read_only: bool,
    destructive: bool,
    idempotent: bool,
}

fn catalogue() -> Vec<Tool> {
    let t = |name, title, description, properties: Value, required: &'static [&'static str]| Tool {
        name,
        title,
        description,
        properties,
        required,
        read_only: false,
        destructive: false,
        idempotent: false,
    };
    let read = |mut tool: Tool| {
        tool.read_only = true;
        tool
    };
    let destructive = |mut tool: Tool| {
        tool.destructive = true;
        tool
    };
    // Calling it again with the same arguments changes nothing more.
    let idem = |mut tool: Tool| {
        tool.idempotent = true;
        tool
    };
    let track = || int("Track id, from get_session.");
    let region = || int("Region id, from get_session.");
    vec![
        // Reading
        read(t("get_session", "Get session",
            "The whole session: tracks (gain, pan, mute, solo) with their regions (start, end, offset, length, gain, fades, in seconds), markers, loop, tempo, sources, undo state and transport. Call this first; ids come from here.",
            json!({}), &[])),
        read(t("get_transport", "Get transport and meters",
            "Whether it is playing, the playhead position in seconds, whether an audio device is running, and live peak meters per track and for the master (dBFS).",
            json!({}), &[])),
        read(t("get_activity", "Get activity log",
            "Recent changes, oldest first, with who made each (the person in the window, an agent by client name, or the system) and whether it succeeded.",
            json!({ "limit": int("How many entries, newest last. Default 30.") }), &[])),
        read(t("get_view", "Get window view",
            "What the window shows: the selected region or track, zoom (pixels per second) and scroll (seconds at the left edge).",
            json!({}), &[])),
        read(t("analyze", "Analyze audio",
            "Render part of the mix in memory and measure it: sample peak (dBFS), RMS (dBFS), integrated loudness (LUFS, ITU-R BS.1770-4) and clipped samples. Measures the master unless `track` is given (that track alone, through its fader and pan).",
            json!({ "track": track(), "start": num("Seconds. Default 0."), "end": num("Seconds. Default: the end of the song.") }), &[])),

        // Session files and export
        destructive(t("new_session", "New session",
            "Start an empty session, discarding the current one (save first if needed). Cannot be undone.",
            json!({ "name": string("Default \"Untitled\"."), "sample_rate": int("Hz, default the current rate.") }), &[])),
        destructive(t("open", "Open session",
            "Open a saved .ostinato session, replacing the current one. Cannot be undone.",
            json!({ "path": string("Absolute path to a .ostinato file.") }), &["path"])),
        idem(t("save", "Save session",
            "Save the session as a .ostinato file (JSON that references the audio files by path). Without `path`, saves where it was last saved.",
            json!({ "path": string("Absolute path ending in .ostinato.") }), &[])),
        idem(t("render", "Export audio",
            "Render the mix (or one track alone) to a WAV file and return its analysis, like the Export button.",
            json!({
                "path": string("Absolute path ending in .wav."),
                "track": track(),
                "start": num("Seconds. Default 0."),
                "end": num("Seconds. Default: the end of the song."),
                "bit_depth": { "type": "string", "enum": ["16", "24", "32f"], "description": "Default 24." },
            }), &["path"])),

        // Session settings
        idem(t("set_tempo", "Set tempo", "Tempo in BPM (20 to 999). Sets the bar grid and beat snapping.",
            json!({ "bpm": num("Beats per minute.") }), &["bpm"])),
        idem(t("set_master_gain", "Set master gain", "Master fader in dB (-120 to +24).",
            json!({ "gain_db": num("dB.") }), &["gain_db"])),

        // Tracks
        t("add_track", "Add track", "Add an empty track at the bottom.",
            json!({ "name": string("Track name."), "gain_db": num("Fader in dB, default 0."), "pan": num("-1 (left) to 1 (right), default 0.") }), &["name"]),
        idem(t("update_track", "Update track", "Change any of a track's name, fader, pan, mute or solo. Leave out what should stay.",
            json!({ "track": track(), "name": string("New name."), "gain_db": num("Fader in dB, -120 to +24."), "pan": num("-1 to 1."), "mute": boolean("Mute."), "solo": boolean("Solo.") }), &["track"])),
        destructive(t("remove_track", "Remove track", "Remove a track and its regions (undoable).",
            json!({ "track": track() }), &["track"])),
        t("duplicate_track", "Duplicate track", "Copy a track with its settings and regions, placed right below it.",
            json!({ "track": track() }), &["track"]),
        idem(t("move_track", "Move track", "Move a track to a position in the list; 0 is the top.",
            json!({ "track": track(), "index": int("New position.") }), &["track", "index"])),

        // Regions
        t("import_audio", "Import audio",
            "Decode an audio file (WAV, AIFF, FLAC, MP3, Ogg Vorbis, Opus, M4A/AAC) and place it on a track as a region. Without `track`, adds a new track named after the file.",
            json!({ "path": string("Absolute path to the audio file."), "track": track(), "at": num("Timeline position in seconds, default 0."), "name": string("Region (and new track) name.") }), &["path"]),
        idem(t("update_region", "Update region",
            "Move, trim, slip, rename, set gain or fades on a region, or move it to another track. Leave out what should stay. `offset` slips the audio inside the region; `length` trims its end.",
            json!({
                "region": region(),
                "name": string("New name."),
                "start": num("Timeline position, seconds."),
                "offset": num("Where in the audio file the region starts, seconds."),
                "length": num("Seconds."),
                "gain_db": num("Region gain in dB, -120 to +24."),
                "fade_in": num("Seconds."),
                "fade_out": num("Seconds."),
                "track": int("Move to this track id."),
            }), &["region"])),
        t("split_region", "Split region", "Cut a region in two at a timeline position inside it.",
            json!({ "region": region(), "at": num("Seconds on the timeline.") }), &["region", "at"]),
        t("duplicate_region", "Duplicate region", "Copy a region onto its track, right after it (or at `at`).",
            json!({ "region": region(), "at": num("Seconds, default the region's end.") }), &["region"]),
        t("add_region", "Add region",
            "Place a region of an audio source that is already loaded (get_session lists `sources`) on a track, as paste does. Use it to reuse audio without importing it again.",
            json!({
                "track": track(),
                "source": int("Source id, from get_session's sources."),
                "at": num("Timeline position, seconds."),
                "offset": num("Where in the source to start, seconds. Default 0."),
                "length": num("Seconds. Default: to the end of the source."),
                "name": string("Region name. Default the source's."),
                "gain_db": num("Region gain in dB, -120 to +24."),
                "fade_in": num("Seconds."),
                "fade_out": num("Seconds."),
            }), &["track", "source", "at"]),
        idem(t("normalize_region", "Normalize region", "Set a region's gain so its loudest sample reaches `peak_db`.",
            json!({ "region": region(), "peak_db": num("Target peak in dBFS, default -1.") }), &["region"])),
        destructive(t("remove_region", "Remove region", "Delete a region (undoable).",
            json!({ "region": region() }), &["region"])),

        // Markers and loop
        t("add_marker", "Add marker", "Add a named marker on the ruler.",
            json!({ "name": string("Marker name."), "at": num("Seconds.") }), &["name", "at"]),
        destructive(t("remove_marker", "Remove marker", "Remove a marker.",
            json!({ "marker": int("Marker id, from get_session.") }), &["marker"])),
        idem(t("set_loop", "Set loop", "Loop playback over [start, end). Leave both out to turn looping off.",
            json!({ "start": num("Seconds."), "end": num("Seconds, after start.") }), &[])),

        // History
        t("undo", "Undo", "Undo the last edit, whoever made it.", json!({}), &[]),
        t("redo", "Redo", "Redo the last undone edit.", json!({}), &[]),

        // Transport
        idem(t("play", "Play", "Start playback from the playhead (needs an audio device).", json!({}), &[])),
        idem(t("stop", "Stop", "Stop playback; the playhead stays where it is.", json!({}), &[])),
        t("toggle_play", "Play/pause", "Play if stopped, stop if playing, like the Space key.", json!({}), &[]),
        idem(t("seek", "Move playhead", "Move the playhead.", json!({ "at": num("Seconds.") }), &["at"])),

        // The window
        idem(t("set_view", "Set window view",
            "Change what the window shows, as clicking, scrolling and the View keys would: select a region or track (selecting one clears the other), clear the selection, zoom, scroll, fit the whole song, show or hide the mixer and the inspector.",
            json!({
                "select_region": region(),
                "select_track": track(),
                "clear_selection": boolean("Select nothing."),
                "zoom": num("Pixels per second, 2 to 2000."),
                "scroll": num("Seconds at the left edge."),
                "fit": boolean("Zoom to fit the whole song."),
                "show_mixer": boolean("Show or hide the mixer (X in the window)."),
                "show_inspector": boolean("Show or hide the inspector and activity panel (I in the window)."),
            }), &[])),
    ]
}

/// The `tools/list` payload.
pub fn list() -> Vec<Value> {
    catalogue()
        .into_iter()
        .map(|t| {
            let mut schema = json!({ "type": "object", "additionalProperties": false });
            if t.properties.as_object().is_some_and(|p| !p.is_empty()) {
                schema["properties"] = t.properties;
            }
            if !t.required.is_empty() {
                schema["required"] = json!(t.required);
            }
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": schema,
                // Hints, spelled out: the spec's defaults assume a tool is destructive and
                // reaches outside the program.
                "annotations": {
                    "readOnlyHint": t.read_only,
                    "destructiveHint": t.destructive,
                    "idempotentHint": t.read_only || t.idempotent,
                    "openWorldHint": false,
                },
            })
        })
        .collect()
}

/// Check a call's arguments against the tool's input schema: known tool, no unknown
/// arguments, required ones present, each of the right JSON type (and enum value).
pub fn validate(name: &str, args: &serde_json::Map<String, Value>) -> Result<(), String> {
    let tool = catalogue().into_iter().find(|t| t.name == name).ok_or_else(|| format!("Unknown tool: {name}"))?;
    let props = tool.properties.as_object().cloned().unwrap_or_default();
    for (k, v) in args {
        let Some(p) = props.get(k) else {
            let known: Vec<&str> = props.keys().map(String::as_str).collect();
            return Err(format!("{name}: unknown argument `{k}` (expected one of: {})", if known.is_empty() { "none".into() } else { known.join(", ") }));
        };
        let ok = match p["type"].as_str() {
            Some("number") => v.is_number(),
            Some("integer") => v.is_u64(),
            Some("string") => v.is_string(),
            Some("boolean") => v.is_boolean(),
            _ => true,
        };
        if !ok {
            return Err(format!("{name}: `{k}` must be {}", match p["type"].as_str() { Some("integer") => "a non-negative integer", Some("number") => "a number", Some("string") => "a string", _ => "a boolean" }));
        }
        if let Some(choices) = p["enum"].as_array() {
            if !choices.contains(v) {
                return Err(format!("{name}: `{k}` must be one of {}", Value::Array(choices.clone())));
            }
        }
    }
    for r in tool.required {
        if !args.contains_key(*r) {
            return Err(format!("{name}: missing required argument `{r}`"));
        }
    }
    Ok(())
}

pub fn names() -> Vec<&'static str> {
    catalogue().into_iter().map(|t| t.name).collect()
}
