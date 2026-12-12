//! Tests for entities: definitions, spawning, targets, damage, the `spawn` action, saving.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::Vec3;

use crate::assets::Assets;
use crate::blocks::{self, Atlas, Registry};
use crate::dimension::DimensionDef;
use crate::entity::{Entities, Entity, Target, MAX_ENTITIES};
use crate::game::Session;
use crate::save::{self, EntitySave, WorldMeta};

fn tmp(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_ent_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn shipped() -> (Arc<Registry>, Atlas) {
    let (r, a) = blocks::load(&Assets::discover(), 8).unwrap();
    (Arc::new(r), a)
}

fn session(debug: bool) -> Session {
    let (reg, atlas) = shipped();
    let meta = WorldMeta { folder: std::env::temp_dir(), name: "T".into(), seed: 7, last_played: 0, debug_enabled: debug };
    Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), meta, None)
}

fn said(s: &Session) -> String {
    s.console.lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n").replace("\n[ERROR] ", " ")
}

fn ids(s: &Session) -> Vec<String> {
    s.entities().iter().map(|e| e.id.clone()).collect()
}

// ---------------------------------------------------------------------------
// definitions
// ---------------------------------------------------------------------------

#[test]
fn the_shipped_entities_load_with_their_own_color_tiles() {
    let (reg, _) = shipped();
    let defs = &reg.entities;
    let dummy = defs.get(defs.resolve("dummy", "phaneuron").unwrap()).unwrap();
    assert_eq!((dummy.id.as_str(), dummy.name.as_str()), ("phaneuron:dummy", "Training Dummy"));
    assert_eq!((dummy.hitbox, dummy.stats.base_hp, dummy.no_ai), ([0.6, 1.9], 50.0, true));
    assert_eq!(dummy.tags, vec!["dummy".to_string()]);
    let slime = defs.get(defs.resolve("phaneuron:slime", "x").unwrap()).unwrap();
    assert_eq!(slime.tags, vec!["hostile".to_string(), "slime".to_string()], "sorted");
    assert_eq!((slime.stats.base_hp, slime.stats.base_attack, slime.no_ai), (20.0, 3.0, false));
    assert_ne!(dummy.tile, slime.tile, "each color has its own tile");
    assert!(defs.resolve("zombie", "phaneuron").is_none());
}

#[test]
fn entity_files_are_checked_and_broken_ones_skipped() {
    let base = tmp("defs");
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    put(&base, "entities/good.toml", "tags = [\"b\", \"Bad Tag\", \"a\", \"a\"]\nhitbox = [1.0, 2.0]\ncolor = \"#102030\"\n[stats]\nbase_hp = 7\n[stats.resist]\nfire = 40\n");
    put(&base, "entities/flat.toml", "hitbox = [1.0, 0.0]\n");
    put(&base, "entities/huge.toml", "hitbox = [9.0, 1.0]\n");
    put(&base, "entities/dead.toml", "[stats]\nbase_hp = 0\n");
    put(&base, "entities/broken.toml", "hitbox = \"wide\"\n");
    put(&base, "entities/custom.toml", "name = \"reserved\"\n");
    let (reg, _) = blocks::load(&Assets::with_roots(vec![base]), 8).unwrap();
    let defs = &reg.entities;
    assert_eq!(defs.defs.len(), 1, "only 'good' survives: {:?}", defs.defs.iter().map(|d| &d.id).collect::<Vec<_>>());
    let g = &defs.defs[0];
    assert_eq!((g.name.as_str(), g.color, g.hitbox, g.stats.base_hp, g.stats.resist.fire), ("good", [16, 32, 48], [1.0, 2.0], 7.0, 40.0), "the name defaults to the file name");
    assert_eq!(g.tags, vec!["a".to_string(), "b".to_string()], "invalid and repeated tags are dropped");
    assert!(defs.resolve("custom", "phaneuron").is_none());
}

#[test]
fn a_missing_entity_type_gets_a_magenta_stand_in() {
    let (reg, _) = shipped();
    let with = reg.with_missing_entities(&["gone:ghost".to_string(), "phaneuron:dummy".to_string()]);
    let id = with.entities.resolve("gone:ghost", "phaneuron").unwrap();
    let d = with.entities.get(id).unwrap();
    assert!(d.missing && d.color == [255, 0, 255] && d.id == "gone:ghost");
    assert_eq!(with.entities.defs.len(), reg.entities.defs.len() + 1, "existing types get no second stand-in");
}

// ---------------------------------------------------------------------------
// spawning
// ---------------------------------------------------------------------------

#[test]
fn spawn_puts_an_entity_in_front_of_the_player_and_it_stands_on_the_ground() {
    let mut s = session(true);
    s.player.yaw = 0.0; // facing -z
    let p = s.player.pos;
    s.run_command("/spawn dummy");
    assert!(said(&s).contains("Spawned Training Dummy ("), "{}", said(&s));
    assert_eq!(s.entity_count(), 1);
    let e = &s.entities()[0];
    assert!(crate::assembly::valid_id(&e.id));
    assert!((e.body.pos.x - p.x).abs() < 0.01 && (e.body.pos.z - (p.z - 1.5)).abs() < 0.01, "1.5 units ahead: {:?} vs {:?}", e.body.pos, p);
    assert_eq!(e.health, 50.0);
    assert!(e.no_ai, "the type says no_ai");
    let y0 = e.body.pos.y;
    for _ in 0..40 {
        s.update(0.05, &Default::default());
    }
    assert!((s.entities()[0].body.pos.y - y0).abs() < 0.01, "it stands on the surface and stays there");
}

#[test]
fn an_entity_spawned_in_the_air_falls_to_the_ground() {
    let mut s = session(true);
    s.run_command("/spawn slime 5 60 5");
    let start = s.entities()[0].body.pos;
    assert_eq!(start.y, 60.0 - 0.0, "exact position when y is given");
    for _ in 0..80 {
        s.update(0.05, &Default::default());
    }
    let end = s.entities()[0].body.pos;
    assert!(end.y < 40.0 && end.y > 0.0, "fell and stopped: {end:?}");
    assert!((end.x - start.x).abs() < 1e-4 && (end.z - start.z).abs() < 1e-4, "straight down");
}

#[test]
fn spawn_positions_and_errors() {
    let mut s = session(true);
    s.player.pos = Vec3::new(2.0, 40.0, 2.0);
    s.run_command("/spawn phaneuron:slime ~3 ~ ~-1");
    let e = &s.entities()[0];
    assert!((e.body.pos.x - 5.0).abs() < 1e-4 && (e.body.pos.y - 40.0).abs() < 1e-4 && (e.body.pos.z - 1.0).abs() < 1e-4, "{:?}", e.body.pos);
    s.run_command("/spawn dummy 10 10");
    let on_surface = s.entities()[1].body.pos;
    assert!((on_surface.x - 10.0).abs() < 1e-4 && on_surface.y > 5.0, "x z puts it on the surface: {on_surface:?}");
    s.run_command("/spawn");
    assert!(said(&s).contains("Usage: /spawn <entity type>") && said(&s).contains("set the world's spawn point"), "{}", said(&s));
    let before = s.entity_count();
    s.run_command("/spawn 42 69");
    assert!(said(&s).contains("spawn point; that is planned but not built yet"));
    assert_eq!(s.entity_count(), before, "numbers never create an entity");
    s.run_command("/spawn zombie");
    assert!(said(&s).contains("there is no entity type 'zombie'. Known types: dummy, slime"), "{}", said(&s));
    s.run_command("/spawn dummy 1 2");
    s.run_command("/spawn dummy a b c");
    assert!(said(&s).matches("Usage: /spawn").count() >= 2 || s.entity_count() == 3, "{}", said(&s));
    assert!(ids(&s).iter().collect::<std::collections::HashSet<_>>().len() == s.entity_count(), "ids are unique");
}

#[test]
fn there_is_a_limit_and_every_id_is_unique() {
    let mut s = session(true);
    let def = s.world.registry.entities.resolve("slime", "phaneuron").unwrap();
    for i in 0..MAX_ENTITIES {
        s.spawn_entity(def, Vec3::new(i as f32 * 0.01, 60.0, 0.0)).unwrap();
    }
    let e = s.spawn_entity(def, Vec3::ZERO).unwrap_err();
    assert!(e.contains("limit"), "{e}");
    let all = ids(&s);
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), MAX_ENTITIES);
    assert!(all.iter().all(|i| crate::assembly::valid_id(i)));
}

#[test]
fn entities_in_unloaded_chunks_are_frozen_not_lost() {
    let mut s = session(true);
    let def = s.world.registry.entities.resolve("slime", "phaneuron").unwrap();
    let far = Vec3::new(900.0, 40.0, 900.0);
    s.spawn_entity(def, far).unwrap();
    for _ in 0..40 {
        s.update(0.05, &Default::default());
    }
    assert_eq!(s.entities()[0].body.pos, far);
}

// ---------------------------------------------------------------------------
// health, damage and targets
// ---------------------------------------------------------------------------

fn spawn_three(s: &mut Session) {
    s.run_command("/spawn dummy 3 60 3");
    s.run_command("/spawn slime 4 60 3");
    s.run_command("/spawn slime 5 60 3");
}

#[test]
fn damage_and_regen_work_on_an_id_a_type_and_a_tag() {
    let mut s = session(true);
    spawn_three(&mut s);
    let [dummy, slime1, slime2]: [String; 3] = ids(&s).try_into().unwrap();
    s.run_command(&format!("/damage {dummy} 10"));
    assert!(said(&s).contains(&format!("({dummy}): health 40 / 50")), "{}", said(&s));
    s.run_command("/damage slime 5");
    let hp = |s: &Session| s.entities().iter().map(|e| e.health).collect::<Vec<_>>();
    assert_eq!(hp(&s), vec![40.0, 15.0, 15.0], "every slime");
    s.run_command("/damage #hostile 3");
    assert_eq!(hp(&s), vec![40.0, 12.0, 12.0], "by tag");
    s.run_command("/regen #dummy 100");
    assert_eq!(hp(&s), vec![50.0, 12.0, 12.0], "healing stops at base_hp");
    s.run_command(&format!("/regen {slime1} 3"));
    assert_eq!(hp(&s)[1], 15.0);
    assert_eq!(s.health, 100.0, "the character is untouched");
    let _ = slime2;
}

#[test]
fn an_entity_at_zero_health_dies_and_disappears() {
    let mut s = session(true);
    spawn_three(&mut s);
    s.run_command("/damage dummy 500");
    assert!(said(&s).contains("Training Dummy (") && said(&s).contains(") died"), "{}", said(&s));
    assert_eq!(s.entity_count(), 2);
    s.run_command("/damage #hostile 999");
    assert_eq!(s.entity_count(), 0);
    s.run_command("/damage slime 1");
    assert!(said(&s).contains("there is no slime right now"));
}

#[test]
fn damage_to_many_entities_is_summarised() {
    let mut s = session(true);
    let def = s.world.registry.entities.resolve("slime", "phaneuron").unwrap();
    for i in 0..6 {
        s.spawn_entity(def, Vec3::new(i as f32, 60.0, 0.0)).unwrap();
    }
    s.run_command("/damage slime 25");
    assert!(said(&s).contains("Hurt 6 entities for 25; 6 died."), "{}", said(&s));
}

#[test]
fn target_errors_say_what_is_wrong() {
    let mut s = session(true);
    spawn_three(&mut s);
    s.run_command("/damage #nothing 5");
    assert!(said(&s).contains("no entity carries the tag #nothing"));
    s.run_command("/damage abcdefghij12 5");
    assert!(said(&s).contains("is not a target"), "{}", said(&s));
    s.run_command("/damage zombie 5");
    assert!(said(&s).contains("'zombie' is not a target"));
    assert!(s.entities().iter().all(|e| e.health == 50.0 || e.health == 20.0), "nothing was hurt");
    // a moving block has no health
    let sand = s.world.registry.id_of("phaneuron:sand").unwrap();
    let top = (0..crate::world::CH as i32).rev().find(|&y| s.world.get(2, y, 2) != 0).unwrap();
    s.world.set_block(2, top + 12, 2, sand);
    for _ in 0..6 {
        s.update(0.05, &Default::default());
    }
    let id = s.assembly_ids().first().cloned().expect("a falling block");
    s.run_command(&format!("/damage {id} 5"));
    assert!(said(&s).contains("moving blocks have no health"), "{}", said(&s));
}

#[test]
fn exe_can_hurt_and_switch_entities_and_refuses_what_is_not_built() {
    let mut s = session(true);
    spawn_three(&mut s);
    s.run_command("/exe dummy damage=5");
    assert_eq!(s.entities()[0].health, 45.0);
    s.run_command("/exe #hostile regen=100 damage=1");
    assert_eq!(s.entities()[1].health, 19.0, "regen up to 20, then 1 off");
    let dummy = s.entities()[0].id.clone();
    s.run_command(&format!("/exe {dummy} no_ai=no"));
    assert!(!s.entities()[0].no_ai, "switched for this one entity");
    assert_eq!(s.entities()[1].no_ai, false);
    s.run_command("/exe slime no_ai=yes");
    assert!(s.entities()[1].no_ai && s.entities()[2].no_ai, "every slime");
    assert!(s.entities()[0].no_ai == false, "the dummy kept its own setting");
    s.run_command(&format!("/exe {dummy} no_ai=maybe"));
    assert!(said(&s).contains("no_ai is yes or no"), "{}", said(&s));
    s.run_command("/exe slime tp=1,2,3");
    assert!(said(&s).contains("'tp' moves the character only for now"));
    s.run_command("/exe slime on_touch=0 damage=1");
    assert!(said(&s).contains("'on_touch' for entities is planned but not built yet"), "{}", said(&s));
    s.run_command("/exe slime list");
    assert!(said(&s).contains("'list' works on blocks only for now"));
}

// ---------------------------------------------------------------------------
// the spawn action
// ---------------------------------------------------------------------------

#[test]
fn a_block_can_spawn_an_entity_above_itself() {
    let mut s = session(true);
    let top = (0..crate::world::CH as i32).rev().find(|&y| s.world.get(4, y, 2) != 0).unwrap();
    let cell = [4, top + 5, 2];
    let stone = s.world.registry.id_of("phaneuron:stone").unwrap();
    s.world.set_block(cell[0], cell[1], cell[2], stone);
    let at = format!("{} {} {}", cell[0], cell[1], cell[2]);
    s.run_command(&format!("/exe {at} on_click spawn=slime"));
    s.run_command(&format!("/exe {at} on_click spawn=\"dummy 2 0 0\""));
    assert!(said(&s).matches("Added 1 rule").count() == 2, "{}", said(&s));
    s.do_use(crate::world::Hit { cell, prev: [cell[0], cell[1] + 1, cell[2]] });
    assert_eq!(s.entity_count(), 2);
    let slime = &s.entities()[0];
    let expected = crate::assembly::cell_feet([cell[0], cell[1] + 1, cell[2]]);
    assert!((slime.body.pos - expected).length() < 1e-4, "feet at the top of the block: {:?} vs {expected:?}", slime.body.pos);
    let dummy = &s.entities()[1];
    assert!((dummy.body.pos.x - crate::assembly::cell_feet([cell[0] + 2, cell[1], cell[2]]).x).abs() < 1e-4, "the offset moves it two cells east");
    s.run_command(&format!("/exe {at} on_click spawn=zombie"));
    assert!(said(&s).contains("unknown entity type 'zombie'"), "{}", said(&s));
    s.run_command(&format!("/exe {at} on_click spawn"));
    assert!(said(&s).contains("needs an entity type"), "{}", said(&s));
}

// ---------------------------------------------------------------------------
// saving
// ---------------------------------------------------------------------------

#[test]
fn entities_survive_saving_and_loading_with_health_and_switches() {
    let (reg, atlas) = shipped();
    let dir = tmp("save_world");
    let meta = save::create_world_with(&dir, "E", 7, true).unwrap();
    let dim = DimensionDef::builtin();
    let mut s = Session::start(reg.clone(), &dim, &crate::tests::chr(), atlas.info(), meta.clone(), None);
    s.run_command("/spawn slime 5 60 5");
    s.run_command("/spawn dummy 6 60 5");
    s.run_command("/damage slime 7");
    s.run_command("/exe dummy no_ai=no");
    for _ in 0..4 {
        s.update(0.05, &Default::default());
    }
    let before: Vec<(String, f32, bool, Vec3)> = s.entities().iter().map(|e| (e.id.clone(), e.health, e.no_ai, e.body.pos)).collect();
    s.save().unwrap();

    let saved = save::load_world(&meta, &reg, &dim.folder_name()).unwrap();
    assert_eq!(saved.entities.entities.len(), 2);
    let s2 = Session::start(saved.registry.clone(), &dim, &crate::tests::chr(), atlas.info(), meta, Some(saved));
    let after: Vec<(String, f32, bool, Vec3)> = s2.entities().iter().map(|e| (e.id.clone(), e.health, e.no_ai, e.body.pos)).collect();
    assert_eq!(before, after);
    assert_eq!((after[0].1, after[1].1, after[1].2), (13.0, 50.0, false));
}

#[test]
fn unknown_record_kinds_and_missing_entity_types_are_kept_when_saving() {
    let (reg, _) = shipped();
    let slime = reg.entities.resolve("slime", "phaneuron").unwrap();
    let e = Entity::new("abcdefghij12".into(), slime, &reg, Vec3::new(1.0, 2.0, 3.0)).unwrap();
    let unknown = vec![(9u8, vec![1u8, 2, 3, 4]), (200u8, vec![])];
    let mut bytes = save::encode_entities(EntitySave { entities: &[e], unknown: &unknown, ..Default::default() }, &reg);
    // an entity of an uninstalled type, written by hand: id, type name, x y z vel health, flags
    let mut body = b"zzzzzzzzzzzz".to_vec();
    let name = b"gone:ghost";
    body.push(name.len() as u8);
    body.extend_from_slice(name);
    for v in [7.0f32, 8.0, 9.0, 0.0, 33.0] {
        body.extend_from_slice(&v.to_le_bytes());
    }
    body.push(1);
    // count is right after the palette: palette_len u16 + "air" (1 + 3 bytes) -> offset 4 + 1 + 2 + 4 = 11
    let count_at = 4 + 1 + 2 + 4;
    let count = u32::from_le_bytes(bytes[count_at..count_at + 4].try_into().unwrap()) + 1;
    bytes[count_at..count_at + 4].copy_from_slice(&count.to_le_bytes());
    bytes.push(2);
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&body);

    assert_eq!(save::entity_type_names(&bytes).unwrap(), vec!["phaneuron:slime".to_string(), "gone:ghost".to_string()]);
    let registry = reg.with_missing_entities(&["gone:ghost".to_string()]);
    let file = save::decode_entities(&bytes, &registry).unwrap();
    assert_eq!(file.entities.len(), 2);
    assert_eq!(file.unknown, unknown, "records of unknown kinds are kept");
    let ghost = &file.entities[1];
    assert!(registry.entities.get(ghost.def).unwrap().missing);
    assert_eq!((ghost.health, ghost.no_ai), (33.0, true));
    let again = save::encode_entities(EntitySave { assemblies: &file.assemblies, entities: &file.entities, unknown: &file.unknown }, &registry);
    // the slime and the ghost come back in the same order, so the bytes match except for the order of kinds
    assert_eq!(save::decode_entities(&again, &registry).unwrap().entities.len(), 2);
    assert!(again.windows(4).any(|w| w == [1, 2, 3, 4]), "the unknown record is still there");
    assert_eq!(save::entity_type_names(&again).unwrap(), vec!["phaneuron:slime".to_string(), "gone:ghost".to_string()]);
}

#[test]
fn a_damaged_entity_record_is_refused_with_a_message() {
    let (reg, _) = shipped();
    let slime = reg.entities.resolve("slime", "phaneuron").unwrap();
    let mut e = Entity::new("abcdefghij12".into(), slime, &reg, Vec3::ONE).unwrap();
    e.health = 0.0;
    let bytes = save::encode_entities(EntitySave { entities: &[e.clone()], ..Default::default() }, &reg);
    assert!(save::decode_entities(&bytes, &reg).unwrap_err().to_string().contains("damaged"));
    e.health = 5.0;
    let twin = Entity::new("abcdefghij12".into(), slime, &reg, Vec3::ONE).unwrap();
    let bytes = save::encode_entities(EntitySave { entities: &[e, twin], ..Default::default() }, &reg);
    assert!(save::decode_entities(&bytes, &reg).is_err(), "a repeated id");
    let good = save::encode_entities(EntitySave::default(), &reg);
    assert!(save::decode_entities(&good, &reg).unwrap().entities.is_empty());
}

// ---------------------------------------------------------------------------
// drawing and the container
// ---------------------------------------------------------------------------

#[test]
fn entities_are_drawn_as_boxes_of_their_size_even_in_first_person() {
    let mut s = session(true);
    assert!(s.model_mesh().is_none());
    s.run_command("/spawn dummy 5 30 5");
    s.run_command("/spawn slime 8 30 5");
    let mesh = s.model_mesh().expect("two boxes");
    assert_eq!((mesh.vertices.len(), mesh.indices.len()), (48, 72));
    let first = &mesh.vertices[..24];
    let (w, h) = (first.iter().map(|v| v.pos[0]).fold(f32::MIN, f32::max) - first.iter().map(|v| v.pos[0]).fold(f32::MAX, f32::min), first.iter().map(|v| v.pos[1]).fold(f32::MIN, f32::max) - first.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min));
    assert!((w - 0.6).abs() < 1e-4 && (h - 1.9).abs() < 1e-4, "the dummy is 0.6 x 1.9: {w} x {h}");
    let second = &mesh.vertices[24..];
    let h2 = second.iter().map(|v| v.pos[1]).fold(f32::MIN, f32::max) - second.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min);
    assert!((h2 - 0.6).abs() < 1e-4, "the slime is 0.6 tall");
    assert_ne!(first[0].uv, second[0].uv, "different colors use different tiles");
}

#[test]
fn matching_finds_entities_by_type_and_tag() {
    let (reg, _) = shipped();
    let (dummy, slime) = (reg.entities.resolve("dummy", "phaneuron").unwrap(), reg.entities.resolve("slime", "phaneuron").unwrap());
    let mut list = Entities::default();
    for (id, def) in [("aaaaaaaaaaa1", dummy), ("aaaaaaaaaaa2", slime), ("aaaaaaaaaaa3", slime)] {
        list.spawn(Entity::new(id.into(), def, &reg, Vec3::ZERO).unwrap()).unwrap();
    }
    assert_eq!(list.matching(&reg, &Target::Type(slime)).len(), 2);
    assert_eq!(list.matching(&reg, &Target::Tag("dummy".into())), vec!["aaaaaaaaaaa1".to_string()]);
    assert_eq!(list.matching(&reg, &Target::Tag("hostile".into())).len(), 2);
    assert!(list.matching(&reg, &Target::Tag("nope".into())).is_empty());
    assert!(list.take_dirty());
    assert!(!list.take_dirty());
    assert!(list.hurt("aaaaaaaaaaa1", 10.0).is_some_and(|h| !h.died && h.health == 40.0));
    assert!(list.hurt("missing", 1.0).is_none());
}
