//! Shrinks Godot's extension_api.json to what completion needs.
//!   godot --headless --dump-extension-api
//!   cargo run --example trim_api -- extension_api.json assets/godot_api.json
use serde_json::{Map, Value, json};

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn ty(v: &Value) -> String {
    let t = v.as_str().unwrap_or("void");
    if let Some(e) = t.strip_prefix("enum::").or(t.strip_prefix("bitfield::")) {
        return e.into();
    }
    if let Some(e) = t.strip_prefix("typedarray::") {
        return format!("Array[{}]", e.rsplit(':').next().unwrap());
    }
    t.split(',').next().unwrap().into()
}

fn args(v: &Value) -> Vec<String> {
    list(v, "arguments").iter().map(|a| format!("{}: {}", a["name"].as_str().unwrap(), ty(&a["type"]))).collect()
}

fn class(c: &Value, out: &mut Map<String, Value>) {
    let methods: Vec<_> = list(c, "methods").iter().map(|m| {
        let ret = if m["return_type"].is_null() { &m["return_value"]["type"] } else { &m["return_type"] };
        let flag = if m["is_virtual"] == true { 1 } else if m["is_static"] == true { 2 } else { 0 };
        json!([m["name"], args(m), ty(ret), flag])
    }).collect();
    let props: Vec<_> = list(c, "properties").iter().chain(list(c, "members"))
        .filter(|p| !p["name"].as_str().unwrap().contains('/'))
        .map(|p| json!([p["name"], ty(&p["type"])])).collect();
    let signals: Vec<_> = list(c, "signals").iter().map(|s| json!([s["name"], args(s)])).collect();
    let consts: Vec<_> = list(c, "constants").iter()
        .chain(list(c, "enums").iter().flat_map(|e| list(e, "values")))
        .map(|k| k["name"].clone()).collect();
    out.insert(c["name"].as_str().unwrap().into(), json!({
        "inherits": c["inherits"].as_str().unwrap_or(""),
        "methods": methods, "props": props, "signals": signals, "consts": consts,
    }));
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let api: Value = serde_json::from_slice(&std::fs::read(&a[1]).unwrap()).unwrap();
    let mut classes = Map::new();
    for c in list(&api, "builtin_classes").iter().chain(list(&api, "classes")) {
        class(c, &mut classes);
    }
    let utils: Vec<_> = list(&api, "utility_functions").iter()
        .map(|f| json!([f["name"], args(f), ty(&f["return_type"]), 0])).collect();
    let singletons: Vec<_> = list(&api, "singletons").iter().map(|s| s["name"].clone()).collect();
    let out = json!({ "version": api["header"]["version_full_name"], "classes": classes, "utils": utils, "singletons": singletons });
    std::fs::write(&a[2], out.to_string()).unwrap();
}
