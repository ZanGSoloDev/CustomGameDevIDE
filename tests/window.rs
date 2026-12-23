//! Drives the real window without a screen: types, clicks and takes pictures.
use editor::app::{App, Settings};
use editor::runlog::{Level, Log, Msg, parse};
use eframe::egui::{Event, Key, Modifiers, vec2};
use egui_kittest::Harness;
use std::path::{Path, PathBuf};

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.path().is_dir() { copy(&e.path(), &t) } else { std::fs::copy(e.path(), t).map(|_| ()).unwrap() }
    }
}

struct Win(Harness<'static, Option<App>>, PathBuf);

/// Works on a copy, so tests never touch the sample itself.
fn window(name: &str) -> Win {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    _ = std::fs::remove_dir_all(&dir);
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("sample"), &dir);
    let d = dir.clone();
    let mut h = Harness::builder().with_size(vec2(1280.0, 800.0)).wgpu().build_ui_state(
        move |ui, a: &mut Option<App>| a.get_or_insert_with(|| App::new(ui.ctx(), Some(d.clone()), Settings::default(), false)).show(ui),
        None,
    );
    h.run_steps(3);
    Win(h, dir)
}

impl Win {
    fn app(&mut self) -> &mut App {
        self.0.state_mut().as_mut().unwrap()
    }
    fn open(&mut self, file: &str, line: usize) {
        let p = self.app().project.path(file);
        self.app().open(&p, Some(line));
        self.0.run_steps(3);
    }
    fn typed(&mut self, s: &str) {
        for c in s.chars() {
            self.0.event(Event::Text(c.to_string()));
            self.0.run_steps(2);
        }
    }
    fn key(&mut self, m: Modifiers, k: Key) {
        self.0.key_press_modifiers(m, k);
        self.0.run_steps(3);
    }
    fn text(&mut self) -> String {
        let a = self.app();
        a.tabs[a.active].text.clone()
    }
    fn picture(&mut self, name: &str) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/pictures");
        std::fs::create_dir_all(&dir).unwrap();
        self.0.render().unwrap().save(dir.join(name)).unwrap();
    }
}

#[test]
fn type_accept_undo_and_save() {
    let mut w = window("type");
    w.open("res://scripts/main.gd", 6);
    w.key(Modifiers::NONE, Key::End);
    w.key(Modifiers::NONE, Key::Enter);
    w.typed("$Pl");
    assert_eq!(w.app().suggestions()[0].label, "Player");
    w.key(Modifiers::NONE, Key::Enter);
    w.typed(".");
    w.picture("members.png");
    w.typed("tak");
    assert_eq!(w.app().suggestions()[0].label, "take_damage");
    w.key(Modifiers::NONE, Key::Tab);
    w.typed("3");
    assert!(w.text().contains("\t$Player.take_damage(10)\n\t$Player.take_damage(3)\n"), "{}", w.text());
    w.key(Modifiers::COMMAND, Key::S);
    let disk = std::fs::read_to_string(w.1.join("scripts/main.gd")).unwrap();
    assert!(disk.contains("take_damage(3)"));
    for _ in 0..12 {
        w.key(Modifiers::COMMAND, Key::Z);
    }
    assert!(!w.text().contains("take_damage(3)"), "undo works across accepted suggestions");
}

#[test]
fn rename_from_the_window() {
    let mut w = window("rename");
    w.open("res://scripts/player.gd", 17);
    let at = w.text().find("take_damage").unwrap();
    let a = w.app();
    let i = a.active;
    a.tabs[i].caret = at + 2;
    a.start_rename();
    w.0.run_steps(3);
    w.picture("rename.png");
    w.typed("hurt");
    w.key(Modifiers::NONE, Key::Enter);
    let read = |w: &Win, f: &str| std::fs::read_to_string(w.1.join(f)).unwrap();
    assert!(read(&w, "scripts/player.gd").contains("func hurt(amount"));
    assert!(read(&w, "scripts/main.gd").contains("$Player.hurt(10)"));
}

#[test]
fn switch_go_to_and_back() {
    let mut w = window("switch");
    w.open("res://src/health.h", 5);
    w.key(Modifiers::ALT, Key::O);
    assert_eq!({ let a = w.app(); a.tabs[a.active].title.clone() }, "health.cpp");
    w.key(Modifiers::ALT, Key::ArrowLeft);
    assert_eq!({ let a = w.app(); a.tabs[a.active].title.clone() }, "health.h");
    w.open("res://scripts/player.gd", 14);
    w.key(Modifiers::NONE, Key::F12);
    assert_eq!({ let a = w.app(); a.tabs[a.active].title.clone() }, "CharacterBody2D");
    w.picture("engine.png");
}

#[test]
fn log_entries() {
    let mut log = Log::default();
    let mut open = false;
    for l in ["Game started", "Game started", "WARNING: Low ammo", "   at: push_warning (core/variant/variant_utility.cpp:1034)", "   GDScript backtrace (most recent call first):", "       [0] _ready (res://scripts/main.gd:6)", "SCRIPT ERROR: Invalid access to property 'x' on a base object of type 'Nil'.", "   at: _ready (res://scripts/main.gd:9)"] {
        if let Some(m) = parse(0, l, 1.25, &mut open) {
            log.push(m);
        }
    }
    let (warn, err) = (&log.entries[2], &log.entries[3]);
    assert_eq!((log.entries.len(), warn.level, warn.category, warn.source.clone()), (4, Level::Warn, "Game", Some(("res://scripts/main.gd".into(), 5))));
    assert_eq!((err.level, err.category, err.source.clone()), (Level::Error, "Script", Some(("res://scripts/main.gd".into(), 8))));
    let Some(Msg::New(_, e)) = parse(2, r"D:\g\A.cs(12,5): error CS0103: The name 'x' does not exist [D:\g\g.csproj]", 0.0, &mut open) else { panic!() };
    assert_eq!((e.category, e.source), ("Build", Some((r"D:\g\A.cs".into(), 11))));
    let mut w = window("log");
    w.open("res://scripts/main.gd", 5);
    w.app().log = log;
    w.0.run_steps(2);
    w.picture("log.png");
}
