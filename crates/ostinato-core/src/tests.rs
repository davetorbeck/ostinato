use std::path::PathBuf;

use serde_json::json;

use crate::analysis::analyze;
use crate::wav::{BitDepth, write_stereo};
use crate::{Command, Origin, Studio, Target};

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ostinato-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn sine(path: &PathBuf, hz: f32, amp: f32, secs: f32, rate: u32) {
    let n = (secs * rate as f32) as usize;
    let s: Vec<f32> = (0..n).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin()).collect();
    write_stereo(path, &s, &s, rate, BitDepth::Float32).unwrap();
}

fn cmd(v: serde_json::Value) -> Command {
    serde_json::from_value(v).unwrap()
}

#[test]
fn a_full_scale_style_sine_measures_where_bs1770_says() {
    let rate = 48_000;
    let n = rate as usize * 5;
    let s: Vec<f32> = (0..n).map(|i| 0.1 * (std::f32::consts::TAU * 1000.0 * i as f32 / rate as f32).sin()).collect();
    let a = analyze(&s, &s, rate);
    let lufs = a.integrated_lufs.unwrap();
    assert!((lufs - -20.0).abs() < 0.3, "1 kHz at -20 dBFS peak reads about -20 LUFS, got {lufs}");
    assert!((a.peak_dbfs - -20.0).abs() < 0.05);
}

#[test]
fn import_mix_split_undo_and_render() {
    let studio = Studio::new(48_000);
    let wav = tmp("tone.wav");
    sine(&wav, 440.0, 0.5, 2.0, 44_100); // resampled on import
    let r = studio.apply(cmd(json!({"op": "import_audio", "path": wav, "at": 1.0})), Origin::Ui).unwrap();
    let (track, region) = (r["track"].as_u64().unwrap() as u32, r["region"].as_u64().unwrap() as u32);
    assert!((r["seconds"].as_f64().unwrap() - 2.0).abs() < 0.01);
    assert!((studio.session().to_seconds(studio.session().length()) - 3.0).abs() < 0.01);

    // Silence before the region starts, the tone after.
    let before = studio.analyze(Target::Master, Some(0.0), Some(0.9)).unwrap();
    assert!(before.peak_dbfs < -100.0);
    let during = studio.analyze(Target::Master, Some(1.0), Some(3.0)).unwrap();
    assert!((during.peak_dbfs - -6.02).abs() < 0.2, "{during:?}");

    // -6 dB on the track halves the level.
    studio.apply(Command::UpdateTrack { track, name: None, gain_db: Some(-6.0), pan: None, mute: None, solo: None }, Origin::Ui).unwrap();
    let quieter = studio.analyze(Target::Master, Some(1.0), Some(3.0)).unwrap();
    assert!((quieter.peak_dbfs - -12.02).abs() < 0.2, "{quieter:?}");

    // Split, then undo twice back to the original.
    let split = studio.apply(cmd(json!({"op": "split_region", "region": region, "at": 2.0})), Origin::Ui).unwrap();
    assert_eq!(studio.session().tracks[0].regions.len(), 2);
    assert!(split["right"].is_number());
    studio.apply(Command::Undo, Origin::Ui).unwrap();
    studio.apply(Command::Undo, Origin::Ui).unwrap();
    assert_eq!(studio.session().tracks[0].regions.len(), 1);
    assert_eq!(studio.session().tracks[0].gain_db, 0.0);
    studio.apply(Command::Redo, Origin::Ui).unwrap();
    assert_eq!(studio.session().tracks[0].gain_db, -6.0);

    // A rejected edit changes nothing and is logged as failed.
    let rev = studio.session();
    assert!(studio.apply(cmd(json!({"op": "update_track", "track": track, "pan": 3.0})), Origin::Ui).is_err());
    assert_eq!(studio.session(), rev);
    assert!(!studio.log(1)[0].ok);

    // Mute silences it; solo on another track silences it too.
    let out = tmp("mix.wav");
    let r = studio.render_to_file(Target::Master, &out, None, None, BitDepth::Pcm24, Origin::Ui).unwrap();
    assert!(out.exists());
    assert!(r["analysis"]["peak_dbfs"].as_f64().unwrap() < -11.0);
    studio.apply(cmd(json!({"op": "add_track", "name": "Empty"})), Origin::Ui).unwrap();
    let empty = studio.session().tracks[1].id;
    studio.apply(cmd(json!({"op": "update_track", "track": empty, "solo": true})), Origin::Ui).unwrap();
    assert!(studio.analyze(Target::Master, Some(1.0), Some(3.0)).unwrap().peak_dbfs < -100.0);
    // A single-track render ignores solo and mute elsewhere.
    assert!(studio.analyze(Target::Track(track), Some(1.0), Some(3.0)).unwrap().peak_dbfs > -13.0);
}

#[test]
fn sessions_round_trip_through_a_file() {
    let studio = Studio::new(48_000);
    let wav = tmp("rt.wav");
    sine(&wav, 220.0, 0.25, 1.0, 48_000);
    studio.apply(cmd(json!({"op": "import_audio", "path": wav, "name": "Bass"})), Origin::Ui).unwrap();
    studio.apply(cmd(json!({"op": "add_marker", "name": "Drop", "at": 0.5})), Origin::Ui).unwrap();
    let file = tmp("song.ostinato");
    studio.apply(cmd(json!({"op": "save", "path": file})), Origin::Ui).unwrap();

    let other = Studio::new(44_100);
    other.apply(cmd(json!({"op": "open", "path": file})), Origin::Ui).unwrap();
    assert_eq!(other.session(), studio.session());
    assert!(other.audio(other.session().sources[0].id).is_some());
}

#[test]
fn unknown_fields_are_rejected_so_agents_learn_the_schema() {
    let bad: Result<Command, _> = serde_json::from_value(json!({"op": "add_track", "name": "x", "volume": 3}));
    assert!(bad.is_err());
}

#[test]
fn duplicate_normalize_and_reorder() {
    let studio = Studio::new(48_000);
    let wav = tmp("dup.wav");
    sine(&wav, 330.0, 0.25, 1.0, 48_000);
    let r = studio.apply(cmd(json!({"op": "import_audio", "path": wav})), Origin::Ui).unwrap();
    let (track, region) = (r["track"].as_u64().unwrap() as u32, r["region"].as_u64().unwrap() as u32);

    let d = studio.apply(cmd(json!({"op": "duplicate_region", "region": region})), Origin::Ui).unwrap();
    assert!((d["start"].as_f64().unwrap() - 1.0).abs() < 1e-6, "placed right after the original");
    assert!((studio.session().to_seconds(studio.session().length()) - 2.0).abs() < 1e-3);

    let n = studio.apply(cmd(json!({"op": "normalize_region", "region": region})), Origin::Ui).unwrap();
    assert!((n["gain_db"].as_f64().unwrap() - 11.04).abs() < 0.05, "0.25 peak is -12.04 dBFS, so +11.04 dB to -1");
    let peak = studio.analyze(Target::Master, Some(0.0), Some(1.0)).unwrap().peak_dbfs;
    assert!((peak - -1.0).abs() < 0.05, "{peak}");

    let t2 = studio.apply(cmd(json!({"op": "duplicate_track", "track": track})), Origin::Ui).unwrap()["track"].as_u64().unwrap() as u32;
    let s = studio.session();
    assert_eq!(s.tracks[1].id, t2);
    assert_eq!(s.tracks[1].regions.len(), 2);
    assert!(s.tracks[1].regions.iter().all(|r| r.id != region), "copies get new ids");
    studio.apply(cmd(json!({"op": "move_track", "track": t2, "index": 0})), Origin::Ui).unwrap();
    assert_eq!(studio.session().tracks[0].id, t2);
}

#[test]
fn add_region_places_part_of_a_loaded_source() {
    let studio = Studio::new(48_000);
    let wav = tmp("add.wav");
    sine(&wav, 220.0, 0.5, 2.0, 48_000);
    let r = studio.apply(cmd(json!({"op": "import_audio", "path": wav})), Origin::Ui).unwrap();
    let track = r["track"].as_u64().unwrap();
    let source = studio.session().sources[0].id;
    let a = studio.apply(cmd(json!({"op": "add_region", "track": track, "source": source, "at": 5.0, "offset": 0.5, "length": 9.0})), Origin::Ui).unwrap();
    let s = studio.session();
    let added = s.region(a["region"].as_u64().unwrap() as u32).unwrap();
    assert_eq!((added.start, added.offset, added.length), (240_000, 24_000, 72_000), "length is cut to what the source has");
    assert!(studio.apply(cmd(json!({"op": "add_region", "track": track, "source": source, "at": 0.0, "offset": 3.0})), Origin::Ui).is_err());
    assert!(studio.apply(cmd(json!({"op": "add_region", "track": track, "source": 999, "at": 0.0})), Origin::Ui).is_err());
}
