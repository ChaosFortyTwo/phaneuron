//! Tests for health: stats, damage, healing, death, the bar, the console commands and rules.

use std::sync::Arc;

use crate::assets::Assets;
use crate::blocks::{self, Atlas, Registry};
use crate::dimension::DimensionDef;
use crate::game::Session;
use crate::save::{self, WorldMeta};
use crate::stats::Stats;
use crate::ui::{DrawList, Ui};

fn registry() -> (Arc<Registry>, Atlas) {
    let (r, a) = blocks::load(&Assets::discover(), 8).unwrap();
    (Arc::new(r), a)
}

fn meta(debug: bool) -> WorldMeta {
    WorldMeta { folder: std::env::temp_dir(), name: "T".into(), seed: 7, last_played: 0, debug_enabled: debug }
}

fn session(debug: bool) -> Session {
    let (reg, atlas) = registry();
    Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), meta(debug), None)
}

fn said(s: &Session) -> String {
    s.console.lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n").replace("\n[ERROR] ", " ")
}

fn ui() -> Ui {
    Ui { dl: DrawList::default(), w: 640.0, h: 360.0, mouse: (0.0, 0.0), click: false, time: 0.0, banner: None, crosshair: None }
}

// ---------------------------------------------------------------------------
// stats
// ---------------------------------------------------------------------------

#[test]
fn the_shipped_character_has_the_default_stats() {
    let assets = Assets::discover();
    let all = crate::character::load_all(&assets);
    let c = &all[0];
    assert_eq!(c.stats, Stats::default());
    assert_eq!(c.stats.base_hp, 100.0);
    assert!(c.stats.problem().is_none());
}

#[test]
fn stats_are_read_from_a_character_file_and_checked() {
    let dir = std::env::temp_dir().join(format!("ph_stats_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("characters")).unwrap();
    std::fs::write(
        dir.join("characters/tank.toml"),
        "name = \"Tank\"\n[stats]\nbase_hp = 250\nbase_attack = 4\ncrit_rate = 12.5\ncrit_damage = 80\n[stats.resist]\nphysical = 30\nfire = -20\nmagic = 150\n",
    )
    .unwrap();
    std::fs::write(dir.join("characters/broken.toml"), "name = \"Broken\"\n[stats]\nbase_hp = 0\n").unwrap();
    std::fs::write(dir.join("characters/odd.toml"), "name = \"Odd\"\n[stats]\ncrit_rate = 150\n").unwrap();
    let all = crate::character::load_all(&Assets::with_roots(vec![dir]));
    assert_eq!(all.len(), 1, "the two broken ones are skipped: {all:?}");
    let s = all[0].stats;
    assert_eq!((s.base_hp, s.base_attack, s.crit_rate, s.crit_damage), (250.0, 4.0, 12.5, 80.0));
    assert_eq!((s.resist.physical, s.resist.fire, s.resist.magic, s.resist.poison), (30.0, -20.0, 150.0, 0.0), "weakness and over 100% are allowed; unset means 0");
    assert!(Stats { base_attack: -1.0, ..Stats::default() }.problem().is_some());
    assert!(Stats { base_hp: f32::NAN, ..Stats::default() }.problem().is_some());
}

// ---------------------------------------------------------------------------
// health
// ---------------------------------------------------------------------------

#[test]
fn a_new_character_starts_at_full_health_and_damage_and_healing_clamp() {
    let mut s = session(false);
    assert_eq!((s.health, s.max_health(), s.health_fraction()), (100.0, 100.0, 1.0));
    assert!(s.damage(30.0));
    assert_eq!(s.health, 70.0);
    assert!((s.health_fraction() - 0.7).abs() < 1e-6);
    s.heal(500.0);
    assert_eq!(s.health, 100.0, "healing stops at the maximum");
    assert!(!s.damage(0.0), "no damage, nothing happens");
    assert!(!s.damage(f32::NAN));
    s.heal(-5.0);
    assert_eq!(s.health, 100.0);
}

#[test]
fn reaching_zero_health_means_dying_and_coming_back_at_spawn_with_full_health() {
    let mut s = session(false);
    s.player.pos = glam::Vec3::new(30.0, 40.0, 30.0);
    s.damage(60.0);
    s.damage(100.0);
    assert_eq!(s.health, 100.0, "back at full health");
    assert!((s.player.pos.x - 0.25).abs() < 0.01 && (s.player.pos.z - 0.25).abs() < 0.01, "at the spawn point: {:?}", s.player.pos);
    assert!(said(&s).contains("You died"));
    assert_eq!(s.player.vel_y, 0.0);
}

#[test]
fn debug_mode_takes_no_damage_but_can_still_heal() {
    let mut s = session(true);
    s.damage(10.0);
    assert_eq!(s.health, 90.0, "a world with debug mode enabled still starts in normal mode, where damage counts");
    s.heal(10.0);
    s.run_command("/switch");
    assert!(s.debug_mode);
    assert!(!s.damage(50.0), "no damage in debug mode");
    assert_eq!(s.health, 100.0);
    s.run_command("/damage 50");
    assert!(said(&s).contains("You take no damage in debug mode"), "{}", said(&s));
    assert_eq!(s.health, 100.0);
    s.run_command("/switch"); // back to normal mode
    s.run_command("/damage 50");
    assert_eq!(s.health, 50.0);
    s.run_command("/switch");
    s.run_command("/regen 20");
    assert_eq!(s.health, 70.0, "healing works in debug mode");
}

// ---------------------------------------------------------------------------
// the console
// ---------------------------------------------------------------------------

#[test]
fn damage_and_regen_commands_take_a_number_and_an_optional_target() {
    let mut s = session(true);
    s.run_command("/damage 25");
    assert_eq!(s.health, 75.0);
    assert!(said(&s).contains("Health: 75 / 100"), "{}", said(&s));
    s.run_command("/damage 0 10.5");
    assert_eq!(s.health, 64.5);
    assert!(said(&s).contains("Health: 64.5 / 100"), "{}", said(&s));
    s.run_command("/regen 100");
    assert_eq!(s.health, 100.0);
    assert!(said(&s).contains("Health: 100 / 100"));
    s.run_command("/damage 0 20");
    s.run_command("/regen 0 5");
    assert_eq!(s.health, 85.0);
    s.run_command("/damage 99999");
    assert_eq!(s.health, 100.0, "dying restores full health");
    assert!(said(&s).contains("You died"));
}

#[test]
fn health_commands_say_what_is_wrong() {
    let mut s = session(true);
    s.run_command("/damage");
    assert!(said(&s).contains("Usage: /damage [target] <amount>"));
    s.run_command("/regen 1 2 3");
    assert!(said(&s).contains("Usage: /regen [target] <amount>"));
    s.run_command("/damage lots");
    assert!(said(&s).contains("'lots' is not an amount"));
    s.run_command("/damage -5");
    assert!(said(&s).contains("not an amount"));
    s.run_command("/damage zombie 5");
    assert!(said(&s).contains("'zombie' is not a target"), "{}", said(&s));
    s.run_command("/regen #playable 5");
    assert!(said(&s).contains("no entity carries the tag #playable"), "{}", said(&s));
    assert_eq!(s.health, 100.0, "nothing changed");
    s.run_command("/help");
    assert!(said(&s).contains("/damage [target] <amount>") && said(&s).contains("/regen [target] <amount>"));
}

#[test]
fn exe_can_hurt_and_heal_the_character_directly() {
    let mut s = session(false);
    s.run_command("/exe 0 damage=40");
    assert_eq!(s.health, 100.0, "the console of a world without debug mode is off");
    let mut s = session(true);
    s.run_command("/exe 0 damage=40");
    assert_eq!(s.health, 60.0);
    s.run_command("/exe regen=25");
    assert_eq!(s.health, 85.0, "no target: the character");
    s.run_command("/exe 0 damage=oops");
    assert!(said(&s).contains("needs a number of 0 or more"), "{}", said(&s));
}

// ---------------------------------------------------------------------------
// rules (the example from the design)
// ---------------------------------------------------------------------------

#[test]
fn a_block_that_heals_whoever_touches_it_works_in_the_game() {
    let mut s = session(true);
    let cell = {
        let top = (0..crate::world::CH as i32).rev().find(|&y| s.world.get(4, y, 2) != 0).unwrap();
        [4, top + 5, 2]
    };
    let stone = s.world.registry.id_of("phaneuron:stone").unwrap();
    s.world.set_block(cell[0], cell[1], cell[2], stone);
    s.run_command(&format!("/exe {} {} {} on_touch=0 regen=100", cell[0], cell[1], cell[2]));
    assert!(said(&s).contains("Added 1 rule"), "{}", said(&s));
    s.damage(70.0);
    assert_eq!(s.health, 30.0);
    s.player.pos = crate::assembly::cell_feet([cell[0], cell[1] + 1, cell[2]]);
    s.update(0.05, &Default::default());
    s.update(0.05, &Default::default());
    assert_eq!(s.health, 100.0, "standing on the block healed the character");
    // and a block that hurts
    s.player.pos = glam::Vec3::new(30.0, 60.0, 30.0);
    s.update(0.05, &Default::default());
    s.run_command(&format!("/exe {} {} {} on_click damage=10", cell[0], cell[1], cell[2]));
    let hit = crate::world::Hit { cell, prev: [cell[0], cell[1] + 1, cell[2]] };
    s.do_use(hit); // normal mode: damage counts
    assert_eq!(s.health, 90.0, "using the block hurt the character");
}

// ---------------------------------------------------------------------------
// the bar and saving
// ---------------------------------------------------------------------------

/// The bar is two rectangles in the bottom left: its frame and the red fill that shrinks from the top.
fn bar_rects(s: &Session) -> Vec<(f32, f32, f32, f32)> {
    let mut u = ui();
    s.hud(&mut u);
    // quads of 4 vertices each, in draw order
    u.dl.verts.chunks(4).map(|q| {
        let xs: Vec<f32> = q.iter().map(|v| v.pos[0]).collect();
        let ys: Vec<f32> = q.iter().map(|v| v.pos[1]).collect();
        let (x0, x1) = (xs.iter().cloned().fold(f32::MAX, f32::min), xs.iter().cloned().fold(f32::MIN, f32::max));
        let (y0, y1) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
        (x0, y0, x1 - x0, y1 - y0)
    }).collect()
}

#[test]
fn the_health_bar_is_a_vertical_bar_in_the_bottom_left_that_follows_health() {
    let mut s = session(false);
    let full = bar_rects(&s);
    let fill_full = full.iter().find(|r| (r.2 - 10.0).abs() < 0.01 && (r.3 - 80.0).abs() < 0.01).expect("a 10 x 80 fill when full");
    assert!(fill_full.0 < 20.0 && fill_full.1 > 360.0 - 100.0, "bottom left: {fill_full:?}");
    assert!(fill_full.3 > fill_full.2, "vertical: taller than wide");
    s.damage(75.0);
    let part = bar_rects(&s);
    let fill = part.iter().find(|r| (r.2 - 10.0).abs() < 0.01 && (r.3 - 20.0).abs() < 0.01).expect("a quarter-high fill");
    assert!((fill.1 + fill.3 - (fill_full.1 + fill_full.3)).abs() < 0.01, "the fill shrinks toward the bottom, its bottom edge stays: {fill:?} vs {fill_full:?}");
    assert!(part.iter().any(|r| (r.3 - 82.0).abs() < 0.01), "the frame stays the same size");
}

#[test]
fn health_is_saved_and_restored_and_an_old_world_starts_at_full() {
    let (reg, atlas) = registry();
    let dir = std::env::temp_dir().join(format!("ph_health_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let meta = save::create_world_with(&dir, "H", 7, true).unwrap();
    let dim = DimensionDef::builtin();
    let mut s = Session::start(reg.clone(), &dim, &crate::tests::chr(), atlas.info(), meta.clone(), None);
    s.damage(35.0);
    s.save().unwrap();
    let saved = save::load_world(&meta, &reg, &dim.folder_name()).unwrap();
    assert_eq!(saved.player.and_then(|p| p.health), Some(65.0));
    let s2 = Session::start(saved.registry.clone(), &dim, &crate::tests::chr(), atlas.info(), meta.clone(), Some(saved));
    assert_eq!(s2.health, 65.0);

    // a saved value of 0, or too high, or nonsense never leaves the character dead or overhealed
    for (given, expected) in [(Some(0.0), 100.0), (Some(9999.0), 100.0), (Some(f32::NAN), 100.0), (None, 100.0), (Some(1.5), 1.5)] {
        let mut saved = save::load_world(&meta, &reg, &dim.folder_name()).unwrap();
        saved.player = saved.player.map(|p| save::PlayerSave { health: given, ..p });
        let s3 = Session::start(saved.registry.clone(), &dim, &crate::tests::chr(), atlas.info(), meta.clone(), Some(saved));
        assert_eq!(s3.health, expected, "saved {given:?}");
    }
}

#[test]
fn the_debug_screen_shows_health() {
    let (s, _, cfg) = {
        let (s, a, c) = crate::tests::test_session();
        (s, a, c)
    };
    let text = s.debug_lines(60.0, &cfg).join("\n");
    assert!(text.contains("Health: 100 / 100"), "{text}");
}
