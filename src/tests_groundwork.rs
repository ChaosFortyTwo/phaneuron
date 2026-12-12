//! Tests for the groundwork: logging, namespaces, states, dimensions, saves, loader, clock.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::Vec3;

use crate::assets::Assets;
use crate::blocks::{self, Atlas, Registry};
use crate::character::{self, CharacterDef};
use crate::config::Config;
use crate::dimension::{self, DimensionDef, NoiseLayer, NoiseType};
use crate::game::{self, Session};
use crate::loader::{ChunkLoader, Done};
use crate::logging::{self, Level, Logger};
use crate::mesh;
use crate::physics::{self, Body};
use crate::player::{Keys, Player};
use crate::save::{self, Persist, PlayerSave, SaveData, Saved, WorldMeta};
use crate::schema;
use crate::terrain::{self, Terrain};
use crate::tests::{chr, test_world, GRAVITY};
use crate::world::{Cell, Chunk, NeighborView, World, BLOCK, CH, CW};

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn tmp(name: &str) -> PathBuf {
    // unique per call, so tests running in parallel never share (or delete) each other's folders
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ph_gw_{name}_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A tiny base game: one block, so `blocks::load` has something to load.
fn fake_base(name: &str) -> PathBuf {
    let base = tmp(name);
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    base
}

/// A mod with one glTF block whose "tip" points north (-z) and a `facing` state.
fn tip_mod() -> PathBuf {
    let dir = tmp("tipmod");
    put(&dir, "mod.toml", "id = \"tipmod\"\n");
    put(&dir, "blocks/tip.toml", "name = \"Tip\"\ncolor = \"#ffaa00\"\nmodel = \"models/tip.gltf\"\n[state.facing]\nvalues = [\"north\", \"east\", \"south\", \"west\"]\n");
    // one triangle: tip at (0,0,-0.45), base corners at (+-0.1,0,0.2)
    let mut bin = Vec::new();
    for v in [[0.0f32, 0.0, -0.45], [0.1, 0.0, 0.2], [-0.1, 0.0, 0.2]] {
        for c in v {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for i in [0u16, 1, 2, 0] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    fs::create_dir_all(dir.join("models")).unwrap();
    fs::write(dir.join("models/tip.bin"), &bin).unwrap();
    put(
        &dir,
        "models/tip.gltf",
        r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-0.1,0,-0.45],"max":[0.1,0,0.2]},
                     {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":6}],
        "buffers":[{"uri":"tip.bin","byteLength":44}]}"#,
    );
    dir
}

fn load_with(dirs: Vec<PathBuf>) -> (Arc<Registry>, Atlas) {
    let (r, a) = blocks::load(&Assets::with_roots(dirs), 8).unwrap();
    (Arc::new(r), a)
}

fn pixel(reg: &Registry, atlas: &Atlas, full_id: &str, face: usize) -> [u8; 4] {
    let tile = reg.blocks[reg.id_of(full_id).unwrap() as usize].tiles[face];
    let (uv, _) = atlas.info().tile_uv(tile);
    atlas.image.get_pixel((uv[0] * atlas.image.width() as f32) as u32 + 1, (uv[1] * atlas.image.height() as f32) as u32 + 1).0
}

fn session(reg: Arc<Registry>, atlas: &Atlas, saved: Option<Saved>) -> Session {
    let meta = WorldMeta { folder: std::env::temp_dir(), name: "T".into(), seed: 7, last_played: 0 , debug_enabled: false};
    Session::start(reg, &DimensionDef::builtin(), &chr(), atlas.info(), meta, saved)
}

// ---------------------------------------------------------------------------
// logging
// ---------------------------------------------------------------------------

#[test]
fn log_lines_are_timestamped_and_only_warnings_reach_the_console() {
    let dir = tmp("log");
    let mut l = Logger::new();
    l.file = Some(fs::File::create(dir.join("log.txt")).unwrap());
    l.record(Level::Info, "just so you know");
    l.record(Level::Warn, "careful");
    l.record(Level::Error, "broken");
    let text = fs::read_to_string(dir.join("log.txt")).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    for (line, tag) in lines.iter().zip(["[INFO] just so you know", "[WARN] careful", "[ERROR] broken"]) {
        // 2026-11-27 21:03:54.577 [WARN] careful
        let b = line.as_bytes();
        assert!(b[4] == b'-' && b[7] == b'-' && b[10] == b' ' && b[13] == b':' && b[16] == b':' && b[19] == b'.', "timestamp shape: {line}");
        assert!(line[24..].starts_with(tag), "{line}");
    }
    let console = l.drain();
    assert_eq!(console.len(), 2, "info stays out of the console");
    assert_eq!(console[0], (Level::Warn, "careful".to_string()));
    assert_eq!(console[1], (Level::Error, "broken".to_string()));
    assert!(l.drain().is_empty(), "draining empties the queue");
}

#[test]
fn the_console_queue_is_bounded() {
    let mut l = Logger::new();
    for i in 0..1000 {
        l.record(Level::Warn, &format!("w{i}"));
    }
    let lines = l.drain();
    assert!(lines.len() <= 200);
    assert_eq!(lines.last().unwrap().1, "w999", "the newest lines are kept");
}

#[test]
fn the_last_three_logs_are_kept() {
    let dir = tmp("rotate");
    for run in 1..=4 {
        logging::rotate_logs(&dir);
        fs::write(dir.join("log.txt"), format!("run {run}")).unwrap();
    }
    assert_eq!(fs::read_to_string(dir.join("log.txt")).unwrap(), "run 4");
    assert_eq!(fs::read_to_string(dir.join("log.1.txt")).unwrap(), "run 3");
    assert_eq!(fs::read_to_string(dir.join("log.2.txt")).unwrap(), "run 2");
    assert!(!dir.join("log.3.txt").exists());
}

// ---------------------------------------------------------------------------
// mods, namespaces, overrides
// ---------------------------------------------------------------------------

#[test]
fn two_mods_with_the_same_block_name_do_not_collide() {
    let base = fake_base("ns_base");
    let (a, b) = (tmp("ns_a"), tmp("ns_b"));
    put(&a, "mod.toml", "id = \"aaa\"\n");
    put(&a, "blocks/ruby.toml", "color = \"#ff0000\"\n");
    put(&b, "blocks/ruby.toml", "color = \"#0000ff\"\n"); // no mod.toml: the folder name is the namespace
    let b_ns = b.file_name().unwrap().to_string_lossy().to_string();
    let (reg, atlas) = load_with(vec![base, a, b]);

    let (ra, rb) = (reg.id_of("aaa:ruby").unwrap(), reg.id_of(&format!("{b_ns}:ruby")).unwrap());
    assert_ne!(ra, rb);
    assert!(reg.id_of("ruby").is_none(), "there is no bare name to fight over");
    assert_eq!(pixel(&reg, &atlas, "aaa:ruby", 1), [255, 0, 0, 255]);
    assert_eq!(pixel(&reg, &atlas, &format!("{b_ns}:ruby"), 1), [0, 0, 255, 255]);
    assert_eq!(reg.resolve("ruby", "aaa"), Some(ra), "a bare name means my own namespace");
    assert_eq!(reg.resolve("stone", "aaa"), reg.id_of("phaneuron:stone"), "then the base game");
}

#[test]
fn bad_mods_are_skipped_with_their_reasons() {
    let base = fake_base("badmods");
    let mk = |name: &str, toml: &str| {
        let d = tmp(name);
        put(&d, "mod.toml", toml);
        d
    };
    let mods = vec![
        mk("bm1", "id = \"alpha\"\n"),
        mk("bm2", "id = \"alpha\"\n"),              // duplicate id
        mk("bm3", "id = \"Bad-Id\"\n"),             // invalid characters
        mk("bm4", "id = \"phaneuron\"\n"),          // reserved
        mk("bm5", "id = \"needy\"\nrequires = [\"nope\"]\n"), // missing requirement
        mk("bm6", "id = \"friend\"\nrequires = [\"alpha\"]\n"), // satisfied requirement
        mk("bm7", "id = [broken\n"),                // syntax error
    ];
    let mut dirs = vec![base];
    dirs.extend(mods);
    let assets = Assets::with_roots(dirs);
    for ok in ["phaneuron", "alpha", "friend"] {
        assert!(assets.has_namespace(ok), "{ok} should load");
    }
    for bad in ["needy", "bad_id", "Bad-Id"] {
        assert!(!assets.has_namespace(bad), "{bad} should be skipped");
    }
    // the base game cannot be taken over by a mod
    assert_eq!(assets.list_defs("blocks", "toml").iter().filter(|d| d.namespace == "phaneuron").count(), 1);
}

#[test]
fn a_mod_can_explicitly_override_a_definition_but_not_invent_one() {
    let base = tmp("ov_base");
    put(&base, "blocks/grass.toml", "color = \"#ff0000\"\n");
    let skin = tmp("ov_skin");
    put(&skin, "mod.toml", "id = \"skin\"\n");
    put(&skin, "override/phaneuron/blocks/grass.toml", "color = \"#0000ff\"\n");
    put(&skin, "override/phaneuron/blocks/ghost.toml", "color = \"#00ff00\"\n"); // overrides nothing
    let assets = Assets::with_roots(vec![base, skin]);
    let defs = assets.list_defs("blocks", "toml");
    assert_eq!(defs.len(), 1, "an override never creates a new definition");
    assert!(defs[0].path.to_string_lossy().contains("override"));
    let (reg, atlas) = blocks::load(&assets, 8).unwrap();
    assert_eq!(pixel(&reg, &atlas, "phaneuron:grass", 1), [0, 0, 255, 255]);
    assert!(reg.id_of("phaneuron:ghost").is_none());
}

#[test]
fn a_block_can_use_a_texture_from_another_namespace() {
    let base = tmp("xref_base");
    put(&base, "blocks/stone.toml", "color = \"#808080\"\n");
    fs::create_dir_all(base.join("textures/blocks")).unwrap();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([9, 8, 7, 255])).save(base.join("textures/blocks/shared.png")).unwrap();
    let m = tmp("xref_mod");
    put(&m, "mod.toml", "id = \"user\"\n");
    put(&m, "blocks/thing.toml", "texture = \"phaneuron:textures/blocks/shared.png\"\n");
    let (reg, atlas) = load_with(vec![base, m]);
    assert_eq!(pixel(&reg, &atlas, "user:thing", 1), [9, 8, 7, 255]);
}

// ---------------------------------------------------------------------------
// block states
// ---------------------------------------------------------------------------

#[test]
fn block_states_pack_into_bits_and_round_trip() {
    let base = fake_base("st_base");
    let m = tmp("st_mod");
    put(&m, "mod.toml", "id = \"farm\"\n");
    put(
        &m,
        "blocks/crop.toml",
        "[state.growth]\nvalues = 8\n[state.facing]\nvalues = [\"north\", \"east\", \"south\", \"west\"]\n[state.wet]\nvalues = [\"dry\", \"wet\"]\n",
    );
    let (reg, _) = load_with(vec![base, m]);
    let st = &reg.blocks[reg.id_of("farm:crop").unwrap() as usize].states;
    assert!(!st.is_empty() && reg.blocks[reg.id_of("phaneuron:stone").unwrap() as usize].states.is_empty());

    let mut s = 0u16;
    s = st.set(s, "growth", 5);
    s = st.set(s, "facing", st.index_of("facing", "east").unwrap());
    s = st.set(s, "wet", 1);
    assert_eq!((st.get(s, "growth"), st.get(s, "wet")), (Some(5), Some(1)));
    assert_eq!(st.value_name(s, "facing"), Some("east"));
    assert_eq!(st.quarter_turns(s), 1);
    assert_eq!(st.describe(s), "facing=east growth=5 wet=wet");
    // changing one field leaves the others alone
    let s2 = st.set(s, "growth", 2);
    assert_eq!((st.get(s2, "growth"), st.value_name(s2, "facing"), st.get(s2, "wet")), (Some(2), Some("east"), Some(1)));
    // out-of-range values clamp, unknown fields are ignored, the default state is 0
    assert_eq!(st.get(st.set(0, "growth", 99), "growth"), Some(7));
    assert_eq!(st.set(s, "nonsense", 1), s);
    assert_eq!(st.describe(0), "facing=north growth=0 wet=dry");
    assert_eq!(st.get(0, "missing"), None);
}

#[test]
fn invalid_state_definitions_skip_only_that_block() {
    let base = fake_base("badst_base");
    let m = tmp("badst_mod");
    put(&m, "mod.toml", "id = \"bad\"\n");
    put(&m, "blocks/wrong_facing.toml", "[state.facing]\nvalues = [\"a\", \"b\"]\n");
    put(&m, "blocks/too_big.toml", "[state.a]\nvalues = 256\n[state.b]\nvalues = 256\n[state.c]\nvalues = 2\n");
    put(&m, "blocks/one_value.toml", "[state.x]\nvalues = 1\n");
    put(&m, "blocks/repeated.toml", "[state.x]\nvalues = [\"y\", \"y\"]\n");
    put(&m, "blocks/bad_name.toml", "[state.Bad-Name]\nvalues = 2\n");
    put(&m, "blocks/syntax.toml", "color = \n");
    put(&m, "blocks/good.toml", "[state.on]\nvalues = 2\n");
    let (reg, _) = load_with(vec![base, m]);
    assert!(reg.id_of("bad:good").is_some());
    for gone in ["wrong_facing", "too_big", "one_value", "repeated", "bad_name", "syntax"] {
        assert!(reg.id_of(&format!("bad:{gone}")).is_none(), "{gone} should have been skipped");
    }
    assert!(reg.id_of("phaneuron:stone").is_some(), "everything else still loads");
}

#[test]
fn stand_ins_keep_missing_blocks_and_are_not_selectable() {
    let (reg, _) = load_with(vec!["assets".into()]);
    let with = reg.with_missing(&["gems:ruby".into(), "stone".into(), "oldmod_thing".into()]);
    assert_eq!(with.blocks.len(), reg.blocks.len() + 2, "'stone' exists, the other two get stand-ins");
    assert_eq!(with.selectable(), reg.selectable(), "players cannot pick a stand-in");
    let ruby = &with.blocks[with.id_of("gems:ruby").unwrap() as usize];
    assert!(ruby.missing && ruby.id == "gems:ruby" && ruby.tiles == [0; 3]);
    assert!(with.id_of("phaneuron:oldmod_thing").is_some(), "old bare names mean the base game");
    assert_eq!(with.resolve("stone", "phaneuron"), reg.id_of("phaneuron:stone"));
}

// ---------------------------------------------------------------------------
// the mesher turns models with `facing`
// ---------------------------------------------------------------------------

#[test]
fn models_turn_to_match_their_facing() {
    let (reg, atlas) = load_with(vec!["assets".into(), tip_mod()]);
    let id = reg.id_of("tipmod:tip").unwrap();
    let states = &reg.blocks[id as usize].states;
    assert!(reg.blocks[id as usize].model.is_some());

    for (name, expect) in [("north", (0.0, -1.0)), ("east", (1.0, 0.0)), ("south", (0.0, 1.0)), ("west", (-1.0, 0.0))] {
        let state = states.set(0, "facing", states.index_of("facing", name).unwrap());
        let idx = Chunk::idx(5, 10, 5);
        let mut blocks = vec![0u16; CW * CW * CH];
        blocks[idx] = id;
        let mut st = HashMap::new();
        if state != 0 {
            st.insert(idx as u32, state);
        }
        let view = NeighborView { key: (0, 0), center: Arc::new(Chunk::from_parts(blocks, st, 10)), xm: None, xp: None, zm: None, zp: None };
        let m = mesh::build_view(&view, &reg, &atlas.info(), 0);
        assert_eq!(m.vertices.len(), 3);
        let centre = Vec3::new(5.5 * BLOCK, 0.0, 5.5 * BLOCK);
        let tip = m
            .vertices
            .iter()
            .map(|v| Vec3::new(v.pos[0] - centre.x, 0.0, v.pos[2] - centre.z))
            .max_by(|a, b| a.length().total_cmp(&b.length()))
            .unwrap()
            .normalize();
        assert!((tip.x - expect.0).abs() < 1e-3 && (tip.z - expect.1).abs() < 1e-3, "facing {name}: tip points {tip:?}");
    }
}

#[test]
fn placed_blocks_face_the_player() {
    use std::f32::consts::{FRAC_PI_2, PI};
    assert_eq!(game::facing_toward_player(0.0), "south", "looking north, the front faces back at you");
    assert_eq!(game::facing_toward_player(FRAC_PI_2), "west");
    assert_eq!(game::facing_toward_player(PI), "north");
    assert_eq!(game::facing_toward_player(-FRAC_PI_2), "east");

    let (reg, atlas) = load_with(vec!["assets".into(), tip_mod()]);
    let mut s = session(reg.clone(), &atlas, None);
    let tip = reg.id_of("tipmod:tip").unwrap();
    let st = &reg.blocks[tip as usize].states;
    s.player.yaw = FRAC_PI_2; // looking east
    assert_eq!(st.value_name(s.placement_state(tip), "facing"), Some("west"));
    s.player.yaw = 0.0;
    assert_eq!(st.value_name(s.placement_state(tip), "facing"), Some("south"));
    // blocks without a facing always start in the default state
    assert_eq!(s.placement_state(reg.id_of("phaneuron:stone").unwrap()), 0);
}

// ---------------------------------------------------------------------------
// terrain and noise
// ---------------------------------------------------------------------------

/// The terrain code of version 0.4.0, copied verbatim, to prove old worlds still generate the same.
mod old_terrain {
    use crate::world::CH;
    // ---------- noise ----------

    fn hash2(ix: i32, iz: i32, seed: u32) -> f32 {
        let mut h = (ix as u32).wrapping_mul(0x27d4_eb2d)
            ^ (iz as u32).wrapping_mul(0x1656_67b1)
            ^ seed.wrapping_mul(0x9e37_79b1);
        h ^= h >> 15;
        h = h.wrapping_mul(0x85eb_ca6b);
        h ^= h >> 13;
        h = h.wrapping_mul(0xc2b2_ae35);
        h ^= h >> 16;
        h as f32 / u32::MAX as f32
    }

    fn value_noise(x: f32, z: f32, seed: u32) -> f32 {
        let (x0, z0) = (x.floor(), z.floor());
        let (fx, fz) = (x - x0, z - z0);
        let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
        let (ix, iz) = (x0 as i32, z0 as i32);
        let a = hash2(ix, iz, seed);
        let b = hash2(ix + 1, iz, seed);
        let c = hash2(ix, iz + 1, seed);
        let d = hash2(ix + 1, iz + 1, seed);
        let top = a + (b - a) * sx;
        let bot = c + (d - c) * sx;
        top + (bot - top) * sz
    }

    /// Fractal noise, roughly 0..1.
    pub fn fbm(x: f32, z: f32, seed: u32, octaves: u32) -> f32 {
        let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
        for o in 0..octaves.max(1) {
            sum += amp * value_noise(x * freq, z * freq, seed.wrapping_add(o * 101));
            norm += amp;
            amp *= 0.5;
            freq *= 2.0;
        }
        sum / norm
    }

    pub fn height(x: i32, z: i32, seed: u32) -> i32 {
        let n = fbm(x as f32 * 0.006, z as f32 * 0.006, seed, 4);
        let h = 60.0 + (n - 0.5) * 2.0 * 32.0;
        (h.round() as i32).clamp(1, CH as i32 - 2)
    }
}

#[test]
fn the_default_terrain_is_identical_to_version_0_4_0() {
    let (reg, _) = load_with(vec!["assets".into()]);
    for seed in [1337u32, 42, 99_999, 2_589_724_975] {
        let t = Terrain::new(&DimensionDef::builtin(), &reg, seed);
        for z in (-300..300).step_by(11) {
            for x in (-300..300).step_by(13) {
                assert_eq!(t.height_at(x, z), old_terrain::height(x, z, seed), "seed {seed} at {x},{z}");
            }
        }
    }
}

#[test]
fn every_noise_kind_stays_in_range_is_deterministic_and_differs() {
    let kinds = [NoiseType::Value, NoiseType::Perlin, NoiseType::Simplex, NoiseType::Ridged];
    let mut fields: Vec<Vec<f32>> = Vec::new();
    for kind in kinds {
        let layer = NoiseLayer { kind, ..NoiseLayer::default() };
        let mut v = Vec::new();
        for i in 0..1500 {
            let (x, z) = (i as f32 * 7.3 - 4000.0, (i * i % 977) as f32 * 3.1 - 1500.0);
            let n = terrain::noise01(&layer, x, z, 42);
            assert!((0.0..=1.0).contains(&n), "{kind:?} out of range: {n}");
            assert_eq!(n, terrain::noise01(&layer, x, z, 42), "{kind:?} must be deterministic");
            v.push(n);
        }
        let spread = v.iter().cloned().fold(0.0f32, f32::max) - v.iter().cloned().fold(1.0f32, f32::min);
        assert!(spread > 0.25, "{kind:?} should actually vary: {spread}");
        fields.push(v);
    }
    for a in 0..kinds.len() {
        for b in a + 1..kinds.len() {
            let diff = fields[a].iter().zip(&fields[b]).filter(|(p, q)| (*p - *q).abs() > 1e-3).count();
            assert!(diff > 1000, "{:?} and {:?} must not be the same noise", kinds[a], kinds[b]);
        }
    }
    // gradient noise is smooth
    let perlin = NoiseLayer { kind: NoiseType::Perlin, ..NoiseLayer::default() };
    for i in 0..200 {
        let (a, b) = (terrain::noise01(&perlin, i as f32, 5.0, 1), terrain::noise01(&perlin, i as f32 + 1.0, 5.0, 1));
        assert!((a - b).abs() < 0.06, "neighbouring blocks should have similar height");
    }
    // a different seed gives a different world
    assert_ne!(terrain::noise01(&perlin, 100.0, 100.0, 1), terrain::noise01(&perlin, 100.0, 100.0, 2));
}

#[test]
fn several_noise_layers_are_averaged_by_weight() {
    let (reg, _) = load_with(vec!["assets".into()]);
    let l0 = NoiseLayer { kind: NoiseType::Perlin, weight: 1.0, base_height: 50.0, amplitude: 10.0, frequency: 0.02, ..NoiseLayer::default() };
    let l1 = NoiseLayer { kind: NoiseType::Simplex, weight: 3.0, base_height: 70.0, amplitude: 20.0, frequency: 0.01, ..NoiseLayer::default() };
    let mut dim = DimensionDef::builtin();
    dim.terrain.noise = vec![l0.clone(), l1.clone()];
    let seed = 555;
    let t = Terrain::new(&dim, &reg, seed);
    for (x, z) in [(0, 0), (31, -17), (-200, 90), (1000, 1000), (-55, -55)] {
        let h = |l: &NoiseLayer, s: u32| l.base_height + (terrain::noise01(l, x as f32, z as f32, s) - 0.5) * 2.0 * l.amplitude;
        let expect = ((h(&l0, seed) * 1.0 + h(&l1, seed.wrapping_add(7919)) * 3.0) / 4.0).round() as i32;
        assert_eq!(t.height_at(x, z), expect.clamp(1, CH as i32 - 2), "at {x},{z}");
    }
}

// ---------------------------------------------------------------------------
// dimensions, characters, config
// ---------------------------------------------------------------------------

#[test]
fn world_toml_defines_namespaced_dimensions_with_validated_noise() {
    let base = fake_base("dim_base");
    put(
        &base,
        "world.toml",
        r##"
[dimension.base]
name = "B"
shader = "normal"
day_length = 600
fixed_time = 0.25
[dimension.base.terrain]
surface = "phaneuron:stone"
subsurface_depth = 3
[[dimension.base.terrain.noise]]
kind = "perlin"
frequency = 0.01
weight = 2
[[dimension.base.terrain.noise]]
kind = "nonsense"
[[dimension.base.terrain.noise]]
kind = "ridged"
sharpness = 2.0
octaves = 99
[dimension.base.sky]
top = "#112233"
[dimension.base.physics]
gravity = 10
[dimension."bad id"]
name = "never"
"##,
    );
    let m = tmp("dim_mod");
    put(&m, "mod.toml", "id = \"cave\"\n");
    put(&m, "world.toml", "[dimension.deep]\nname = \"Deep\"\n");
    let dims = dimension::load_all(&Assets::with_roots(vec![base, m]));
    let ids: Vec<&str> = dims.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["phaneuron:base", "cave:deep"]);

    let d = &dims[0];
    assert_eq!((d.name.as_str(), d.shader.as_str()), ("B", "simple"), "a shader that does not exist yet falls back to simple");
    assert_eq!((d.day_length, d.fixed_time), (600.0, Some(0.25)));
    assert_eq!(d.terrain.surface, "phaneuron:stone");
    assert_eq!(d.terrain.subsurface_depth, 3);
    assert_eq!(d.terrain.noise.len(), 2, "the layer with an unknown kind is skipped");
    assert_eq!((d.terrain.noise[0].kind, d.terrain.noise[0].weight, d.terrain.noise[0].frequency), (NoiseType::Perlin, 2.0, 0.01));
    assert_eq!((d.terrain.noise[1].kind, d.terrain.noise[1].sharpness, d.terrain.noise[1].octaves), (NoiseType::Ridged, 2.0, 8));
    assert_eq!(d.sky.top.0, [0x11, 0x22, 0x33]);
    assert_eq!(d.physics.gravity, 10.0);
    assert_eq!((dims[1].namespace.as_str(), dims[1].name.as_str()), ("cave", "Deep"));
    assert_eq!(dims[1].folder_name(), "cave_deep");
    assert_eq!(dims[1].terrain.noise.len(), 1, "defaults fill in everything that is not written");
}

#[test]
fn missing_or_broken_world_toml_falls_back_to_the_builtin_dimension() {
    let builtin = format!("{:?}", DimensionDef::builtin());
    let none = dimension::load_all(&Assets::with_roots(vec![fake_base("dim_none")]));
    assert_eq!(none.len(), 1);
    assert_eq!(format!("{:?}", none[0]), builtin);

    let broken = fake_base("dim_broken");
    put(&broken, "world.toml", "[dimension.base\nthis is not toml");
    assert_eq!(format!("{:?}", dimension::load_all(&Assets::with_roots(vec![broken]))[0]), builtin);

    let empty_noise = fake_base("dim_empty");
    put(&empty_noise, "world.toml", "[dimension.base.terrain]\n[[dimension.base.terrain.noise]]\nkind = \"nope\"\n");
    assert_eq!(dimension::load_all(&Assets::with_roots(vec![empty_noise]))[0].terrain.noise.len(), 1, "no usable layer: default terrain");
}

#[test]
fn noise_parameters_are_checked_per_kind() {
    let allowed = |kind: &str| -> Vec<&'static str> {
        let k = schema::noise_kind(kind).unwrap();
        schema::NOISE_COMMON.iter().chain(k.extra.iter()).map(|f| f.name).collect()
    };
    let table: toml::Table = toml::from_str("kind = \"perlin\"\nsharpness = 2.0\nfrequency = 0.1\n").unwrap();
    assert_eq!(schema::check_names("test", "", &table, &allowed("perlin")), 1, "perlin has no sharpness");
    assert_eq!(schema::check_names("test", "", &table, &allowed("ridged")), 0, "ridged does");
    assert!(schema::noise_kind("nonsense").is_none());
}

#[test]
fn the_shipped_world_toml_and_character_match_the_built_in_defaults() {
    let assets = Assets::with_roots(vec!["assets".into()]);
    let dims = dimension::load_all(&assets);
    assert_eq!(format!("{:?}", dims[0]), format!("{:?}", DimensionDef::builtin()));
    let chars = character::load_all(&assets);
    assert_eq!(format!("{:?}", chars[0]), format!("{:?}", CharacterDef::default()));
}

#[test]
fn characters_are_validated_and_shape_the_player() {
    let base = fake_base("chr_base");
    put(&base, "characters/small.toml", "name = \"Small\"\nhitbox = [0.3, 1.0]\nsneak_height = 0.5\neye_height = 0.9\nwalk_speed = 3.0\n");
    put(&base, "characters/negative.toml", "walk_speed = -1.0\n");
    put(&base, "characters/tall_sneak.toml", "sneak_height = 3.0\n");
    put(&base, "characters/high_eyes.toml", "eye_height = 5.0\n");
    put(&base, "characters/huge.toml", "hitbox = [9.0, 2.0]\n");
    put(&base, "characters/syntax.toml", "walk_speed = \n");
    let chars = character::load_all(&Assets::with_roots(vec![base]));
    assert_eq!(chars.len(), 1, "only the valid character remains");
    assert_eq!((chars[0].id.as_str(), chars[0].name.as_str(), chars[0].walk_speed), ("phaneuron:small", "Small", 3.0));

    let p = Player::with_character(Vec3::ZERO, &chars[0]);
    assert_eq!((p.hitbox.half_width, p.hitbox.height, p.hitbox.sneak_height), (0.15, 1.0, 0.5));
    assert_eq!((p.body.half_width, p.eye), (0.15, 0.9));
}

#[test]
fn config_survives_old_sections_and_syntax_errors() {
    let base = fake_base("cfg_base");
    put(&base, "config.toml", "[world]\nseed = 1\n[sky]\ntop = \"#000000\"\n[player]\nwalk_speed = 99\n[render]\nrender_distance = 5\nrender_distanse = 9\n");
    let cfg = Config::load(&Assets::with_roots(vec![base])).unwrap();
    assert_eq!(cfg.render.render_distance, 5);
    assert_eq!(cfg.input.mouse_sensitivity, 0.0022);

    let broken = fake_base("cfg_broken");
    put(&broken, "config.toml", "[render\nnonsense");
    let cfg = Config::load(&Assets::with_roots(vec![broken])).unwrap();
    assert_eq!(cfg.render.render_distance, Config::default().render.render_distance, "defaults, not a crash");
}

// ---------------------------------------------------------------------------
// world storage: state, block data, snapshots
// ---------------------------------------------------------------------------

#[test]
fn state_and_block_data_follow_the_block() {
    let (mut world, _, _) = test_world();
    let y = world.height_at(0, 0) + 1;
    world.set_cell(0, y, 0, Cell { id: 2, state: 5 });
    assert_eq!((world.get(0, y, 0), world.state(0, y, 0)), (2, 5));
    let idx = Chunk::idx(0, y as usize, 0) as u32;
    assert_eq!(world.edits()[&(0, 0)][&idx], Cell { id: 2, state: 5 }, "the edit records the state");

    assert!(world.set_block_data(0, y, 0, Some(vec![1, 2, 3])));
    assert_eq!(world.block_data(0, y, 0), Some(&[1u8, 2, 3][..]));
    assert!(world.take_data_dirty() && !world.take_data_dirty());

    world.set_state(0, y, 0, 7);
    assert_eq!(world.state(0, y, 0), 7);
    assert_eq!(world.block_data(0, y, 0), Some(&[1u8, 2, 3][..]), "a state change keeps the block's data");

    world.set_block(0, y, 0, 3);
    assert_eq!((world.get(0, y, 0), world.state(0, y, 0)), (3, 0), "a new block starts in the default state");
    assert_eq!(world.block_data(0, y, 0), None, "and does not inherit the old block's data");

    assert!(!world.set_block_data(0, y + 5, 0, Some(vec![9])), "air cannot hold data");
    assert!(world.set_cell(0, y, 0, Cell { id: 3, state: 0 }).is_empty(), "setting the same cell again changes nothing");
}

#[test]
fn chunks_are_copy_on_write_snapshots_with_versions() {
    let (mut world, _, _) = test_world();
    let y = world.height_at(5, 5);
    let snapshot = world.chunk((0, 0)).unwrap().clone();
    let (old_id, v0) = (snapshot.get(5, y as usize, 5), snapshot.version);
    world.set_block(5, y, 5, 0);
    assert_eq!(snapshot.get(5, y as usize, 5), old_id, "a snapshot never changes under a running job");
    assert_eq!(snapshot.version, v0);
    assert_eq!(world.get(5, y, 5), 0);
    assert_eq!(world.chunk((0, 0)).unwrap().version, v0 + 1);

    // an interior edit leaves the neighbours alone; a border edit tells them to re-mesh
    let (n_before, e_before) = (world.chunk((-1, 0)).unwrap().version, world.chunk((1, 0)).unwrap().version);
    world.set_block(5, y - 1, 5, 0);
    assert_eq!(world.chunk((-1, 0)).unwrap().version, n_before);
    let yb = world.height_at(0, 5);
    world.set_block(0, yb, 5, 0);
    assert_eq!(world.chunk((-1, 0)).unwrap().version, n_before + 1, "x = 0 touches the chunk on the west");
    assert_eq!(world.chunk((1, 0)).unwrap().version, e_before);
}

#[test]
fn bodies_fall_land_and_fly() {
    let (world, _, _) = test_world();
    let ground = (world.height_at(0, 0) as f32 + 1.0) * BLOCK;
    let mut body = Body::new(Vec3::new(0.25, ground + 6.0, 0.25), 0.3, 2.0);
    for _ in 0..180 {
        body.vel_y -= GRAVITY / 60.0;
        let v = Vec3::new(0.0, body.vel_y, 0.0);
        physics::move_body(&world, &mut body, v, 1.0 / 60.0, false);
    }
    assert!(body.on_ground);
    assert!((body.pos.y - ground).abs() < 0.01, "lands exactly on the ground: {} vs {ground}", body.pos.y);

    let y0 = body.pos.y;
    for _ in 0..60 {
        physics::move_body(&world, &mut body, Vec3::new(0.0, 3.0, 0.0), 1.0 / 60.0, true);
    }
    assert!((body.pos.y - y0 - 3.0).abs() < 0.05, "flying moves straight up");
    assert!(!body.on_ground);
}

// ---------------------------------------------------------------------------
// saves
// ---------------------------------------------------------------------------

fn persist<'a>(world: &'a World, dimension: &'a str, edits: bool, data: bool) -> Persist<'a> {
    Persist { dimension, edits: world.edits(), blockdata: world.blockdata(), registry: &world.registry, entities: crate::save::EntitySave::default(), write_edits: edits, write_data: data, write_entities: false }
}

fn save_data(ticks: u64) -> SaveData {
    SaveData { player: PlayerSave { x: 1.0, y: 2.0, z: 3.0, yaw: 0.5, pitch: -0.25, health: None }, selected_block: "phaneuron:stone".into(), time_ticks: ticks }
}

#[test]
fn states_block_data_and_time_round_trip_through_a_save() {
    let (reg, _) = load_with(vec!["assets".into(), tip_mod()]);
    let dir = tmp("save_rt");
    let meta = save::create_world(&dir, "RT", 11).unwrap();
    let dim = DimensionDef::builtin();
    let mut world = World::new(reg.clone(), &dim, 11);
    world.generate((0, 0));
    let tip = reg.id_of("tipmod:tip").unwrap();
    let south = reg.blocks[tip as usize].states.set(0, "facing", 2);
    let y = world.height_at(3, 4) + 1;
    world.set_cell(3, y, 4, Cell { id: tip, state: south });
    world.set_block_data(3, y, 4, Some(vec![42; 100]));
    save::save_world(&meta, &save_data(4321), &persist(&world, &dim.folder_name(), true, true)).unwrap();

    let saved = save::load_world(&meta, &reg, &dim.folder_name()).unwrap();
    assert_eq!(saved.time_ticks, 4321);
    let idx = Chunk::idx(3, y as usize, 4) as u32;
    assert_eq!(saved.edits[&(0, 0)][&idx], Cell { id: tip, state: south });
    assert_eq!(saved.blockdata[&(0, 0)][&idx], vec![42; 100]);
    assert!(meta.folder.join("dimensions/phaneuron_base/edits.bin").is_file());
    assert!(!meta.folder.join("edits.bin").exists(), "new saves use the per-dimension layout");

    // another dimension of the same world has its own, empty, storage
    let other = save::load_world(&meta, &reg, "cave_deep").unwrap();
    assert!(other.edits.is_empty() && other.blockdata.is_empty());
}

#[test]
fn blocks_from_a_missing_mod_survive_a_load_and_save_cycle() {
    let tip_dir = tip_mod();
    let (with_mod, _) = load_with(vec!["assets".into(), tip_dir]);
    let (without_mod, _) = load_with(vec!["assets".into()]);
    let dir = tmp("save_missing");
    let meta = save::create_world(&dir, "M", 3).unwrap();
    let dim = DimensionDef::builtin();
    let folder = dim.folder_name();

    let mut w1 = World::new(with_mod.clone(), &dim, 3);
    w1.generate((0, 0));
    let tip = with_mod.id_of("tipmod:tip").unwrap();
    let y = w1.height_at(2, 2) + 1;
    let state = with_mod.blocks[tip as usize].states.set(0, "facing", 3);
    w1.set_cell(2, y, 2, Cell { id: tip, state });
    save::save_world(&meta, &save_data(1), &persist(&w1, &folder, true, false)).unwrap();

    // play without the mod: the block is a stand-in, and saving writes it back unchanged
    let saved = save::load_world(&meta, &without_mod, &folder).unwrap();
    let stand_in = saved.registry.id_of("tipmod:tip").expect("a stand-in exists");
    assert!(saved.registry.blocks[stand_in as usize].missing);
    assert_eq!(saved.registry.selectable(), without_mod.selectable());
    let mut w2 = World::new(saved.registry.clone(), &dim, 3);
    w2.set_edits(saved.edits);
    w2.generate((0, 0));
    assert_eq!(w2.get(2, y, 2), stand_in, "the block is still there while the mod is off");
    assert_eq!(w2.state(2, y, 2), state, "and so is its state");
    save::save_world(&meta, &save_data(2), &persist(&w2, &folder, true, false)).unwrap();

    // turn the mod back on: the original block returns
    let back = save::load_world(&meta, &with_mod, &folder).unwrap();
    let idx = Chunk::idx(2, y as usize, 2) as u32;
    assert_eq!(back.edits[&(0, 0)][&idx], Cell { id: tip, state });
}

fn v1_edits_bytes() -> Vec<u8> {
    // version 1: palette of bare names, entries without state
    let mut b = b"PHED\x01".to_vec();
    b.extend_from_slice(&3u16.to_le_bytes());
    for name in ["air", "stone", "grass"] {
        b.push(name.len() as u8);
        b.extend_from_slice(name.as_bytes());
    }
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&(-2i32).to_le_bytes());
    b.extend_from_slice(&5i32.to_le_bytes());
    b.extend_from_slice(&3u32.to_le_bytes());
    for (idx, pal) in [(100u32, 1u16), (200, 2), (300, 0)] {
        b.extend_from_slice(&idx.to_le_bytes());
        b.extend_from_slice(&pal.to_le_bytes());
    }
    b
}

#[test]
fn version_1_edit_files_and_the_old_folder_layout_still_load_and_get_upgraded() {
    let (reg, _) = load_with(vec!["assets".into()]);
    let stone = reg.id_of("phaneuron:stone").unwrap();
    let grass = reg.id_of("phaneuron:grass").unwrap();

    let edits = save::decode_edits(&v1_edits_bytes(), &reg).unwrap();
    let chunk = &edits[&(-2, 5)];
    assert_eq!(chunk[&100], Cell { id: stone, state: 0 }, "bare names mean the base game");
    assert_eq!(chunk[&200], Cell { id: grass, state: 0 });
    assert_eq!(chunk[&300], Cell { id: 0, state: 0 });

    // a world folder as 0.2 to 0.4 wrote it: edits.bin next to world.toml
    let dir = tmp("legacy");
    let meta = save::create_world(&dir, "Old", 9).unwrap();
    fs::write(meta.folder.join("edits.bin"), v1_edits_bytes()).unwrap();
    let saved = save::load_world(&meta, &reg, "phaneuron_base").unwrap();
    assert_eq!(saved.edits[&(-2, 5)][&100].id, stone);

    // saving upgrades the layout and keeps the old file as a backup
    let dim = DimensionDef::builtin();
    let mut world = World::new(saved.registry.clone(), &dim, 9);
    world.set_edits(saved.edits);
    save::save_world(&meta, &save_data(0), &persist(&world, "phaneuron_base", true, false)).unwrap();
    assert!(meta.folder.join("dimensions/phaneuron_base/edits.bin").is_file());
    assert!(meta.folder.join("edits.bin.v1").is_file() && !meta.folder.join("edits.bin").exists());
    let again = save::load_world(&meta, &reg, "phaneuron_base").unwrap();
    assert_eq!(again.edits[&(-2, 5)][&200], Cell { id: grass, state: 0 });
}

#[test]
fn damaged_save_files_are_rejected_not_trusted() {
    let (reg, _) = load_with(vec!["assets".into()]);
    for bad in [&b""[..], b"nope", b"PHED\x09\x00\x00", b"PHED\x02\x01\x00\x03ab"] {
        assert!(save::decode_edits(bad, &reg).is_err());
    }
    let good = save::encode_blockdata(&HashMap::from([((0, 0), HashMap::from([(5u32, vec![1u8, 2, 3])]))]));
    assert_eq!(save::decode_blockdata(&good).unwrap()[&(0, 0)][&5], vec![1, 2, 3]);
    for cut in 0..good.len() {
        assert!(save::decode_blockdata(&good[..cut]).is_err(), "truncated at {cut} must fail");
    }
    let mut huge = b"PHBD\x01".to_vec();
    huge.extend_from_slice(&1u32.to_le_bytes());
    huge.extend_from_slice(&[0; 8]);
    huge.extend_from_slice(&1u32.to_le_bytes());
    huge.extend_from_slice(&0u32.to_le_bytes());
    huge.extend_from_slice(&(u32::MAX).to_le_bytes());
    assert!(save::decode_blockdata(&huge).is_err(), "an absurd length is refused before allocating");
}

// ---------------------------------------------------------------------------
// background loader
// ---------------------------------------------------------------------------

fn wait_for<T>(loader: &mut ChunkLoader, want: usize, mut keep: impl FnMut(Done) -> Option<T>) -> Vec<T> {
    let mut got = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while got.len() < want {
        assert!(Instant::now() < deadline, "the workers did not finish in time");
        for d in loader.poll(64) {
            if let Some(t) = keep(d) {
                got.push(t);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    got
}

#[test]
fn worker_threads_generate_and_mesh_exactly_like_the_game_thread() {
    let (reg, atlas) = load_with(vec!["assets".into()]);
    let mut reference = World::new(reg.clone(), &DimensionDef::builtin(), 77);
    let keys: Vec<(i32, i32)> = (-1..=1).flat_map(|z| (-1..=1).map(move |x| (x, z))).collect();
    for &k in &keys {
        reference.generate(k);
    }

    let mut loader = ChunkLoader::new(reference.terrain().clone(), reg.clone(), atlas.info(), 3);
    for &k in &keys {
        assert!(loader.request_gen(k, None));
        assert!(!loader.request_gen(k, None), "a chunk already being generated is not requested twice");
        assert!(loader.is_pending_gen(k));
    }
    let chunks = wait_for(&mut loader, 9, |d| match d {
        Done::Gen { key, chunk } => Some((key, chunk)),
        _ => None,
    });
    assert_eq!(loader.in_flight(), (0, 0));
    let mut built = World::new(reg.clone(), &DimensionDef::builtin(), 77);
    for (key, chunk) in chunks {
        for (x, y, z) in [(0, 10, 0), (7, 55, 9), (15, 70, 15), (3, 5, 12)] {
            assert_eq!(chunk.get(x, y, z), reference.chunk(key).unwrap().get(x, y, z), "chunk {key:?} at {x},{y},{z}");
        }
        built.insert_chunk(key, chunk);
    }

    let view = built.neighbor_view((0, 0)).unwrap();
    let version = view.center.version;
    assert!(loader.request_mesh(view));
    let meshes = wait_for(&mut loader, 1, |d| match d {
        Done::Mesh { key, version, mesh } => Some((key, version, mesh)),
        _ => None,
    });
    let (key, v, mesh) = &meshes[0];
    let sync = mesh::build(&reference, &atlas.info(), (0, 0));
    assert_eq!((*key, *v), ((0, 0), version));
    assert_eq!((mesh.vertices.len(), mesh.indices.len()), (sync.vertices.len(), sync.indices.len()));
    assert!(!mesh.indices.is_empty());

    // an edit makes the finished mesh stale: its version no longer matches
    let y = built.height_at(5, 5);
    built.set_block(5, y, 5, 0);
    assert_ne!(built.chunk((0, 0)).unwrap().version, *v);
}

#[test]
fn dropping_the_loader_stops_the_workers_and_edits_travel_to_generation_jobs() {
    let (reg, atlas) = load_with(vec!["assets".into()]);
    let dim = DimensionDef::builtin();
    let mut world = World::new(reg.clone(), &dim, 5);
    world.generate((4, 4));
    let y = world.height_at(4 * 16 + 1, 4 * 16 + 1);
    world.set_block(4 * 16 + 1, y, 4 * 16 + 1, 0);
    let edits = world.edits_for((4, 4));
    assert!(edits.is_some());

    let mut loader = ChunkLoader::new(world.terrain().clone(), reg, atlas.info(), 2);
    loader.request_gen((4, 4), edits);
    let got = wait_for(&mut loader, 1, |d| match d {
        Done::Gen { chunk, .. } => Some(chunk),
        _ => None,
    });
    assert_eq!(got[0].get(1, y as usize, 1), 0, "the player's edit is applied by the worker too");
    drop(loader); // must not hang or panic
}

// ---------------------------------------------------------------------------
// the clock
// ---------------------------------------------------------------------------

#[test]
fn the_game_clock_runs_at_twenty_ticks_per_second_whatever_the_frame_rate() {
    let (reg, atlas) = load_with(vec!["assets".into()]);
    for fps in [20.0f32, 30.0, 60.0, 144.0] {
        let mut s = session(reg.clone(), &atlas, None);
        for _ in 0..(fps as u32) {
            s.update(1.0 / fps, &Keys::default());
        }
        assert!((19..=21).contains(&s.ticks), "{fps} fps gave {} ticks in one second", s.ticks);
    }
    let mut s = session(reg, &atlas, None);
    s.update(1.0, &Keys::default());
    assert!(s.ticks <= 5, "a long hitch does not make the game race to catch up: {}", s.ticks);
}

#[test]
fn the_world_clock_starts_in_the_morning_and_can_be_frozen() {
    let mut dim = DimensionDef::builtin();
    dim.day_length = 1200.0; // 24000 ticks
    assert_eq!(game::clock(0, &dim), (1, 6.0));
    assert_eq!(game::clock(12000, &dim), (1, 18.0));
    assert_eq!(game::clock(24000, &dim), (2, 6.0));
    assert_eq!(game::clock(24000 * 3 + 6000, &dim), (4, 12.0));
    dim.fixed_time = Some(0.5);
    assert_eq!(game::clock(0, &dim), (1, 18.0));
    assert_eq!(game::clock(999_999, &dim), (1, 18.0), "a frozen sky never moves");
}

#[test]
fn a_session_restores_time_selection_and_stand_ins_from_a_save() {
    let (reg, atlas) = load_with(vec!["assets".into(), tip_mod()]);
    let tip = reg.id_of("tipmod:tip").unwrap();
    let saved = Saved {
        player: None,
        selected_block: Some("tipmod:tip".into()),
        time_ticks: 1234,
        edits: HashMap::new(),
        blockdata: HashMap::new(),
        entities: crate::save::EntityFile::default(),
        registry: reg.clone(),
    };
    let s = session(reg.clone(), &atlas, Some(saved));
    assert_eq!(s.ticks, 1234);
    assert_eq!(s.selected, tip as usize - 1);

    // an unknown or stand-in selection falls back to the first block instead of crashing
    let with_missing = Arc::new(reg.with_missing(&["gone:thing".into()]));
    let saved = Saved {
        player: None,
        selected_block: Some("gone:thing".into()),
        time_ticks: 0,
        edits: HashMap::new(),
        blockdata: HashMap::new(),
        entities: crate::save::EntityFile::default(),
        registry: with_missing.clone(),
    };
    assert_eq!(session(reg, &atlas, Some(saved)).selected, 0);
}

// ---------------------------------------------------------------------------
// schema and generated documentation
// ---------------------------------------------------------------------------

#[test]
fn unknown_keys_are_reported_with_line_numbers_and_suggestions() {
    let text = "name = \"x\"\ncolour = \"#fff\"\nsolidd = true\n\n[state.growth]\nvalues = 2\n";
    let table: toml::Table = toml::from_str(text).unwrap();
    assert_eq!(schema::check_keys("block.toml", text, &table, schema::BLOCK_FIELDS), 2);
    assert_eq!(schema::line_of_key(text, "colour"), Some(2));
    assert_eq!(schema::line_of_key(text, "state"), Some(5));
    assert_eq!(schema::line_of_key(text, "solidd"), Some(3));
    assert_eq!(schema::line_of_key(text, "nothing"), None);
    let ok: toml::Table = toml::from_str("color = \"#fff\"\nsolid = false\n").unwrap();
    assert_eq!(schema::check_keys("ok.toml", "", &ok, schema::BLOCK_FIELDS), 0);
}

#[test]
fn the_reference_document_is_generated_from_the_tables_and_is_up_to_date() {
    let generated = schema::reference_markdown();
    for f in schema::BLOCK_FIELDS.iter().chain(schema::CHARACTER_FIELDS).chain(schema::DIMENSION_FIELDS).chain(schema::NOISE_COMMON) {
        assert!(generated.contains(&format!("`{}`", f.name)), "the reference is missing `{}`", f.name);
    }
    for k in schema::NOISE_KINDS {
        assert!(generated.contains(&format!("**`{}`**", k.name)));
    }
    let on_disk = fs::read_to_string("docs/REFERENCE.md").expect("docs/REFERENCE.md exists");
    assert_eq!(
        on_disk.replace("\r\n", "\n"),
        generated,
        "docs/REFERENCE.md is stale: run `cargo run -- --write-docs` and commit the result"
    );
}
