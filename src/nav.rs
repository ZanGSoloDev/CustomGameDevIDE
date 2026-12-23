//! Go to definition, header/source switch, and rename with a preview.
use crate::infer::{Scope, chain_at_end};
use crate::lexer::{Lang, Tok, is_word, lex, word_at};
use crate::project::{Kind, Project, read};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Clone)]
pub enum Target {
    /// Zero-based line.
    File(PathBuf, usize),
    Engine(String, String),
}

/// Where the thing at byte `at` is defined. `s.before` is ignored.
pub fn definition(s: Scope, text: &str, at: usize) -> Option<Target> {
    let toks = lex(text, s.lang);
    let (r, tok) = toks.iter().find(|(r, _)| r.start <= at && at <= r.end && !matches!(text[r.clone()].chars().next(), Some(c) if c.is_ascii_punctuation() && !"$\"'@_".contains(c)))?.clone();
    let s = Scope { before: &text[..r.start], ..s };
    let node_line = |path: &str| {
        let me = s.project.res(s.file);
        let n = s.node(path)?;
        let scene = s.project.scenes.iter().find(|(_, ns)| ns.iter().any(|x| std::ptr::eq(x, n))).map(|(k, _)| k).or_else(|| s.project.scenes.iter().find(|(_, ns)| ns.iter().any(|x| x.script == me)).map(|(k, _)| k))?;
        Some(Target::File(s.project.path(scene), n.line))
    };
    match tok {
        Tok::Comment => return None,
        Tok::NodePath => return node_line(&text[r.start + 1..r.end]),
        Tok::Str => {
            let v = text[r].trim_matches(['"', '\'']);
            if v.starts_with("res://") {
                return Some(Target::File(s.project.path(v), 0)).filter(|t| matches!(t, Target::File(p, _) if p.exists()));
            }
            return node_line(v);
        }
        _ => {}
    }
    let word = &text[word_at(text, at)?];
    let member = |ty: &str| {
        let m = s.members(ty).into_iter().find(|m| m.name == word)?;
        Some(match m.line {
            Some((p, l)) => Target::File(p, l),
            None => Target::Engine(m.owner, m.name),
        })
    };
    let head = s.before.trim_end_matches(['?', '!']);
    if s.lang != Lang::Cpp {
        if let Some(expr) = head.strip_suffix('.') {
            if let Some(t) = chain_at_end(expr).and_then(|e| s.infer(e)).and_then(|ty| member(&ty)) {
                return Some(t);
            }
        } else {
            if let Some(l) = s.locals().into_iter().find(|l| l.name == word) {
                return Some(Target::File(s.file.into(), l.line));
            }
            if s.before.ends_with('%') && let Some(t) = node_line(&format!("%{word}")) {
                return Some(t);
            }
            if let Some(t) = member(&s.me()) {
                return Some(t);
            }
        }
        if let Some(p) = s.project.classes.get(word) {
            let line = s.project.info[p].symbols.iter().find(|x| x.name == word).map_or(0, |x| x.line);
            return Some(Target::File(p.clone(), line));
        }
        if let Some(p) = s.project.autoloads.get(word) {
            return Some(Target::File(s.project.path(p), 0));
        }
        if s.api.classes.contains_key(word) {
            return Some(Target::Engine(word.into(), String::new()));
        }
    }
    // Last resort: a symbol with this name in the same language. In C++ prefer
    // the body in the .cpp, unless the caret is already on it.
    let here = text[..at].matches('\n').count();
    let mut hits: Vec<_> = s.project.info.iter().filter(|(f, _)| Lang::of(f) == s.lang)
        .flat_map(|(f, i)| i.symbols.iter().filter(|x| x.name == word).map(move |x| (f, x)))
        .filter(|(f, x)| *f != s.file || x.line != here).collect();
    hits.sort_by_key(|(f, x)| (x.kind != Kind::Class && is_header(f), f.file_stem() != s.file.file_stem(), f.to_path_buf(), x.line));
    hits.first().map(|(f, x)| Target::File(f.to_path_buf(), x.line))
}

fn is_header(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "h" || e == "hpp")
}

/// `.h` <-> `.cpp`; for Godot scripts, script <-> the scene that uses it.
pub fn counterpart(p: &Project, file: &Path) -> Option<PathBuf> {
    let ext = file.extension()?.to_str()?;
    let want: &[&str] = match ext {
        "h" | "hpp" => &["cpp", "cc", "cxx", "c", "inl"],
        "cpp" | "cc" | "cxx" | "c" | "inl" => &["h", "hpp"],
        "gd" | "cs" => {
            let me = p.res(file);
            let users = |root: bool| p.scenes.iter().find(|(_, n)| if root { n.first().is_some_and(|r| r.script == me) } else { n.iter().any(|x| x.script == me) });
            return users(true).or_else(|| users(false)).map(|(s, _)| p.path(s));
        }
        "tscn" => {
            let nodes = p.scenes.get(&p.res(file))?;
            return nodes.iter().find(|n| !n.script.is_empty()).map(|n| p.path(&n.script));
        }
        _ => return None,
    };
    // The closest folder wins, so Public/Private pairs work and same names elsewhere do not.
    p.files.iter().filter(|f| f.file_stem() == file.file_stem() && f.extension().and_then(|e| e.to_str()).is_some_and(|e| want.contains(&e)))
        .max_by_key(|f| f.components().zip(file.components()).take_while(|(a, b)| a == b).count()).cloned()
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub file: PathBuf,
    pub range: std::ops::Range<usize>,
    pub line: usize,
    pub preview: String,
    pub on: bool,
    /// Why it was left unticked.
    pub why: String,
}

/// Every place that may need the new name. Unsure ones are listed but unticked.
pub fn rename_hits(s: Scope, text: &str, at: usize, open: &HashMap<PathBuf, String>) -> Option<(String, Vec<Hit>)> {
    let w = word_at(text, at)?;
    let old = text[w.clone()].to_string();
    if s.lang.keywords().contains(&old.as_str()) || old.starts_with(|c: char| c.is_ascii_digit()) || s.lang == Lang::Other {
        return None;
    }
    let target = definition(s, text, at);
    if matches!(target, Some(Target::Engine(..))) {
        return None;
    }
    let here = Scope { before: &text[..w.start], ..s };
    let is_member = here.before.ends_with('.');
    let local = (!is_member).then(|| here.locals().into_iter().find(|l| l.name == old)).flatten()
        .or_else(|| {
            // The caret may be on the declaration itself, which is not "before" the caret yet.
            let eol = text[at..].find('\n').map_or(text.len(), |n| at + n);
            let line = text[..at].matches('\n').count();
            (!is_member).then(|| Scope { before: &text[..eol], ..s }.locals().into_iter().find(|l| l.name == old && l.line == line)).flatten()
        });
    let mut hits = vec![];
    if let Some(l) = local {
        // A local stays inside its function.
        let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
        let func_starts: Vec<usize> = s.project.info.get(s.file).map(|_| crate::project::scan(text, s.lang)).unwrap_or_default().symbols.iter().filter(|x| x.kind == Kind::Func).map(|x| x.line).collect();
        let first = func_starts.iter().rev().find(|f| **f <= l.line).copied().unwrap_or(l.line);
        let last = func_starts.iter().find(|f| **f > l.line).copied().unwrap_or(starts.len());
        let range = starts[first]..starts.get(last).copied().unwrap_or(text.len());
        for (r, t) in lex(text, s.lang) {
            if range.contains(&r.start) && text[r.clone()] == old && !matches!(t, Tok::Str | Tok::Comment) && !text[..r.start].ends_with('.') {
                hits.push(hit(s.file, text, r, true, ""));
            }
        }
        return Some((old, hits));
    }
    let home = match &target {
        Some(Target::File(p, _)) => p.clone(),
        _ => s.file.to_path_buf(),
    };
    let family = |f: &Path| {
        // Files whose bare `name` means the same symbol: the file itself, its C++ pair, and children.
        let mut cur = f.to_path_buf();
        for _ in 0..16 {
            if cur == home || (Lang::of(f) == Lang::Cpp && cur.file_stem() == home.file_stem()) {
                return true;
            }
            match s.project.info.get(&cur).and_then(|i| s.project.script_of(&i.extends)) {
                Some(n) if n != cur => cur = n,
                _ => return false,
            }
        }
        false
    };
    let global = s.project.classes.contains_key(&old);
    for f in &s.project.files {
        let lang = Lang::of(f);
        let scene = f.extension().is_some_and(|e| e == "tscn");
        if (lang == Lang::Other && !scene) || (lang != Lang::Other && (lang == Lang::Cpp) != (s.lang == Lang::Cpp)) {
            continue;
        }
        let body = if f == s.file { text.to_string() } else { open.get(f).cloned().unwrap_or_else(|| read(f)) };
        if !body.contains(&old) {
            continue;
        }
        if scene {
            // Signals wired up in the Godot editor call functions by name.
            for key in ["method", "signal"] {
                let pat = format!(" {key}=\"{old}\"");
                for (i, _) in body.match_indices(&pat) {
                    let from = i + key.len() + 3;
                    let mine = s.project.scenes.get(&s.project.res(f)).is_some_and(|n| n.iter().any(|n| !n.script.is_empty() && family(&s.project.path(&n.script))));
                    hits.push(hit(f, &body, from..from + old.len(), mine, if mine { "" } else { "scene does not use this script" }));
                }
            }
            continue;
        }
        let fam = family(f);
        for (r, t) in lex(&body, lang) {
            let tok = &body[r.clone()];
            match t {
                Tok::Comment => {
                    for (i, _) in tok.match_indices(&old) {
                        let r = r.start + i..r.start + i + old.len();
                        if word_at(&body, r.start) == Some(r.clone()) {
                            hits.push(hit(f, &body, r, false, "comment"));
                        }
                    }
                }
                Tok::Str if tok.trim_matches(['"', '\'']) == old => {
                    let i = r.start + tok.find(&old).unwrap();
                    hits.push(hit(f, &body, i..i + old.len(), false, "text"));
                }
                Tok::Str | Tok::NodePath => {}
                _ if tok == old => {
                    let sc = Scope { file: f, lang, before: &body[..r.start], ..s };
                    let (on, why) = if lang == Lang::Cpp {
                        (fam || global || body[..r.start].ends_with(['.', '>', ':']), "other class")
                    } else if let Some(e) = sc.before.trim_end_matches(['?', '!']).strip_suffix('.') {
                        match chain_at_end(e).and_then(|e| sc.infer(e)) {
                            Some(ty) => (s_member_home(sc, &ty, &old).is_some_and(|p| p == home), "member of another class"),
                            None => (false, "type unknown"),
                        }
                    } else if sc.locals().iter().any(|l| l.name == old) {
                        (false, "local variable")
                    } else {
                        (fam || global, "other class")
                    };
                    hits.push(hit(f, &body, r, on, if on { "" } else { why }));
                }
                _ => {}
            }
        }
    }
    Some((old, hits))
}

fn s_member_home(s: Scope, ty: &str, name: &str) -> Option<PathBuf> {
    s.members(ty).into_iter().find(|m| m.name == name)?.line.map(|l| l.0)
}

fn hit(file: &Path, text: &str, range: std::ops::Range<usize>, on: bool, why: &str) -> Hit {
    let line = text[..range.start].matches('\n').count();
    let preview = text.lines().nth(line).unwrap_or("").trim().chars().take(110).collect();
    Hit { file: file.into(), range, line, preview, on, why: why.into() }
}

pub fn valid_name(n: &str, lang: Lang) -> bool {
    !n.is_empty() && n.chars().all(is_word) && !n.starts_with(|c: char| c.is_ascii_digit()) && !lang.keywords().contains(&n)
}

/// Replaces the ticked hits of one file, last first so offsets stay right.
pub fn apply(text: &str, hits: &[&Hit], new: &str) -> String {
    let mut out = text.to_string();
    let mut hits = hits.to_vec();
    hits.sort_by_key(|h| std::cmp::Reverse(h.range.start));
    for h in hits {
        out.replace_range(h.range.clone(), new);
    }
    out
}
