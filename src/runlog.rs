//! Runs the game and turns its output into log entries, like Unreal's Output Log
//! or Unity's Console: time, category, level, and a place in the code to jump to.
use crate::project::re;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub secs: f32,
    pub level: Level,
    pub category: &'static str,
    pub text: String,
    /// Stack and origin lines printed under a warning or error.
    pub detail: Vec<String>,
    /// File (`res://` or a full path) and zero-based line.
    pub source: Option<(String, usize)>,
}

pub enum Msg {
    New(u8, Entry),
    /// Another line for the last entry of that stream.
    More(u8, String),
    Done(String),
}

re!(ANSI, r"\x1b\[[0-9;]*m");
re!(RES_AT, r"(res://[^:()]+):(\d+)");
re!(BUILD, r"^\s*(.+?)\((\d+),\d+\): (error|warning) (\w+: .*?)(?: \[.*\])?$");

pub fn source_in(line: &str) -> Option<(String, usize)> {
    let c = RES_AT.captures(line)?;
    Some((c[1].into(), c[2].parse::<usize>().ok()?.saturating_sub(1)))
}

/// One output line to a log message. `open` remembers whether an error block is being read.
pub fn parse(stream: u8, line: &str, secs: f32, open: &mut bool) -> Option<Msg> {
    let line = ANSI.replace_all(line, "").trim_end().to_string();
    if *open && line.starts_with([' ', '\t']) {
        return Some(Msg::More(stream, line.trim().into()));
    }
    *open = false;
    if line.is_empty() || line.starts_with("Godot Engine v") {
        return None;
    }
    let entry = |level, category, text: &str, source| Some(Msg::New(stream, Entry { secs, level, category, text: text.into(), detail: vec![], source }));
    if let Some(c) = BUILD.captures(&line) {
        let level = if &c[3] == "error" { Level::Error } else { Level::Warn };
        return entry(level, "Build", &c[4], Some((c[1].into(), c[2].parse::<usize>().unwrap_or(1).saturating_sub(1))));
    }
    for (head, level, cat) in [("SCRIPT ERROR: ", Level::Error, "Script"), ("USER SCRIPT ERROR: ", Level::Error, "Script"), ("USER ERROR: ", Level::Error, "Game"), ("USER WARNING: ", Level::Warn, "Game"), ("SHADER ERROR: ", Level::Error, "Shader"), ("ERROR: ", Level::Error, "Engine"), ("WARNING: ", Level::Warn, "Engine")] {
        if let Some(t) = line.strip_prefix(head) {
            *open = true;
            return entry(level, cat, t, source_in(t));
        }
    }
    entry(Level::Info, if stream == 2 { "Build" } else { "Game" }, &line, None)
}

#[derive(Default)]
pub struct Log {
    pub entries: Vec<Entry>,
    last: [Option<usize>; 3],
}

impl Log {
    pub fn push(&mut self, m: Msg) {
        match m {
            Msg::New(s, e) => {
                self.last[s as usize] = Some(self.entries.len());
                self.entries.push(e);
            }
            Msg::More(s, line) => {
                if let Some(e) = self.last[s as usize].and_then(|i| self.entries.get_mut(i)) {
                    if e.source.is_none() {
                        e.source = source_in(&line);
                    }
                    // push_error and push_warning come from game code, not the engine.
                    if line.starts_with("at: push_") {
                        e.category = "Game";
                    }
                    e.detail.push(line);
                }
            }
            Msg::Done(_) => {}
        }
    }
    pub fn note(&mut self, level: Level, text: impl Into<String>) {
        self.entries.push(Entry { secs: 0.0, level, category: "Editor", text: text.into(), detail: vec![], source: None });
    }
    pub fn clear(&mut self) {
        *self = Log::default();
    }
    pub fn count(&self, l: Level) -> usize {
        self.entries.iter().filter(|e| e.level == l).count()
    }
}

#[derive(Default)]
struct Slot {
    child: Option<Child>,
    stop: bool,
}

/// A running game. Dropping it closes the game.
pub struct Run {
    slot: Arc<Mutex<Slot>>,
    pub rx: mpsc::Receiver<Msg>,
}

fn quiet(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // no console window
    }
    c
}

/// A headless Godot that only serves code intelligence.
pub fn background_godot(godot: &Path, project: &Path, port: u16) -> std::io::Result<Child> {
    quiet(Command::new(godot).args(["--editor", "--headless", "--lsp-port", &port.to_string(), "--path"]).arg(project).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())).spawn()
}

impl Run {
    pub fn start(godot: PathBuf, project: PathBuf, extra: Vec<String>, wake: impl Fn() + Send + Sync + 'static) -> Run {
        let (tx, rx) = mpsc::channel();
        let slot = Arc::new(Mutex::new(Slot::default()));
        let (shared, wake) = (slot.clone(), Arc::new(wake));
        std::thread::spawn(move || {
            let began = Instant::now();
            let exec = |cmd: &mut Command, streams: [u8; 2]| -> Result<bool, String> {
                let mut child = {
                    let mut slot = shared.lock().unwrap();
                    if slot.stop {
                        return Ok(false);
                    }
                    let mut child = quiet(cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())).spawn().map_err(|e| e.to_string())?;
                    let pipes = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
                    slot.child = Some(child);
                    pipes
                };
                let pump = |r: &mut (dyn Read + Send), stream: u8| {
                    let (mut open, mut r, mut buf) = (false, BufReader::new(r), vec![]);
                    while r.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                        if let Some(m) = parse(stream, &String::from_utf8_lossy(&buf), began.elapsed().as_secs_f32(), &mut open) {
                            _ = tx.send(m);
                            wake();
                        }
                        buf.clear();
                    }
                };
                std::thread::scope(|s| {
                    s.spawn(|| pump(&mut child.0, streams[0]));
                    s.spawn(|| pump(&mut child.1, streams[1]));
                });
                loop {
                    let mut slot = shared.lock().unwrap();
                    if let Some(status) = slot.child.as_mut().and_then(|c| c.try_wait().ok().flatten()) {
                        return Ok(status.success());
                    }
                    drop(slot);
                    std::thread::sleep(Duration::from_millis(30));
                }
            };
            let has_cs = std::fs::read_dir(&project).is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "csproj"))));
            let built = if has_cs { exec(Command::new("dotnet").args(["build", "--nologo", "-v", "q", "-clp:NoSummary"]).current_dir(&project), [2, 2]) } else { Ok(true) };
            let end = match built {
                Ok(true) => match exec(Command::new(&godot).arg("--path").arg(&project).args(&extra), [0, 1]) {
                    Ok(_) => "Game closed".into(),
                    Err(e) => format!("Could not start Godot: {e}"),
                },
                Ok(false) => "Build stopped or failed, game not started".into(),
                Err(e) => format!("Could not run dotnet: {e}"),
            };
            _ = tx.send(Msg::Done(end));
            wake();
        });
        Run { slot, rx }
    }

    pub fn stop(&self) {
        let mut s = self.slot.lock().unwrap();
        s.stop = true;
        if let Some(c) = s.child.as_mut() {
            _ = c.kill();
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}
