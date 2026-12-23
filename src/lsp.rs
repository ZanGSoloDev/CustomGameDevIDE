//! Client for the language server inside the Godot editor (TCP, port 6005).
//! Optional: the editor's own completion works without it.
use crate::{complete::Extra, project::Kind};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

pub const PORT: u16 = 6005;

pub enum Cmd {
    /// New or changed text.
    Sync(PathBuf, String),
    Close(PathBuf),
    Complete { id: u64, path: PathBuf, line: usize, col: usize },
}

#[derive(Clone, Debug)]
pub struct Diag {
    pub line: usize,
    pub from: usize,
    pub to: usize,
    pub error: bool,
    pub text: String,
}

pub enum Event {
    Up,
    Down,
    WrongProject(String),
    Completion(u64, Vec<Extra>),
    Diags(PathBuf, Vec<Diag>),
}

pub struct Lsp {
    pub tx: mpsc::Sender<Cmd>,
    pub rx: mpsc::Receiver<Event>,
}

fn uri(p: &Path) -> String {
    let mut s = String::from("file:///");
    for b in p.to_string_lossy().replace('\\', "/").trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"/:._-~".contains(&b) { s.push(b as char) } else { s += &format!("%{b:02X}") }
    }
    s
}

fn from_uri(u: &str) -> PathBuf {
    let s = u.trim_start_matches("file:///").as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < s.len() {
        let hex = (s[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        out.push(hex.unwrap_or(s[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    PathBuf::from(String::from_utf8_lossy(&out).replace('/', std::path::MAIN_SEPARATOR_STR))
}

fn send(s: &mut TcpStream, mut v: Value) -> std::io::Result<()> {
    v["jsonrpc"] = "2.0".into();
    let body = v.to_string();
    s.write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
}

fn receive(r: &mut impl BufRead) -> Option<Value> {
    let mut len = 0;
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).ok()? == 0 {
            return None;
        }
        if let Some(n) = l.to_ascii_lowercase().strip_prefix("content-length:") {
            len = n.trim().parse().ok()?;
        }
        if l.trim().is_empty() {
            break;
        }
    }
    let mut b = vec![0; len];
    r.read_exact(&mut b).ok()?;
    serde_json::from_slice(&b).ok()
}

fn extra(v: &Value) -> Option<Extra> {
    let label = v["label"].as_str()?.split('(').next()?.trim_matches(['"', '\'']).to_string();
    let kind = match v["kind"].as_u64().unwrap_or(0) {
        2..=4 => Kind::Func,
        7 | 8 | 13 | 22 => Kind::Class,
        14 => Kind::Keyword,
        17 => Kind::File,
        20 | 21 => Kind::Const,
        23 => Kind::Signal,
        _ => Kind::Var,
    };
    (!label.is_empty()).then(|| Extra { label, kind, detail: "from Godot".into() })
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    n(a) == n(b)
}

fn handle(v: Value, root: &Path, ready: &AtomicBool, out: &mpsc::Sender<Event>) {
    let p = &v["params"];
    match v["method"].as_str() {
        Some("textDocument/publishDiagnostics") => {
            let n = |v: &Value| v.as_u64().unwrap_or(0) as usize;
            let d = p["diagnostics"].as_array().into_iter().flatten().map(|d| Diag {
                line: n(&d["range"]["start"]["line"]),
                from: n(&d["range"]["start"]["character"]),
                to: n(&d["range"]["end"]["character"]),
                error: d["severity"].as_u64() == Some(1),
                text: d["message"].as_str().unwrap_or("").into(),
            }).collect();
            _ = out.send(Event::Diags(from_uri(p["uri"].as_str().unwrap_or("")), d));
        }
        // Godot has some other project open: its answers would be wrong here.
        Some("gdscript_client/changeWorkspace") => {
            let path = p["path"].as_str().unwrap_or("");
            if !same_dir(Path::new(path), root) {
                _ = out.send(Event::WrongProject(path.into()));
            }
        }
        Some(_) => {}
        None if v["id"] == 0 => {
            ready.store(true, SeqCst);
            _ = out.send(Event::Up);
        }
        None => {
            let r = &v["result"];
            let list = r.as_array().or(r["items"].as_array());
            if let Some(id) = v["id"].as_u64() {
                _ = out.send(Event::Completion(id, list.into_iter().flatten().filter_map(extra).collect()));
            }
        }
    }
}

impl Lsp {
    /// Keeps trying in the background, so Godot can be opened before or after the editor.
    pub fn start(root: PathBuf, port: u16, wake: impl Fn() + Send + Sync + 'static) -> Lsp {
        let (tx, cmds) = mpsc::channel::<Cmd>();
        let (out, rx) = mpsc::channel();
        let wake = Arc::new(wake);
        std::thread::spawn(move || {
            let mut docs: HashMap<PathBuf, (String, i64)> = HashMap::new();
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            loop {
                let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else {
                    // Remember what is open while waiting.
                    let until = Instant::now() + Duration::from_secs(2);
                    loop {
                        match cmds.recv_timeout(until.saturating_duration_since(Instant::now())) {
                            Ok(Cmd::Sync(p, t)) => _ = docs.insert(p, (t, 1)),
                            Ok(Cmd::Close(p)) => _ = docs.remove(&p),
                            Ok(_) => {}
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(_) => return,
                        }
                    }
                    continue;
                };
                _ = s.set_nodelay(true);
                let (ready, dead) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
                let Ok(rs) = s.try_clone() else { continue };
                {
                    let (ready, dead, out, wake, root) = (ready.clone(), dead.clone(), out.clone(), wake.clone(), root.clone());
                    std::thread::spawn(move || {
                        let mut r = BufReader::new(rs);
                        while let Some(v) = receive(&mut r) {
                            handle(v, &root, &ready, &out);
                            wake();
                        }
                        dead.store(true, SeqCst);
                    });
                }
                let hello = json!({ "id": 0, "method": "initialize", "params": { "processId": std::process::id(), "rootUri": uri(&root), "rootPath": root.to_string_lossy(), "capabilities": { "textDocument": { "completion": {}, "publishDiagnostics": {} } } } });
                let start = Instant::now();
                let mut ok = send(&mut s, hello).is_ok();
                while ok && !ready.load(SeqCst) && !dead.load(SeqCst) && start.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                ok = ok && ready.load(SeqCst) && send(&mut s, json!({ "method": "initialized", "params": {} })).is_ok();
                let open = |s: &mut TcpStream, p: &Path, t: &str| send(s, json!({ "method": "textDocument/didOpen", "params": { "textDocument": { "uri": uri(p), "languageId": "gdscript", "version": 1, "text": t } } })).is_ok();
                for (p, (t, _)) in &docs {
                    ok = ok && open(&mut s, p, t);
                }
                while ok && !dead.load(SeqCst) {
                    ok = match cmds.recv_timeout(Duration::from_millis(300)) {
                        Ok(Cmd::Sync(p, t)) => {
                            let sent = match docs.get(&p) {
                                Some((_, v)) => send(&mut s, json!({ "method": "textDocument/didChange", "params": { "textDocument": { "uri": uri(&p), "version": v + 1 }, "contentChanges": [{ "text": t }] } })).is_ok(),
                                None => open(&mut s, &p, &t),
                            };
                            let v = docs.get(&p).map_or(1, |d| d.1 + 1);
                            docs.insert(p, (t, v));
                            sent
                        }
                        Ok(Cmd::Close(p)) => {
                            docs.remove(&p);
                            send(&mut s, json!({ "method": "textDocument/didClose", "params": { "textDocument": { "uri": uri(&p) } } })).is_ok()
                        }
                        Ok(Cmd::Complete { id, path, line, col }) => send(&mut s, json!({ "id": id, "method": "textDocument/completion", "params": { "textDocument": { "uri": uri(&path) }, "position": { "line": line, "character": col }, "context": { "triggerKind": 1 } } })).is_ok(),
                        Err(mpsc::RecvTimeoutError::Timeout) => true,
                        Err(_) => return,
                    };
                }
                _ = out.send(Event::Down);
                wake();
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Lsp { tx, rx }
    }
}
