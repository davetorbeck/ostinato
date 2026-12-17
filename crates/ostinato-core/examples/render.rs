//! Headless mixdown: `cargo run --release -p ostinato-core --example render -- STEMS_DIR OUT.wav`
//! imports every audio file in a folder (one track each) and renders the mix with a report.

use std::path::Path;

use ostinato_core::wav::BitDepth;
use ostinato_core::{Command, Origin, Studio, Target};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, out] = args.as_slice() else {
        eprintln!("usage: render STEMS_DIR OUT.wav");
        std::process::exit(2);
    };
    let studio = Studio::new(48_000);
    let mut files: Vec<_> = std::fs::read_dir(dir).expect("folder").flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        let cmd = Command::ImportAudio { path: f.to_string_lossy().into(), track: None, at: None, name: None };
        match studio.apply(cmd, Origin::System) {
            Ok(v) => println!("{:<28} {:>7.2} s", f.file_name().unwrap().to_string_lossy(), v["seconds"].as_f64().unwrap()),
            Err(e) => eprintln!("skip: {e}"),
        }
    }
    let t = std::time::Instant::now();
    let report = studio
        .render_to_file(Target::Master, Path::new(out), None, None, BitDepth::Pcm24, Origin::System)
        .expect("render");
    println!("rendered in {:.2} s", t.elapsed().as_secs_f64());
    println!("{}", serde_json::to_string_pretty(&report["analysis"]).unwrap());
}
