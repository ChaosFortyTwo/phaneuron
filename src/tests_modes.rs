//! Tests for normal mode and debug mode, hardness and the "enable debug mode" world option.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::assets::Assets;
use crate::blocks::{self, Atlas, Registry};
use crate::dimension::DimensionDef;
use crate::game::{Interaction, Session};
use crate::input::Input;
use crate::save::{self, WorldMeta};
use crate::world::{Hit, CH};

fn tmp(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_modes_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// Blocks: stone, `soft` (breaks at once), `slow` (2 s), `rock` (unbreakable).
fn registry(name: &str) -> (Arc<Registry>, Atlas) {
    let base = tmp(name);
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    put(&base, "blocks/soft.toml", "color = \"#00ff00\"\n");
    put(&base, "blocks/slow.toml", "color = \"#ffff00\"\nhardness = 2.0\n");
    put(&base, "blocks/rock.toml", "color = \"#222222\"\nhardness = -1\n");
    let (r, a) = blocks::load(&Assets::with_roots(vec![base]), 8).unwrap();
    (Arc::new(r), a)
}

fn meta(debug: bool) -> WorldMeta {
    WorldMeta { folder: std::env::temp_dir(), name: "T".into(), seed: 7, last_played: 0, debug_enabled: debug }
}

fn session(name: &str, debug_world: bool) -> Session {
    let (reg, atlas) = registry(name);
    Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), meta(debug_world), None)
}

/// Put `block` at a free spot above the ground and aim at it. Returns the cell.
fn aim_at(s: &mut Session, block: &str, x: i32) -> [i32; 3] {
    let id = s.world.registry.id_of(block).unwrap();
    let top = (0..CH as i32).rev().find(|&y| s.world.get(x, y, 2) != 0).unwrap_or(10);
    let cell = [x, top + 5, 2];
    s.world.set_block(cell[0], cell[1], cell[2], id);
    s.target = Some(Hit { cell, prev: [cell[0], cell[1] + 1, cell[2]] });
    cell
}

fn hold() -> Input {
    Input { left_held: true, ..Input::default() }
}

fn is_break(i: Option<Interaction>) -> bool {
    matches!(i, Some(Interaction::Break(_)))
}

#[test]
fn breaking_takes_the_hardness_time_while_the_button_is_held() {
    let mut s = session("hold", false);
    aim_at(&mut s, "phaneuron:slow", 2);
    assert_eq!(s.break_progress(), None);
    for i in 0..3 {
        assert!(!is_break(s.plan_interaction(0.25, &hold())), "frame {i}: not done yet");
        let p = s.break_progress().unwrap();
        assert!((p - (i as f32 + 1.0) * 0.125).abs() < 1e-4, "progress {p}");
    }
    assert!(!is_break(s.plan_interaction(0.25, &hold())), "1.0 s of 2.0 s");
    assert!(!is_break(s.plan_interaction(0.25, &hold())));
    assert!(!is_break(s.plan_interaction(0.25, &hold())));
    assert!(!is_break(s.plan_interaction(0.25, &hold())), "1.75 s of 2.0 s");
    assert!(s.break_progress().unwrap() > 0.85);
    assert!(is_break(s.plan_interaction(0.25, &hold())), "2.0 s: it breaks");
    assert_eq!(s.break_progress(), None, "and the bar is gone");
}

#[test]
fn letting_go_or_aiming_elsewhere_starts_over() {
    let mut s = session("reset", false);
    let a = aim_at(&mut s, "phaneuron:slow", 2);
    let b = aim_at(&mut s, "phaneuron:slow", 6);
    s.target = Some(Hit { cell: a, prev: [a[0], a[1] + 1, a[2]] });
    for _ in 0..6 {
        s.plan_interaction(0.25, &hold());
    }
    assert!(s.break_progress().unwrap() > 0.7);
    // let go for one frame
    s.plan_interaction(0.05, &Input::default());
    assert_eq!(s.break_progress(), None);
    // hold again: starts from zero
    for _ in 0..6 {
        assert!(!is_break(s.plan_interaction(0.25, &hold())));
    }
    // aim at the other block: the progress does not carry over
    s.target = Some(Hit { cell: b, prev: [b[0], b[1] + 1, b[2]] });
    assert!(!is_break(s.plan_interaction(0.25, &hold())));
    assert!(s.break_progress().unwrap() < 0.2);
}

#[test]
fn hardness_zero_breaks_at_once_and_minus_one_never() {
    let mut s = session("extremes", false);
    aim_at(&mut s, "phaneuron:soft", 2);
    assert!(is_break(s.plan_interaction(0.016, &Input { click: true, left_held: true, ..Input::default() })));
    aim_at(&mut s, "phaneuron:rock", 4);
    for _ in 0..200 {
        assert!(!is_break(s.plan_interaction(0.25, &hold())), "unbreakable stays");
    }
    assert_eq!(s.break_progress(), None);
}

#[test]
fn placing_still_works_and_holding_break_wins() {
    let mut s = session("place", false);
    aim_at(&mut s, "phaneuron:slow", 2);
    let right = Input { right_click: true, ..Input::default() };
    assert!(matches!(s.plan_interaction(0.016, &right), Some(Interaction::Place(_))));
    let both = Input { right_click: true, left_held: true, ..Input::default() };
    assert!(!matches!(s.plan_interaction(0.016, &both), Some(Interaction::Place(_))), "while breaking, no placing");
}

#[test]
fn debug_mode_breaks_everything_at_once_except_the_bottom_layer() {
    let mut s = session("debug_break", true);
    s.run_command("/switch");
    assert!(s.debug_mode);
    let click = Input { click: true, left_held: true, ..Input::default() };
    for block in ["phaneuron:slow", "phaneuron:rock"] {
        aim_at(&mut s, block, 2);
        assert!(is_break(s.plan_interaction(0.016, &click)), "{block} breaks at once in debug mode");
    }
    s.target = Some(Hit { cell: [2, 0, 2], prev: [2, 1, 2] });
    assert!(!is_break(s.plan_interaction(0.016, &click)), "the bottom layer stays, even in debug mode");
    // and normal mode again
    s.run_command("/switch");
    aim_at(&mut s, "phaneuron:slow", 2);
    assert!(!is_break(s.plan_interaction(0.016, &click)));
}

#[test]
fn every_world_starts_in_normal_mode_and_switch_toggles_debug_mode() {
    let mut s = session("switch", true);
    assert!(!s.debug_mode && !s.player.flying, "normal mode: no flying");
    s.run_command("/switch");
    assert!(s.debug_mode && s.player.flying);
    assert!(s.debug_lines(60.0, &crate::config::Config::load(&Assets::with_roots(vec!["assets".into()])).unwrap()).join("\n").contains("Mode: DEBUG"));
    s.run_command("/switch");
    assert!(!s.debug_mode && !s.player.flying);
    // a new session of the same world starts in normal mode again
    s.run_command("/switch");
    let (reg, atlas) = registry("switch2");
    let again = Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), meta(true), None);
    assert!(!again.debug_mode && !again.player.flying);
}

#[test]
fn without_the_option_the_console_does_nothing() {
    let mut s = session("locked", false);
    let before = s.player.pos;
    s.run_command("/switch");
    s.run_command("/tp 10 40 10");
    assert!(!s.debug_mode && !s.player.flying, "/switch is refused");
    assert_eq!(s.player.pos, before, "/tp is refused too");
}

#[test]
fn the_debug_option_is_saved_with_the_world() {
    let dir = tmp("flag");
    let off = save::create_world_with(&dir, "Off", 1, false).unwrap();
    let on = save::create_world_with(&dir, "On", 2, true).unwrap();
    assert!(!off.debug_enabled && on.debug_enabled);
    let listed = save::list_worlds(&dir);
    assert_eq!(listed.iter().find(|m| m.name == "On").map(|m| m.debug_enabled), Some(true));
    assert_eq!(listed.iter().find(|m| m.name == "Off").map(|m| m.debug_enabled), Some(false));

    // saving the world keeps the option
    let (reg, atlas) = registry("flag_reg");
    let mut s = Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), on.clone(), None);
    s.save().unwrap();
    let again = save::list_worlds(&dir);
    assert_eq!(again.iter().find(|m| m.name == "On").map(|m| m.debug_enabled), Some(true));

    // a world file from before the option has no value: that means off
    put(&dir, "Old/world.toml", "name = \"Old\"\nseed = 5\ncreated = 1\nlast_played = 1\n");
    let old = save::list_worlds(&dir);
    assert_eq!(old.iter().find(|m| m.name == "Old").map(|m| m.debug_enabled), Some(false));
}

#[test]
fn hardness_is_read_checked_and_shipped() {
    let base = tmp("hardness");
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    put(&base, "blocks/bad.toml", "color = \"#808080\"\nhardness = -5\n");
    put(&base, "blocks/ok.toml", "color = \"#808080\"\nhardness = 1.5\n");
    let (reg, _) = blocks::load(&Assets::with_roots(vec![base]), 8).unwrap();
    let h = |n: &str| reg.blocks[reg.id_of(n).unwrap() as usize].hardness;
    assert_eq!((h("phaneuron:ok"), h("phaneuron:bad"), h("phaneuron:stone")), (1.5, 0.0, 0.0), "an invalid value falls back to instant");

    let (shipped, _) = blocks::load(&Assets::discover(), 8).unwrap();
    let s = |n: &str| shipped.blocks[shipped.id_of(n).unwrap() as usize].hardness;
    assert!(s("phaneuron:stone") > s("phaneuron:dirt"), "stone takes longer than dirt");
    assert!(["dirt", "grass", "sand", "gravel", "stone"].iter().all(|b| s(&format!("phaneuron:{b}")) > 0.0));
}
