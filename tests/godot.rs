//! Against a real Godot. Set GODOT to its executable, then: cargo test --test godot -- --ignored
use editor::{lsp::*, runlog::*};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn godot() -> PathBuf {
    std::env::var("GODOT").expect("set GODOT").into()
}
fn copy(name: &str) -> PathBuf {
    let to = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    _ = std::fs::remove_dir_all(&to);
    for d in ["scenes", "scripts"] {
        std::fs::create_dir_all(to.join(d)).unwrap();
        for e in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("sample").join(d)).unwrap().flatten() {
            std::fs::copy(e.path(), to.join(d).join(e.file_name())).unwrap();
        }
    }
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("sample/project.godot"), to.join("project.godot")).unwrap();
    to
}

#[test]
#[ignore = "needs Godot"]
fn game_output_reaches_the_log() {
    let dir = copy("run");
    // First import, so class names are known.
    std::process::Command::new(godot()).args(["--headless", "--import", "--path"]).arg(&dir).output().unwrap();
    let run = Run::start(godot(), dir, vec!["--headless".into(), "--quit-after".into(), "20".into()], || ());
    let mut log = Log::default();
    loop {
        match run.rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            Msg::Done(_) => break,
            m => log.push(m),
        }
    }
    let has = |l: Level, t: &str, line: usize| log.entries.iter().any(|e| e.level == l && e.text == t && (line == 0 || e.source == Some(("res://scripts/main.gd".into(), line - 1))));
    assert!(has(Level::Info, "Health is now 90", 0), "{:#?}", log.entries);
    assert!(has(Level::Warn, "This is a sample warning", 6), "{:#?}", log.entries);
    assert!(has(Level::Error, "This is a sample error", 9), "{:#?}", log.entries);
}

#[test]
#[ignore = "needs Godot"]
fn stop_closes_the_game() {
    let run = Run::start(godot(), copy("stop"), vec!["--headless".into()], || ());
    run.rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let t = Instant::now();
    run.stop();
    while !matches!(run.rx.recv_timeout(Duration::from_secs(5)).unwrap(), Msg::Done(_)) {}
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
#[ignore = "needs Godot"]
fn language_server_answers() {
    let dir = copy("lsp");
    let port = 6117;
    let mut child = background_godot(&godot(), &dir, port).unwrap();
    let l = Lsp::start(dir.clone(), port, || ());
    let f = dir.join("scripts").join("main.gd");
    let text = "extends Node2D\n\nfunc _ready() -> void:\n\tvar broken: int = \"no\"\n\tadd_ch\n";
    l.tx.send(Cmd::Sync(f.clone(), text.into())).unwrap();
    let (mut up, mut diags, mut items) = (false, vec![], vec![]);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(45) && (diags.is_empty() || items.is_empty()) {
        match l.rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Event::Up) => {
                up = true;
                l.tx.send(Cmd::Complete { id: 7, path: f.clone(), line: 4, col: 7 }).unwrap();
            }
            Ok(Event::Diags(p, d)) if p == f => diags = d,
            Ok(Event::Completion(7, i)) => items = i,
            Ok(Event::WrongProject(p)) => panic!("wrong project {p}"),
            _ => {}
        }
    }
    _ = child.kill();
    _ = child.wait();
    assert!(up, "never connected");
    assert!(diags.iter().any(|d| d.error && d.line == 3), "{diags:?}");
    assert!(items.iter().any(|i| i.label == "add_child"), "{} items", items.len());
}
