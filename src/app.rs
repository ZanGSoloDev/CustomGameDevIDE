//! The window: project and engine trees, tabs, editor, suggestions, log.
use crate::api::Api;
use crate::complete::{self, Completion, Extra, Habits, Item};
use crate::infer::Scope;
use crate::lexer::{Lang, is_word};
use crate::lsp::{self, Cmd, Diag, Event, Lsp};
use crate::nav::{self, Hit, Target};
use crate::project::{Kind, Project, read, scan};
use crate::runlog::{self, Level, Log, Msg, Run};
use crate::theme::{self, *};
use eframe::egui::{self, Align, Color32, Key, KeyboardShortcut, Modifiers, Pos2, Rect, RichText, Sense, Shape, Stroke, TextFormat, Ui, Vec2, pos2, text::{CCursor, CCursorRange, LayoutJob}, vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Settings {
    pub godot: PathBuf,
    /// Used when the project has C# in it.
    pub godot_mono: PathBuf,
    pub last_project: PathBuf,
}

impl Settings {
    /// Prototype shortcut: settings live next to the source and stay out of Git.
    fn file() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("settings.local.json")
    }
    pub fn load() -> Settings {
        std::fs::read(Self::file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    fn save(&self) {
        _ = std::fs::write(Self::file(), serde_json::to_string_pretty(self).unwrap());
    }
}

pub struct Tab {
    pub path: PathBuf,
    pub title: String,
    pub text: String,
    pub lang: Lang,
    pub dirty: bool,
    crlf: bool,
    readonly: bool,
    /// Caret as a byte offset.
    pub caret: usize,
    set_caret: Option<usize>,
    reveal: bool,
    diags: Vec<Diag>,
    galley: Option<(u64, Arc<egui::Galley>)>,
    uid: u64,
}

impl Tab {
    fn id(&self) -> egui::Id {
        egui::Id::unique(("editor", self.uid))
    }
    pub fn replace(&mut self, r: std::ops::Range<usize>, new: &str, caret: usize) {
        self.text.replace_range(r, new);
        self.caret = caret;
        self.set_caret = Some(caret);
        self.dirty = true;
    }
    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }
}

struct Popup {
    c: Completion,
    sel: usize,
    request: u64,
    extras: Vec<Extra>,
}

struct Rename {
    old: String,
    new: String,
    lang: Lang,
    hits: Vec<Hit>,
    fresh: bool,
}

#[derive(Default)]
struct Tree {
    dirs: BTreeMap<String, Tree>,
    files: Vec<PathBuf>,
}

pub struct App {
    pub project: Project,
    pub api: Api,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub log: Log,
    settings: Settings,
    habits: Habits,
    tree: Tree,
    engine: Vec<(&'static str, Vec<String>)>,
    engine_find: String,
    popup: Option<Popup>,
    rename: Option<Rename>,
    find: Option<(String, usize, bool)>,
    closing: Option<usize>,
    quitting: bool,
    history: Vec<(PathBuf, usize)>,
    lsp: Option<Lsp>,
    lsp_on: bool,
    lsp_up: bool,
    background: Option<std::process::Child>,
    run: Option<Run>,
    show: [bool; 3],
    collapse: bool,
    log_find: String,
    log_sel: Option<usize>,
    log_open: bool,
    next: u64,
    was_focused: bool,
    ctx: egui::Context,
}

fn chars(text: &str, byte: usize) -> usize {
    text[..byte].chars().count()
}
fn bytes(text: &str, ch: usize) -> usize {
    text.char_indices().nth(ch).map_or(text.len(), |(i, _)| i)
}
fn line_offset(text: &str, line: usize) -> usize {
    if line == 0 { 0 } else { text.match_indices('\n').nth(line - 1).map_or(text.len(), |(i, _)| i + 1) }
}
fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl App {
    pub fn new(ctx: &egui::Context, folder: Option<PathBuf>, settings: Settings, lsp_on: bool) -> App {
        theme::apply(ctx);
        let api = Api::load();
        let mut groups: Vec<(&'static str, Vec<String>)> = ["2D nodes", "3D nodes", "UI nodes", "Other nodes", "Resources", "Values and globals"].map(|g| (g, vec![])).into();
        for (name, c) in &api.classes {
            let i = ["Node2D", "Node3D", "Control", "Node", "Resource"].iter().position(|p| api.is_a(name, p)).unwrap_or(5);
            // Skip internals nobody types.
            if !(i == 5 && c.inherits == "Object" && name.ends_with("Extension")) {
                groups[i].1.push(name.clone());
            }
        }
        groups.iter_mut().for_each(|g| g.1.sort());
        let mut app = App { project: Project::default(), api, tabs: vec![], active: 0, log: Log::default(), settings, habits: Habits::default(), tree: Tree::default(), engine: groups, engine_find: String::new(), popup: None, rename: None, find: None, closing: None, quitting: false, history: vec![], lsp: None, lsp_on, lsp_up: false, background: None, run: None, show: [true; 3], collapse: false, log_find: String::new(), log_sel: None, log_open: true, next: 1, was_focused: true, ctx: ctx.clone() };
        let last = app.settings.last_project.clone();
        if let Some(f) = folder.or((!last.as_os_str().is_empty() && last.is_dir()).then_some(last)) {
            app.open_project(&f);
        }
        app
    }

    pub fn open_project(&mut self, root: &Path) {
        // `canonicalize` gives \\?\ paths on Windows, which Godot does not understand.
        let root = std::path::absolute(root).unwrap_or(root.into());
        self.stop_background();
        self.run = None;
        self.project = Project::open(&root);
        (self.tabs, self.active, self.history, self.popup) = (vec![], 0, vec![], None);
        self.habits = std::fs::read(self.habits_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        self.rebuild_tree();
        self.lsp_up = false;
        self.lsp = (self.lsp_on && root.join("project.godot").exists()).then(|| {
            let ctx = self.ctx.clone();
            Lsp::start(root.clone(), lsp::PORT, move || ctx.request_repaint())
        });
        if self.lsp_on {
            self.settings.last_project = root;
            self.settings.save();
        }
    }

    /// Godot's own cache folder: already ignored by Git, and only used if it exists.
    fn habits_file(&self) -> PathBuf {
        self.project.root.join(".godot").join("editor_habits.json")
    }

    fn rebuild_tree(&mut self) {
        self.tree = Tree::default();
        for f in &self.project.files {
            let rel = f.strip_prefix(&self.project.root).unwrap_or(f);
            let mut t = &mut self.tree;
            for d in rel.parent().into_iter().flat_map(|p| p.components()) {
                t = t.dirs.entry(d.as_os_str().to_string_lossy().into_owned()).or_default();
            }
            t.files.push(f.clone());
        }
    }

    fn reload(&mut self) {
        self.project.reload();
        for t in self.tabs.iter_mut().filter(|t| !t.readonly) {
            if t.dirty {
                self.project.set_unsaved(&t.path, scan(&t.text, t.lang));
            } else if t.path.exists() {
                // Godot or another editor may have changed it.
                let disk = read(&t.path).replace("\r\n", "\n");
                if disk != t.text {
                    t.caret = 0;
                    t.set_caret = Some(0);
                    t.text = disk;
                }
            }
        }
        self.rebuild_tree();
    }

    fn sync(&self, i: usize) {
        let t = &self.tabs[i];
        if let Some(l) = self.lsp.as_ref().filter(|_| t.lang == Lang::Gd && !t.readonly) {
            _ = l.tx.send(Cmd::Sync(t.path.clone(), t.text.clone()));
        }
    }

    fn add_tab(&mut self, path: PathBuf, title: String, raw: String, lang: Lang, readonly: bool) {
        self.next += 1;
        self.tabs.push(Tab { crlf: raw.contains("\r\n"), text: raw.replace("\r\n", "\n"), path, title, lang, readonly, dirty: false, caret: 0, set_caret: None, reveal: false, diags: vec![], galley: None, uid: self.next });
        self.active = self.tabs.len() - 1;
        self.sync(self.active);
    }

    pub fn open(&mut self, path: &Path, line: Option<usize>) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            self.active = i;
        } else {
            let Ok(raw) = std::fs::read(path) else {
                return self.log.note(Level::Error, format!("Cannot open {}", path.display()));
            };
            let Ok(raw) = String::from_utf8(raw) else {
                return self.log.note(Level::Info, format!("{} is not a text file", path.file_name().unwrap_or_default().to_string_lossy()));
            };
            self.add_tab(path.into(), path.file_name().unwrap_or_default().to_string_lossy().into_owned(), raw, Lang::of(path), false);
        }
        self.goto_line(line);
    }

    fn goto_line(&mut self, line: Option<usize>) {
        self.popup = None;
        let t = &mut self.tabs[self.active];
        if let Some(l) = line {
            let at = line_offset(&t.text, l);
            t.caret = at + t.text[at..].bytes().take_while(|b| *b == b'\t' || *b == b' ').count();
        }
        t.set_caret = Some(t.caret);
        t.reveal = true;
        let id = t.id();
        self.ctx.memory_mut(|m| m.request_focus(id));
    }

    fn open_class(&mut self, class: &str, member: &str) {
        let path = PathBuf::from(format!("engine://{class}"));
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            self.active = i;
        } else {
            self.add_tab(path, class.into(), self.api.stub(class), Lang::Gd, true);
        }
        let words = [format!("func {member}("), format!("var {member}:"), format!("signal {member}("), format!("const {member}")];
        // C# asks for `MoveAndSlide`; the engine page says `move_and_slide`.
        let line = self.tabs[self.active].text.lines().position(|l| words.iter().any(|w| l.starts_with(w.as_str())) || l.split([' ', '(', ':']).nth(1).is_some_and(|n| !member.is_empty() && crate::api::pascal(n) == member));
        self.goto_line(Some(line.unwrap_or(0)));
    }

    fn remember(&mut self) {
        if let Some(t) = self.tabs.get(self.active) {
            self.history.push((t.path.clone(), t.text[..t.caret].matches('\n').count()));
        }
    }

    fn go(&mut self, t: Target) {
        self.remember();
        match t {
            Target::File(p, l) => self.open(&p, Some(l)),
            Target::Engine(c, m) => self.open_class(&c, &m),
        }
    }

    fn back(&mut self) {
        if let Some((p, l)) = self.history.pop() {
            match p.to_string_lossy().strip_prefix("engine://") {
                Some(c) => {
                    self.open_class(c, "");
                    self.goto_line(Some(l));
                }
                None => self.open(&p, Some(l)),
            }
        }
    }

    pub fn save(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        if t.readonly || !t.dirty {
            return;
        }
        let out = if t.crlf { t.text.replace('\n', "\r\n") } else { t.text.clone() };
        match std::fs::write(&t.path, out) {
            Ok(()) => t.dirty = false,
            Err(e) => return self.log.note(Level::Error, format!("Could not save {}: {e}", t.title)),
        }
        self.reload();
    }

    fn close(&mut self, i: usize) {
        if self.tabs[i].dirty {
            self.closing = Some(i);
            return;
        }
        let t = self.tabs.remove(i);
        if let Some(l) = &self.lsp {
            _ = l.tx.send(Cmd::Close(t.path));
        }
        self.popup = None;
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    fn definition_at(&self, i: usize, at: usize) -> Option<Target> {
        let t = &self.tabs[i];
        nav::definition(Scope { project: &self.project, api: &self.api, file: &t.path, lang: t.lang, before: "" }, &t.text, at)
    }

    pub fn start_rename(&mut self) {
        let Some(t) = self.tabs.get(self.active).filter(|t| !t.readonly) else { return };
        let open: HashMap<_, _> = self.tabs.iter().filter(|t| !t.readonly).map(|t| (t.path.clone(), t.text.clone())).collect();
        let s = Scope { project: &self.project, api: &self.api, file: &t.path, lang: t.lang, before: "" };
        let found = nav::rename_hits(s, &t.text, t.caret, &open);
        self.popup = None;
        match found {
            Some((old, hits)) if !hits.is_empty() => self.rename = Some(Rename { new: old.clone(), old, lang: t.lang, hits, fresh: true }),
            _ => self.log.note(Level::Info, "Nothing to rename here: put the caret on a name from your own code"),
        }
    }

    fn apply_rename(&mut self, r: Rename) {
        let mut files: BTreeMap<PathBuf, Vec<&Hit>> = BTreeMap::new();
        for h in r.hits.iter().filter(|h| h.on) {
            files.entry(h.file.clone()).or_default().push(h);
        }
        let (count, nfiles) = (files.values().map(Vec::len).sum::<usize>(), files.len());
        for (f, hits) in files {
            if let Some(i) = self.tabs.iter().position(|t| t.path == f) {
                let t = &mut self.tabs[i];
                let grow = r.new.len() as isize - r.old.len() as isize;
                let before = hits.iter().filter(|h| h.range.end <= t.caret).count() as isize;
                t.text = nav::apply(&t.text, &hits, &r.new);
                let mut caret = t.caret.saturating_add_signed(grow * before).min(t.text.len());
                while !t.text.is_char_boundary(caret) {
                    caret -= 1;
                }
                t.caret = caret;
                t.set_caret = Some(caret);
                t.dirty = true;
                self.sync(i);
                self.save(i);
            } else if let Err(e) = std::fs::write(&f, nav::apply(&read(&f), &hits, &r.new)) {
                self.log.note(Level::Error, format!("Could not write {}: {e}", f.display()));
            }
        }
        self.reload();
        self.log.note(Level::Info, format!("Renamed {} to {}: {count} places in {nfiles} files", r.old, r.new));
    }

    /// Opens or refreshes the suggestion list at the caret.
    pub fn suggest(&mut self, forced: bool) {
        let old = self.popup.take();
        let Some(t) = self.tabs.get(self.active).filter(|t| !t.readonly) else { return };
        let (before, after) = t.text.split_at(t.caret);
        let s = Scope { project: &self.project, api: &self.api, file: &t.path, lang: t.lang, before };
        let mut c = complete::complete(s, after, &self.habits, forced);
        let extras = old.filter(|o| o.c.start == c.start).map(|o| o.extras).unwrap_or_default();
        let quiet = c.items.is_empty() && (s.in_text().is_some() || !before.ends_with('.') && !forced);
        let start = c.start.min(before.len());
        complete::merge(&mut c, &before[start..], &extras, &self.habits);
        // Already fully typed and nothing better to offer.
        if quiet || (!forced && c.items.len() == 1 && c.items[0].insert == before[c.start..]) {
            return;
        }
        self.next += 1;
        if let Some(l) = self.lsp.as_ref().filter(|_| self.lsp_up && t.lang == Lang::Gd && !c.closed) {
            let line = before.matches('\n').count();
            _ = l.tx.send(Cmd::Complete { id: self.next, path: t.path.clone(), line, col: before[t.line_start(t.caret)..].chars().count() });
        }
        self.popup = Some(Popup { c, sel: 0, request: self.next, extras });
    }

    pub fn suggestions(&self) -> Vec<&Item> {
        self.popup.iter().flat_map(|p| &p.c.items).collect()
    }

    /// `whole`: also replace the rest of the word after the caret (Tab).
    fn accept(&mut self, n: usize, whole: bool) {
        let Some(p) = self.popup.take() else { return };
        let Some(item) = p.c.items.get(n) else { return };
        let i = self.active;
        let t = &mut self.tabs[i];
        let end = t.caret + if whole { t.text[t.caret..].chars().take_while(|c| is_word(*c)).map(char::len_utf8).sum() } else { 0 };
        let back = item.insert.chars().rev().take(item.back).map(char::len_utf8).sum::<usize>();
        t.replace(p.c.start..end, &item.insert, p.c.start + item.insert.len() - back);
        self.habits.picked(item);
        if self.habits_file().parent().is_some_and(Path::exists) {
            _ = std::fs::write(self.habits_file(), serde_json::to_string(&self.habits).unwrap());
        }
        self.changed(i);
    }

    fn changed(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        t.dirty = true;
        t.diags.clear();
        self.project.set_unsaved(&t.path, scan(&t.text, t.lang));
        self.sync(i);
    }

    pub fn start_game(&mut self) {
        for i in 0..self.tabs.len() {
            self.save(i);
        }
        let cs = self.project.files.iter().any(|f| f.extension().is_some_and(|e| e == "csproj"));
        let godot = if cs { &self.settings.godot_mono } else { &self.settings.godot }.clone();
        self.log_open = true;
        if !godot.is_file() {
            return self.log.note(Level::Error, format!("Pick your {} first: File > Set Godot…", if cs { "Godot .NET executable" } else { "Godot executable" }));
        }
        self.run = None;
        self.log.clear();
        self.log_sel = None;
        self.log.note(Level::Info, format!("Starting {}", self.project.name));
        let ctx = self.ctx.clone();
        self.run = Some(Run::start(godot, self.project.root.clone(), vec![], move || ctx.request_repaint()));
    }

    fn stop_background(&mut self) {
        if let Some(mut c) = self.background.take() {
            _ = c.kill();
            _ = c.wait();
        }
    }

    fn poll(&mut self) {
        let msgs: Vec<Msg> = self.run.iter().flat_map(|r| r.rx.try_iter()).collect();
        for m in msgs {
            if let Msg::Done(why) = &m {
                self.log.note(Level::Info, why.clone());
                self.run = None;
            }
            self.log.push(m);
        }
        let events: Vec<Event> = self.lsp.iter().flat_map(|l| l.rx.try_iter()).collect();
        for e in events {
            match e {
                Event::Up => self.lsp_up = true,
                Event::Down => self.lsp_up = false,
                Event::WrongProject(p) => {
                    self.log.note(Level::Warn, format!("Godot has another project open ({p}), so its suggestions are ignored"));
                    (self.lsp, self.lsp_up) = (None, false);
                }
                Event::Completion(id, extras) => {
                    let Some(t) = self.tabs.get(self.active) else { continue };
                    if let Some(p) = self.popup.as_mut().filter(|p| p.request == id && p.c.start <= t.caret) {
                        let chosen = p.c.items.get(p.sel).map(|i| i.label.clone()).filter(|_| p.sel > 0);
                        let start = p.c.start;
                        complete::merge(&mut p.c, &t.text[start..t.caret], &extras, &self.habits);
                        p.extras = extras;
                        p.sel = chosen.and_then(|c| p.c.items.iter().position(|i| i.label == c)).unwrap_or(0);
                    }
                }
                Event::Diags(path, d) => {
                    let key = |p: &Path| p.to_string_lossy().to_lowercase();
                    if let Some(t) = self.tabs.iter_mut().find(|t| key(&t.path) == key(&path)) {
                        t.diags = d;
                    }
                }
            }
        }
    }

    // ---- drawing ----

    pub fn show(&mut self, ui: &mut Ui) {
        self.poll();
        let focused = ui.input(|i| i.focused);
        if focused && !self.was_focused && !self.project.root.as_os_str().is_empty() {
            self.reload();
        }
        self.was_focused = focused;
        if ui.input(|i| i.viewport().close_requested()) && self.tabs.iter().any(|t| t.dirty) && !self.quitting {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = Some(usize::MAX);
        }
        self.keys(ui);
        let bar = |m: f32| egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(8, m as i8));
        egui::Panel::top("top").frame(bar(5.0)).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").frame(bar(3.0)).show(ui, |ui| self.status(ui));
        if self.log_open {
            egui::Panel::bottom("log").frame(bar(4.0)).resizable(true).default_size(210.0).min_size(90.0).show(ui, |ui| self.log_panel(ui));
        }
        egui::Panel::left("left").frame(bar(4.0)).resizable(true).default_size(270.0).min_size(150.0).show(ui, |ui| self.left(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(EDITOR)).show(ui, |ui| {
            self.tab_bar(ui);
            if self.active < self.tabs.len() { self.editor(ui) } else { self.welcome(ui) }
        });
        self.dialogs(ui.ctx().clone());
    }

    fn keys(&mut self, ui: &mut Ui) {
        if self.rename.is_some() || self.closing.is_some() {
            return;
        }
        let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        let (ctrl, alt, shift, none) = (Modifiers::COMMAND, Modifiers::ALT, Modifiers::SHIFT, Modifiers::NONE);
        if hit(ctrl, Key::S) && self.active < self.tabs.len() {
            self.save(self.active);
        }
        if hit(ctrl, Key::Space) {
            self.suggest(true);
        }
        if hit(shift, Key::F6) || hit(none, Key::F2) {
            self.start_rename();
        }
        if (hit(ctrl, Key::B) || hit(none, Key::F12)) && let Some(t) = self.tabs.get(self.active) {
            if let Some(t) = self.definition_at(self.active, t.caret) {
                self.go(t);
            }
        }
        if hit(alt, Key::O) && let Some(t) = self.tabs.get(self.active) {
            match nav::counterpart(&self.project, &t.path) {
                Some(p) => {
                    self.remember();
                    self.open(&p, None);
                }
                None => self.log.note(Level::Info, format!("{} has no matching file", t.title)),
            }
        }
        if hit(alt, Key::ArrowLeft) {
            self.back();
        }
        if hit(ctrl, Key::P) {
            self.find = Some((String::new(), 0, true));
        }
        if hit(ctrl, Key::W) && self.active < self.tabs.len() {
            self.close(self.active);
        }
        if hit(shift, Key::F5) {
            self.stop_game();
        } else if hit(none, Key::F5) {
            self.start_game();
        }
    }

    fn stop_game(&mut self) {
        if let Some(r) = &self.run {
            r.stop();
        }
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open project…").clicked() && let Some(p) = rfd::FileDialog::new().pick_folder() {
                    if self.tabs.iter().any(|t| t.dirty) { self.log.note(Level::Warn, "Save or close your changed files first") } else { self.open_project(&p) }
                }
                for (label, mono) in [("Set Godot…", false), ("Set Godot .NET…", true)] {
                    if ui.button(label).clicked() && let Some(p) = rfd::FileDialog::new().add_filter("Godot", &["exe"]).pick_file() {
                        *if mono { &mut self.settings.godot_mono } else { &mut self.settings.godot } = p;
                        self.settings.save();
                    }
                }
            });
            ui.label(RichText::new(&self.project.name).strong().color(Color32::WHITE));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if self.run.is_some() {
                    if ui.button(RichText::new("Stop").color(RED)).on_hover_text("Shift+F5").clicked() {
                        self.stop_game();
                    }
                } else if ui.add_enabled(!self.project.files.is_empty(), egui::Button::new(RichText::new("Run").color(GREEN))).on_hover_text("Save all and run (F5)").clicked() {
                    self.start_game();
                }
                if ui.button("Go to file or symbol").on_hover_text("Ctrl+P").clicked() {
                    self.find = Some((String::new(), 0, true));
                }
            });
        });
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.selectable_label(self.log_open, "Log").clicked() {
                self.log_open = !self.log_open;
            }
            if let Some(t) = self.tabs.get(self.active) {
                let line = t.text[..t.caret].matches('\n').count();
                if let Some(d) = t.diags.iter().find(|d| d.line == line) {
                    ui.label(RichText::new(&d.text).color(if d.error { RED } else { YELLOW }));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if let Some(t) = self.tabs.get(self.active) {
                    ui.label(RichText::new(t.lang.name()).color(DIM));
                    let line = t.text[..t.caret].matches('\n').count() + 1;
                    ui.label(RichText::new(format!("{line}:{}", t.text[t.line_start(t.caret)..t.caret].chars().count() + 1)).color(DIM));
                }
                if self.lsp.is_some() {
                    if self.lsp_up {
                        ui.label(RichText::new("Godot connected").color(GREEN));
                    } else if self.background.is_some() {
                        ui.label(RichText::new("Starting Godot…").color(YELLOW));
                    } else if ui.small_button("Godot not connected").on_hover_text("Click to start Godot in the background for error checking.\nIt also connects by itself when you open the project in Godot.").clicked() {
                        match runlog::background_godot(&self.settings.godot, &self.project.root, lsp::PORT) {
                            Ok(c) => self.background = Some(c),
                            Err(_) => self.log.note(Level::Error, "Pick your Godot executable first: File > Set Godot…"),
                        }
                    }
                }
            });
        });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.28);
            for (what, key) in [("Go to file or symbol", "Ctrl+P"), ("Go to definition", "Ctrl+Click"), ("Go back", "Alt+Left"), ("Switch header / source / scene", "Alt+O"), ("Rename", "F2"), ("Suggestions", "Ctrl+Space"), ("Run", "F5")] {
                ui.label(RichText::new(format!("{what}   {key}")).color(DIM).size(15.0));
            }
        });
    }

    fn left(&mut self, ui: &mut Ui) {
        let mut open = None;
        let mut class = None;
        let current = self.tabs.get(self.active).map(|t| t.path.clone()).unwrap_or_default();
        egui::Panel::bottom("engine").frame(egui::Frame::new()).resizable(true).default_size(260.0).min_size(60.0).show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(self.api.version.replace("Godot Engine v", "Engine: Godot ").replace(".stable.official", "")).strong());
            ui.add(egui::TextEdit::singleline(&mut self.engine_find).hint_text("Find class").desired_width(f32::INFINITY));
            egui::ScrollArea::both().id_salt("engine").auto_shrink(false).show(ui, |ui| {
                let row = |ui: &mut Ui, n: &str| ui.selectable_label(current == Path::new(&format!("engine://{n}")), badge_text("C", TEAL, n)).clicked();
                if self.engine_find.is_empty() {
                    for (g, names) in &self.engine {
                        egui::CollapsingHeader::new(*g).show(ui, |ui| {
                            for n in names {
                                if row(ui, n) {
                                    class = Some(n.clone());
                                }
                            }
                        });
                    }
                } else {
                    let mut found: Vec<_> = self.api.classes.keys().filter_map(|n| complete::fuzzy(&self.engine_find, n).map(|s| (s.0, n))).collect();
                    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
                    for (_, n) in found.into_iter().take(60) {
                        if row(ui, n) {
                            class = Some(n.clone());
                        }
                    }
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
            ui.label(RichText::new("Project").strong());
            egui::ScrollArea::both().id_salt("project").auto_shrink(false).show(ui, |ui| {
                draw_tree(ui, &self.tree, &current, &mut open, 0);
            });
        });
        if let Some(p) = open {
            self.remember();
            self.open(&p, None);
        }
        if let Some(c) = class {
            self.go(Target::Engine(c, String::new()));
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui) {
        let mut close = None;
        egui::Frame::new().fill(PANEL).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, t) in self.tabs.iter().enumerate() {
                        let on = i == self.active;
                        let r = egui::Frame::new().fill(if on { EDITOR } else { PANEL }).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                            let (b, c) = file_badge(&t.path);
                            let name = if t.dirty { format!("{} •", t.title) } else { t.title.clone() };
                            let l = ui.add(egui::Label::new(badge_text(b, c, &name)).selectable(false).sense(Sense::click()));
                            if l.clicked() {
                                self.active = i;
                                self.popup = None;
                            }
                            if l.middle_clicked() || ui.small_button("×").clicked() {
                                close = Some(i);
                            }
                        });
                        if on {
                            let r = r.response.rect;
                            ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(2.0, ACCENT));
                        }
                    }
                });
            });
        });
        if let Some(i) = close {
            self.close(i);
        }
    }

    fn editor(&mut self, ui: &mut Ui) {
        let i = self.active;
        let id = self.tabs[i].id();
        if ui.memory(|m| m.has_focus(id)) {
            self.editor_keys(ui);
        }
        let blocked = self.rename.is_some() || self.find.is_some() || self.closing.is_some();
        let ctrl = ui.input(|x| x.modifiers.command) && !blocked;
        let t = &mut self.tabs[i];
        if let Some(c) = t.set_caret.take() {
            let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(chars(&t.text, c)))));
            egui::TextEdit::store_state(ui.ctx(), id, st);
        }
        let digits = t.text.matches('\n').count().max(99).ilog10() + 1;
        let gutter = digits as f32 * 8.0 + 26.0;
        let mut goto = None;
        let mut edited = false;
        let mut caret_rect = Rect::ZERO;
        let old_caret = t.caret;
        let scope = (&self.project, &self.api);
        egui::ScrollArea::both().id_salt(id).auto_shrink(false).show(ui, |ui| {
            let view = ui.clip_rect();
            let under = ui.painter().add(Shape::Noop);
            let (lang, cache) = (t.lang, &mut t.galley);
            let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _w: f32| {
                let h = hash(buf.as_str()) ^ u64::from(ui.ctx().pixels_per_point().to_bits());
                if let Some((k, g)) = cache.as_ref().filter(|c| c.0 == h) {
                    _ = k;
                    return g.clone();
                }
                let g = ui.fonts_mut(|f| f.layout_job(highlight(buf.as_str(), lang)));
                *cache = Some((h, g.clone()));
                g
            };
            let mut shown: &str = "";
            let buf: &mut dyn egui::TextBuffer = if t.readonly {
                shown = &t.text;
                &mut shown
            } else {
                &mut t.text
            };
            let out = egui::TextEdit::multiline(buf).id(id).font(CODE).frame(egui::Frame::NONE.inner_margin(egui::Margin { left: gutter as i8, right: 20, top: 4, bottom: 60 })).lock_focus(true).desired_width(f32::INFINITY)
                .min_size(ui.available_size()).layouter(&mut layouter).show(ui);
            _ = shown;
            let (galley, origin) = (out.galley.clone(), out.galley_pos);
            edited = out.response.response.changed();
            if let Some(r) = out.cursor_range {
                t.caret = bytes(&t.text, r.primary.index.0);
            }
            caret_rect = galley.pos_from_cursor(CCursor::new(chars(&t.text, t.caret))).translate(origin.to_vec2());
            if t.reveal {
                t.reveal = false;
                // Sideways, stay at the start of the lines whenever the caret fits.
                let x = if caret_rect.left() < origin.x + view.width() - gutter - 40.0 { origin.x - gutter..=origin.x - gutter + view.width() } else { caret_rect.left() - 200.0..=caret_rect.left() + 40.0 };
                ui.scroll_to_rect(Rect::from_x_y_ranges(x, caret_rect.y_range()), Some(Align::Center));
                ui.ctx().request_repaint();
            }
            // Current line, then line numbers that stay put when scrolling sideways.
            let here = Rect::from_x_y_ranges(view.x_range(), caret_rect.y_range());
            ui.painter().set(under, Shape::rect_filled(here, 0.0, LINE));
            let p = ui.painter();
            p.rect_filled(Rect::from_min_max(view.min, pos2(view.left() + gutter - 8.0, view.bottom())), 0.0, EDITOR);
            let row_h = galley.rows.first().map_or(17.0, |r| r.row.size.y);
            let first = galley.rows.partition_point(|r| origin.y + r.pos.y + row_h < view.top());
            for (n, r) in galley.rows.iter().enumerate().skip(first).take_while(|(_, r)| origin.y + r.pos.y < view.bottom()) {
                let y = origin.y + r.pos.y;
                let bad = t.diags.iter().filter(|d| d.line == n).max_by_key(|d| d.error);
                let color = bad.map_or(if (y - caret_rect.top()).abs() < 2.0 { TEXT } else { DIM.gamma_multiply(0.7) }, |d| if d.error { RED } else { YELLOW });
                p.text(pos2(view.left() + gutter - 16.0, y), egui::Align2::RIGHT_TOP, n + 1, CODE, color);
                if let Some(d) = bad {
                    let x0 = origin.x + r.row.x_offset(d.from.min(r.row.glyphs.len()).into());
                    let x1 = origin.x + r.row.x_offset((if d.to > d.from { d.to } else { usize::MAX }).min(r.row.glyphs.len()).into());
                    p.hline(x0..=x1.max(x0 + 8.0), y + row_h, Stroke::new(1.5, color));
                }
            }
            // Ctrl turns names into links.
            if ctrl && let Some(pos) = out.response.response.hover_pos() {
                let at = bytes(&t.text, galley.cursor_from_pos(pos - origin).index.0);
                let s = Scope { project: scope.0, api: scope.1, file: &t.path, lang: t.lang, before: "" };
                if let Some(target) = nav::definition(s, &t.text, at) {
                    if let Some(w) = crate::lexer::word_at(&t.text, at) {
                        let x = |b: usize| galley.pos_from_cursor(CCursor::new(chars(&t.text, b))).translate(origin.to_vec2());
                        p.hline(x(w.start).left()..=x(w.end).left(), x(w.start).bottom(), Stroke::new(1.0, BLUE));
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if out.response.response.clicked() {
                        goto = Some(target);
                    }
                }
            }
        });
        if let Some(target) = goto {
            return self.go(target);
        }
        if edited {
            self.changed(i);
            let t = &self.tabs[i];
            let typed = ui.input(|x| x.events.iter().any(|e| matches!(e, egui::Event::Text(s) if s.chars().count() == 1)));
            let last = t.text[..t.caret].chars().next_back().unwrap_or(' ');
            let word = is_word(last);
            if typed && (word || ".$%/\"".contains(last)) || (self.popup.is_some() && word) {
                self.suggest(false);
            } else {
                self.popup = None;
            }
        } else if self.tabs[i].caret != old_caret {
            self.popup = None;
        }
        self.draw_popup(ui, caret_rect);
    }

    fn editor_keys(&mut self, ui: &mut Ui) {
        let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        if let Some(p) = &mut self.popup {
            let n = p.c.items.len();
            if hit(Modifiers::NONE, Key::Escape) {
                self.popup = None;
            } else if n > 0 {
                if hit(Modifiers::NONE, Key::ArrowDown) {
                    p.sel = (p.sel + 1) % n;
                }
                if hit(Modifiers::NONE, Key::ArrowUp) {
                    p.sel = (p.sel + n - 1) % n;
                }
                let sel = p.sel;
                if hit(Modifiers::NONE, Key::Tab) {
                    self.accept(sel, true);
                } else if hit(Modifiers::NONE, Key::Enter) {
                    self.accept(sel, false);
                }
                return;
            }
        }
        let i = self.active;
        let t = &mut self.tabs[i];
        let plain = egui::TextEdit::load_state(ui.ctx(), t.id()).and_then(|s| s.cursor.char_range()).is_none_or(|r| r.is_empty());
        if t.readonly || !plain {
            return;
        }
        if hit(Modifiers::NONE, Key::Enter) {
            let line = &t.text[t.line_start(t.caret)..t.caret];
            let mut pad: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            let opens = if t.lang == Lang::Gd { line.trim_end().ends_with([':', '(', '[', '{']) } else { line.trim_end().ends_with('{') };
            if opens {
                pad += if pad.starts_with(' ') || t.lang == Lang::Cs && t.text.contains("\n    ") { "    " } else { "\t" };
            }
            let at = t.caret;
            t.replace(at..at, &format!("\n{pad}"), at + 1 + pad.len());
            t.reveal = false;
            self.changed(i);
        } else if hit(Modifiers::COMMAND, Key::Slash) {
            let mark = if t.lang == Lang::Gd { "# " } else { "// " };
            let at = t.line_start(t.caret);
            let at = at + t.text[at..].bytes().take_while(|b| *b == b'\t' || *b == b' ').count();
            let caret = t.caret;
            if t.text[at..].starts_with(mark.trim_end()) {
                let n = if t.text[at..].starts_with(mark) { mark.len() } else { mark.len() - 1 };
                t.replace(at..at + n, "", caret.saturating_sub(n).max(at));
            } else {
                t.replace(at..at, mark, caret + mark.len());
            }
            self.changed(i);
        }
    }

    fn draw_popup(&mut self, ui: &mut Ui, caret: Rect) {
        let Some(p) = &self.popup else { return };
        if p.c.items.is_empty() {
            return;
        }
        let (row, max) = (22.0, 10);
        let n = p.c.items.len();
        let height = row * n.min(max) as f32;
        let screen = ui.ctx().content_rect();
        let below = caret.bottom() + height + 12.0 < screen.bottom();
        let pos: Pos2 = if below { caret.left_bottom() + vec2(-24.0, 4.0) } else { caret.left_top() - vec2(24.0, height + 12.0) };
        let mut pick = None;
        egui::Area::new(egui::Id::unique("suggestions")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, Color32::from_rgb(67, 69, 74))).corner_radius(6.0).inner_margin(4.0).show(ui, |ui| {
                ui.set_width(560.0);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let first = p.sel.saturating_sub(max - 1).min(n - n.min(max));
                for (k, it) in p.c.items.iter().enumerate().skip(first).take(max) {
                    let (r, resp) = ui.allocate_exact_size(vec2(560.0, row), Sense::click());
                    if k == p.sel || resp.hovered() {
                        ui.painter().rect_filled(r, 4.0, if k == p.sel { SELECT } else { LINE });
                    }
                    let (b, c) = badge(it.kind);
                    ui.painter().text(r.left_center() + vec2(12.0, 0.0), egui::Align2::CENTER_CENTER, b, CODE, c);
                    let mut job = LayoutJob::default();
                    for (x, ch) in it.label.chars().enumerate() {
                        let color = if it.hits.contains(&x) { Color32::WHITE } else { TEXT };
                        let mut f = TextFormat::simple(CODE, color);
                        if it.hits.contains(&x) {
                            f.underline = Stroke::new(1.0, ACCENT);
                        }
                        job.append(&ch.to_string(), 0.0, f);
                    }
                    job.wrap = egui::text::TextWrapping::truncate_at_width(360.0);
                    let g = ui.fonts_mut(|f| f.layout_job(job));
                    let used = g.size().x + 40.0;
                    ui.painter().galley(r.left_center() + vec2(26.0, -g.size().y / 2.0), g, TEXT);
                    let mut d = LayoutJob::simple_singleline(it.detail.clone(), egui::FontId::proportional(12.0), DIM);
                    d.wrap = egui::text::TextWrapping::truncate_at_width((548.0 - used).max(20.0));
                    let g = ui.fonts_mut(|f| f.layout_job(d));
                    ui.painter().galley(r.right_center() - vec2(g.size().x + 8.0, g.size().y / 2.0), g, DIM);
                    if resp.clicked() {
                        pick = Some(k);
                    }
                }
            });
        });
        if let Some(k) = pick {
            self.accept(k, false);
            let id = self.tabs[self.active].id();
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    fn log_panel(&mut self, ui: &mut Ui) {
        let mut jump = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Log").strong());
            if ui.button("Clear").clicked() {
                self.log.clear();
                self.log_sel = None;
            }
            ui.toggle_value(&mut self.collapse, "Collapse").on_hover_text("Group identical messages");
            for (n, (l, name)) in [(Level::Info, "Messages"), (Level::Warn, "Warnings"), (Level::Error, "Errors")].into_iter().enumerate() {
                let c = self.log.count(l);
                ui.toggle_value(&mut self.show[n], RichText::new(format!("{name} {c}")).color(if c > 0 { level_color(l) } else { DIM }));
            }
            ui.add(egui::TextEdit::singleline(&mut self.log_find).hint_text("Filter").desired_width(180.0));
        });
        let find = self.log_find.to_lowercase();
        let mut rows: Vec<(usize, usize)> = vec![];
        let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
        for (i, e) in self.log.entries.iter().enumerate() {
            if !self.show[e.level as usize] || !(find.is_empty() || e.text.to_lowercase().contains(&find) || e.category.to_lowercase().contains(&find)) {
                continue;
            }
            if self.collapse && let Some(r) = seen.get(&(e.category, e.text.as_str())) {
                rows[*r].1 += 1;
                continue;
            }
            seen.insert((e.category, &e.text), rows.len());
            rows.push((i, 1));
        }
        let detail = self.log_sel.and_then(|i| self.log.entries.get(i)).filter(|e| !e.detail.is_empty()).cloned();
        if let Some(e) = &detail {
            egui::Panel::bottom("detail").frame(egui::Frame::new().inner_margin(4.0)).resizable(true).default_size(80.0).show(ui, |ui| {
                egui::ScrollArea::both().id_salt("detail").auto_shrink(false).show(ui, |ui| {
                    ui.label(RichText::new(&e.text).color(level_color(e.level)));
                    for d in &e.detail {
                        match runlog::source_in(d) {
                            Some(s) => {
                                if ui.link(d).clicked() {
                                    jump = Some(s);
                                }
                            }
                            None => _ = ui.label(RichText::new(d).color(DIM)),
                        }
                    }
                });
            });
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(EDITOR)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("log").auto_shrink(false).stick_to_bottom(true).show_rows(ui, 19.0, rows.len(), |ui, range| {
                for (i, n) in &rows[range] {
                    let e = &self.log.entries[*i];
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 19.0), Sense::click());
                    if self.log_sel == Some(*i) || resp.hovered() {
                        ui.painter().rect_filled(r, 0.0, if self.log_sel == Some(*i) { SELECT } else { LINE });
                    }
                    let c = level_color(e.level);
                    if e.level != Level::Info {
                        ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0.0, c);
                    }
                    let mut job = LayoutJob::default();
                    let dim = TextFormat::simple(CODE, DIM);
                    job.append(&format!("{:>7.2}  ", e.secs), 0.0, dim.clone());
                    job.append(&format!("{:<8}", e.category), 0.0, TextFormat::simple(CODE, TEAL));
                    job.append(&e.text, 0.0, TextFormat::simple(CODE, c));
                    if let Some((f, l)) = &e.source {
                        job.append(&format!("   {}:{}", f.rsplit(['/', '\\']).next().unwrap(), l + 1), 0.0, dim);
                    }
                    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 60.0);
                    let g = ui.fonts_mut(|f| f.layout_job(job));
                    ui.painter().galley(r.left_center() + vec2(8.0, -g.size().y / 2.0), g, TEXT);
                    if *n > 1 {
                        ui.painter().text(r.right_center() - vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, format!("×{n}"), CODE, YELLOW);
                    }
                    if resp.double_clicked() {
                        jump = e.source.clone();
                    }
                    if resp.clicked() {
                        self.log_sel = Some(*i);
                    }
                }
            });
        });
        if let Some((f, l)) = jump {
            let p = if f.starts_with("res://") { self.project.path(&f) } else { PathBuf::from(f) };
            self.go(Target::File(p, l));
        }
    }

    fn dialogs(&mut self, ctx: egui::Context) {
        let (enter, esc) = if self.rename.is_some() || self.find.is_some() || self.closing.is_some() { ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape))) } else { (false, false) };
        let window = |t: &str| egui::Window::new(t.to_string()).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_TOP, vec2(0.0, 90.0));

        if let Some(i) = self.closing {
            let all = i == usize::MAX;
            window("Unsaved changes").show(&ctx, |ui| {
                ui.label(if all { "Some files have unsaved changes.".into() } else { format!("{} has unsaved changes.", self.tabs[i].title) });
                ui.horizontal(|ui| {
                    let save = ui.button("Save").clicked();
                    if save || ui.button("Discard").clicked() {
                        let which: Vec<usize> = if all { (0..self.tabs.len()).collect() } else { vec![i] };
                        for k in which {
                            if save { self.save(k) } else { self.tabs[k].dirty = false }
                        }
                        // A failed save keeps the file open.
                        self.closing = None;
                        if !all && !self.tabs[i].dirty {
                            self.close(i);
                            self.reload();
                        } else if all && self.tabs.iter().all(|t| !t.dirty) {
                            self.quitting = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    if ui.button("Cancel").clicked() || esc {
                        self.closing = None;
                    }
                });
            });
            return;
        }

        if let Some(mut r) = self.rename.take() {
            let mut done = esc;
            let mut apply = false;
            window("Rename").show(&ctx, |ui| {
                ui.set_width(680.0);
                let e = ui.add(egui::TextEdit::singleline(&mut r.new).font(CODE).desired_width(f32::INFINITY));
                if r.fresh {
                    r.fresh = false;
                    e.request_focus();
                    let mut st = egui::TextEdit::load_state(ui.ctx(), e.id).unwrap_or_default();
                    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(r.new.chars().count()))));
                    egui::TextEdit::store_state(ui.ctx(), e.id, st);
                }
                let valid = nav::valid_name(&r.new, r.lang);
                let taken = r.new != r.old && r.hits.iter().filter(|h| h.on).any(|h| self.project.info.get(&h.file).is_some_and(|i| i.symbols.iter().any(|s| s.name == r.new)));
                if !valid {
                    ui.label(RichText::new("Not a valid name").color(RED));
                } else if taken {
                    ui.label(RichText::new("This name is already used in one of these files").color(YELLOW));
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                    let mut last = PathBuf::new();
                    for h in &mut r.hits {
                        if h.file != last {
                            last = h.file.clone();
                            ui.label(RichText::new(self.project.res(&h.file)).color(DIM));
                        }
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut h.on, RichText::new(format!("{:>4}  {}", h.line + 1, h.preview)).font(egui::FontId::monospace(12.5)));
                            if !h.why.is_empty() {
                                ui.label(RichText::new(&h.why).color(YELLOW));
                            }
                        });
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let n = r.hits.iter().filter(|h| h.on).count();
                    let ok = valid && r.new != r.old && n > 0;
                    apply = ui.add_enabled(ok, egui::Button::new(format!("Rename {n} places")).fill(ACCENT)).clicked() || (enter && ok);
                    done |= ui.button("Cancel").clicked();
                });
            });
            if apply {
                self.apply_rename(r);
            } else if !done {
                self.rename = Some(r);
                return;
            }
            if let Some(t) = self.tabs.get(self.active) {
                ctx.memory_mut(|m| m.request_focus(t.id()));
            }
            return;
        }

        if let Some((mut q, mut sel, fresh)) = self.find.take() {
            let mut found: Vec<(f32, Kind, String, String, Target)> = vec![];
            for f in &self.project.files {
                let name = f.file_name().unwrap_or_default().to_string_lossy();
                if let Some((s, _)) = complete::fuzzy(&q, &name) {
                    found.push((s + 6.0, Kind::File, name.into_owned(), self.project.res(f), Target::File(f.clone(), usize::MAX)));
                }
            }
            if !q.is_empty() {
                for (f, i) in &self.project.info {
                    for s in &i.symbols {
                        if let Some((sc, _)) = complete::fuzzy(&q, &s.name) {
                            found.push((sc, s.kind, s.name.clone(), format!("{}:{}", self.project.res(f), s.line + 1), Target::File(f.clone(), s.line)));
                        }
                    }
                }
                for c in self.api.classes.keys() {
                    if let Some((sc, _)) = complete::fuzzy(&q, c) {
                        found.push((sc - 6.0, Kind::Class, c.clone(), "Godot".into(), Target::Engine(c.clone(), String::new())));
                    }
                }
            }
            found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.2.cmp(&b.2)).then_with(|| a.3.cmp(&b.3)));
            found.truncate(14);
            let n = found.len().max(1);
            ctx.input_mut(|i| {
                sel = (sel + i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown)) % n;
                sel = (sel + n * 8 - i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp).min(8)) % n;
            });
            let mut go = enter.then_some(sel);
            window("Go to file or symbol").show(&ctx, |ui| {
                ui.set_width(620.0);
                let e = ui.add(egui::TextEdit::singleline(&mut q).font(CODE).desired_width(f32::INFINITY));
                if fresh {
                    e.request_focus();
                }
                if e.changed() {
                    sel = 0;
                }
                for (k, f) in found.iter().enumerate() {
                    let (b, c) = badge(f.1);
                    ui.horizontal(|ui| {
                        if ui.selectable_label(k == sel, badge_text(b, c, &f.2)).clicked() {
                            go = Some(k);
                        }
                        ui.label(RichText::new(&f.3).color(DIM));
                    });
                }
            });
            if let Some(f) = go.and_then(|k| found.into_iter().nth(k)) {
                match f.4 {
                    Target::File(p, usize::MAX) => {
                        self.remember();
                        self.open(&p, None);
                    }
                    t => self.go(t),
                }
            } else if !esc && !enter {
                self.find = Some((q, sel, false));
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop_background();
    }
}

fn level_color(l: Level) -> Color32 {
    match l {
        Level::Info => TEXT,
        Level::Warn => YELLOW,
        Level::Error => RED,
    }
}

fn badge_text(b: &str, c: Color32, name: &str) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.append(b, 0.0, TextFormat::simple(egui::FontId::monospace(11.0), c));
    j.append(name, 7.0, TextFormat::simple(egui::FontId::proportional(13.5), TEXT));
    j
}

fn file_badge(p: &Path) -> (&'static str, Color32) {
    if p.to_string_lossy().starts_with("engine:") {
        return ("C ", TEAL);
    }
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "gd" => ("GD", BLUE),
        "cs" => ("C#", GREEN),
        "cpp" | "cc" | "cxx" | "c" => ("C+", BLUE),
        "h" | "hpp" => ("H ", PURPLE),
        "tscn" => ("SC", ORANGE),
        "godot" | "tres" | "gdshader" => ("G ", TEAL),
        _ => ("· ", DIM),
    }
}

fn draw_tree(ui: &mut Ui, t: &Tree, current: &Path, open: &mut Option<PathBuf>, depth: usize) {
    for (name, d) in &t.dirs {
        egui::CollapsingHeader::new(name).id_salt((name, depth)).default_open(depth == 0 && t.dirs.len() < 8).show(ui, |ui| draw_tree(ui, d, current, open, depth + 1));
    }
    for f in &t.files {
        let (b, c) = file_badge(f);
        if ui.selectable_label(f == current, badge_text(b, c, &f.file_name().unwrap_or_default().to_string_lossy())).clicked() {
            *open = Some(f.clone());
        }
    }
}

