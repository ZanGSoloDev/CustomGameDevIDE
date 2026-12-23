//! Reads a project and reports speed and coverage. Changes nothing.
//!   cargo run --release --example measure -- <project folder>...
use editor::{api::Api, complete::*, infer::*, lexer::*, project::*};
use std::time::Instant;

fn main() {
    let api = Api::load();
    for dir in std::env::args().skip(1) {
        let t = Instant::now();
        let mut p = Project::open(std::path::Path::new(&dir));
        let open = t.elapsed();
        let t = Instant::now();
        p.reload();
        let again = t.elapsed();
        let (mut known, mut unknown, mut times) = (0, vec![], vec![]);
        for f in p.info.keys().filter(|f| matches!(Lang::of(f), Lang::Gd | Lang::Cs)) {
            let text = read(f).replace("\r\n", "\n");
            let lang = Lang::of(f);
            let toks = lex(&text, lang);
            for w in toks.windows(2) {
                // Every `.member` in the code: would we have offered it?
                if &text[w[0].0.clone()] != "." || !matches!(w[1].1, Tok::Ident | Tok::Func | Tok::Type) {
                    continue;
                }
                let name = &text[w[1].0.clone()];
                let before = &text[..w[1].0.start];
                let s = Scope { project: &p, api: &api, file: f, lang, before };
                let t = Instant::now();
                let c = complete(s, "", &Habits::default(), false);
                times.push(t.elapsed().as_secs_f32() * 1000.0);
                let line = before.lines().last().unwrap_or("");
                let listed = c.items.iter().any(|i| i.label == name);
                let ty = s.infer(chain_at_end(&before[..before.len() - 1]).unwrap_or(""));
                if listed || ty.is_some_and(|t| s.members(&t).iter().any(|m| m.name == name)) { known += 1 } else { unknown.push(format!("{} -> {name}", line.trim())) }
            }
        }
        times.sort_by(f32::total_cmp);
        let at = |q: f32| times.get((times.len() as f32 * q) as usize).copied().unwrap_or(0.0);
        println!("{}: {} files, {} scripts, {} scenes, opened in {:.0?}, refreshed in {:.0?}", p.name, p.files.len(), p.info.len(), p.scenes.len(), open, again);
        println!("  members offered: {known} of {} | suggestion time: typical {:.1} ms, slowest 1% {:.1} ms", known + unknown.len(), at(0.5), at(0.99));
        for u in unknown.iter().step_by((unknown.len() / 12).max(1)).take(12) {
            println!("    missed: {u}");
        }
    }
}
