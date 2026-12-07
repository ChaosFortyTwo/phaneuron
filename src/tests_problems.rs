//! Tests for the startup problem screen: reserved entity names.

use std::fs;
use std::path::{Path, PathBuf};

use crate::assets::Assets;
use crate::input::Input;
use crate::problems::{self, Outcome, ProblemScreen};
use crate::ui::{DrawList, Ui};

fn tmp(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_prob_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn ui() -> Ui {
    Ui { dl: DrawList::default(), w: 640.0, h: 360.0, mouse: (0.0, 0.0), click: false, time: 0.0, banner: None, crosshair: None }
}

/// A base game and one mod, each with the given entity files.
fn world(name: &str, base_entities: &[&str], mod_entities: &[&str]) -> (Assets, PathBuf) {
    let game = tmp(name);
    let base = game.join("assets");
    let m = game.join("mods").join("zoo");
    put(&base, "world.toml", "");
    put(&m, "mod.toml", "id = \"zoo\"\n");
    for e in base_entities {
        put(&base, &format!("entities/{e}"), "name = \"x\"\n");
    }
    for e in mod_entities {
        put(&m, &format!("entities/{e}"), "name = \"x\"\n");
    }
    (Assets::with_roots(vec![base, m]), game)
}

#[test]
fn an_entity_called_custom_is_found_in_mods_and_the_base_game() {
    let (assets, _) = world("scan", &["custom.toml", "pig.toml"], &["CUSTOM.toml", "cow.toml", "customer.toml"]);
    let found = problems::scan(&assets);
    assert_eq!(found.len(), 2, "{found:?}");
    let base = found.iter().find(|p| p.path.to_string_lossy().contains("assets")).expect("the base game one");
    assert!(!base.removable, "the base game is never touched");
    let modded = found.iter().find(|p| p.path.to_string_lossy().contains("zoo")).expect("the mod one");
    assert!(modded.removable);
    assert!(modded.what.contains("reserved") && modded.what.to_lowercase().contains("custom"));
    assert!(modded.path.is_absolute(), "the full path is shown: {}", modded.path.display());
}

#[test]
fn names_that_only_contain_the_word_are_fine() {
    let (assets, _) = world("fine", &["pig.toml"], &["customer.toml", "custom_pig.toml", "my_custom.toml"]);
    assert!(problems::scan(&assets).is_empty());
    let (assets, _) = world("none", &[], &[]);
    assert!(problems::scan(&assets).is_empty(), "no entities at all");
}

#[test]
fn removing_moves_the_file_and_never_erases_it() {
    let (assets, game) = world("remove", &[], &["custom.toml", "cow.toml"]);
    let found = problems::scan(&assets);
    let dest = problems::remove(&found[0], &game).unwrap();
    assert!(!found[0].path.exists());
    assert!(dest.is_file() && dest.starts_with(game.join("removed")), "{}", dest.display());
    assert_eq!(fs::read_to_string(&dest).unwrap(), "name = \"x\"\n", "the content is intact");
    assert!(game.join("mods/zoo/entities/cow.toml").exists(), "other files are untouched");
    assert!(problems::scan(&assets).is_empty());
    // a second file with the same name does not overwrite the first
    put(&game.join("mods/zoo"), "entities/custom.toml", "name = \"second\"\n");
    let again = problems::scan(&assets);
    let dest2 = problems::remove(&again[0], &game).unwrap();
    assert_ne!(dest, dest2);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "name = \"x\"\n");
    assert_eq!(fs::read_to_string(&dest2).unwrap(), "name = \"second\"\n");
}

#[test]
fn the_screen_asks_before_removing_and_cancel_keeps_the_file() {
    let (assets, game) = world("confirm", &["custom.toml"], &["custom.toml"]);
    let found = problems::scan(&assets);
    let (base_i, mod_i) = (found.iter().position(|p| !p.removable).unwrap(), found.iter().position(|p| p.removable).unwrap());
    let mut screen = ProblemScreen::new(found.clone());

    screen.ask_to_remove(base_i);
    assert!(screen.answer(true, &game).is_none(), "the base game file cannot even be asked about");
    assert!(found[base_i].path.exists());

    screen.ask_to_remove(mod_i);
    assert!(screen.answer(false, &game).is_none());
    assert!(found[mod_i].path.exists(), "Cancel keeps the file");
    assert!(!game.join("removed").exists());

    screen.ask_to_remove(mod_i);
    let note = screen.answer(true, &game).unwrap();
    assert!(note.starts_with("Moved to ") && note.contains("removed"), "{note}");
    assert!(!found[mod_i].path.exists());
}

#[test]
fn the_screen_draws_waits_for_an_answer_and_continues_when_nothing_is_left() {
    let (assets, game) = world("draw", &[], &["custom.toml"]);
    let mut screen = ProblemScreen::new(problems::scan(&assets));
    let mut u = ui();
    assert!(matches!(screen.ui(&mut u, &Input::default(), &game), Outcome::Stay));
    assert!(!u.dl.verts.is_empty(), "something was drawn");
    // the confirmation dialog: Escape cancels
    screen.ask_to_remove(0);
    let esc = Input { escape: true, ..Input::default() };
    assert!(matches!(screen.ui(&mut ui(), &esc, &game), Outcome::Stay));
    assert!(assets_still_there(&game), "Escape cancelled");
    screen.ask_to_remove(0);
    assert!(matches!(screen.ui(&mut ui(), &Input { enter: true, ..Input::default() }, &game), Outcome::Stay), "Enter does not confirm a removal");
    assert!(assets_still_there(&game));
    // answered yes: nothing is left, so the game goes on
    screen.answer(true, &game);
    assert!(matches!(screen.ui(&mut ui(), &Input::default(), &game), Outcome::Continue));
    // an empty screen never blocks
    assert!(matches!(ProblemScreen::new(Vec::new()).ui(&mut ui(), &Input::default(), &game), Outcome::Continue));
}

fn assets_still_there(game: &Path) -> bool {
    game.join("mods/zoo/entities/custom.toml").exists()
}
