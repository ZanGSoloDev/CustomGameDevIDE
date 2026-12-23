//! Works out the type of the expression left of a dot, using scenes, scripts
//! and Godot's class list. Plain lookups: nothing is guessed or generated.
use crate::api::{Api, pascal};
use crate::lexer::{Lang, Tok, lex};
use crate::project::{Kind, Project, SceneNode, re};
use std::path::{Path, PathBuf};

/// Everything a lookup needs: the project, plus where the caret is.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub project: &'a Project,
    pub api: &'a Api,
    pub file: &'a Path,
    pub lang: Lang,
    /// Text before the caret.
    pub before: &'a str,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub kind: Kind,
    pub args: String,
    pub ty: String,
    /// Class or script that declares it.
    pub owner: String,
    /// 0 = declared on the type itself, higher = inherited from further up.
    pub depth: usize,
    pub line: Option<(PathBuf, usize)>,
    pub virt: bool,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: String,
    pub init: String,
    pub line: usize,
}

re!(CHAIN, r#"((?:\$(?:"[^"]*"|(?:\.\./)*\w+(?:/\w+)*)|%\w+|\w+(?:<[\w.]+>)?(?:\([^()]*(?:\([^()]*\)[^()]*)*\))?)(?:[?!]?\.\w+(?:<[\w.]+>)?(?:\([^()]*(?:\([^()]*\)[^()]*)*\))?)*)$"#);
re!(SEG, r#"^(\$(?:"[^"]*"|(?:\.\./)*\w+(?:/\w+)*)|%\w+|\w+)(<[\w.]+>)?(\((?:[^()]*(?:\([^()]*\)[^()]*)*)\))?"#);
re!(STR_ARG, r#"^\(\s*&?\^?"([^"]*)""#);
re!(GD_LOCAL, r"^\s+(?:var|const)\s+(\w+)\s*(?::\s*([\w.\[\]]+)\s*)?(?::?=\s*(.+?))?\s*(?:#.*)?$");
re!(GD_FOR, r"^\s+for\s+(\w+)\s*(?::\s*([\w.]+)\s*)?in\s+(.+?):");
re!(GD_HEAD, r"^(?:static\s+)?func\s+\w+\s*\((.*)$");
re!(CS_LOCAL, r"^\s*(?:foreach\s*\(\s*)?([A-Za-z_][\w.<>\[\],]*\??)\s+(\w+)\s*(?:=\s*(.+?);?\s*$|;|\s+in\s+)");
re!(CS_HEAD, r"^\s*(?:\[[^\]]*\]\s*)*(?:(?:public|private|protected|internal|static|override|virtual|async|partial)\s+)+[\w.<>\[\],?]+\s+\w+\s*\((.*)$");
re!(CS_PATTERN, r"\bis\s+([A-Z][\w.]*)\s+(\w+)");

/// The dotted expression at the end of `s`, such as `$Player/Sprite.material`.
pub fn chain_at_end(s: &str) -> Option<&str> {
    let line = &s[s.rfind('\n').map_or(0, |i| i + 1)..];
    CHAIN.captures(line).map(|c| c.get(1).unwrap().as_str())
}

pub fn clean(ty: &str) -> &str {
    let t = ty.trim().trim_end_matches('?').trim_start_matches("Godot.");
    if t.starts_with("Array[") || t.ends_with("[]") {
        return "Array";
    }
    match t {
        "string" => "String",
        "double" => "float",
        _ => t,
    }
}

impl<'a> Scope<'a> {
    pub fn me(&self) -> String {
        self.project.res(self.file)
    }

    pub fn name(&self, n: &str) -> String {
        if self.lang == Lang::Cs { pascal(n) } else { n.into() }
    }

    /// Members of a type: its script first, then every parent.
    pub fn members(&self, ty: &str) -> Vec<Member> {
        let mut out: Vec<Member> = vec![];
        if let Some(values) = ty.strip_prefix("enum|") {
            return values.split(',').filter(|v| !v.is_empty()).map(|v| Member { name: v.into(), kind: Kind::Const, args: String::new(), ty: "int".into(), owner: "enum".into(), depth: 0, line: None, virt: false }).collect();
        }
        let mut ty = clean(ty).to_string();
        let mut depth = 0;
        for _ in 0..16 {
            let Some(path) = self.project.script_of(&ty) else { break };
            let Some(info) = self.project.info.get(&path) else { break };
            let owner = if info.class_name.is_empty() { path.file_name().unwrap().to_string_lossy().into_owned() } else { info.class_name.clone() };
            // C# files can hold several classes; keep to the one asked for.
            let only = (self.lang == Lang::Cs && ty != info.class_name && !ty.starts_with("res://")).then(|| ty.clone());
            for s in info.symbols.iter().filter(|s| only.as_ref().is_none_or(|o| s.owner == *o)) {
                if !out.iter().any(|m| m.name == s.name) {
                    out.push(Member { name: s.name.clone(), kind: s.kind, args: s.args.clone(), ty: self.symbol_type(&path, &s.ty, &s.init), owner: owner.clone(), depth, line: Some((path.clone(), s.line)), virt: false });
                }
            }
            depth += 1;
            let next = if info.extends.is_empty() { "RefCounted".into() } else { clean(&info.extends).to_string() };
            if next == ty {
                break;
            }
            ty = next;
        }
        for (cname, c) in self.api.chain(&ty) {
            let mut add = |name: &str, kind, args: String, ty: &str, virt| out.push(Member { name: self.name(name), kind, args, ty: ty.into(), owner: cname.into(), depth, line: None, virt });
            c.methods.iter().for_each(|m| add(&m.0, Kind::Func, m.1.join(", "), &m.2, m.is_virtual()));
            c.props.iter().for_each(|p| add(&p.0, Kind::Var, String::new(), &p.1, false));
            c.signals.iter().for_each(|s| add(&s.0, Kind::Signal, s.1.join(", "), "Signal", false));
            for k in &c.consts {
                // C# spells `Vector3.UP` as `Vector3.Up`.
                let value = c.inherits.is_empty() && cname != "Object";
                let name = if value && self.lang == Lang::Cs { pascal(&k.to_lowercase()) } else { k.clone() };
                out.push(Member { name, kind: Kind::Const, args: String::new(), ty: if value { cname.into() } else { "int".into() }, owner: cname.into(), depth, line: None, virt: false });
            }
            depth += 1;
        }
        out
    }

    fn symbol_type(&self, file: &Path, ty: &str, init: &str) -> String {
        if !ty.is_empty() && ty != "var" {
            return clean(ty).into();
        }
        // Only cheap, non-recursive cases here: node paths, casts, literals, constructors.
        let s = Scope { file, before: "", ..*self };
        s.simple(init).unwrap_or_default()
    }

    fn simple(&self, e: &str) -> Option<String> {
        let e = e.trim().trim_end_matches(';').trim_start_matches("await ").trim();
        if let Some((_, t)) = e.rsplit_once(" as ") {
            return Some(clean(t).into());
        }
        let first = e.chars().next()?;
        if first == '"' {
            return Some("String".into());
        }
        if first == '[' {
            return Some("Array".into());
        }
        if first == '{' {
            return Some("Dictionary".into());
        }
        if first.is_ascii_digit() && e.bytes().all(|b| b.is_ascii_digit() || b"._f".contains(&b)) {
            return Some(if e.contains(['.', 'f']) { "float" } else { "int" }.into());
        }
        if e == "true" || e == "false" {
            return Some("bool".into());
        }
        let e = e.strip_prefix("new ").unwrap_or(e);
        let seg = SEG.captures(e)?;
        let whole = seg.get(0).unwrap().end() == e.len();
        let name = &seg[1];
        if name.starts_with(['$', '%']) || matches!(name, "get_node" | "get_node_or_null" | "GetNode" | "GetNodeOrNull") {
            return whole.then(|| self.node_segment(&seg)).flatten();
        }
        let known = self.api.classes.contains_key(name) || self.project.classes.contains_key(name);
        (known && (whole && seg.get(3).is_some() || e[name.len()..].starts_with(".new("))).then(|| name.into())
    }

    pub fn node(&self, path: &str) -> Option<&'a SceneNode> {
        if let Some(u) = path.strip_prefix('%') {
            return self.project.nodes_for(self.file).into_iter().map(|n| n.2).find(|n| n.unique && n.name == u);
        }
        self.project.nodes_for(self.file).into_iter().find(|n| n.0 == path).map(|n| n.2)
    }

    fn node_segment(&self, seg: &regex::Captures) -> Option<String> {
        if let Some(g) = seg.get(2) {
            return Some(g.as_str().trim_matches(['<', '>']).into());
        }
        let path = match seg[1].strip_prefix('$') {
            Some(p) => p.trim_matches('"').to_string(),
            None if seg[1].starts_with('%') => seg[1].into(),
            None => STR_ARG.captures(seg.get(3)?.as_str())?[1].into(),
        };
        self.node(&path).map(|n| n.ty.clone()).or(Some("Node".into()))
    }

    /// Variables and parameters visible at the caret, nearest first.
    pub fn locals(&self) -> Vec<Local> {
        let mut out: Vec<Local> = vec![];
        let lines: Vec<&str> = self.before.lines().collect();
        let mut push = |name: &str, ty: &str, init: &str, line| {
            if !name.is_empty() && !out.iter().any(|l: &Local| l.name == name) {
                out.push(Local { name: name.into(), ty: ty.into(), init: init.into(), line });
            }
        };
        let gs = |c: &regex::Captures, i: usize| c.get(i).map_or(String::new(), |m| m.as_str().into());
        for (n, l) in lines.iter().enumerate().rev() {
            match self.lang {
                Lang::Gd => {
                    if let Some(c) = GD_HEAD.captures(l) {
                        for p in c[1].split(')').next().unwrap_or("").split(',') {
                            let (decl, init) = p.split_once('=').unwrap_or((p, ""));
                            let (name, ty) = decl.split_once(':').unwrap_or((decl, ""));
                            push(name.trim(), ty.trim(), init.trim(), n);
                        }
                        break;
                    } else if let Some(c) = GD_LOCAL.captures(l) {
                        push(&c[1], &gs(&c, 2), &gs(&c, 3), n);
                    } else if let Some(c) = GD_FOR.captures(l) {
                        push(&c[1], &gs(&c, 2), "", n);
                    } else if !l.is_empty() && !l.starts_with([' ', '\t', '#', ')']) {
                        break;
                    }
                }
                Lang::Cs => {
                    for c in CS_PATTERN.captures_iter(l) {
                        push(&c[2], &c[1], "", n);
                    }
                    if let Some(c) = CS_HEAD.captures(l) {
                        for p in c[1].split(')').next().unwrap_or("").split(',') {
                            let mut w = p.split('=').next().unwrap().split_whitespace().rev();
                            let name = w.next().unwrap_or("");
                            push(name, w.next().unwrap_or(""), "", n);
                        }
                        break;
                    } else if let Some(c) = CS_LOCAL.captures(l).filter(|c| !matches!(&c[1], "return" | "using" | "else" | "new" | "await" | "throw" | "case" | "goto")) {
                        push(&c[2], if &c[1] == "var" { "" } else { &c[1] }, &gs(&c, 3), n);
                    }
                }
                _ => break,
            }
        }
        out
    }

    /// `State` -> its values, for an enum here or anywhere in the project.
    fn enum_of(&self, name: &str) -> Option<String> {
        [Some(self.file), self.project.classes.get(name).map(PathBuf::as_path)].into_iter().flatten().filter_map(|f| self.project.info.get(f))
            .flat_map(|i| &i.symbols).find(|s| s.name == name && s.ty.starts_with("enum|")).map(|s| s.ty.clone())
    }

    pub fn infer(&self, expr: &str) -> Option<String> {
        self.infer_n(expr, 6)
    }

    fn infer_n(&self, expr: &str, depth: u8) -> Option<String> {
        if depth == 0 {
            return None;
        }
        if let Some(t) = self.simple(expr) {
            return Some(t);
        }
        let mut rest = expr.trim().trim_end_matches(';').trim_start_matches("await ").trim();
        let seg = SEG.captures(rest)?;
        rest = &rest[seg.get(0).unwrap().end()..];
        let name = &seg[1];
        let call = seg.get(3).is_some();
        let mut ty = if name.starts_with(['$', '%']) || name.starts_with("GetNode") || name.starts_with("get_node") {
            self.node_segment(&seg)?
        } else if matches!(name, "self" | "this") {
            self.me()
        } else if matches!(name, "super" | "base") {
            self.project.info.get(self.file)?.extends.clone()
        } else if let Some(l) = self.locals().into_iter().find(|l| l.name == name).filter(|_| !call) {
            if l.ty.is_empty() { self.infer_n(&l.init, depth - 1)? } else { clean(&l.ty).into() }
        } else if let Some(m) = self.members(&self.me()).into_iter().find(|m| m.name == name && m.kind != Kind::Class) {
            m.ty
        } else if let Some(values) = self.enum_of(name) {
            values
        } else if let Some(p) = self.project.autoloads.get(name) {
            if p.ends_with(".tscn") { self.project.scenes.get(p)?.first()?.ty.clone() } else { p.clone() }
        } else if self.api.classes.contains_key(name) || self.project.classes.contains_key(name) {
            name.into()
        } else {
            self.api.utils.iter().find(|u| self.name(&u.0) == name)?.2.clone()
        };
        while let Some(r) = rest.trim_start_matches(['?', '!']).strip_prefix('.') {
            let seg = SEG.captures(r)?;
            rest = &r[seg.get(0).unwrap().end()..];
            if matches!(&seg[1], "new" | "duplicate" | "Instance") {
                continue;
            }
            if let Some(g) = seg.get(2) {
                ty = g.as_str().trim_matches(['<', '>']).into();
                continue;
            }
            ty = self.members(&ty).into_iter().find(|m| m.name == seg[1])?.ty;
            if ty.is_empty() {
                return None;
            }
        }
        // Anything left over (`a + b`) means this was not a plain expression.
        (rest.trim().is_empty() && !ty.is_empty() && ty != "void").then_some(ty)
    }

    pub fn in_text(&self) -> Option<Tok> {
        crate::lexer::open_at_end(self.before, self.lang)
    }
}

/// Identifier tokens equal to `name`.
pub fn idents<'t>(text: &'t str, lang: Lang, name: &'t str) -> impl Iterator<Item = (std::ops::Range<usize>, Tok)> + 't {
    lex(text, lang).into_iter().filter(move |(r, _)| &text[r.clone()] == name)
}
