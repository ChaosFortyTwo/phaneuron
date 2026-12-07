//! Tests for block rules (`rules.rs`): parsing, matching, random ticks, bad data.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::assets::Assets;
use crate::blocks::{self, Registry};
use crate::dimension::DimensionDef;
use crate::rules::{self, Action, Cond, Matcher, Rng};
use crate::world::World;

fn tmp(name: &str) -> PathBuf {
    // unique per call, so tests running in parallel never share (or delete) each other's folders
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_rules_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A tiny base game with stone, grass (tagged) and the given extra block files.
fn registry(name: &str, extra: &[(&str, &str)]) -> Registry {
    let base = tmp(name);
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    put(&base, "blocks/grass.toml", "color = \"#00aa00\"\ntags = [\"grass_like\"]\n");
    for (file, text) in extra {
        put(&base, &format!("blocks/{file}.toml"), text);
    }
    blocks::load(&Assets::with_roots(vec![base]), 8).unwrap().0
}

const SURE_DIRT: &str = "[[on_random_tick]]\nwhen = { adjacent_to = \"#grass_like\", above = \"#transparent\" }\ndo = { become = \"grass\" }\n";

fn world_with(reg: Registry) -> World {
    let mut w = World::new(Arc::new(reg), &DimensionDef::builtin(), 7);
    w.generate((0, 0));
    w.generate((1, 0));
    w
}

#[test]
fn shipped_dirt_rule_and_grass_tag_load() {
    let assets = Assets::discover();
    let (reg, _) = blocks::load(&assets, 8).unwrap();
    let dirt = &reg.blocks[reg.id_of("phaneuron:dirt").unwrap() as usize];
    assert_eq!(dirt.rules.get(rules::Trigger::RandomTick).len(), 1);
    let r = &dirt.rules.get(rules::Trigger::RandomTick)[0];
    let grass = reg.id_of("phaneuron:grass").unwrap();
    assert_eq!(r.action, Action::Become(grass));
    assert!((r.chance - 0.05).abs() < 1e-6);
    assert!(r.when.contains(&Cond::AdjacentTo(Matcher::Tag("grass_like".into()))));
    assert!(r.when.contains(&Cond::Above(Matcher::Tag("transparent".into()))));
    assert_eq!(reg.blocks[grass as usize].tags, vec!["grass_like".to_string()]);
}

#[test]
fn dirt_next_to_grass_becomes_grass_only_when_uncovered() {
    let reg = registry("spread", &[("dirt", SURE_DIRT)]);
    let (dirt, grass, stone) = (reg.id_of("phaneuron:dirt").unwrap(), reg.id_of("phaneuron:grass").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let mut rng = Rng::new(1);
    // open air at y=100: grass beside the dirt
    w.set_block(5, 100, 5, dirt);
    w.set_block(6, 100, 5, grass);
    assert!(!rules::tick_cell(&mut w, 5, 100, 5, &mut rng).is_empty());
    assert_eq!(w.get(5, 100, 5), grass);
    // covered dirt stays dirt
    w.set_block(10, 100, 5, dirt);
    w.set_block(11, 100, 5, grass);
    w.set_block(10, 101, 5, stone);
    assert!(rules::tick_cell(&mut w, 10, 100, 5, &mut rng).is_empty());
    assert_eq!(w.get(10, 100, 5), dirt);
    // dirt without grass nearby stays dirt
    w.set_block(10, 100, 12, dirt);
    assert!(rules::tick_cell(&mut w, 10, 100, 12, &mut rng).is_empty());
}

#[test]
fn adjacency_works_across_chunk_borders_and_diagonally() {
    let reg = registry("border", &[("dirt", SURE_DIRT)]);
    let (dirt, grass) = (reg.id_of("phaneuron:dirt").unwrap(), reg.id_of("phaneuron:grass").unwrap());
    let mut w = world_with(reg);
    let mut rng = Rng::new(2);
    w.set_block(15, 100, 5, dirt); // last column of chunk (0,0)
    w.set_block(16, 101, 6, grass); // first column of chunk (1,0), one up and one over: a corner
    let changed = rules::tick_cell(&mut w, 15, 100, 5, &mut rng);
    assert_eq!(w.get(15, 100, 5), grass);
    assert!(changed.contains(&(0, 0)) && changed.contains(&(1, 0)), "a border edit touches both chunks: {changed:?}");
}

#[test]
fn chance_zero_never_fires_and_random_ticks_find_the_block() {
    let never = registry("never", &[("dirt", &SURE_DIRT.replace("do =", "chance = 0.0\ndo ="))]);
    let (dirt, grass) = (never.id_of("phaneuron:dirt").unwrap(), never.id_of("phaneuron:grass").unwrap());
    let mut w = world_with(never);
    let mut rng = Rng::new(3);
    w.set_block(5, 100, 5, dirt);
    w.set_block(6, 100, 5, grass);
    for _ in 0..200 {
        assert!(rules::tick_cell(&mut w, 5, 100, 5, &mut rng).is_empty());
    }

    let sure = registry("sure", &[("dirt", SURE_DIRT)]);
    let (dirt, grass) = (sure.id_of("phaneuron:dirt").unwrap(), sure.id_of("phaneuron:grass").unwrap());
    let mut w = world_with(sure);
    w.set_block(5, 100, 5, dirt);
    w.set_block(6, 100, 5, grass);
    let changed = rules::random_tick(&mut w, (0, 0), 1, 300_000, &mut rng).changed;
    assert!(changed.contains(&(0, 0)));
    assert_eq!(w.get(5, 100, 5), grass);
}

#[test]
fn set_state_rule_changes_only_the_state() {
    let lamp = "[state.mode]\nvalues = [\"off\", \"on\"]\n\n[[on_random_tick]]\ndo = { set_state = { mode = \"on\" } }\n";
    let reg = registry("state", &[("lamp", lamp)]);
    let id = reg.id_of("phaneuron:lamp").unwrap();
    assert_eq!(reg.blocks[id as usize].rules.get(rules::Trigger::RandomTick).len(), 1);
    let mut w = world_with(reg);
    let mut rng = Rng::new(4);
    w.set_block(5, 100, 5, id);
    assert_eq!(w.state(5, 100, 5), 0);
    rules::tick_cell(&mut w, 5, 100, 5, &mut rng);
    assert_eq!(w.get(5, 100, 5), id);
    assert_eq!(w.state(5, 100, 5), 1);
}

#[test]
fn broken_rules_are_skipped_but_the_block_and_good_rules_load() {
    let bad = r#"
[[on_random_tick]]
when = { next_to = "stone" }
do = { become = "stone" }

[[on_random_tick]]
do = { become = "no_such_block" }

[[on_random_tick]]
do = { become = "stone", set_state = { a = 1 } }

[[on_random_tick]]
chance = 2.0
do = { become = "stone" }

[[on_random_tick]]
do = "tp 1 2 3"

[[on_random_tick]]
when = { above = "air" }
do = { become = "stone" }
"#;
    let reg = registry("bad", &[("weird", bad)]);
    let id = reg.id_of("phaneuron:weird").expect("the block itself still loads");
    assert_eq!(reg.blocks[id as usize].rules.get(rules::Trigger::RandomTick).len(), 1, "only the last, valid rule survives");
}

#[test]
fn tags_are_validated_and_sorted() {
    assert!(rules::valid_tag("grass_like").is_ok());
    assert!(rules::valid_tag("Upper").is_err());
    assert!(rules::valid_tag("").is_err());
    assert!(rules::valid_tag("abcdefghij12").is_ok(), "tags are always written with a #, so 12 letters are fine");
    assert!(rules::valid_tag("0").is_ok());
    let reg = registry("tags", &[("moss", "tags = [\"b_tag\", \"Bad\", \"a_tag\", \"abcdefghij12\", \"a_tag\"]\n")]);
    let moss = &reg.blocks[reg.id_of("phaneuron:moss").unwrap() as usize];
    assert_eq!(moss.tags, vec!["a_tag".to_string(), "abcdefghij12".to_string(), "b_tag".to_string()]);
}

#[test]
fn builtin_tags_and_planned_triggers() {
    let glass = "opaque = false\nsolid = true\n\n[[on_click]]\ndo = { become = \"stone\" }\n";
    let reg = registry("builtin", &[("glass", glass)]);
    let (glass, stone) = (reg.id_of("phaneuron:glass").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    assert!(Matcher::Tag("transparent".into()).matches(&reg, glass));
    assert!(!Matcher::Tag("transparent".into()).matches(&reg, stone));
    assert!(Matcher::Tag("transparent".into()).matches(&reg, 0), "air is transparent");
    assert!(Matcher::Tag("solid".into()).matches(&reg, stone));
    assert!(reg.blocks[glass as usize].rules.get(rules::Trigger::RandomTick).is_empty(), "a planned trigger does nothing yet");
}

#[test]
fn stand_in_blocks_keep_rules_working() {
    let reg = registry("standin", &[("dirt", SURE_DIRT)]);
    let dirt = reg.id_of("phaneuron:dirt").unwrap();
    let extended = reg.with_missing(&["gone:thing".to_string()]);
    assert_eq!(extended.blocks[dirt as usize].rules.get(rules::Trigger::RandomTick).len(), 1);
    assert!(extended.blocks.last().unwrap().rules.get(rules::Trigger::RandomTick).is_empty());
}

#[test]
fn rng_stays_in_range() {
    let mut r = Rng::new(9);
    for _ in 0..10_000 {
        assert!(r.below(16) < 16);
        let u = r.unit();
        assert!((0.0..1.0).contains(&u));
    }
}

// ---------------------------------------------------------------------------
// scheduled updates and `move` (falling blocks)
// ---------------------------------------------------------------------------

const FALLER: &str = "[[on_neighbor_change]]\nwhen = { below = \"air\" }\ndo = { move = \"down\" }\n";
const SLIDER: &str = "[state.mode]\nvalues = [\"a\", \"b\"]\n\n[[on_neighbor_change]]\ndo = { move = \"east\" }\n";

/// Run `ticks` game ticks starting after tick `from`; returns the last tick.
fn settle(w: &mut World, rng: &mut Rng, from: u64, ticks: u64) -> u64 {
    for t in from + 1..=from + ticks {
        w.set_clock(t);
        rules::run_scheduled(w, rng);
    }
    from + ticks
}

#[test]
fn shipped_sand_and_gravel_have_the_fall_property() {
    let (reg, _) = blocks::load(&Assets::discover(), 8).unwrap();
    for name in ["phaneuron:sand", "phaneuron:gravel"] {
        let b = &reg.blocks[reg.id_of(name).unwrap() as usize];
        assert!(b.fall, "{name} falls");
        assert!(b.rules.get(rules::Trigger::NeighborChange).is_empty() && b.rules.get(rules::Trigger::RandomTick).is_empty(), "{name} needs no rules, `fall` is a property");
        assert_eq!(b.tags, vec!["falling".to_string()]);
    }
}

#[test]
fn sand_waits_two_ticks_then_falls_onto_the_ground() {
    let reg = registry("fall", &[("sand", FALLER)]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let mut rng = Rng::new(5);
    w.set_block(5, 95, 5, stone);
    w.set_block(5, 100, 5, sand);
    assert_eq!(w.pending_updates(), 1);
    w.set_clock(1);
    assert!(rules::run_scheduled(&mut w, &mut rng).changed.is_empty(), "not due yet");
    assert_eq!(w.get(5, 100, 5), sand);
    w.set_clock(2);
    assert!(!rules::run_scheduled(&mut w, &mut rng).changed.is_empty());
    assert_eq!((w.get(5, 100, 5), w.get(5, 99, 5)), (0, sand), "one step per update");
    settle(&mut w, &mut rng, 2, 40);
    assert_eq!(w.get(5, 96, 5), sand, "it lands on the stone");
    assert_eq!(w.get(5, 97, 5), 0);
    assert_eq!(w.pending_updates(), 0, "a resting block schedules nothing");
}

#[test]
fn a_column_falls_together_when_its_support_is_removed() {
    let reg = registry("column", &[("sand", FALLER)]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let mut rng = Rng::new(6);
    w.set_block(5, 90, 5, stone);
    w.set_block(5, 95, 5, stone); // the support
    for y in 96..=98 {
        w.set_block(5, y, 5, sand);
    }
    let t = settle(&mut w, &mut rng, 0, 10);
    assert_eq!(w.get(5, 96, 5), sand, "resting: nothing moves");
    w.set_block(5, 95, 5, 0); // dig out the support
    settle(&mut w, &mut rng, t, 80);
    assert_eq!((w.get(5, 91, 5), w.get(5, 92, 5), w.get(5, 93, 5)), (sand, sand, sand));
    assert_eq!(w.get(5, 94, 5), 0);
}

#[test]
fn move_keeps_state_and_stops_at_unloaded_chunks() {
    let reg = registry("slide", &[("slider", SLIDER)]);
    let slider = reg.id_of("phaneuron:slider").unwrap();
    let mut w = world_with(reg); // chunks (0,0) and (1,0) are loaded, (2,0) is not
    let mut rng = Rng::new(7);
    w.set_cell(28, 100, 5, crate::world::Cell { id: slider, state: 1 });
    settle(&mut w, &mut rng, 0, 40);
    assert_eq!(w.get(28, 100, 5), 0);
    assert_eq!(w.get(31, 100, 5), slider, "it slid to the last loaded cell and stopped there");
    assert_eq!(w.state(31, 100, 5), 1, "the state moved along");
    assert_eq!(w.get(32, 100, 5), 0, "nothing appeared in the unloaded chunk");
    assert_eq!(w.pending_updates(), 0);
}

#[test]
fn move_is_blocked_by_other_blocks_and_by_the_world_floor() {
    let reg = registry("blocked", &[("sand", FALLER)]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let mut rng = Rng::new(8);
    w.set_block(5, 0, 5, sand); // at the very bottom: nothing below
    w.set_block(9, 100, 9, sand);
    w.set_block(9, 99, 9, stone);
    settle(&mut w, &mut rng, 0, 20);
    assert_eq!(w.get(5, 0, 5), sand);
    assert_eq!(w.get(9, 100, 9), sand);
}

#[test]
fn bad_move_rules_are_skipped() {
    let reg = registry("badmove", &[("odd", "[[on_neighbor_change]]\ndo = { move = \"sideways\" }\n\n[[on_neighbor_change]]\ndo = { move = 3 }\n")]);
    let odd = reg.id_of("phaneuron:odd").unwrap();
    assert!(reg.blocks[odd as usize].rules.get(rules::Trigger::NeighborChange).is_empty());
}

#[test]
fn many_updates_are_spread_over_ticks() {
    let reg = registry("many", &[("sand", FALLER)]);
    let sand = reg.id_of("phaneuron:sand").unwrap();
    let mut w = world_with(reg);
    let mut rng = Rng::new(9);
    let n = rules::MAX_UPDATES_PER_TICK + 500;
    for i in 0..n as i32 {
        w.set_block(i % 16, 100 + i / 256, (i / 16) % 16, sand);
    }
    assert!(w.pending_updates() >= n);
    w.set_clock(2);
    rules::run_scheduled(&mut w, &mut rng);
    assert!(w.pending_updates() > 0, "the rest waits for the next tick");
}

#[test]
fn every_trigger_is_known_to_the_block_schema() {
    // a trigger missing from the schema would still work, but the game would warn about an
    // "unknown key" for every block that uses it
    for t in rules::TRIGGERS {
        let n = t.name();
        assert!(crate::schema::BLOCK_FIELDS.iter().any(|f| f.name == n), "{n} is missing from BLOCK_FIELDS");
        assert!(crate::functions::find(n).is_some_and(|f| f.built.contains(&crate::functions::Target::Block)), "{n} is missing from the function table");
    }
}
