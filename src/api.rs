//! Godot's own class list, embedded in the binary. Completion works with Godot closed.
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct Method(pub String, pub Vec<String>, pub String, pub u8);

impl Method {
    pub fn is_virtual(&self) -> bool {
        self.3 == 1
    }
}

#[derive(Deserialize)]
pub struct Class {
    pub inherits: String,
    pub methods: Vec<Method>,
    pub props: Vec<(String, String)>,
    pub signals: Vec<(String, Vec<String>)>,
    pub consts: Vec<String>,
}

#[derive(Deserialize)]
pub struct Api {
    pub version: String,
    pub classes: HashMap<String, Class>,
    pub utils: Vec<Method>,
    pub singletons: Vec<String>,
}

impl Api {
    pub fn load() -> Self {
        serde_json::from_str(include_str!("../assets/godot_api.json")).expect("bundled class list is valid")
    }

    /// The class, then its parents, nearest first.
    pub fn chain<'a>(&'a self, name: &str) -> Vec<(&'a str, &'a Class)> {
        let mut out = vec![];
        let mut next = name.to_string();
        while let Some((k, c)) = self.classes.get_key_value(&next) {
            out.push((k.as_str(), c));
            next = c.inherits.clone();
        }
        out
    }

    pub fn is_a(&self, class: &str, parent: &str) -> bool {
        self.chain(class).iter().any(|(n, _)| *n == parent)
    }

    /// Readable, read-only page for the Engine tree.
    pub fn stub(&self, name: &str) -> String {
        let Some(c) = self.classes.get(name) else { return String::new() };
        let mut s = format!("# {} (read-only)\nclass_name {name}", self.version);
        if !c.inherits.is_empty() {
            s += &format!(" extends {}", c.inherits);
        }
        s += "\n";
        for (n, a) in &c.signals {
            s += &format!("\nsignal {n}({})", a.join(", "));
        }
        s += "\n";
        for (n, t) in &c.props {
            s += &format!("\nvar {n}: {t}");
        }
        s += "\n";
        for m in &c.methods {
            s += &format!("\nfunc {}({}) -> {}", m.0, m.1.join(", "), m.2);
        }
        s += "\n";
        for k in &c.consts {
            s += &format!("\nconst {k}");
        }
        s
    }
}

/// Godot's C# names: `is_on_floor` -> `IsOnFloor`, `_ready` -> `_Ready`.
pub fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for (i, c) in s.chars().enumerate() {
        if c == '_' {
            up = true;
            if i == 0 {
                out.push('_');
            }
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}
