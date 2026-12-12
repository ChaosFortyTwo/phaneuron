//! Tests for the shared function table, the new triggers, `/exe` and `/clear`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::Vec3;

use crate::assets::Assets;
use crate::blocks::{self, Atlas, Registry};
use crate::dimension::DimensionDef;
use crate::exe::{self, Clause, Ctx, Subject};
use crate::functions::{self, Kind, Target};
use crate::game::{Interaction, Session};
use crate::input::Input;
use crate::rules::{self, Action, Actor, Cond, Effect, Rng, TpTarget, Trigger};
use crate::save::{self, WorldMeta};
use crate::world::{Hit, World, CH};

fn tmp(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_exe_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// stone, grass (#grass_like), door (toggles `open` on click), lamp (3-valued `level`),
/// pad (teleports the character that touches it), plate (counts touches), mat (leaves sand when
/// broken), sand (falls).
fn registry(name: &str) -> (Arc<Registry>, Atlas) {
    let base = tmp(name);
    put(&base, "blocks/stone.toml", "color = \"#808080\"\nhardness = 1\n");
    put(&base, "blocks/grass.toml", "color = \"#00aa00\"\ntags = [\"grass_like\"]\n");
    put(&base, "blocks/sand.toml", "color = \"#ddcc88\"\nfall = true\n");
    put(&base, "blocks/door.toml", "color = \"#aa7733\"\n[state.open]\nvalues = [\"no\", \"yes\"]\n\n[[on_click]]\ndo = { toggle_state = \"open\" }\n");
    put(&base, "blocks/lamp.toml", "color = \"#ffffaa\"\n[state.level]\nvalues = [\"a\", \"b\", \"c\"]\n");
    put(&base, "blocks/pad.toml", "color = \"#ff00ff\"\n\n[[on_touch]]\nactor = \"0\"\ndo = { tp = \"0 80 0\" }\n");
    put(&base, "blocks/plate.toml", "color = \"#00ffff\"\n[state.n]\nvalues = [\"0\", \"1\", \"2\", \"3\", \"4\", \"5\"]\n\n[[on_touch]]\ndo = { toggle_state = \"n\" }\n");
    put(&base, "entities/dummy.toml", "name = \"Dummy\"\ntags = [\"dummy\"]\n[stats]\nbase_hp = 50\n");
    put(&base, "blocks/mat.toml", "color = \"#222222\"\n\n[[on_break]]\ndo = { become = \"sand\" }\n");
    let (r, a) = blocks::load(&Assets::with_roots(vec![base]), 8).unwrap();
    (Arc::new(r), a)
}

fn world_of(reg: Arc<Registry>) -> World {
    let mut w = World::new(reg, &DimensionDef::builtin(), 7);
    w.generate((0, 0));
    w.generate((1, 0));
    w
}

fn tokens(line: &str) -> Vec<String> {
    exe::tokenize(line).unwrap()
}

fn ctx() -> Ctx<'static> {
    Ctx { player_cell: [10, 60, 10], assembly_ids: &[], entities: &exe::no_entities }
}

fn run_exe(w: &mut World, line: &str) -> Result<exe::Report, String> {
    exe::exe(w, &mut Rng::new(1), &ctx(), &tokens(line))
}

fn id(reg: &Registry, name: &str) -> u16 {
    reg.id_of(&format!("phaneuron:{name}")).unwrap()
}

// ---------------------------------------------------------------------------
// the function table
// ---------------------------------------------------------------------------

#[test]
fn names_are_unique_and_every_trigger_of_the_game_is_in_the_table() {
    let mut seen = std::collections::HashSet::new();
    for f in functions::FUNCTIONS {
        assert!(seen.insert(f.name), "{} is listed twice", f.name);
        assert!(f.built.iter().all(|t| f.targets.contains(t)), "{}: built must be a subset of targets", f.name);
    }
    for t in rules::TRIGGERS {
        let f = functions::find(t.name()).unwrap_or_else(|| panic!("{} is missing from the table", t.name()));
        assert_eq!(f.kind, Kind::Trigger);
        assert!(f.built.contains(&Target::Block));
    }
    // every function the plan names is there
    for name in [
        "light", "inventory", "hardness", "explosive", "fall", "tags", "tool", "on_click", "on_break", "on_place", "on_random_tick", "on_neighbor_change",
        "on_signal", "on_touch", "on_death", "on_spawn", "adjacent_to", "above", "light_level", "time_of_day", "in_dimension", "has_tag", "signal_frequency",
        "chance", "sees", "in_reach", "health_below", "become", "break_block", "place_block", "move", "push", "toggle_state", "set_state", "tp", "damage",
        "regen", "spawn", "explode", "open_menu", "give",
    ] {
        assert!(functions::find(name).is_some(), "{name} is not in the function table");
    }
}

#[test]
fn everything_the_table_calls_built_for_blocks_has_code() {
    let (reg, _) = registry("code");
    let lamp = id(&reg, "lamp");
    let own = &reg.blocks[lamp as usize].states;
    let table = |s: &str| toml::from_str::<toml::Table>(s).unwrap();
    let samples = [
        ("adjacent_to", "#solid"),
        ("above", "air"),
        ("below", "air"),
        ("has_tag", "#solid"),
        ("time_of_day", "day"),
        ("in_dimension", "phaneuron:base"),
    ];
    let mut checked = 0;
    for f in functions::FUNCTIONS.iter().filter(|f| f.kind == Kind::Condition && f.built.contains(&Target::Block)) {
        if f.name == "chance" {
            let t = table("chance = 0.5\ndo = { become = \"stone\" }");
            assert!(rules::compile_rule(&t, "phaneuron", &reg, own, Some(Trigger::RandomTick), "t").is_ok());
            checked += 1;
            continue;
        }
        let (_, v) = samples.iter().find(|(n, _)| *n == f.name).unwrap_or_else(|| panic!("add a sample for the condition {}", f.name));
        let t = table(&format!("when = {{ {} = \"{v}\" }}\ndo = {{ become = \"stone\" }}", f.name));
        rules::compile_rule(&t, "phaneuron", &reg, own, Some(Trigger::RandomTick), "t").unwrap_or_else(|e| panic!("{}: {e}", f.name));
        checked += 1;
    }
    let samples = [
        ("become", "stone"),
        ("move", "down"),
        ("set_state", "level=b"),
        ("toggle_state", "level"),
        ("place_block", "stone"),
        ("break_block", ""),
        ("tp", "0 80 0"),
        ("damage", "5"),
        ("regen", "5"),
        ("spawn", "dummy"),
    ];
    for f in functions::FUNCTIONS.iter().filter(|f| f.kind == Kind::Action && (f.built.contains(&Target::Block) || f.built.contains(&Target::Entity))) {
        let (_, v) = samples.iter().find(|(n, _)| *n == f.name).unwrap_or_else(|| panic!("add a sample for the action {}", f.name));
        let t = table(&format!("do = {{ {} = \"{v}\" }}", f.name));
        rules::compile_rule(&t, "phaneuron", &reg, own, Some(Trigger::Click), "t").unwrap_or_else(|e| panic!("{}: {e}", f.name));
        checked += 1;
    }
    assert!(checked >= 14, "only {checked} functions were checked");
}

#[test]
fn refusals_say_why() {
    let msg = |name: &str, t: Target| functions::check(name, t).unwrap_err();
    assert_eq!(msg("on_break", Target::Entity), "'on_break' cannot be applied to an entity");
    assert_eq!(msg("on_death", Target::Block), "'on_death' cannot be applied to a block");
    assert!(msg("on_signal", Target::Block).contains("planned but not built yet (needs signals (step 5))"));
    assert!(msg("explode", Target::Entity).contains("planned but not built yet (needs explosions (step 3))"));
    assert!(functions::check("regen", Target::Entity).is_ok() && functions::check("damage", Target::Entity).is_ok());
    assert!(msg("sparkle", Target::Block).starts_with("unknown function 'sparkle'. Known functions:"));
    assert!(functions::check("on_touch", Target::Block).is_ok());
    assert!(functions::check("tp", Target::Entity).is_ok());
    let r = functions::reference_markdown();
    assert!(r.contains("`explode`") && r.contains("planned, needs explosions (step 3)"));
}

// ---------------------------------------------------------------------------
// triggers, conditions and actions from block files
// ---------------------------------------------------------------------------

#[test]
fn the_new_triggers_load_from_block_files() {
    let (reg, _) = registry("triggers");
    let rules_of = |n: &str, t: Trigger| reg.blocks[id(&reg, n) as usize].rules.get(t).len();
    assert_eq!(rules_of("door", Trigger::Click), 1);
    assert_eq!(rules_of("pad", Trigger::Touch), 1);
    assert_eq!(rules_of("mat", Trigger::Break), 1);
    assert_eq!(reg.blocks[id(&reg, "pad") as usize].rules.get(Trigger::Touch)[0].actor, rules::ActorFilter::Character);
    assert_eq!(reg.blocks[id(&reg, "pad") as usize].rules.get(Trigger::Touch)[0].action, Action::Tp(TpTarget::parse(&["0", "80", "0"]).unwrap()));
}

#[test]
fn planned_triggers_and_actions_in_files_are_skipped_with_a_reason() {
    let base = tmp("planned");
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    put(&base, "blocks/odd.toml", "color = \"#808080\"\n\n[[on_signal]]\ndo = { become = \"stone\" }\n\n[[on_random_tick]]\ndo = { explode = 5 }\n\n[[on_random_tick]]\ndo = { tp = \"0 1 2\" }\n\n[[on_click]]\ndo = { become = \"stone\" }\n");
    let (reg, _) = blocks::load(&Assets::with_roots(vec![base]), 8).unwrap();
    let odd = &reg.blocks[id(&reg, "odd") as usize];
    assert!(!odd.rules.any(Trigger::RandomTick), "explode is planned and tp needs someone who triggered it");
    assert!(odd.rules.any(Trigger::Click), "the valid rule survives");
    let own = &odd.states;
    let t = |s: &str| toml::from_str::<toml::Table>(s).unwrap();
    let e = rules::compile_rule(&t("do = { explode = 5 }"), "phaneuron", &reg, own, Some(Trigger::Click), "x").unwrap_err();
    assert!(e.contains("'explode' for blocks is planned but not built yet (needs explosions (step 3))"), "{e}");
    let e = rules::compile_rule(&t("do = { tp = \"0 1 2\" }"), "phaneuron", &reg, own, Some(Trigger::RandomTick), "x").unwrap_err();
    assert!(e.contains("needs an entity to act on"), "{e}");
    let e = rules::compile_rule(&t("do = { become = \"stone\" }\nactor = \"0\""), "phaneuron", &reg, own, Some(Trigger::RandomTick), "x").unwrap_err();
    assert!(e.contains("'actor' only works"), "{e}");
}

#[test]
fn new_conditions_hold_when_they_should() {
    let (reg, _) = registry("conds");
    let (stone, grass) = (id(&reg, "stone"), id(&reg, "grass"));
    let mut w = world_of(reg.clone());
    w.set_block(5, 100, 5, stone);
    let own = &reg.blocks[stone as usize].states;
    let compile = |when: &str| {
        let t = toml::from_str::<toml::Table>(&format!("when = {{ {when} }}\ndo = {{ become = \"grass\" }}")).unwrap();
        rules::compile_rule(&t, "phaneuron", &reg, own, Some(Trigger::RandomTick), "t").unwrap()
    };
    let fires = |w: &mut World, when: &str| {
        w.set_block(5, 100, 5, stone);
        let r = compile(when);
        let mut fx = Vec::new();
        rules::run_list(w, [5, 100, 5], stone, Some(Trigger::RandomTick), &[r], &mut Rng::new(1), None, &mut fx);
        w.get(5, 100, 5) == grass
    };
    w.set_hour(10.0);
    assert!(fires(&mut w, "time_of_day = \"day\""));
    assert!(!fires(&mut w, "time_of_day = \"night\""));
    w.set_hour(23.5);
    assert!(fires(&mut w, "time_of_day = \"22-2\""), "a range over midnight");
    assert!(fires(&mut w, "time_of_day = \"night\""));
    w.set_hour(12.0);
    assert!(!fires(&mut w, "time_of_day = \"22-2\""));
    assert!(fires(&mut w, "in_dimension = \"phaneuron:base\""));
    assert!(!fires(&mut w, "in_dimension = \"phaneuron:nether\""));
    assert!(fires(&mut w, "has_tag = \"#solid\""));
    assert!(!fires(&mut w, "has_tag = \"#grass_like\""));
    assert_eq!(compile("time_of_day = \"20-23.5\"").when, vec![Cond::TimeOfDay(20.0, 23.5)]);
}

#[test]
fn new_actions_do_what_they_say() {
    let (reg, _) = registry("actions");
    let (stone, lamp, sand) = (id(&reg, "stone"), id(&reg, "lamp"), id(&reg, "sand"));
    let mut w = world_of(reg.clone());
    let mut rng = Rng::new(2);
    let run = |w: &mut World, rng: &mut Rng, at: [i32; 3], block: u16, action: &str| {
        let t = toml::from_str::<toml::Table>(&format!("do = {{ {action} }}")).unwrap();
        let rule = rules::compile_rule(&t, "phaneuron", &reg, &reg.blocks[block as usize].states, Some(Trigger::Click), "t").unwrap();
        rules::run_list(w, at, block, Some(Trigger::Click), &[rule], rng, Some(Actor::Character), &mut Vec::new());
    };
    // toggle_state walks through three values and wraps
    w.set_block(5, 100, 5, lamp);
    let levels: Vec<u16> = (0..4).map(|_| { run(&mut w, &mut rng, [5, 100, 5], lamp, "toggle_state = \"level\""); w.state(5, 100, 5) }).collect();
    assert_eq!(levels, vec![1, 2, 0, 1]);
    // place_block goes above by default, only into air, and takes an offset
    run(&mut w, &mut rng, [5, 100, 5], lamp, "place_block = \"stone\"");
    assert_eq!(w.get(5, 101, 5), stone);
    run(&mut w, &mut rng, [5, 100, 5], lamp, "place_block = \"sand\"");
    assert_eq!(w.get(5, 101, 5), stone, "not into an occupied cell");
    run(&mut w, &mut rng, [5, 100, 5], lamp, "place_block = \"sand 2 0 0\"");
    assert_eq!(w.get(7, 100, 5), sand);
    // break_block, default above; the bottom layer is safe
    run(&mut w, &mut rng, [5, 100, 5], lamp, "break_block = \"\"");
    assert_eq!(w.get(5, 101, 5), 0);
    w.set_block(5, 1, 5, lamp);
    run(&mut w, &mut rng, [5, 1, 5], lamp, "break_block = \"0 -1 0\"");
    assert_ne!(w.get(5, 0, 5), 0, "y = 0 stays");
}

#[test]
fn teleport_rules_leave_an_effect_for_the_right_actor_only() {
    let (reg, _) = registry("tp");
    let pad = id(&reg, "pad");
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, pad);
    let mut fx = Vec::new();
    rules::run_trigger(&mut w, [5, 100, 5], &mut Rng::new(3), Trigger::Touch, None, &mut fx);
    assert!(fx.is_empty(), "nobody touched it");
    rules::run_trigger(&mut w, [5, 100, 5], &mut Rng::new(3), Trigger::Touch, Some(Actor::Character), &mut fx);
    assert_eq!(fx, vec![Effect::Teleport(TpTarget::parse(&["0", "80", "0"]).unwrap())]);
    assert_eq!(TpTarget::parse(&["~", "~2", "5"]).unwrap().resolve(Vec3::new(1.0, 2.0, 3.0)), (1.0, Some(4.0), 5.0));
    assert!(TpTarget::parse(&["1"]).is_err() && TpTarget::parse(&["a", "b"]).is_err());
}

// ---------------------------------------------------------------------------
// /exe: parsing and targets
// ---------------------------------------------------------------------------

#[test]
fn the_command_line_is_split_by_names_not_by_position() {
    assert_eq!(tokens("tp=\"0 80 0\" a  b"), vec!["tp=0 80 0", "a", "b"]);
    assert!(exe::tokenize("say \"oops").is_err());
    let (t, c) = exe::split_target(&tokens("0 55 9 adjacent_to=#grass_like on_touch=0 become=stone"));
    assert_eq!(t, vec!["0", "55", "9"]);
    assert_eq!(c.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["adjacent_to", "on_touch", "become"], "the order of the clauses is free");
    let (t, c) = exe::split_target(&tokens("on_break become=stone"));
    assert!(t.is_empty() && c.len() == 2);
    let (t, c) = exe::split_target(&tokens("0 55 9 list"));
    assert_eq!((t.len(), c[0].name.as_str(), c[0].value.clone()), (3, "list", None));
    let (_, c) = exe::split_target(&tokens("tp=\"0 80 0\""));
    assert_eq!(c[0].text(), "tp=\"0 80 0\"", "the text reads back the same");
    let (_, c) = exe::split_target(&tokens("on_touch=0"));
    assert_eq!(c[0], Clause { name: "on_touch".into(), value: Some("0".into()) });
}

#[test]
fn targets_are_blocks_the_character_or_entities() {
    let clauses = |s: &str| exe::split_target(&tokens(s)).1;
    let sub = |target: &[&str], line: &str| exe::resolve_subject(&target.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &clauses(line), &ctx());
    assert_eq!(sub(&["0", "55", "9"], "become=stone"), Ok(Subject::Block([0, 55, 9])));
    assert_eq!(sub(&["~", "~1", "-2"], "become=stone"), Ok(Subject::Block([10, 61, -2])), "~ is relative to the player's cell");
    assert_eq!(sub(&["0"], "tp=0,80,0"), Ok(Subject::Character));
    assert!(sub(&["0", "55"], "become=stone").is_err());
    assert!(sub(&["1", "x", "3"], "become=stone").unwrap_err().contains("three whole numbers"));
    assert!(sub(&["#hostile"], "tp=0,80,0").unwrap_err().contains("tags as targets need entities"));
    assert!(sub(&["abcdefghij12"], "tp=0,80,0").unwrap_err().contains("no entity has the id"));
    assert!(sub(&["zombie"], "tp=0,80,0").is_err());
    let with_ids = Ctx { player_cell: [0, 0, 0], assembly_ids: &["abcdefghij12".to_string()], entities: &exe::no_entities };
    assert_eq!(exe::resolve_subject(&["abcdefghij12".to_string()], &[], &with_ids), Ok(Subject::Assembly("abcdefghij12".into())));
    // no target: the character when the function works on entities, else "no valid target"
    assert_eq!(sub(&[], "tp=0,80,0"), Ok(Subject::Character));
    assert_eq!(sub(&[], "become=stone"), Err("no valid target".into()));
    assert_eq!(sub(&[], "tool=1"), Err("no valid target: you are not holding an item".into()), "items would be next, and there are none");
}

// ---------------------------------------------------------------------------
// /exe: on blocks
// ---------------------------------------------------------------------------

#[test]
fn exe_adds_a_rule_to_one_block_that_the_file_does_not_have() {
    let (reg, _) = registry("add");
    let stone = id(&reg, "stone");
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, stone);
    w.set_block(6, 100, 5, stone);
    let r = run_exe(&mut w, "5 100 5 on_touch=0 tp=0,70,0").unwrap();
    assert!(r.lines[0].contains("Added 1 rule"), "{:?}", r.lines);
    let mut fx = Vec::new();
    rules::run_trigger(&mut w, [5, 100, 5], &mut Rng::new(1), Trigger::Touch, Some(Actor::Character), &mut fx);
    assert_eq!(fx, vec![Effect::Teleport(TpTarget::parse(&["0", "70", "0"]).unwrap())]);
    let mut fx = Vec::new();
    rules::run_trigger(&mut w, [6, 100, 5], &mut Rng::new(1), Trigger::Touch, Some(Actor::Character), &mut fx);
    assert!(fx.is_empty(), "the block next to it has no such rule");
    // the filter: on_touch=0 is for the character only
    let mut fx = Vec::new();
    rules::run_trigger(&mut w, [5, 100, 5], &mut Rng::new(1), Trigger::Touch, None, &mut fx);
    assert!(fx.is_empty());
}

#[test]
fn the_example_from_the_design_works_now_that_health_exists() {
    let (reg, _) = registry("example");
    let stone = id(&reg, "stone");
    let mut w = world_of(reg);
    w.set_block(0, 55, 9, stone);
    run_exe(&mut w, "0 55 9 on_touch=0 regen=100").unwrap();
    let mut fx = Vec::new();
    rules::run_trigger(&mut w, [0, 55, 9], &mut Rng::new(1), Trigger::Touch, Some(Actor::Character), &mut fx);
    assert_eq!(fx, vec![Effect::Heal(100.0)], "touching the block heals the character by 100");
    let mut fx = Vec::new();
    rules::run_trigger(&mut w, [0, 55, 9], &mut Rng::new(1), Trigger::Touch, None, &mut fx);
    assert!(fx.is_empty(), "nobody touched it");
    run_exe(&mut w, "0 55 9 on_click damage=5").unwrap();
    assert!(run_exe(&mut w, "0 55 9 on_click damage=lots").unwrap_err().contains("needs a number of 0 or more"));
    assert!(run_exe(&mut w, "0 55 9 on_click damage=-3").unwrap_err().contains("needs a number of 0 or more"));
    // something that still waits for a later step is refused with the reason
    let e = run_exe(&mut w, "0 55 9 on_touch=0 explode=5").unwrap_err();
    assert!(e.contains("'explode' for blocks is planned but not built yet (needs explosions (step 3))"), "{e}");
}

#[test]
fn exe_refuses_what_cannot_work_with_clear_messages() {
    let (reg, _) = registry("refuse");
    let stone = id(&reg, "stone");
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, stone);
    let err = |w: &mut World, line: &str| run_exe(w, line).unwrap_err();
    assert_eq!(err(&mut w, "0 on_break become=stone"), "'on_break' cannot be applied to an entity", "the character cannot break things");
    assert!(err(&mut w, "5 100 5 on_death become=stone").contains("cannot be applied to a block"));
    assert!(err(&mut w, "5 100 5 on_signal become=stone").contains("planned but not built yet (needs signals (step 5))"));
    assert!(err(&mut w, "5 100 5 on_random_tick tp=0,80,0").contains("needs an entity to act on"));
    assert!(err(&mut w, "5 100 5 on_random_tick=0 become=stone").contains("takes no value"));
    assert!(err(&mut w, "5 100 5 on_click on_touch become=stone").contains("only one trigger"));
    assert!(err(&mut w, "5 100 5 on_click").contains("nothing to do"));
    assert!(err(&mut w, "5 100 5 on_click sparkle=1").contains("unknown function 'sparkle'"));
    assert!(err(&mut w, "5 100 5 hardness=3").contains("is a property"));
    assert!(err(&mut w, "5 100 5 on_click adjacent_to become=stone").contains("needs a value"));
    assert!(err(&mut w, "5 100 5 on_click become=nonsense").contains("unknown block 'nonsense'"));
    assert!(err(&mut w, "5 100 5 on_click list become=stone").contains("stands alone"));
    assert!(err(&mut w, "5 101 5 become=stone").contains("no block at 5 101 5"));
    assert!(err(&mut w, "900 100 900 become=stone").contains("not loaded"));
    assert!(err(&mut w, "").contains("Usage"));
    assert!(err(&mut w, "abcdefghij12 become=stone").contains("no entity has the id"));
    assert!(w.custom.get([5, 100, 5]).is_none(), "refused commands store nothing");
}

#[test]
fn without_a_trigger_the_action_runs_once_now() {
    let (reg, _) = registry("now");
    let (stone, sand, grass) = (id(&reg, "stone"), id(&reg, "sand"), id(&reg, "grass"));
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, stone);
    let r = run_exe(&mut w, "5 100 5 become=sand").unwrap();
    assert_eq!(w.get(5, 100, 5), sand);
    assert!(!r.changed.is_empty());
    // a condition that does not hold means nothing happens
    let r = run_exe(&mut w, "5 100 5 below=#solid become=stone").unwrap_err_or_report();
    assert!(r.contains("Nothing happened"), "{r}");
    assert_eq!(w.get(5, 100, 5), sand);
    w.set_block(5, 99, 5, grass);
    run_exe(&mut w, "5 100 5 below=#grass_like become=stone").unwrap();
    assert_eq!(w.get(5, 100, 5), stone);
    // the character: tp without a trigger is an effect
    let r = run_exe(&mut w, "0 tp=1,2,3").unwrap();
    assert_eq!(r.effects, vec![Effect::Teleport(TpTarget::parse(&["1", "2", "3"]).unwrap())]);
    let r = run_exe(&mut w, "tp=~,~,~5").unwrap();
    assert_eq!(r.effects.len(), 1, "no target: the character");
    assert!(run_exe(&mut w, "0 on_touch=0 tp=1,2,3").unwrap_err().contains("'on_touch' for entities is planned but not built yet"));
}

trait ReportText {
    fn unwrap_err_or_report(self) -> String;
}
impl ReportText for Result<exe::Report, String> {
    fn unwrap_err_or_report(self) -> String {
        match self {
            Ok(r) => r.lines.join("\n"),
            Err(e) => e,
        }
    }
}

#[test]
fn list_shows_file_rules_and_custom_rules() {
    let (reg, _) = registry("list");
    let door = id(&reg, "door");
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, door);
    run_exe(&mut w, "5 100 5 on_break chance=0.5 become=stone").unwrap();
    let text = run_exe(&mut w, "5 100 5 list").unwrap().lines.join("\n");
    assert!(text.contains("phaneuron:door"), "{text}");
    assert!(text.contains("on_click x1"), "{text}");
    assert!(text.contains("rules added with /exe: 1"), "{text}");
    assert!(text.contains("on_break chance=0.5 become=stone"), "{text}");
}

#[test]
fn clear_removes_rules_and_restore_brings_the_file_rules_back() {
    let (reg, _) = registry("clear");
    let (door, stone) = (id(&reg, "door"), id(&reg, "stone"));
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, door);
    run_exe(&mut w, "5 100 5 on_break become=stone").unwrap();
    run_exe(&mut w, "5 100 5 on_place become=stone").unwrap();
    let click = |w: &mut World| {
        let before = w.state(5, 100, 5);
        rules::run_trigger(w, [5, 100, 5], &mut Rng::new(1), Trigger::Click, Some(Actor::Character), &mut Vec::new());
        w.state(5, 100, 5) != before
    };
    assert!(click(&mut w), "the file rule toggles the door");

    // /clear custom: only the /exe rules go
    let r = exe::clear(&mut w, &ctx(), &tokens("custom 5 100 5")).unwrap();
    assert!(r.lines[0].contains("Removed 2 rule lines"), "{:?}", r.lines);
    assert!(w.custom.get([5, 100, 5]).is_none());
    assert!(click(&mut w), "the file rules still work");

    // /clear: everything, the file rules are switched off for this block only
    run_exe(&mut w, "5 100 5 on_break become=stone").unwrap();
    w.set_block(7, 100, 5, door);
    let r = exe::clear(&mut w, &ctx(), &tokens("5 100 5")).unwrap();
    assert!(r.lines[0].contains("switched off") && r.lines[0].contains("restore"), "{:?}", r.lines);
    assert!(!click(&mut w), "the door no longer reacts");
    assert!(rules::has_rules(&w, [7, 100, 5], door, Trigger::Click), "another door still does");
    assert!(!rules::has_rules(&w, [5, 100, 5], door, Trigger::Click));
    let listed = run_exe(&mut w, "5 100 5 list").unwrap().lines.join("\n");
    assert!(listed.contains("switched off"), "{listed}");
    // custom rules added afterwards work even while the file rules are off
    run_exe(&mut w, "5 100 5 on_click become=stone").unwrap();
    rules::run_trigger(&mut w, [5, 100, 5], &mut Rng::new(1), Trigger::Click, Some(Actor::Character), &mut Vec::new());
    assert_eq!(w.get(5, 100, 5), stone);
    // replacing the block resets everything: it is a new door with its file rules
    w.set_block(5, 100, 5, door);
    assert!(w.custom.get([5, 100, 5]).is_none(), "a new block starts clean");
    assert!(rules::has_rules(&w, [5, 100, 5], door, Trigger::Click), "and has the rules of its file again");
}

#[test]
fn a_new_block_starts_clean_and_a_state_change_keeps_the_rules() {
    let (reg, _) = registry("reset");
    let (door, lamp, stone) = (id(&reg, "door"), id(&reg, "lamp"), id(&reg, "stone"));
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, lamp);
    run_exe(&mut w, "5 100 5 on_click set_state=level=c").unwrap();
    // changing only the state keeps them
    w.set_cell(5, 100, 5, crate::world::Cell { id: lamp, state: 1 });
    assert!(w.custom.get([5, 100, 5]).is_some());
    // replacing the block drops them
    w.set_block(5, 100, 5, stone);
    assert!(w.custom.get([5, 100, 5]).is_none());
    w.set_block(5, 100, 5, lamp);
    assert!(!rules::has_rules(&w, [5, 100, 5], lamp, Trigger::Click));
    // a clear on a restored block
    w.set_block(8, 100, 5, door);
    exe::clear(&mut w, &ctx(), &tokens("8 100 5")).unwrap();
    assert!(!rules::has_rules(&w, [8, 100, 5], door, Trigger::Click));
    run_exe(&mut w, "8 100 5 restore").unwrap();
    assert!(rules::has_rules(&w, [8, 100, 5], door, Trigger::Click), "restore switches the file rules back on");
    assert!(run_exe(&mut w, "8 100 5 restore").unwrap().lines[0].contains("nothing to restore"));
    // clearing air or the character is harmless
    assert!(exe::clear(&mut w, &ctx(), &tokens("5 101 5")).is_err());
    assert!(exe::clear(&mut w, &ctx(), &[]).unwrap().lines[0].contains("Nothing to clear"));
}

#[test]
fn an_on_neighbor_change_rule_added_with_exe_starts_working_at_once() {
    let (reg, _) = registry("nbr");
    let stone = id(&reg, "stone");
    let mut w = world_of(reg);
    w.set_block(5, 100, 5, stone);
    run_exe(&mut w, "5 100 5 on_neighbor_change below=air move=down").unwrap();
    assert_eq!(w.pending_updates(), 1);
    w.set_clock(5);
    rules::run_scheduled(&mut w, &mut Rng::new(1));
    assert_eq!((w.get(5, 100, 5), w.get(5, 99, 5)), (0, stone), "the stone block fell one step");
}

// ---------------------------------------------------------------------------
// saving
// ---------------------------------------------------------------------------

#[test]
fn custom_rules_are_saved_as_text_and_checked_again_on_load() {
    let (reg, _) = registry("persist");
    let (stone, door) = (id(&reg, "stone"), id(&reg, "door"));
    let mut w = world_of(reg.clone());
    w.set_block(5, 100, 5, stone);
    w.set_block(6, 100, 5, door);
    run_exe(&mut w, "5 100 5 on_touch=0 tp=\"0 80 0\"").unwrap();
    run_exe(&mut w, "5 100 5 on_click become=sand").unwrap();
    exe::clear(&mut w, &ctx(), &tokens("6 100 5")).unwrap();
    assert!(w.custom.take_dirty());

    let saved = w.custom.to_saved(&reg);
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].at, [5, 100, 5]);
    assert_eq!(saved[0].lines, vec!["on_touch=0 tp=\"0 80 0\"".to_string(), "on_click become=sand".to_string()]);
    assert!(saved[1].file_rules_off, "{saved:?}");

    // through the file
    let dir = tmp("persist_world");
    let meta = save::create_world_with(&dir, "R", 1, true).unwrap();
    save::write_custom(&meta, "phaneuron_base", saved.clone()).unwrap();
    let text = fs::read_to_string(save::custom_path(&meta, "phaneuron_base")).unwrap();
    assert!(text.contains("[[block]]") && text.contains("on_touch=0 tp=\\\"0 80 0\\\"") || text.contains("on_touch=0 tp="), "{text}");
    let back = save::read_custom(&meta, "phaneuron_base");
    assert_eq!(back, saved);

    // into a fresh world: the rules work again
    let mut w2 = world_of(reg.clone());
    w2.set_block(5, 100, 5, stone);
    w2.set_block(6, 100, 5, door);
    w2.custom.load(back, &reg);
    assert!(rules::has_rules(&w2, [5, 100, 5], stone, Trigger::Touch));
    assert!(rules::has_rules(&w2, [5, 100, 5], stone, Trigger::Click));
    assert!(!rules::has_rules(&w2, [6, 100, 5], door, Trigger::Click), "the switched-off file rules stay off");
    let mut fx = Vec::new();
    rules::run_trigger(&mut w2, [5, 100, 5], &mut Rng::new(1), Trigger::Touch, Some(Actor::Character), &mut fx);
    assert_eq!(fx.len(), 1);

    // nothing to save: the file goes away
    save::write_custom(&meta, "phaneuron_base", Vec::new()).unwrap();
    assert!(!save::custom_path(&meta, "phaneuron_base").exists());
}

#[test]
fn lines_that_no_longer_compile_and_unknown_blocks_are_kept_not_lost() {
    let (reg, _) = registry("keep");
    let saved = vec![
        exe::SavedBlock { at: [1, 70, 1], block: "phaneuron:stone".into(), file_rules_off: false, lines: vec!["on_click become=gone_block".into(), "on_click become=sand".into()] },
        exe::SavedBlock { at: [2, 70, 2], block: "othermod:ruby".into(), file_rules_off: false, lines: vec!["on_click become=stone".into()] },
    ];
    let mut store = exe::CustomStore::default();
    store.load(saved.clone(), &reg);
    assert_eq!(store.get([1, 70, 1]).unwrap().lines.len(), 2, "both lines are kept");
    assert_eq!(store.get([1, 70, 1]).unwrap().rules_for(Trigger::Click).len(), 1, "only the valid one does anything");
    assert!(store.get([2, 70, 2]).is_none(), "an uninstalled block has no active rules");
    assert_eq!(store.to_saved(&reg), saved, "and everything is written back as it was");
}

// ---------------------------------------------------------------------------
// the game session
// ---------------------------------------------------------------------------

fn meta(debug: bool) -> WorldMeta {
    WorldMeta { folder: std::env::temp_dir(), name: "T".into(), seed: 7, last_played: 0, debug_enabled: debug }
}

fn session(name: &str, debug: bool) -> Session {
    let (reg, atlas) = registry(name);
    Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), meta(debug), None)
}

fn said(s: &Session) -> String {
    // an error that was wrapped over several lines reads as one message again
    s.console.lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n").replace("\n[ERROR] ", " ")
}

fn spot(s: &Session, x: i32) -> [i32; 3] {
    let top = (0..CH as i32).rev().find(|&y| s.world.get(x, y, 2) != 0).unwrap_or(10);
    [x, top + 5, 2]
}

fn aim(s: &mut Session, block: &str, x: i32) -> Hit {
    let cell = spot(s, x);
    let b = id(&s.world.registry.clone(), block);
    s.world.set_block(cell[0], cell[1], cell[2], b);
    let hit = Hit { cell, prev: [cell[0], cell[1] + 1, cell[2]] };
    s.target = Some(hit);
    hit
}

#[test]
fn right_click_uses_a_block_with_on_click_rules_and_sneaking_places_instead() {
    let mut s = session("use", true);
    let hit = aim(&mut s, "door", 2);
    let right = Input { right_click: true, ..Input::default() };
    assert!(matches!(s.plan_interaction(0.016, &right), Some(Interaction::Use(_))));
    assert_eq!(s.world.state(hit.cell[0], hit.cell[1], hit.cell[2]), 0);
    s.do_use(hit);
    assert_eq!(s.world.state(hit.cell[0], hit.cell[1], hit.cell[2]), 1, "the door opened");
    s.do_use(hit);
    assert_eq!(s.world.state(hit.cell[0], hit.cell[1], hit.cell[2]), 0, "and closed again");
    s.player.sneaking = true;
    assert!(matches!(s.plan_interaction(0.016, &right), Some(Interaction::Place(_))), "sneak to build against it");
    s.player.sneaking = false;
    let held = Input { right_held: true, ..Input::default() };
    s.plan_interaction(1.0, &Input::default());
    assert!(s.plan_interaction(0.016, &held).is_none(), "holding the button never builds against a usable block");
    aim(&mut s, "stone", 6);
    assert!(matches!(s.plan_interaction(0.016, &right), Some(Interaction::Place(_))), "an ordinary block is built against");
}

#[test]
fn breaking_and_placing_run_their_rules() {
    let mut s = session("breakplace", true);
    s.run_command("/switch");
    let hit = aim(&mut s, "mat", 2);
    let changed = s.do_break(hit);
    assert!(!changed.is_empty());
    let sand = id(&s.world.registry.clone(), "sand");
    assert_eq!(s.world.get(hit.cell[0], hit.cell[1], hit.cell[2]), sand, "breaking the mat left sand behind");
    // a rule added with /exe runs when that block is broken
    let hit = aim(&mut s, "stone", 6);
    s.run_command(&format!("/exe {} {} {} on_break become=sand", hit.cell[0], hit.cell[1], hit.cell[2]));
    s.do_break(hit);
    assert_eq!(s.world.get(hit.cell[0], hit.cell[1], hit.cell[2]), sand, "a rule added with /exe runs when the block is broken");
}

#[test]
fn standing_on_a_pad_triggers_on_touch_at_once_and_then_once_a_second() {
    let mut s = session("touch", true);
    let cell = spot(&s, 4);
    let plate = id(&s.world.registry.clone(), "plate");
    s.world.set_block(cell[0], cell[1], cell[2], plate);
    s.player.pos = crate::assembly::cell_feet([cell[0], cell[1] + 1, cell[2]]);
    let n = |s: &Session| s.world.state(cell[0], cell[1], cell[2]);
    for _ in 0..10 {
        s.update(0.05, &Default::default());
    }
    assert_eq!(n(&s), 1, "it fired when the contact started, and not again within half a second");
    for _ in 0..14 {
        s.update(0.05, &Default::default());
    }
    assert_eq!(n(&s), 2, "and once more after a second");
    // walking away ends the contact; coming back fires at once
    s.player.pos = crate::assembly::cell_feet([cell[0] + 6, cell[1] + 8, cell[2]]);
    s.update(0.05, &Default::default());
    s.player.pos = crate::assembly::cell_feet([cell[0], cell[1] + 1, cell[2]]);
    s.update(0.05, &Default::default());
    s.update(0.05, &Default::default());
    assert_eq!(n(&s), 3);
}

#[test]
fn a_pad_teleports_only_the_character_standing_on_it() {
    let mut s = session("padtp", true);
    let cell = spot(&s, 4);
    let pad = id(&s.world.registry.clone(), "pad");
    s.world.set_block(cell[0], cell[1], cell[2], pad);
    s.player.pos = crate::assembly::cell_feet([cell[0], cell[1] + 1, cell[2]]);
    s.update(0.05, &Default::default());
    s.update(0.05, &Default::default());
    assert!(s.player.pos.y > 70.0, "sent up to 80 world units: {:?}", s.player.pos);
}

#[test]
fn console_commands_follow_the_same_functions() {
    let mut s = session("console", true);
    let cell = spot(&s, 2);
    let stone = id(&s.world.registry.clone(), "stone");
    s.world.set_block(cell[0], cell[1], cell[2], stone);
    let at = format!("{} {} {}", cell[0], cell[1], cell[2]);
    s.run_command(&format!("/exe {at} on_touch=0 tp=0,80,0"));
    assert!(said(&s).contains("Added 1 rule"), "{}", said(&s));
    s.run_command(&format!("/exe {at} on_touch=0 explode=5"));
    assert!(said(&s).contains("'explode' for blocks is planned but not built yet (needs explosions (step 3))"), "{}", said(&s));
    assert!(s.console.lines.iter().any(|(t, _)| t.starts_with("[ERROR] ")), "errors are shown in red");
    s.run_command("/exe 0 on_break become=stone");
    assert!(said(&s).contains("'on_break' cannot be applied to an entity"));
    s.run_command("/exe become=stone");
    assert!(said(&s).contains("no valid target"));
    s.run_command(&format!("/exe {at} list"));
    assert!(said(&s).contains("rules added with /exe: 1"));
    s.run_command(&format!("/clear custom {at}"));
    assert!(said(&s).contains("Removed 1 rule line"));
    s.run_command("/exe tp=~,~,~");
    assert!(said(&s).contains("Teleported to"), "tp with no target moves the character: {}", said(&s));
    s.run_command("/spawn zombie");
    assert!(said(&s).contains("there is no entity type 'zombie'"), "{}", said(&s));
    s.run_command("/dimension x");
    assert!(said(&s).contains("/dimension is planned but not built yet"));
    s.run_command("/exe say \"unclosed");
    assert!(said(&s).contains("quote was opened"));
    s.run_command("/help");
    assert!(said(&s).contains("/exe [target]") && said(&s).contains("/clear [target]"));
}

#[test]
fn exe_and_clear_exist_only_in_worlds_with_debug_mode() {
    let mut s = session("locked", false);
    let cell = spot(&s, 2);
    let stone = id(&s.world.registry.clone(), "stone");
    s.world.set_block(cell[0], cell[1], cell[2], stone);
    s.run_command(&format!("/exe {} {} {} become=sand", cell[0], cell[1], cell[2]));
    assert_eq!(s.world.get(cell[0], cell[1], cell[2]), stone, "nothing happened");
    assert!(said(&s).contains("console is off"));
}

#[test]
fn rules_added_in_the_console_survive_saving_and_loading_a_world() {
    let (reg, atlas) = registry("sessionsave");
    let dir = tmp("sessionsave_dir");
    let meta = save::create_world_with(&dir, "Keep", 7, true).unwrap();
    let dim = DimensionDef::builtin();
    let mut s = Session::start(reg.clone(), &dim, &crate::tests::chr(), atlas.info(), meta.clone(), None);
    let cell = spot(&s, 2);
    let stone = id(&reg, "stone");
    s.world.set_block(cell[0], cell[1], cell[2], stone);
    s.run_command(&format!("/exe {} {} {} on_click become=sand", cell[0], cell[1], cell[2]));
    s.save().unwrap();
    assert!(save::custom_path(&meta, &dim.folder_name()).is_file());

    let saved = save::load_world(&meta, &reg, &dim.folder_name()).unwrap();
    let s2 = Session::start(saved.registry.clone(), &dim, &crate::tests::chr(), atlas.info(), meta, Some(saved));
    // the edit that placed the stone is part of the save, so the same block is there again
    s2.world.custom.get(cell).expect("the rule came back");
    assert_eq!(s2.world.custom.get(cell).unwrap().lines, vec!["on_click become=sand".to_string()]);
}

#[test]
fn function_problems_are_reported_before_a_missing_block() {
    let (reg, _) = registry("order");
    let mut w = world_of(reg);
    // nothing is at 0 120 9, but the function problem is the more useful thing to hear first
    let e = run_exe(&mut w, "0 120 9 on_touch=0 explode=5").unwrap_err();
    assert!(e.contains("'explode' for blocks is planned but not built yet (needs explosions (step 3))"), "{e}");
    let e = run_exe(&mut w, "0 120 9 on_death become=stone").unwrap_err();
    assert!(e.contains("cannot be applied to a block"), "{e}");
    assert!(run_exe(&mut w, "0 120 9 become=stone").unwrap_err().contains("no block at 0 120 9"), "a valid command still needs a block");
}

#[test]
fn long_messages_are_wrapped_to_fit_the_console() {
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
    let lines = exe::wrap_lines(text, 30);
    assert!(lines.len() > 2 && lines.iter().all(|l| l.chars().count() <= 30), "{lines:?}");
    assert_eq!(lines.join(" "), text, "nothing is lost");
    assert_eq!(exe::wrap_lines("short", 30), vec!["short"]);
    let mut s = session("wrap", true);
    s.run_command("/exe 5 5 5 sparkle=1");
    let said_lines: Vec<String> = s.console.lines.iter().map(|(t, _)| t.clone()).filter(|t| t.starts_with("[ERROR]")).collect();
    assert!(said_lines.len() >= 2, "the long list of known functions is wrapped: {said_lines:?}");
    assert!(said_lines.iter().all(|l| l.chars().count() <= 80), "{said_lines:?}");
}
