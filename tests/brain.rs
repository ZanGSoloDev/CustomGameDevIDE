//! Completion, go-to and rename, checked on the sample game.
use editor::{api::Api, complete::*, infer::Scope, lexer::Lang, nav::*, project::*};
use std::{collections::HashMap, path::Path, sync::LazyLock};

static API: LazyLock<Api> = LazyLock::new(Api::load);

fn sample() -> Project {
    Project::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("sample"))
}

/// Completes at the `|` in `code`, as if it were typed in `file`.
fn at(p: &Project, file: &str, code: &str, habits: &Habits) -> (Vec<Item>, String) {
    let f = p.path(file);
    let (before, after) = code.split_once('|').unwrap();
    let s = Scope { project: p, api: &API, file: &f, lang: Lang::of(&f), before };
    let c = complete(s, after, habits, false);
    (c.items, before[c.start..].into())
}

fn labels(file: &str, code: &str) -> Vec<String> {
    at(&sample(), file, code, &Habits::default()).0.into_iter().map(|i| i.label).collect()
}

const PLAYER: &str = "res://scripts/player.gd";
const MAIN: &str = "res://scripts/main.gd";

#[test]
fn node_paths_come_from_the_scene() {
    // Its own children first, then what surrounds it where it is instanced.
    assert_eq!(labels(PLAYER, "func f():\n\t$|"), ["HurtTimer", "Sprite", "Sprite/Muzzle", "..", "../UI", "../UI/ScoreLabel"]);
    assert_eq!(labels(PLAYER, "func f():\n\tget_node(\"muz|\")"), ["Sprite/Muzzle"]);
    assert_eq!(labels(MAIN, "func f():\n\t%|"), ["ScoreLabel"]);
}

#[test]
fn csharp_node_type_ranks_matching_nodes_first() {
    let mut p = sample();
    let f = p.path("res://scripts/P.cs");
    p.set_info(&f, scan("public partial class P : CharacterBody2D\n{\n}\n", Lang::Cs));
    p.scenes.values_mut().flatten().filter(|n| n.script == PLAYER).for_each(|n| n.script = "res://scripts/P.cs".into());
    let (i, _) = at(&p, "res://scripts/P.cs", "    void F()\n    {\n        GetNode<Timer>(\"|", &Habits::default());
    assert_eq!(i[0].label, "HurtTimer");
    let (i, _) = at(&p, "res://scripts/P.cs", "    void F()\n    {\n        GetNode<Timer>(\"HurtTimer\").sta|", &Habits::default());
    assert_eq!(i[0].label, "Start");
    let (i, _) = at(&p, "res://scripts/P.cs", "    public override _Phy|", &Habits::default());
    assert_eq!(i[0].insert, "void _PhysicsProcess(double delta)\n    {\n    \t\n    }");
}

#[test]
fn types_flow_through_nodes_scripts_and_calls() {
    assert_eq!(labels(PLAYER, "func f():\n\t$HurtTimer.sta|")[0], "start");
    assert_eq!(labels(PLAYER, "func f():\n\tsprite.textu|")[0], "texture");
    // Player.tscn is instanced in Main, so its script's members show up.
    assert_eq!(labels(MAIN, "func f():\n\t$Player.take|")[0], "take_damage");
    assert_eq!(labels(MAIN, "func f():\n\tvar p := $Player\n\tp.velocity.len|")[0], "length");
    assert_eq!(labels(MAIN, "func f():\n\tGameState.add|")[0], "add_score");
    assert_eq!(labels(MAIN, "func f(who: Player):\n\twho.hea|")[0], "health");
}

#[test]
fn strings_actions_files_and_groups() {
    assert_eq!(labels(PLAYER, "func f():\n\tInput.is_action_pressed(\"ju|")[0], "jump");
    assert_eq!(labels(PLAYER, "func f():\n\tInput.get_axis(\"move_left\", \"mr|")[0], "move_right");
    assert_eq!(labels(MAIN, "var s = preload(\"player|")[0], "res://scenes/player.tscn");
    assert_eq!(labels(MAIN, "func f():\n\tis_in_group(\"|"), ["heroes"]);
    assert_eq!(labels(MAIN, "# play|"), Vec::<String>::new());
    assert_eq!(labels(MAIN, "var s = \"play|"), Vec::<String>::new());
    assert_eq!(labels(MAIN, "var pla|"), Vec::<String>::new());
}

#[test]
fn stubs_give_the_signature_and_nothing_else() {
    let (i, typed) = at(&sample(), MAIN, "extends Node2D\n\nfunc _pro|", &Habits::default());
    assert_eq!((i[0].insert.as_str(), typed.as_str()), ("_process(delta: float) -> void:\n\t", "_pro"));
}

#[test]
fn habits_change_the_order() {
    let p = sample();
    let mut h = Habits::default();
    let code = "func f():\n\t$Sprite.set_|";
    let (items, _) = at(&p, PLAYER, code, &h);
    let pick = items.iter().find(|i| i.label == "set_flip_h" || i.label == "set_process").unwrap().clone();
    assert_ne!(items[0].label, pick.label);
    (0..6).for_each(|_| h.picked(&pick));
    assert_eq!(at(&p, PLAYER, code, &h).0[0].label, pick.label);
}

fn def(file: &str, needle: &str) -> Option<(String, usize)> {
    let p = sample();
    let f = p.path(file);
    let text = read(&f);
    let i = text.find(needle).unwrap() + needle.len() - 1;
    match definition(Scope { project: &p, api: &API, file: &f, lang: Lang::of(&f), before: "" }, &text, i)? {
        Target::File(f, l) => Some((p.res(&f), l + 1)),
        Target::Engine(c, m) => Some((format!("{c}.{m}"), 0)),
    }
}

#[test]
fn go_to_definition() {
    assert_eq!(def(MAIN, "$Player.take_damage"), Some((PLAYER.into(), 18)));
    assert_eq!(def(MAIN, "GameState.add_score"), Some(("res://scripts/game_state.gd".into(), 6)));
    assert_eq!(def(PLAYER, "move_and_slide"), Some(("CharacterBody2D.move_and_slide".into(), 0)));
    assert_eq!(def(PLAYER, ":= $Sprite"), Some(("res://scenes/player.tscn".into(), 8)));
    assert_eq!(def("res://src/health.h", "void damage"), Some(("res://src/health.cpp".into(), 6)));
    assert_eq!(def("res://src/health.cpp", "Health::damage"), Some(("res://src/health.h".into(), 6)));
}

#[test]
fn header_source_and_scene_switch() {
    let p = sample();
    let c = |f: &str| counterpart(&p, &p.path(f)).map(|x| p.res(&x));
    assert_eq!(c("res://src/health.h").unwrap(), "res://src/health.cpp");
    assert_eq!(c("res://src/health.cpp").unwrap(), "res://src/health.h");
    assert_eq!(c(PLAYER).unwrap(), "res://scenes/player.tscn");
}

fn rename(file: &str, needle: &str) -> Vec<(String, usize, bool)> {
    let p = sample();
    let f = p.path(file);
    let text = read(&f);
    let i = text.find(needle).unwrap() + needle.len() - 1;
    let s = Scope { project: &p, api: &API, file: &f, lang: Lang::of(&f), before: "" };
    rename_hits(s, &text, i, &HashMap::new()).map(|r| r.1).unwrap_or_default().into_iter().map(|h| (p.res(&h.file), h.line + 1, h.on)).collect()
}

#[test]
fn rename_covers_scenes_and_respects_scope() {
    assert_eq!(rename(PLAYER, "func take_damage"), [(MAIN.into(), 7, true), (PLAYER.into(), 18, true)]);
    // Wired up in the scene file, not in code.
    assert_eq!(rename(MAIN, "_on_player_health_changed"), [("res://scenes/main.tscn".into(), 17, true), (MAIN.into(), 12, true)]);
    // A parameter stays in its function.
    assert_eq!(rename(PLAYER, "(amount"), [(PLAYER.into(), 18, true), (PLAYER.into(), 19, true)]);
    // Engine names cannot be renamed.
    assert!(rename(PLAYER, "move_and_slide").is_empty());
    assert_eq!(rename("res://src/health.h", "void damage").iter().filter(|h| h.2).count(), 2);
}

#[test]
fn enums_and_unknown_types() {
    let mut p = sample();
    let f = p.path(MAIN);
    p.set_info(&f, scan("extends Node\nenum State {\n\tIDLE, # waiting\n\tRUN = 4,\n}\nenum One { A, B }\nvar x := 1\n", Lang::Gd));
    let l = |code: &str| at(&p, MAIN, code, &Habits::default()).0.into_iter().map(|i| i.label).collect::<Vec<_>>();
    assert_eq!(l("func f():\n\tvar s = State.|"), ["IDLE", "RUN"]);
    assert_eq!(l("func f():\n\tvar s = One.|"), ["A", "B"]);
    assert!(l("func f():\n\tvar s = Vector3.|").contains(&"ZERO".to_string()));
    assert!(l("func f():\n\tvar s = 3.|").is_empty());
    // Nothing is known about `thing`, so your own names are offered once you type.
    assert_eq!(l("func f(thing):\n\tthing.take|")[0], "take_damage");
    assert!(!labels(MAIN, "func f():\n\t$Player.|").contains(&"Player".to_string()));
}
