//! Everything the editor knows about a project: files, scenes, input actions,
//! autoloads, groups and the symbols in each script.
use crate::lexer::Lang;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

macro_rules! re {
    ($name:ident, $s:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new($s).unwrap());
    };
}
pub(crate) use re;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Func,
    Var,
    Const,
    Signal,
    Class,
    Node,
    Action,
    File,
    Group,
    Keyword,
    Stub,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    /// Zero-based.
    pub line: usize,
    pub args: String,
    /// Declared type, or empty.
    pub ty: String,
    /// Right-hand side, used when no type was declared.
    pub init: String,
    pub owner: String,
}

#[derive(Default, Clone, Debug)]
pub struct FileInfo {
    pub class_name: String,
    pub extends: String,
    pub symbols: Vec<Symbol>,
}

#[derive(Clone, Debug, Default)]
pub struct SceneNode {
    /// "." for the root, otherwise "A/B".
    pub path: String,
    pub name: String,
    /// Engine class, or `res://…` of the attached script.
    pub ty: String,
    pub base: String,
    pub script: String,
    pub instance: String,
    pub unique: bool,
    pub line: usize,
}

#[derive(Default)]
pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub files: Vec<PathBuf>,
    pub scenes: BTreeMap<String, Vec<SceneNode>>,
    pub actions: Vec<String>,
    pub autoloads: BTreeMap<String, String>,
    pub groups: BTreeSet<String>,
    pub info: HashMap<PathBuf, FileInfo>,
    pub classes: HashMap<String, PathBuf>,
    /// Last seen size and time of each file, so unchanged ones are not read again.
    seen: HashMap<PathBuf, (u64, Option<std::time::SystemTime>)>,
    raw_scenes: HashMap<PathBuf, (Vec<SceneNode>, BTreeSet<String>)>,
}

const SKIP: &[&str] = &["target", "node_modules", "bin", "obj", "Binaries", "Intermediate", "Saved", "DerivedDataCache"];

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !name.starts_with('.') && !SKIP.contains(&name.as_str()) && !e.path().join(".gdignore").exists() {
                walk(&e.path(), out);
            }
        } else if ft.is_file() && !name.ends_with(".import") && !name.ends_with(".uid") {
            out.push(e.path());
        }
    }
}

fn attr<'a>(line: &'a str, key: &str) -> &'a str {
    let k = format!(" {key}=\"");
    line.find(&k).map(|i| &line[i + k.len()..]).and_then(|s| s.split('"').next()).unwrap_or("")
}

fn ext_id(s: &str) -> &str {
    s.split("ExtResource(\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("")
}

pub fn parse_scene(text: &str, groups: &mut BTreeSet<String>) -> Vec<SceneNode> {
    let mut ext: HashMap<&str, &str> = HashMap::new();
    let mut nodes: Vec<SceneNode> = vec![];
    let mut in_node = false;
    for (n, line) in text.lines().enumerate() {
        if line.starts_with('[') {
            in_node = line.starts_with("[node ");
            if line.starts_with("[ext_resource ") {
                ext.insert(attr(line, "id"), attr(line, "path"));
            } else if in_node {
                let (name, parent) = (attr(line, "name").to_string(), attr(line, "parent"));
                let path = match parent {
                    "" => ".".into(),
                    "." => name.clone(),
                    p => format!("{p}/{name}"),
                };
                let instance = line.split(" instance=").nth(1).and_then(|s| ext.get(ext_id(s))).unwrap_or(&"").to_string();
                if let Some(g) = line.split(" groups=[").nth(1).and_then(|g| g.split(']').next()) {
                    groups.extend(g.split(',').map(|g| g.trim().trim_matches('"').to_string()));
                }
                nodes.push(SceneNode { path, name, base: attr(line, "type").into(), instance, line: n, ..Default::default() });
            }
        } else if in_node && let Some(node) = nodes.last_mut() {
            if let Some(v) = line.strip_prefix("script = ") {
                node.script = ext.get(ext_id(v)).unwrap_or(&"").to_string();
            } else if line == "unique_name_in_owner = true" {
                node.unique = true;
            }
        }
    }
    nodes
}

re!(GD_ANNO, r"^(?:@\w+(?:\([^)]*\))?\s+)+");
re!(GD_FUNC, r"^(?:static\s+)?func\s+(\w+)\s*\((.*?)\)\s*(?:->\s*([\w.\[\]]+))?\s*:?");
re!(GD_VAR, r"^(?:static\s+)?(var|const)\s+(\w+)\s*(?::\s*([\w.\[\], ]+?)\s*)?(?::?=\s*(.+?))?\s*:?\s*(?:#.*)?$");
re!(CS_TYPE, r"\b(class|struct|interface|enum|record)\s+(\w+)(?:<[^>]*>)?(?:\s*:\s*([\w.]+))?");
re!(CS_FUNC, r"^\s*(?:\[[^\]]*\]\s*)*((?:(?:public|private|protected|internal|static|override|virtual|abstract|async|sealed|partial|new|delegate|extern)\s+)*)([\w.<>\[\],?]+)\s+(\w+)\s*(?:<[^>]*>)?\s*\((.*?)(?:\)|$)");
re!(CS_VAR, r"^\s*(?:\[[^\]]*\]\s*)*((?:(?:public|private|protected|internal|static|readonly|const|override|virtual|required|event)\s+)*)([\w.<>\[\],]+\??)\s+(\w+)\s*(?:=>?\s*(.+?);?|;|\{.*)\s*$");
re!(CPP_TYPE, r"^\s*(?:class|struct|enum(?:\s+class)?)\s+(?:\w+_API\s+)?(\w+)\s*(?:final\s*)?(?::\s*(?:public\s+)?([\w:]+))?[^;]*$");
re!(CPP_FUNC, r"^\s*(?:(?:virtual|static|inline|explicit|constexpr|const|FORCEINLINE)\s+)*(?:([\w:<>,]+[\s*&]+))?(?:(\w+)::)?(~?\w+)\s*\(([^;{]*?)\)?\s*(?:const)?\s*(?:override|final)?\s*(?:;|\{.*|:.*)?$");
const NOT_TYPES: &[&str] = &["return", "new", "else", "await", "throw", "using", "case", "goto", "delete", "in", "is", "as", "if", "while", "for", "foreach", "switch", "catch", "lock", "namespace", "class", "struct", "enum", "var", "yield", "public", "private", "protected", "break", "continue"];

const CS_MODIFIERS: &[&str] = &["public", "private", "protected", "internal", "static", "readonly", "const", "override", "virtual", "abstract", "async", "sealed", "partial", "required", "event", "new", "delegate", "extern"];

fn add_values(ty: &mut String, code: &str) {
    for v in code.split(',').filter_map(|v| v.split(['=', '#']).next()).map(str::trim).filter(|v| !v.is_empty() && v.chars().all(crate::lexer::is_word)) {
        ty.push_str(v);
        ty.push(',');
    }
}

pub fn scan(text: &str, lang: Lang) -> FileInfo {
    let mut f = FileInfo::default();
    let mut owner = String::new();
    let mut signal_next = false;
    // The enum whose values are being read, until its closing brace.
    let mut in_enum: Option<usize> = None;
    let sym = |name: &str, kind, line, args: &str, ty: &str, init: &str, owner: &str| Symbol { name: name.into(), kind, line, args: args.trim().into(), ty: ty.trim().into(), init: init.trim().into(), owner: owner.into() };
    for (n, raw) in text.lines().enumerate() {
        if let Some(e) = in_enum {
            let code = raw.split(['#', '}']).next().unwrap().split("//").next().unwrap();
            add_values(&mut f.symbols[e].ty, code);
            if raw.contains('}') {
                in_enum = None;
            }
            continue;
        }
        match lang {
            Lang::Gd => {
                if raw.starts_with([' ', '\t', '#']) {
                    continue;
                }
                let l = GD_ANNO.replace(raw, "");
                let l = l.as_ref();
                if let Some(c) = l.strip_prefix("class_name ") {
                    let mut w = c.split_whitespace();
                    f.class_name = w.next().unwrap_or("").trim_end_matches(',').into();
                    f.symbols.push(sym(&f.class_name, Kind::Class, n, "", "", "", ""));
                    if w.next() == Some("extends") {
                        f.extends = w.next().unwrap_or("").into();
                    }
                } else if let Some(c) = l.strip_prefix("extends ") {
                    f.extends = c.split_whitespace().next().unwrap_or("").trim_matches('"').into();
                } else if let Some(c) = l.strip_prefix("signal ") {
                    let (name, args) = c.split_once('(').unwrap_or((c, ""));
                    f.symbols.push(sym(name.trim(), Kind::Signal, n, args.split(')').next().unwrap_or(""), "Signal", "", ""));
                } else if let Some(c) = l.strip_prefix("enum ") {
                    let (name, vals) = c.split_once('{').unwrap_or((c, ""));
                    if !name.trim().is_empty() {
                        let mut ty = String::from("enum|");
                        add_values(&mut ty, vals.split('}').next().unwrap());
                        f.symbols.push(sym(name.trim(), Kind::Class, n, "", &ty, "", ""));
                        in_enum = (!c.contains('}')).then_some(f.symbols.len() - 1);
                    } else {
                        for v in vals.split([',', '}']) {
                            let v = v.split('=').next().unwrap().trim();
                            if !v.is_empty() && !v.starts_with('#') {
                                f.symbols.push(sym(v, Kind::Const, n, "", "int", "", ""));
                            }
                        }
                    }
                } else if let Some(c) = GD_FUNC.captures(l) {
                    f.symbols.push(sym(&c[1], Kind::Func, n, &c[2], c.get(3).map_or("", |m| m.as_str()), "", ""));
                } else if let Some(c) = GD_VAR.captures(l) {
                    let kind = if &c[1] == "const" { Kind::Const } else { Kind::Var };
                    f.symbols.push(sym(&c[2], kind, n, "", c.get(3).map_or("", |m| m.as_str()), c.get(4).map_or("", |m| m.as_str()), ""));
                }
            }
            Lang::Cs => {
                let t = raw.trim_start();
                if t.starts_with("//") || t.starts_with("using ") {
                    continue;
                }
                let is_signal = signal_next || t.contains("[Signal]");
                signal_next = t.trim_end() == "[Signal]";
                let first = t.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                let modifier = t.starts_with('[') || CS_MODIFIERS.contains(&first);
                if let Some(c) = CS_TYPE.captures(raw).filter(|_| ["class", "struct", "interface", "enum", "record"].iter().any(|k| t.contains(k))) {
                    owner = c[2].into();
                    if f.class_name.is_empty() && &c[1] == "class" {
                        f.class_name = owner.clone();
                        f.extends = c.get(3).map_or("", |m| m.as_str()).into();
                    }
                    let is_enum = &c[1] == "enum";
                    let mut ty = String::from(if is_enum { "enum|" } else { "" });
                    if is_enum && let Some((_, v)) = t.split_once('{') {
                        add_values(&mut ty, v.split('}').next().unwrap());
                    }
                    f.symbols.push(sym(&c[2], Kind::Class, n, "", &ty, "", ""));
                    in_enum = (is_enum && !t.contains('}')).then_some(f.symbols.len() - 1);
                } else if let Some(c) = (t.contains('(') && (modifier || !t.trim_end().ends_with(';') && !NOT_TYPES.contains(&first))).then(|| CS_FUNC.captures(raw)).flatten().filter(|c| !NOT_TYPES.contains(&&c[2])) {
                    if is_signal {
                        f.symbols.push(sym(c[3].trim_end_matches("EventHandler"), Kind::Signal, n, &c[4], "Signal", "", &owner));
                    } else if !c[1].is_empty() || t.trim_end().ends_with([')', '{']) || t.contains("=>") {
                        f.symbols.push(sym(&c[3], Kind::Func, n, &c[4], &c[2], "", &owner));
                    }
                } else if let Some(c) = modifier.then(|| CS_VAR.captures(raw)).flatten().filter(|c| !c[1].is_empty() && !NOT_TYPES.contains(&&c[2])) {
                    let kind = if c[1].contains("const") { Kind::Const } else { Kind::Var };
                    f.symbols.push(sym(&c[3], kind, n, "", &c[2], "", &owner));
                }
            }
            Lang::Cpp => {
                let t = raw.trim_start();
                if t.starts_with("//") || t.starts_with('#') {
                    continue;
                }
                if let Some(c) = CPP_TYPE.captures(raw) {
                    owner = c[1].into();
                    if f.class_name.is_empty() {
                        f.class_name = owner.clone();
                        f.extends = c.get(2).map_or("", |m| m.as_str()).into();
                    }
                    f.symbols.push(sym(&c[1], Kind::Class, n, "", "", "", ""));
                } else if let Some(c) = CPP_FUNC.captures(raw) {
                    let ret = c.get(1).map_or("", |m| m.as_str()).trim();
                    let of = c.get(2).map_or("", |m| m.as_str());
                    // A bare `name(...)` is a call unless it is a constructor.
                    let decl = !ret.is_empty() || !of.is_empty() || c[3].trim_start_matches('~') == owner;
                    if decl && !NOT_TYPES.contains(&ret) && !NOT_TYPES.contains(&&c[3]) {
                        f.symbols.push(sym(&c[3], Kind::Func, n, &c[4], ret, "", if of.is_empty() { &owner } else { of }));
                    }
                }
            }
            Lang::Other => {}
        }
    }
    f
}

pub fn read(p: &Path) -> String {
    std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

impl Project {
    pub fn open(root: &Path) -> Project {
        let mut p = Project { root: root.into(), ..Default::default() };
        p.name = root.file_name().map_or("project".into(), |n| n.to_string_lossy().into_owned());
        p.reload();
        p
    }

    /// Looks at the folder again and reads only what changed.
    pub fn reload(&mut self) {
        self.files.clear();
        walk(&self.root, &mut self.files);
        self.files.sort();
        (self.scenes, self.groups) = Default::default();
        let mut old = std::mem::take(&mut self.info);
        let mut scenes = std::mem::take(&mut self.raw_scenes);
        let seen = std::mem::take(&mut self.seen);
        self.classes.clear();
        self.settings();
        for f in self.files.clone() {
            let (lang, scene) = (Lang::of(&f), f.extension().is_some_and(|e| e == "tscn"));
            if lang == Lang::Other && !scene {
                continue;
            }
            let stamp = std::fs::metadata(&f).map(|m| (m.len(), m.modified().ok())).unwrap_or_default();
            let same = seen.get(&f) == Some(&stamp);
            self.seen.insert(f.clone(), stamp);
            if scene {
                let raw = scenes.remove(&f).filter(|_| same).unwrap_or_else(|| {
                    let mut groups = BTreeSet::new();
                    (parse_scene(&read(&f), &mut groups), groups)
                });
                self.groups.extend(raw.1.iter().cloned());
                self.scenes.insert(self.res(&f), raw.0.clone());
                self.raw_scenes.insert(f, raw);
            } else {
                let info = old.remove(&f).filter(|_| same).unwrap_or_else(|| scan(&read(&f), lang));
                self.set_info(&f, info);
            }
        }
        self.resolve_nodes();
    }

    /// Replaces what is known about one file, for example while it is being typed in.
    pub fn set_unsaved(&mut self, f: &Path, info: FileInfo) {
        self.seen.remove(f);
        self.set_info(f, info);
    }

    pub fn set_info(&mut self, f: &Path, info: FileInfo) {
        self.classes.retain(|_, p| p != f);
        for s in info.symbols.iter().filter(|s| s.kind == Kind::Class) {
            self.classes.entry(s.name.clone()).or_insert_with(|| f.into());
        }
        self.info.insert(f.into(), info);
    }

    fn settings(&mut self) {
        self.actions.clear();
        self.autoloads.clear();
        let mut section = "";
        let text = read(&self.root.join("project.godot"));
        for l in text.lines() {
            if l.starts_with('[') {
                section = l.trim_matches(['[', ']']);
            } else if let Some((k, v)) = l.split_once('=').filter(|(k, _)| !k.starts_with([' ', '"', '}'])) {
                match section {
                    "application" if k == "config/name" => self.name = v.trim_matches('"').into(),
                    "input" => self.actions.push(k.into()),
                    "autoload" => {
                        self.autoloads.insert(k.into(), v.trim_matches(['"', '*']).into());
                    }
                    "global_group" => {
                        self.groups.insert(k.into());
                    }
                    _ => {}
                }
            }
        }
        if !text.is_empty() {
            for a in ["ui_accept", "ui_cancel", "ui_select", "ui_left", "ui_right", "ui_up", "ui_down", "ui_focus_next", "ui_focus_prev"] {
                if !self.actions.iter().any(|x| x == a) {
                    self.actions.push(a.into());
                }
            }
        }
    }

    fn root_of(&self, scene: &str, depth: u8) -> (String, String) {
        let Some(n) = self.scenes.get(scene).and_then(|n| n.first()) else {
            // Imported models have no .tscn, and their root is a Node3D.
            return ("Node3D".into(), String::new());
        };
        if n.instance.is_empty() || depth == 0 {
            return (n.base.clone(), n.script.clone());
        }
        let (base, script) = self.root_of(&n.instance, depth - 1);
        (base, if n.script.is_empty() { script } else { n.script.clone() })
    }

    fn resolve_nodes(&mut self) {
        let mut fixed = self.scenes.clone();
        for node in fixed.values_mut().flatten() {
            if !node.instance.is_empty() {
                let (base, script) = self.root_of(&node.instance, 8);
                node.base = base;
                if node.script.is_empty() {
                    node.script = script;
                }
            }
            node.ty = if node.script.is_empty() { node.base.clone() } else { node.script.clone() };
        }
        self.scenes = fixed;
    }

    pub fn res(&self, p: &Path) -> String {
        format!("res://{}", p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/"))
    }

    pub fn path(&self, res: &str) -> PathBuf {
        res.strip_prefix("res://").unwrap_or(res).split('/').fold(self.root.clone(), |p, s| p.join(s))
    }

    /// Nodes reachable from the scenes this script is attached to: (path, scene, node).
    pub fn nodes_for(&self, script: &Path) -> Vec<(String, &str, &SceneNode)> {
        let me = self.res(script);
        let mut out: Vec<(String, &str, &SceneNode)> = vec![];
        for (scene, nodes) in &self.scenes {
            for host in nodes.iter().filter(|n| n.script == me) {
                for n in nodes.iter().filter(|n| n.path != host.path) {
                    let rel = relative(&host.path, &n.path);
                    if !out.iter().any(|(p, ..)| *p == rel) {
                        out.push((rel, scene, n));
                    }
                }
            }
        }
        out
    }

    /// The script behind a type name (`Player`) or path (`res://player.gd`).
    pub fn script_of(&self, ty: &str) -> Option<PathBuf> {
        if ty.starts_with("res://") { Some(self.path(ty)).filter(|p| self.info.contains_key(p)) } else { self.classes.get(ty).cloned() }
    }
}

pub fn relative(from: &str, to: &str) -> String {
    let split = |s: &str| if s == "." { vec![] } else { s.split('/').map(String::from).collect::<Vec<_>>() };
    let (f, t) = (split(from), split(to));
    let same = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut parts = vec!["..".to_string(); f.len() - same];
    parts.extend_from_slice(&t[same..]);
    parts.join("/")
}
