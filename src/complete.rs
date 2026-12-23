//! The autocomplete. It offers names that exist, ranked by fit, distance and
//! your own habits (a plain counter). It never writes logic.
use crate::api::pascal;
use crate::infer::{Scope, chain_at_end};
use crate::lexer::{Lang, Tok, is_word};
use crate::project::{Kind, re};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub insert: String,
    /// How many characters to step back after inserting, to land inside `()` or before a quote.
    pub back: usize,
    pub kind: Kind,
    pub detail: String,
    pub score: f32,
    /// Matched characters in `label`, for bold text.
    pub hits: Vec<usize>,
    pub context: String,
}

#[derive(Default)]
pub struct Completion {
    /// Byte offset where the replaced text starts.
    pub start: usize,
    pub items: Vec<Item>,
    /// The list holds everything there is, so language-server extras are unwanted.
    pub closed: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Habits(HashMap<String, u32>);

impl Habits {
    pub fn picked(&mut self, item: &Item) {
        *self.0.entry(format!("{}|{}", item.context, item.label)).or_default() += 1;
        *self.0.entry(format!("|{}", item.label)).or_default() += 1;
    }
    fn bonus(&self, context: &str, label: &str) -> f32 {
        let n = |k: String| *self.0.get(&k).unwrap_or(&0) as f32;
        (n(format!("{context}|{label}")) * 2.0 + n(format!("|{label}"))).ln_1p() * 9.0
    }
}

/// Fuzzy match. Word starts and runs of letters count most: `gn` and `getn` both find `get_node`.
pub fn fuzzy(query: &str, label: &str) -> Option<(f32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0.0, vec![]));
    }
    let l: Vec<char> = label.chars().collect();
    let q: Vec<char> = query.chars().collect();
    let same = |a: char, b: char| a.eq_ignore_ascii_case(&b);
    let starts = |i: usize| i == 0 || !l[i - 1].is_alphanumeric() || (l[i].is_uppercase() && !l[i - 1].is_uppercase());
    let run = |prefer_starts: bool| {
        let mut hits: Vec<usize> = vec![];
        let mut at = 0;
        for (n, c) in q.iter().enumerate() {
            let next = (at..l.len()).find(|&i| same(l[i], *c))?;
            let next_ok = |i: usize| q[n + 1..].iter().try_fold(i + 1, |p, c| (p..l.len()).find(|&j| same(l[j], *c)).map(|j| j + 1)).is_some();
            let run_on = hits.last().is_some_and(|h| h + 1 == next);
            let pick = if prefer_starts && !run_on { (at..l.len()).find(|&i| same(l[i], *c) && starts(i) && next_ok(i)).unwrap_or(next) } else { next };
            hits.push(pick);
            at = pick + 1;
        }
        let mut s = 0.0;
        for (n, &h) in hits.iter().enumerate() {
            s += if n > 0 && hits[n - 1] + 1 == h { 9.0 } else if starts(h) { 8.0 } else { -4.0 };
            s += f32::from(u8::from(l[h] == q[n]));
        }
        s += if hits[0] == 0 { 14.0 } else { 0.0 };
        s += if q.len() == l.len() { 12.0 } else { 0.0 };
        Some((s / q.len() as f32 * 4.0 - l.len() as f32 * 0.15, hits))
    };
    let (a, b) = (run(true)?, run(false)?);
    let best = if a.0 >= b.0 { a } else { b };
    // Scattered letters in the middle of words are noise, not a match.
    (best.0 > 0.0).then_some(best)
}

re!(NODE_STR, r#"\b(?:get_node|get_node_or_null|has_node|GetNode|GetNodeOrNull|HasNode)(?:<([\w.]+)>)?\(\s*"([^"]*)$"#);
re!(DOLLAR, r#"\$("?)([\w/.]*)$"#);
re!(UNIQUE, r"(?:^|[\s(\[,=:])%(\w*)$");
re!(ACTION, r#"\b(?:is_action\w*|get_action_\w+|get_axis|get_vector|action_press|action_release|IsAction\w*|GetAction\w+|GetAxis|GetVector|ActionPress|ActionRelease)\((?:\s*&?"[^"]*"\s*,)*\s*&?"([^"]*)$"#);
re!(RES, r#"\b(?:preload|load|change_scene_to_file|Load(?:<[\w.]+>)?|ChangeSceneToFile)\(\s*"([^"]*)$"#);
re!(GROUP, r#"\b(?:is_in_group|add_to_group|remove_from_group|get_nodes_in_group|get_first_node_in_group|call_group|IsInGroup|AddToGroup|RemoveFromGroup|GetNodesInGroup|GetFirstNodeInGroup|CallGroup)\(\s*&?"([^"]*)$"#);
re!(EMIT, r#"\bemit_signal\(\s*&?"(\w*)$"#);
re!(CONNECT, r"\.(?:connect|disconnect|is_connected)\(\s*(\w*)$");
re!(OVERRIDE, r"^(\s*)(?:(static\s+)?func|(?:public|protected)\s+override(?:\s+\w+)?)\s+(\w*)$");
re!(TYPE_POS, r"(?:^\s*(?:@\w+(?:\([^)]*\))?\s+)*(?:static\s+)?(?:var|const)\s+\w+\s*:\s*|\bfunc\s+\w+\s*\((?:[^)]*,)?\s*\w+\s*:\s*|->\s*|\bextends\s+|\bis\s+(?:not\s+)?|\bas\s+|\bnew\s+|<)(\w*)$");
re!(DECL, r"\b(?:var|const|signal|class_name|enum|class|for|void|int|float|bool|string)\s+\w*$");

struct Out<'a> {
    query: &'a str,
    habits: &'a Habits,
    context: String,
    items: Vec<Item>,
}

impl Out<'_> {
    fn add(&mut self, label: &str, insert: String, back: usize, kind: Kind, detail: String, base: f32) {
        if let Some((s, hits)) = fuzzy(self.query, label) {
            let score = s + base + self.habits.bonus(&self.context, label);
            self.items.push(Item { label: label.into(), insert, back, kind, detail, score, hits, context: self.context.clone() });
        }
    }
    fn name(&mut self, label: &str, kind: Kind, detail: &str, base: f32) {
        self.add(label, label.into(), 0, kind, detail.into(), base);
    }
    /// A function gets its brackets, with the caret inside when it takes arguments.
    fn call(&mut self, label: &str, args: &str, ret: &str, owner: &str, base: f32) {
        let detail = format!("({args}) -> {}  {owner}", if ret.is_empty() { "?" } else { ret });
        self.add(label, format!("{label}()"), usize::from(!args.is_empty()), Kind::Func, detail, base);
    }
    fn done(mut self, start: usize, closed: bool) -> Completion {
        rank(&mut self.items);
        Completion { start, items: self.items, closed }
    }
}

pub fn rank(items: &mut Vec<Item>) {
    items.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.label.cmp(&b.label)));
    let mut seen = std::collections::HashSet::new();
    items.retain(|i| seen.insert(i.label.clone()));
    items.truncate(200);
}

fn short(ty: &str) -> &str {
    ty.rsplit('/').next().unwrap_or(ty)
}

pub fn complete(s: Scope, after: &str, habits: &Habits, forced: bool) -> Completion {
    let before = s.before;
    let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
    let out = |query, context: &str| Out { query, habits, context: context.into(), items: vec![] };
    let at = |q: &str| before.len() - q.len();
    let in_text = s.in_text();
    if in_text == Some(Tok::Comment) || s.lang == Lang::Other {
        return Completion::default();
    }

    // Node paths, from the scenes this script is attached to.
    let node = if let Some(c) = NODE_STR.captures(line) {
        Some((c.get(2).unwrap().as_str(), c.get(1).map_or("", |m| m.as_str()), true))
    } else if s.lang == Lang::Gd && let Some(c) = DOLLAR.captures(line) {
        let q = c.get(2).unwrap().as_str();
        // `$Sprite.pos` is a member of the node, not a path.
        (!q.trim_start_matches(['.', '/']).contains('.')).then_some((q, "", !c[1].is_empty()))
    } else {
        None
    };
    if let Some((q, want, quoted)) = node {
        let mut o = out(q, "node");
        for (path, scene, n) in s.project.nodes_for(s.file) {
            let fits = want.is_empty() || n.ty == want || s.api.is_a(&n.base, want) || s.project.info.get(&s.project.path(&n.script)).is_some_and(|i| i.class_name == want);
            let base = if fits { 30.0 } else { -20.0 } - path.matches("..").count() as f32 * 12.0 - path.matches('/').count() as f32 * 2.0;
            let plain = path.chars().all(|c| is_word(c) || "/.".contains(c));
            let insert = if quoted || plain { path.clone() } else { format!("\"{path}\"") };
            o.add(&path, insert, 0, Kind::Node, format!("{}  {}", short(&n.ty), short(scene)), base);
        }
        return o.done(at(q), true);
    }
    if s.lang == Lang::Gd && in_text.is_none() && let Some(c) = UNIQUE.captures(line) {
        let q = c.get(1).unwrap().as_str();
        let mut o = out(q, "node");
        for (_, scene, n) in s.project.nodes_for(s.file).into_iter().filter(|n| n.2.unique) {
            o.name(&n.name, Kind::Node, &format!("{}  {}", short(&n.ty), short(scene)), 0.0);
        }
        return o.done(at(q), true);
    }
    if let Some(q) = ACTION.captures(line).map(|c| c.get(1).unwrap().as_str()) {
        let mut o = out(q, "action");
        for a in &s.project.actions {
            o.name(a, Kind::Action, "input action", if a.starts_with("ui_") { -10.0 } else { 10.0 });
        }
        return o.done(at(q), true);
    }
    if let Some(q) = RES.captures(line).map(|c| c.get(1).unwrap().as_str()) {
        let mut o = out(q, "file");
        for f in &s.project.files {
            let r = s.project.res(f);
            // Match on the name too, so typing `enemy` is enough.
            let hit = fuzzy(q, &r).or_else(|| fuzzy(q, short(&r)).map(|(sc, _)| (sc, vec![])));
            if let Some((score, hits)) = hit {
                let score = score + habits.bonus("file", &r) + if r.ends_with(".tscn") || r.ends_with(".tres") { 6.0 } else { 0.0 };
                o.items.push(Item { insert: r.clone(), label: r, back: 0, kind: Kind::File, detail: String::new(), score, hits, context: "file".into() });
            }
        }
        return o.done(at(q), true);
    }
    if let Some(q) = GROUP.captures(line).map(|c| c.get(1).unwrap().as_str()) {
        let mut o = out(q, "group");
        for g in &s.project.groups {
            o.name(g, Kind::Group, "group", 0.0);
        }
        return o.done(at(q), true);
    }
    if let Some(q) = EMIT.captures(line).map(|c| c.get(1).unwrap().as_str()) {
        let mut o = out(q, "signal");
        for m in s.members(&s.me()).iter().filter(|m| m.kind == Kind::Signal) {
            o.name(&m.name, Kind::Signal, &format!("({})  {}", m.args, m.owner), -4.0 * m.depth as f32);
        }
        return o.done(at(q), true);
    }
    if in_text.is_some() {
        return Completion::default();
    }

    // `signal.connect(` wants a function name without brackets.
    if s.lang == Lang::Gd && let Some(c) = CONNECT.captures(line) {
        let q = c.get(1).unwrap().as_str();
        let mut o = out(q, "callback");
        for m in s.members(&s.me()).iter().filter(|m| m.kind == Kind::Func && m.depth == 0) {
            o.name(&m.name, Kind::Func, &format!("({})", m.args), if m.name.starts_with("_on") { 10.0 } else { 0.0 });
        }
        return o.done(at(q), false);
    }

    // Signatures of engine callbacks. The body stays yours.
    if let Some(c) = OVERRIDE.captures(line) {
        let q = c.get(3).unwrap().as_str();
        let mut o = out(q, "override");
        if c.get(2).is_none() && s.lang != Lang::Cpp {
            let members = s.members(&s.me());
            for m in members.iter().filter(|m| m.virt && !members.iter().any(|x| x.depth == 0 && x.name == m.name)) {
                let common = matches!(m.name.trim_start_matches('_').to_lowercase().as_str(), "ready" | "process" | "physics_process" | "physicsprocess" | "input" | "unhandled_input" | "unhandledinput");
                let (label, insert) = if s.lang == Lang::Gd {
                    (m.name.clone(), format!("{}({}) -> {}:\n\t", m.name, m.args, m.ty))
                } else {
                    let ty = |t: &str| match t { "float" => "double".into(), "String" => "string".into(), "int" => "long".into(), t => t.to_string() };
                    let args: Vec<_> = m.args.split(", ").filter_map(|a| a.split_once(": ")).map(|(n, t)| {
                        let p = pascal(n);
                        format!("{} {}{}", ty(t), p[..1].to_lowercase(), &p[1..])
                    }).collect();
                    let ret = if line.trim_end().ends_with("override") || line.split_whitespace().last() == Some(q) && line.split_whitespace().rev().nth(1) == Some("override") { format!("{} ", ty(&m.ty)) } else { String::new() };
                    let pad = &c[1];
                    (m.name.clone(), format!("{ret}{}({})\n{pad}{{\n{pad}\t\n{pad}}}", m.name, args.join(", ")))
                };
                let back = if s.lang == Lang::Cs { c[1].chars().count() + 2 } else { 0 };
                o.add(&label, insert, back, Kind::Stub, format!("({}) -> {}  {}", m.args, m.ty, m.owner), if common { 25.0 } else { 0.0 } - 2.0 * m.depth as f32);
            }
        }
        return o.done(at(q), true);
    }

    let qlen: usize = before.chars().rev().take_while(|c| is_word(*c)).map(char::len_utf8).sum();
    let q = &before[before.len() - qlen..];
    let head = &before[..before.len() - qlen];
    let has_parens = after.starts_with('(');
    let strip = |mut c: Completion| {
        if has_parens {
            for i in c.items.iter_mut().filter(|i| i.kind == Kind::Func) {
                i.insert = i.label.clone();
                i.back = 0;
            }
        }
        c
    };

    // Members of whatever is left of the dot.
    if let Some(expr) = head.strip_suffix('.') {
        // `1.` is a number, `Vector3.` is not.
        if expr.rsplit(|c| !is_word(c)).next().is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit())) {
            return Completion::default();
        }
        let expr = expr.trim_end_matches(['?', '!']);
        let ty = chain_at_end(expr).and_then(|e| s.infer(e));
        let Some(ty) = ty else {
            // Unknown type: names from your own scripts, marked as unsure.
            let mut o = out(q, "?");
            for (f, info) in s.project.info.iter().filter(|(f, _)| !q.is_empty() && Lang::of(f) == s.lang) {
                let from = f.file_name().unwrap_or_default().to_string_lossy();
                for m in &info.symbols {
                    match m.kind {
                        Kind::Func => o.call(&m.name, &m.args, &m.ty, &format!("{from}?"), 0.0),
                        Kind::Var | Kind::Signal => o.name(&m.name, m.kind, &format!("{from}?"), 0.0),
                        _ => {}
                    }
                }
            }
            return strip(o.done(at(q), false));
        };
        let mut o = out(q, short(&ty));
        let own = matches!(chain_at_end(expr), Some("self" | "this" | "super" | "base"));
        for m in s.members(&ty) {
            // A script's own `class_name` is not a member of it.
            if m.kind == Kind::Class && m.name == m.owner {
                continue;
            }
            // Engine callbacks and private names are noise from outside.
            let hidden = m.name.starts_with('_') && !own;
            let base = 20.0 - 2.5 * m.depth as f32 - if hidden { 40.0 } else { 0.0 } - if m.kind == Kind::Const { 12.0 } else { 0.0 };
            match m.kind {
                Kind::Func => o.call(&m.name, &m.args, &m.ty, &m.owner, base),
                Kind::Signal => o.name(&m.name, m.kind, &format!("signal({})  {}", m.args, m.owner), base - 2.0),
                k => o.name(&m.name, k, &format!("{}  {}", short(&m.ty), m.owner), base),
            }
        }
        if s.lang == Lang::Gd && !ty.starts_with("enum|") && expr.ends_with(|c: char| c.is_alphanumeric()) && chain_at_end(expr).is_some_and(|e| s.api.classes.contains_key(e) || s.project.classes.contains_key(e)) {
            o.call("new", "", &ty, "", 15.0);
        }
        return strip(o.done(at(q), false));
    }

    if let Some(c) = TYPE_POS.captures(line).filter(|_| s.lang != Lang::Cpp) {
        let q = c.get(1).unwrap().as_str();
        let mut o = out(q, "type");
        for k in s.project.classes.keys() {
            o.name(k, Kind::Class, "project", 18.0);
        }
        for (k, c) in &s.api.classes {
            o.name(k, Kind::Class, &c.inherits, if c.inherits.is_empty() { 8.0 } else { 0.0 });
        }
        if s.lang == Lang::Gd {
            o.name("void", Kind::Keyword, "", 6.0);
        }
        return o.done(at(q), true);
    }

    // Naming something new: stay out of the way.
    if DECL.is_match(line) || (q.is_empty() && !forced) || q.starts_with(|c: char| c.is_ascii_digit()) {
        return Completion::default();
    }

    let mut o = out(q, "");
    for (n, l) in s.locals().iter().enumerate() {
        let ty = if l.ty.is_empty() { s.infer(&l.init).unwrap_or_default() } else { l.ty.clone() };
        o.name(&l.name, Kind::Var, &format!("{}  local", short(&ty)), 34.0 - n.min(8) as f32);
    }
    if s.lang != Lang::Cpp {
        for m in s.members(&s.me()) {
            let base = if m.depth == 0 { 26.0 } else { 14.0 - m.depth as f32 } - if m.virt { 25.0 } else { 0.0 } - if m.kind == Kind::Const && m.depth > 0 { 10.0 } else { 0.0 };
            match m.kind {
                Kind::Func => o.call(&m.name, &m.args, &m.ty, &m.owner, base),
                k => o.name(&m.name, k, &format!("{}  {}", short(&m.ty), m.owner), base),
            }
        }
        for a in s.project.autoloads.keys() {
            o.name(a, Kind::Class, "autoload", 16.0);
        }
        for k in &s.api.singletons {
            o.name(k, Kind::Class, "singleton", 12.0);
        }
        for k in s.api.classes.keys() {
            o.name(k, Kind::Class, "", 2.0);
        }
    } else {
        // C++ has no type model yet: names from the project, nearest file first.
        for (f, info) in &s.project.info {
            if Lang::of(f) == Lang::Cpp {
                for m in &info.symbols {
                    let near = if f.file_stem() == s.file.file_stem() { 20.0 } else { 5.0 };
                    if m.kind == Kind::Func { o.call(&m.name, &m.args, &m.ty, &m.owner, near) } else { o.name(&m.name, m.kind, &m.owner, near) }
                }
            }
        }
    }
    for k in s.project.classes.keys() {
        o.name(k, Kind::Class, "project", 12.0);
    }
    if s.lang == Lang::Gd {
        for u in &s.api.utils {
            o.call(&u.0, &u.1.join(", "), &u.2, "", 10.0);
        }
        for (n, a, r) in [("preload", "path: String", "Resource"), ("load", "path: String", "Resource"), ("range", "end: int", "Array"), ("len", "var: Variant", "int"), ("assert", "condition: bool", "void")] {
            o.call(n, a, r, "GDScript", 10.0);
        }
    }
    for k in s.lang.keywords() {
        o.name(k, Kind::Keyword, "", 16.0);
    }
    strip(o.done(at(q), false))
}

/// A suggestion from a language server.
#[derive(Clone, Debug)]
pub struct Extra {
    pub label: String,
    pub kind: Kind,
    pub detail: String,
}

/// Adds what the language server knows and we do not. Our entry wins a tie.
pub fn merge(c: &mut Completion, query: &str, extras: &[Extra], habits: &Habits) {
    if c.closed {
        return;
    }
    let mut o = Out { query, habits, context: String::new(), items: std::mem::take(&mut c.items) };
    let known: std::collections::HashSet<String> = o.items.iter().map(|i| i.label.clone()).collect();
    for e in extras.iter().filter(|e| !known.contains(&e.label)) {
        if e.kind == Kind::Func { o.call(&e.label, "?", "", &e.detail, 12.0) } else { o.name(&e.label, e.kind, &e.detail, 12.0) }
    }
    rank(&mut o.items);
    c.items = o.items;
}
