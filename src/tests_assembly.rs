//! Tests for assemblies (`assembly.rs`): falling blocks, landing, saving, the game loop.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::Vec3;

use crate::assembly::{self, Assemblies, Assembly, MAX_ASSEMBLIES};
use crate::assets::Assets;
use crate::blocks::{self, Registry};
use crate::dimension::DimensionDef;
use crate::game::Session;
use crate::rules::{self, Rng};
use crate::save::{self, Persist, PlayerSave, SaveData};
use crate::world::{Cell, World, BLOCK};

const GRAVITY: f32 = 28.0;
const DT: f32 = 0.05;

fn tmp(name: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_asm_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn assets_for(name: &str, extra: &[(&str, &str)]) -> (Arc<Registry>, blocks::Atlas) {
    let base = tmp(name);
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    put(&base, "blocks/sand.toml", "color = \"#ddcc88\"\nfall = true\n");
    for (file, text) in extra {
        put(&base, &format!("blocks/{file}.toml"), text);
    }
    let (r, a) = blocks::load(&Assets::with_roots(vec![base]), 8).unwrap();
    (Arc::new(r), a)
}

fn world_with(reg: Arc<Registry>) -> World {
    let mut w = World::new(reg, &DimensionDef::builtin(), 7);
    w.generate((0, 0));
    w.generate((1, 0));
    w
}

fn no_block(_: [i32; 3]) -> bool {
    false
}

/// Run game ticks the way the game does, falls included. Returns the ticks used.
fn run(w: &mut World, asm: &mut Assemblies, rng: &mut Rng, from: u64, max_ticks: u64) -> u64 {
    let mut t = from;
    while t < from + max_ticks {
        t += 1;
        w.set_clock(t);
        for pos in rules::run_scheduled(w, rng).falls {
            asm.start_fall(w, pos, rng);
        }
        asm.tick(w, GRAVITY, DT, &no_block);
        if asm.is_empty() && w.pending_updates() == 0 {
            break;
        }
    }
    t
}

#[test]
fn instance_ids_are_twelve_letters_and_digits_and_never_repeat() {
    let mut rng = Rng::new(1);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..2000 {
        let id = assembly::random_id(&mut rng);
        assert!(assembly::valid_id(&id), "{id}");
        assert!(seen.insert(id));
    }
    assert!(!assembly::valid_id("short"));
    assert!(!assembly::valid_id("abcdefghij-1"));
    assert!(!assembly::valid_id("abcdefghij123"));
}

#[test]
fn a_falling_block_leaves_the_world_and_lands_smoothly() {
    let (reg, _) = assets_for("fall", &[]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let (mut asm, mut rng) = (Assemblies::default(), Rng::new(2));
    w.set_block(5, 70, 5, stone);
    w.set_block(5, 90, 5, sand); // 19 empty cells between them
    // the first update turns it into a moving block
    w.set_clock(2);
    for pos in rules::run_scheduled(&mut w, &mut rng).falls {
        asm.start_fall(&mut w, pos, &mut rng);
    }
    assert_eq!(asm.len(), 1);
    assert_eq!(w.get(5, 90, 5), 0, "it left the world");
    assert!(asm.take_dirty());

    // free fall under 28 u/s^2: 19 cells = 9.5 units take sqrt(2 * 9.5 / 28) = 0.82 s = 16 ticks
    let mut ys = vec![asm.list()[0].body.pos.y];
    let mut ticks = 0;
    while !asm.is_empty() && ticks < 60 {
        ticks += 1;
        w.set_clock(2 + ticks);
        asm.tick(&mut w, GRAVITY, DT, &no_block);
        if let Some(a) = asm.list().first() {
            ys.push(a.body.pos.y);
        }
    }
    assert!((15..=19).contains(&ticks), "fell in {ticks} ticks, a stepped fall would need about 38");
    assert!(ys.windows(2).all(|p| p[1] < p[0]), "it moves down every tick");
    let drops: Vec<f32> = ys.windows(2).map(|p| p[0] - p[1]).collect();
    assert!(drops.windows(2).all(|d| d[1] > d[0] - 1e-4), "and keeps speeding up: {drops:?}");
    assert_eq!(w.get(5, 71, 5), sand, "it lands on the stone");
    assert_eq!(w.get(5, 90, 5), 0);
    assert!(asm.take_dirty(), "landing is a change that must be saved");
}

#[test]
fn drawing_is_smoothed_between_ticks() {
    let a = {
        let mut a = Assembly::block("abcdefghij12".into(), Cell { id: 1, state: 0 }, Vec3::new(1.0, 10.0, 1.0));
        a.prev = Vec3::new(1.0, 10.0, 1.0);
        a.body.pos = Vec3::new(1.0, 9.0, 1.0);
        a
    };
    assert!((a.draw_pos(0.0).y - 10.0).abs() < 1e-6);
    assert!((a.draw_pos(0.5).y - 9.5).abs() < 1e-6);
    assert!((a.draw_pos(1.0).y - 9.0).abs() < 1e-6);
    assert!((a.draw_pos(7.0).y - 9.0).abs() < 1e-6, "alpha is clamped");
}

#[test]
fn a_column_falls_and_every_block_lands_in_order() {
    let (reg, _) = assets_for("column", &[]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let (mut asm, mut rng) = (Assemblies::default(), Rng::new(3));
    w.set_block(5, 60, 5, stone);
    for y in 80..=83 {
        w.set_block(5, y, 5, sand);
    }
    run(&mut w, &mut asm, &mut rng, 0, 400);
    for y in 61..=64 {
        assert_eq!(w.get(5, y, 5), sand, "y={y}");
    }
    assert_eq!((w.get(5, 65, 5), w.get(5, 80, 5)), (0, 0));
    assert!(asm.is_empty());
    assert_eq!(w.pending_updates(), 0);
}

#[test]
fn a_block_placed_in_the_way_catches_the_falling_one() {
    let (reg, _) = assets_for("catch", &[]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let (mut asm, mut rng) = (Assemblies::default(), Rng::new(4));
    w.set_block(5, 60, 5, stone);
    w.set_block(5, 85, 5, sand);
    let t = run(&mut w, &mut asm, &mut rng, 0, 4);
    assert_eq!(asm.len(), 1, "still in the air");
    w.set_block(5, 70, 5, stone); // someone builds a ledge below it
    run(&mut w, &mut asm, &mut rng, t, 200);
    assert_eq!(w.get(5, 71, 5), sand, "it lands on the new ledge");
    assert_eq!(w.get(5, 61, 5), 0);
}

#[test]
fn a_block_waits_while_the_player_stands_where_it_would_land() {
    let (reg, _) = assets_for("wait", &[]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    let (mut asm, mut rng) = (Assemblies::default(), Rng::new(5));
    w.set_block(5, 60, 5, stone);
    w.set_block(5, 66, 5, sand);
    w.set_clock(2);
    for pos in rules::run_scheduled(&mut w, &mut rng).falls {
        asm.start_fall(&mut w, pos, &mut rng);
    }
    let occupied = |c: [i32; 3]| c == [5, 61, 5];
    for t in 0..60 {
        w.set_clock(3 + t);
        asm.tick(&mut w, GRAVITY, DT, &occupied);
    }
    assert_eq!(asm.len(), 1, "it rests in the air above the player and waits");
    assert_eq!(w.get(5, 61, 5), 0);
    asm.tick(&mut w, GRAVITY, DT, &no_block);
    assert!(asm.is_empty());
    assert_eq!(w.get(5, 61, 5), sand, "the player stepped away");
}

#[test]
fn blocks_in_unloaded_chunks_are_frozen_not_lost() {
    let (reg, _) = assets_for("frozen", &[]);
    let sand = reg.id_of("phaneuron:sand").unwrap();
    let mut w = world_with(reg);
    let far = Vec3::new(500.0, 40.0, 500.0); // nowhere near a loaded chunk
    let mut asm = Assemblies::from_saved(vec![Assembly::block("abcdefghij12".into(), Cell { id: sand, state: 0 }, far)]);
    for t in 0..40 {
        w.set_clock(t);
        asm.tick(&mut w, GRAVITY, DT, &no_block);
    }
    assert_eq!(asm.len(), 1);
    assert_eq!(asm.list()[0].body.pos, far, "it did not move");
}

#[test]
fn a_block_with_no_free_place_is_lost_with_a_log_line_and_nothing_else_breaks() {
    let (reg, _) = assets_for("lost", &[]);
    let (sand, stone) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:stone").unwrap());
    let mut w = world_with(reg);
    for y in 100..=120 {
        w.set_block(5, y, 5, stone);
    }
    let feet = assembly::cell_feet([5, 100, 5]);
    let mut asm = Assemblies::from_saved(vec![Assembly::block("abcdefghij12".into(), Cell { id: sand, state: 0 }, feet)]);
    asm.tick(&mut w, GRAVITY, DT, &no_block);
    assert!(asm.is_empty(), "the block is gone");
    assert_eq!(w.get(5, 100, 5), stone, "and nothing was overwritten");
}

#[test]
fn too_many_falling_blocks_wait_instead_of_slowing_the_game() {
    let (reg, _) = assets_for("many", &[]);
    let sand = reg.id_of("phaneuron:sand").unwrap();
    let mut w = world_with(reg);
    let (mut asm, mut rng) = (Assemblies::default(), Rng::new(6));
    let mut placed = 0;
    'outer: for layer in 0..8 {
        for z in 0..16 {
            for x in 0..16 {
                if placed == MAX_ASSEMBLIES + 20 {
                    break 'outer;
                }
                w.set_block(x, 100 + layer * 2, z, sand);
                placed += 1;
            }
        }
    }
    let mut started = 0;
    for z in 0..16 {
        for x in 0..16 {
            for layer in 0..8 {
                if !asm.start_fall(&mut w, [x, 100 + layer * 2, z], &mut rng).is_empty() {
                    started += 1;
                }
            }
        }
    }
    assert_eq!(started, MAX_ASSEMBLIES);
    assert_eq!(asm.len(), MAX_ASSEMBLIES);
    let left = (0..16).flat_map(|z| (0..16).flat_map(move |x| (0..8).map(move |l| (x, 100 + l * 2, z)))).filter(|&(x, y, z)| w.get(x, y, z) == sand).count();
    assert_eq!(left, 20, "the rest stay where they are, nothing vanished");
}

#[test]
fn entities_round_trip_and_keep_blocks_of_missing_mods() {
    let (reg, _) = assets_for("enc", &[("gem", "color = \"#ff00ff\"\nfall = true\n")]);
    let (sand, gem) = (reg.id_of("phaneuron:sand").unwrap(), reg.id_of("phaneuron:gem").unwrap());
    let mut a = Assembly::block("Ab3dEf6hIj9L".into(), Cell { id: sand, state: 0 }, Vec3::new(1.25, 33.5, -7.75));
    a.body.vel_y = -4.5;
    let mut b = Assembly::block("zzzzzzzzzzzz".into(), Cell { id: gem, state: 3 }, Vec3::new(0.25, 10.0, 0.25));
    b.cells.push(([1, 2, -1], Cell { id: sand, state: 0 }));
    let bytes = save::encode_entities(save::EntitySave { assemblies: &[a.clone(), b.clone()], ..Default::default() }, &reg);
    assert_eq!(save::entity_palette_names(&bytes).unwrap().len(), 2);

    let back = save::decode_entities(&bytes, &reg).unwrap().assemblies;
    assert_eq!(back.len(), 2);
    assert_eq!((back[0].id.as_str(), back[0].body.pos, back[0].body.vel_y), ("Ab3dEf6hIj9L", a.body.pos, -4.5));
    assert_eq!(back[1].cells, b.cells);

    // load it with a registry that lacks the gem: it comes back as a stand-in and is written back unchanged
    let (small, _) = assets_for("enc_small", &[]);
    let missing = save::entity_palette_names(&bytes).unwrap().into_iter().filter(|n| small.resolve(n, "phaneuron").is_none()).collect::<Vec<_>>();
    assert_eq!(missing, vec!["phaneuron:gem".to_string()]);
    let extended = small.with_missing(&missing);
    let loaded = save::decode_entities(&bytes, &extended).unwrap().assemblies;
    assert!(extended.blocks[loaded[1].cells[0].1.id as usize].missing);
    assert_eq!(save::encode_entities(save::EntitySave { assemblies: &loaded, ..Default::default() }, &extended), bytes, "the unknown block survives a save");
}

#[test]
fn damaged_entity_files_are_refused_with_a_message() {
    let (reg, _) = assets_for("damaged", &[]);
    let sand = reg.id_of("phaneuron:sand").unwrap();
    let one = [Assembly::block("abcdefghij12".into(), Cell { id: sand, state: 0 }, Vec3::ONE)];
    let good = save::encode_entities(save::EntitySave { assemblies: &one, ..Default::default() }, &reg);
    assert!(save::decode_entities(&good[..good.len() - 3], &reg).is_err(), "truncated");
    let mut bad = good.clone();
    bad[0] = b'X';
    assert!(save::decode_entities(&bad, &reg).is_err(), "wrong magic");
    let two = [Assembly::block("abcdefghij12".into(), Cell { id: sand, state: 0 }, Vec3::ONE), Assembly::block("abcdefghij12".into(), Cell { id: sand, state: 0 }, Vec3::ONE)];
    let twice = save::encode_entities(save::EntitySave { assemblies: &two, ..Default::default() }, &reg);
    assert!(save::decode_entities(&twice, &reg).is_err(), "a repeated id");
}

#[test]
fn a_block_in_the_air_survives_save_and_load_and_lands_afterwards() {
    let (reg, atlas) = assets_for("session", &[]);
    let sand = reg.id_of("phaneuron:sand").unwrap();
    let dir = tmp("session_saves");
    let meta = save::create_world(&dir, "Air", 7).unwrap();
    let dim = DimensionDef::builtin();
    let mut s = Session::start(reg.clone(), &dim, &crate::tests::chr(), atlas.info(), meta.clone(), None);
    let top = (0..crate::world::CH as i32).rev().find(|&y| s.world.get(2, y, 2) != 0).unwrap();
    s.world.set_block(2, top + 20, 2, sand);
    for _ in 0..8 {
        s.update(0.05, &Default::default());
    }
    assert_eq!(s.moving_blocks(), 1, "in the air");
    s.save().unwrap();
    assert!(meta.folder.join("dimensions").join(dim.folder_name()).join("entities.bin").is_file());

    let saved = save::load_world(&meta, &reg, &dim.folder_name()).unwrap();
    assert_eq!(saved.entities.assemblies.len(), 1);
    let mut s2 = Session::start(saved.registry.clone(), &dim, &crate::tests::chr(), atlas.info(), meta, Some(saved));
    assert_eq!(s2.moving_blocks(), 1, "it is still falling after loading");
    for _ in 0..200 {
        s2.update(0.05, &Default::default());
    }
    assert_eq!(s2.moving_blocks(), 0);
    assert_eq!(s2.world.get(2, top + 1, 2), sand, "and it lands where the ground is");
}

#[test]
fn moving_blocks_are_drawn_even_in_first_person() {
    let (reg, atlas) = assets_for("draw", &[]);
    let sand = reg.id_of("phaneuron:sand").unwrap();
    let meta = save::WorldMeta { folder: std::env::temp_dir(), name: "T".into(), seed: 7, last_played: 0 , debug_enabled: false};
    let mut s = Session::start(reg, &DimensionDef::builtin(), &crate::tests::chr(), atlas.info(), meta, None);
    assert!(s.model_mesh().is_none(), "nothing to draw in first person");
    let top = (0..crate::world::CH as i32).rev().find(|&y| s.world.get(2, y, 2) != 0).unwrap();
    s.world.set_block(2, top + 20, 2, sand);
    for _ in 0..6 {
        s.update(0.05, &Default::default());
    }
    let mesh = s.model_mesh().expect("the falling block is drawn");
    assert_eq!((mesh.vertices.len(), mesh.indices.len()), (24, 36), "one cube");
    let ys: Vec<f32> = mesh.vertices.iter().map(|v| v.pos[1]).collect();
    let (lo, hi) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
    assert!((hi - lo - BLOCK).abs() < 1e-4, "a cube of one block");
    assert!(lo < (top + 20) as f32 * BLOCK, "and it has fallen below where it started");
}

#[test]
fn the_save_helpers_still_write_nothing_for_worlds_without_moving_blocks() {
    let (reg, _) = assets_for("noent", &[]);
    let dir = tmp("noent_saves");
    let meta = save::create_world(&dir, "N", 1).unwrap();
    let w = world_with(reg.clone());
    let data = SaveData { player: PlayerSave { x: 0.0, y: 0.0, z: 0.0, yaw: 0.0, pitch: 0.0, health: None }, selected_block: "stone".into(), time_ticks: 0 };
    let p = Persist { dimension: "phaneuron_base", edits: w.edits(), blockdata: w.blockdata(), entities: save::EntitySave::default(), registry: &w.registry, write_edits: false, write_data: false, write_entities: false };
    save::save_world(&meta, &data, &p).unwrap();
    assert!(!meta.folder.join("dimensions").join("phaneuron_base").join("entities.bin").exists());
    assert!(save::load_world(&meta, &reg, "phaneuron_base").unwrap().entities.assemblies.is_empty());
}
