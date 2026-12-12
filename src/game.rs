//! One running world: player, terrain streaming, block editing, camera, HUD,
//! debug screen, console, saving, and the game clock.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use glam::Vec3;

use crate::blocks::{AtlasInfo, Registry};
use crate::character::CharacterDef;
use crate::config::Config;
use crate::dimension::DimensionDef;
use crate::input::Input;
use crate::loader::{self, ChunkLoader, Done};
use crate::logging::Level;
use crate::assembly::Assemblies;
use crate::entity::{Entities, Entity, Target as EntityTarget};
use crate::exe;
use crate::mesh::{self, MeshData};
use crate::player::{Keys, Player};
use crate::player_model;
use crate::render::{Camera, Renderer, DYN_INDICES, DYN_VERTS};
use crate::rules::{self, Actor, Effect, Rng, TpTarget, Trigger};
use crate::save::{self, Persist, PlayerSave, SaveData, Saved, WorldMeta};
use crate::ui::{col, col_a, Tex, Ui, GLYPH, WHITE};
use crate::world::{Cell, Hit, World, BLOCK, CH, CW};

const AUTOSAVE: Duration = Duration::from_secs(60);
const REPEAT_DELAY: f32 = 0.2;
const HOTBAR_SLOTS: usize = 9;
const THIRD_PERSON_DISTANCE: f32 = 3.5;
const CONSOLE_LINES: usize = 12;
const MAX_COORD: f32 = 1_000_000.0;
/// The game clock: 20 ticks per second, independent of the frame rate.
pub const TICK_SECONDS: f32 = 0.05;
pub const TICKS_PER_SECOND: f32 = 20.0;
const MAX_TICKS_PER_FRAME: u32 = 5;
/// Random ticks: positions tried per loaded chunk per game tick, and how far from the player
/// (in chunks) the world keeps changing by itself.
const RANDOM_TICKS_PER_CHUNK: u32 = 48;
const SIMULATION_RADIUS: i32 = 4;
/// Finished chunk jobs handled per frame (the rest wait), so uploads never hitch a frame.
const MAX_RESULTS_PER_FRAME: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    First,
    /// From behind and above: the camera orbits, the body keeps its facing.
    Third,
}

#[derive(Default)]
pub struct Console {
    pub open: bool,
    pub input: String,
    /// (text, age in seconds); warnings and errors start with `[WARN]` / `[ERROR]`
    pub lines: Vec<(String, f32)>,
}

/// What a frame's mouse input does to the targeted block.
pub enum Interaction {
    Break(Hit),
    Place(Hit),
    /// Right-click on a block that has `on_click` rules.
    Use(Hit),
}

/// Progress of breaking one block by hand.
struct Breaking {
    cell: [i32; 3],
    id: u16,
    seconds: f32,
}

pub struct Session {
    pub world: World,
    pub player: Player,
    pub meta: WorldMeta,
    pub dimension: DimensionDef,
    pub character: CharacterDef,
    /// Index into the registry's selectable blocks.
    pub selected: usize,
    pub target: Option<Hit>,
    /// Debug mode (`/switch`, only in worlds created with it): flying, every block breaks at
    /// once, no damage, one-hit kills. Every world starts in normal mode.
    pub debug_mode: bool,
    /// The character's health (out of `character.stats.base_hp`).
    pub health: f32,
    /// The block being broken right now (hold the button until its hardness time has passed).
    breaking: Option<Breaking>,
    /// Blocks with `on_touch` rules that the player touches right now, and the tick at which
    /// each fires next (at once when the contact starts, then once per second).
    touching: HashMap<[i32; 3], u64>,
    pub view: View,
    pub console: Console,
    /// World time in ticks since the world was created.
    pub ticks: u64,
    tick_accum: f32,
    rng: Rng,
    /// Chunks whose blocks were changed by rules; they are meshed again in the background.
    stale: HashSet<(i32, i32)>,
    /// Moving blocks (falling sand and gravel).
    assemblies: Assemblies,
    /// Entities defined in `entities/*.toml`.
    entities: Entities,
    /// Chunks that changed because a block started or ended a fall: they are meshed again at
    /// once (not in the background), so a block never shows twice or not at all.
    urgent: HashSet<(i32, i32)>,
    atlas: AtlasInfo,
    loader: ChunkLoader,
    cooldown: f32,
    last_save: Instant,
}

pub fn chunk_of(p: Vec3) -> (i32, i32) {
    let cell = |v: f32| (v / BLOCK).floor() as i32;
    (cell(p.x).div_euclid(CW as i32), cell(p.z).div_euclid(CW as i32))
}

/// (day number from 1, hour 0..24) for a world time. Tick 0 is 06:00.
pub fn clock(ticks: u64, dim: &DimensionDef) -> (u64, f32) {
    let day_ticks = ((dim.day_length * TICKS_PER_SECOND) as u64).max(1);
    let frac = match dim.fixed_time {
        Some(f) => f,
        None => (ticks % day_ticks) as f32 / day_ticks as f32,
    };
    let day = if dim.fixed_time.is_some() { 0 } else { ticks / day_ticks };
    (day + 1, (6.0 + frac * 24.0) % 24.0)
}

/// Which way a block's front should face when placed by someone looking along `yaw`:
/// toward the player, i.e. opposite of the look direction.
pub fn facing_toward_player(yaw: f32) -> &'static str {
    let (dx, dz) = (yaw.sin(), -yaw.cos());
    if dx.abs() > dz.abs() {
        if dx > 0.0 {
            "west"
        } else {
            "east"
        }
    } else if dz < 0.0 {
        "south"
    } else {
        "north"
    }
}

impl Session {
    pub fn start(
        registry: Arc<Registry>,
        dimension: &DimensionDef,
        character: &CharacterDef,
        atlas: AtlasInfo,
        meta: WorldMeta,
        saved: Option<Saved>,
    ) -> Session {
        // a save may bring stand-in blocks for missing mods: play with its registry
        let registry = saved.as_ref().map_or(registry, |s| s.registry.clone());
        let mut world = World::new(registry.clone(), dimension, meta.seed);
        let mut selected = 0;
        let mut saved_player = None;
        let mut ticks = 0;
        let mut assemblies = Assemblies::default();
        let mut entities = Entities::default();
        world.custom.load(save::read_custom(&meta, &dimension.folder_name()), &registry);
        if let Some(s) = saved {
            assemblies = Assemblies::from_saved(s.entities.assemblies);
            entities = Entities::from_saved(s.entities.entities, s.entities.unknown);
            world.set_edits(s.edits);
            world.set_blockdata(s.blockdata);
            saved_player = s.player;
            ticks = s.time_ticks;
            if let Some(name) = s.selected_block {
                if let Some(id) = registry.resolve(&name, &dimension.namespace) {
                    if id != 0 && (id as usize) < registry.real_count {
                        selected = id as usize - 1;
                    }
                }
            }
        }

        let base_hp = character.stats.base_hp;
        let health = saved_player.and_then(|p| p.health).filter(|h| h.is_finite() && *h > 0.0).map_or(base_hp, |h| h.min(base_hp));
        let player = match saved_player {
            Some(p) => {
                let mut pl = Player::with_character(Vec3::new(p.x, p.y, p.z), character);
                pl.yaw = p.yaw;
                pl.body_yaw = p.yaw;
                pl.pitch = p.pitch;
                pl
            }
            None => {
                let h = world.height_at(0, 0) as f32;
                Player::with_character(Vec3::new(0.5 * BLOCK, (h + 1.0) * BLOCK, 0.5 * BLOCK), character)
            }
        };

        // Generate the area around the player up front so the first frame has ground.
        let (cx, cz) = chunk_of(player.pos);
        for dz in -2..=2 {
            for dx in -2..=2 {
                world.generate((cx + dx, cz + dz));
            }
        }

        let loader = ChunkLoader::new(world.terrain().clone(), registry, atlas, loader::default_threads());
        log_info!("world '{}' started in {} with {} chunk worker thread(s)", meta.name, dimension.id, loader.threads());
        Session {
            world,
            player,
            meta,
            dimension: dimension.clone(),
            character: character.clone(),
            selected,
            target: None,
            debug_mode: false,
            health,
            breaking: None,
            touching: HashMap::new(),
            view: View::First,
            console: Console::default(),
            ticks,
            tick_accum: 0.0,
            rng: Rng::new(ticks.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)),
            stale: HashSet::new(),
            assemblies,
            entities,
            urgent: HashSet::new(),
            atlas,
            loader,
            cooldown: 0.0,
            last_save: Instant::now(),
        }
    }

    fn block_count(&self) -> usize {
        self.world.registry.selectable()
    }

    fn selected_id(&self) -> u16 {
        (self.selected + 1) as u16
    }

    /// First-person eye position (also where block targeting starts).
    pub fn eye(&self) -> Vec3 {
        self.player.pos + Vec3::new(0.0, self.player.eye + self.player.visual_dy, 0.0)
    }

    /// Distance you can move from `origin` along `dir` before hitting a block (at most `max`).
    fn free_distance(&self, origin: Vec3, dir: Vec3, max: f32) -> f32 {
        let mut t = 0.1;
        while t < max {
            let p = (origin + dir * t) / BLOCK;
            if self.world.get(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32) != 0 {
                return (t - 0.2).max(0.1);
            }
            t += 0.05;
        }
        max
    }

    pub fn camera(&self) -> Camera {
        let eye = self.eye();
        let fwd = self.player.forward();
        match self.view {
            View::First => Camera { eye, forward: fwd },
            View::Third => {
                let d = self.free_distance(eye, -fwd, THIRD_PERSON_DISTANCE);
                Camera { eye: eye - fwd * d, forward: fwd }
            }
        }
    }

    /// Mouse wheel button in third person: bring the camera back to the way the body faces.
    pub fn align_view_to_body(&mut self) {
        if self.view != View::First {
            self.player.yaw = self.player.body_yaw;
        }
    }

    /// F4: switch between first person and third person.
    pub fn toggle_view(&mut self) {
        self.view = match self.view {
            View::First => View::Third,
            View::Third => View::First,
        };
    }

    /// The player figure, only drawn in third person.
    /// Everything drawn fresh every frame: the player's model (not in first person) and the
    /// moving blocks, smoothed between game ticks.
    pub fn model_mesh(&self) -> Option<MeshData> {
        let mut mesh = if self.view != View::First {
            player_model::build(&self.player, &self.world.registry.player_tiles, &self.atlas)
        } else {
            MeshData::default()
        };
        if !self.assemblies.is_empty() {
            let alpha = self.tick_accum / TICK_SECONDS;
            self.assemblies.append_mesh(&self.world.registry, &self.atlas, alpha, &mut mesh, DYN_VERTS, DYN_INDICES);
        }
        if !self.entities.is_empty() {
            let alpha = self.tick_accum / TICK_SECONDS;
            self.entities.append_mesh(&self.world.registry, &self.atlas, alpha, &mut mesh, DYN_VERTS, DYN_INDICES);
        }
        (!mesh.indices.is_empty()).then_some(mesh)
    }

    /// Outline box of the block under the crosshair.
    pub fn highlight(&self) -> Option<(Vec3, Vec3)> {
        self.target.map(|h| {
            let lo = Vec3::new(h.cell[0] as f32, h.cell[1] as f32, h.cell[2] as f32) * BLOCK;
            (lo, lo + Vec3::splat(BLOCK))
        })
    }

    pub fn update(&mut self, dt: f32, keys: &Keys) {
        self.player.body_follows_view = self.view == View::First;
        self.player.update(dt, keys, &self.world, &self.character, self.dimension.physics.gravity);
        self.target = self.world.raycast(self.eye(), self.player.forward(), self.character.reach);
        for line in &mut self.console.lines {
            line.1 += dt;
        }
        self.console.lines.retain(|l| l.1 < 120.0);

        // the game clock: whole ticks at a fixed rate, whatever the frame rate is
        self.tick_accum += dt;
        let mut n = 0;
        while self.tick_accum >= TICK_SECONDS && n < MAX_TICKS_PER_FRAME {
            self.tick_accum -= TICK_SECONDS;
            self.ticks += 1;
            n += 1;
            self.world.set_clock(self.ticks);
            self.world.set_hour(clock(self.ticks, &self.dimension).1);
            let center = chunk_of(self.player.pos);
            let ticked = rules::random_tick(&mut self.world, center, SIMULATION_RADIUS, RANDOM_TICKS_PER_CHUNK, &mut self.rng);
            self.stale.extend(ticked.changed);
            let mut falls = ticked.falls;
            let updated = rules::run_scheduled(&mut self.world, &mut self.rng);
            self.stale.extend(updated.changed);
            falls.extend(updated.falls);
            for pos in falls {
                let keys = self.assemblies.start_fall(&mut self.world, pos, &mut self.rng);
                self.urgent.extend(keys);
            }
            self.touch_tick();
            if !self.entities.is_empty() {
                self.entities.tick(&self.world, self.dimension.physics.gravity, TICK_SECONDS);
            }
            if !self.assemblies.is_empty() {
                let body = self.player.pos;
                let (hw, height) = (self.player.hitbox.half_width, self.player.height());
                let blocked = move |c: [i32; 3]| {
                    let lo = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) * BLOCK;
                    let hi = lo + Vec3::splat(BLOCK);
                    lo.x < body.x + hw && hi.x > body.x - hw && lo.y < body.y + height && hi.y > body.y && lo.z < body.z + hw && hi.z > body.z - hw
                };
                let landed = self.assemblies.tick(&mut self.world, self.dimension.physics.gravity, TICK_SECONDS, &blocked);
                self.urgent.extend(landed);
            }
        }
        if n == MAX_TICKS_PER_FRAME {
            self.tick_accum = 0.0; // far behind (a long hitch): do not try to catch up
        }
    }

    /// Hand chunk work to the background threads and collect what they finished.
    /// The ids of the moving blocks, for tests.
    #[cfg(test)]
    pub fn assembly_ids(&self) -> Vec<String> {
        self.assemblies.list().iter().map(|a| a.id.clone()).collect()
    }

    /// How many moving blocks (assemblies) exist right now.
    pub fn moving_blocks(&self) -> usize {
        self.assemblies.len()
    }

    pub fn stream(&mut self, renderer: &mut Renderer, cfg: &Config) {
        let center = chunk_of(self.player.pos);
        let rd = cfg.render.render_distance;
        if !self.urgent.is_empty() {
            let keys: Vec<_> = self.urgent.drain().collect();
            for k in &keys {
                self.stale.remove(k);
            }
            self.remesh(keys, renderer);
        }
        for key in self.world.unload_far(center, rd) {
            renderer.remove_chunk(key);
        }

        // 1. finished work
        for done in self.loader.poll(MAX_RESULTS_PER_FRAME) {
            match done {
                Done::Gen { key, chunk } => {
                    let near = (key.0 - center.0).abs() <= rd + 3 && (key.1 - center.1).abs() <= rd + 3;
                    if near {
                        self.world.insert_chunk(key, chunk);
                    }
                }
                Done::Mesh { key, version, mesh } => {
                    // a mesh built from an older version of the chunk (or its neighbours) is dropped;
                    // the chunk simply gets meshed again
                    if self.world.chunk(key).is_some_and(|c| c.version == version) {
                        renderer.upload(key, mesh);
                        self.stale.remove(&key);
                    }
                }
            }
        }

        // 2. new work, nearest first, never more than a few jobs per thread in flight
        let cap = self.loader.threads() * 3;
        let (gen_flight, mesh_flight) = self.loader.in_flight();
        let mut budget = cap.saturating_sub(gen_flight);
        for key in self.world.missing_chunks(center, rd) {
            if budget == 0 {
                break;
            }
            if !self.loader.is_pending_gen(key) && self.loader.request_gen(key, self.world.edits_for(key)) {
                budget -= 1;
            }
        }
        let mut budget = cap.saturating_sub(mesh_flight);
        // chunks changed by rules keep their old mesh on screen until the new one is ready
        let mut stale: Vec<(i32, i32)> = self.stale.iter().copied().collect();
        stale.sort_by_key(|k| (k.0 - center.0).pow(2) + (k.1 - center.1).pow(2));
        for key in stale {
            if budget == 0 {
                break;
            }
            if !self.world.has_chunk(key) {
                self.stale.remove(&key);
                continue;
            }
            if self.loader.is_pending_mesh(key) {
                continue;
            }
            if let Some(view) = self.world.neighbor_view(key) {
                if self.loader.request_mesh(view) {
                    budget -= 1;
                }
            }
        }
        for key in self.world.mesh_candidates(center, rd) {
            if budget == 0 {
                break;
            }
            if renderer.has_mesh(key) || self.loader.is_pending_mesh(key) {
                continue;
            }
            if let Some(view) = self.world.neighbor_view(key) {
                if self.loader.request_mesh(view) {
                    budget -= 1;
                }
            }
        }
    }

    pub fn select_delta(&mut self, delta: i32) {
        let n = self.block_count() as i32;
        self.selected = (self.selected as i32 + delta).rem_euclid(n) as usize;
    }

    pub fn select(&mut self, index: usize) {
        if index < self.block_count() {
            self.selected = index;
        }
    }

    fn remesh(&self, keys: Vec<(i32, i32)>, renderer: &mut Renderer) {
        for key in keys {
            if self.world.has_chunk(key) {
                renderer.upload(key, mesh::build(&self.world, &self.atlas, key));
            }
        }
    }

    fn overlaps_player(&self, cell: [i32; 3]) -> bool {
        let lo = Vec3::new(cell[0] as f32, cell[1] as f32, cell[2] as f32) * BLOCK;
        let hi = lo + Vec3::splat(BLOCK);
        let (p, hw) = (self.player.pos, self.player.hitbox.half_width);
        let (pmin, pmax) = (Vec3::new(p.x - hw, p.y, p.z - hw), Vec3::new(p.x + hw, p.y + self.player.height(), p.z + hw));
        lo.x < pmax.x && hi.x > pmin.x && lo.y < pmax.y && hi.y > pmin.y && lo.z < pmax.z && hi.z > pmin.z
    }

    /// Break with the left button, place with the right (hold to repeat).
    pub fn interact(&mut self, dt: f32, input: &Input, renderer: &mut Renderer) {
        match self.plan_interaction(dt, input) {
            Some(Interaction::Break(hit)) => self.break_block(hit, renderer),
            Some(Interaction::Place(hit)) => self.place_block(hit, renderer),
            Some(Interaction::Use(hit)) => self.use_block(hit, renderer),
            None => {}
        }
    }

    /// Decide what this frame's mouse buttons do to the block under the crosshair (and keep
    /// track of how far a slow block is broken). Nothing is changed in the world here.
    pub fn plan_interaction(&mut self, dt: f32, input: &Input) -> Option<Interaction> {
        self.cooldown = (self.cooldown - dt).max(0.0);
        let Some(hit) = self.target else {
            self.breaking = None;
            return None;
        };
        let ready = self.cooldown <= 0.0;
        if input.click || input.left_held {
            let id = self.world.get(hit.cell[0], hit.cell[1], hit.cell[2]);
            match self.break_seconds(hit.cell, id) {
                // instant: one click breaks, holding repeats
                Some(t) if t <= 0.0 => {
                    self.breaking = None;
                    if input.click || ready {
                        return Some(Interaction::Break(hit));
                    }
                }
                // takes time: hold the button on the same block until it is done
                Some(t) => {
                    let mut b = match self.breaking.take() {
                        Some(b) if b.cell == hit.cell && b.id == id => b,
                        _ => Breaking { cell: hit.cell, id, seconds: 0.0 },
                    };
                    b.seconds += dt;
                    if b.seconds >= t {
                        return Some(Interaction::Break(hit));
                    }
                    self.breaking = Some(b);
                }
                None => self.breaking = None,
            }
        } else {
            self.breaking = None;
            if input.right_click || (input.right_held && ready) {
                let id = self.world.get(hit.cell[0], hit.cell[1], hit.cell[2]);
                // a block with on_click rules is used instead of built against; sneak to build
                if !self.player.sneaking && rules::has_rules(&self.world, hit.cell, id, Trigger::Click) {
                    if input.right_click {
                        return Some(Interaction::Use(hit));
                    }
                } else {
                    return Some(Interaction::Place(hit));
                }
            }
        }
        None
    }

    /// How long breaking this block by hand takes, in seconds; `None` if it cannot be broken.
    /// Debug mode breaks everything at once. The bottom layer stays, so nobody falls out of the world.
    pub fn break_seconds(&self, cell: [i32; 3], id: u16) -> Option<f32> {
        if cell[1] <= 0 {
            return None;
        }
        if self.debug_mode {
            return Some(0.0);
        }
        let h = self.world.registry.blocks.get(id as usize).map_or(0.0, |b| b.hardness);
        (h >= 0.0).then_some(h)
    }

    /// How far the block under the crosshair is broken, 0 to 1 (nothing while not breaking).
    pub fn break_progress(&self) -> Option<f32> {
        let b = self.breaking.as_ref()?;
        let t = self.break_seconds(b.cell, b.id)?;
        (t > 0.0).then(|| (b.seconds / t).clamp(0.0, 1.0))
    }

    pub fn break_block(&mut self, hit: Hit, renderer: &mut Renderer) {
        let affected = self.do_break(hit);
        self.remesh(affected, renderer);
        self.cooldown = REPEAT_DELAY;
    }

    /// Break the block and run its `on_break` rules. Returns the chunks whose meshes changed.
    pub fn do_break(&mut self, hit: Hit) -> Vec<(i32, i32)> {
        if hit.cell[1] <= 0 {
            return Vec::new(); // keep the bottom layer so nobody falls out of the world
        }
        let id = self.world.get(hit.cell[0], hit.cell[1], hit.cell[2]);
        // the rules belong to the block that was there, so take them before it goes
        let rules = rules::rules_for(&self.world, hit.cell, id, Trigger::Break);
        let mut affected = self.world.set_block(hit.cell[0], hit.cell[1], hit.cell[2], 0);
        if !rules.is_empty() {
            let mut fx = Vec::new();
            affected.extend(rules::run_list(&mut self.world, hit.cell, id, Some(Trigger::Break), &rules, &mut self.rng, Some(Actor::Character), &mut fx));
            self.apply_effects(fx);
        }
        affected.sort_unstable();
        affected.dedup();
        affected
    }

    /// Use the block under the crosshair: run its `on_click` rules.
    pub fn use_block(&mut self, hit: Hit, renderer: &mut Renderer) {
        let affected = self.do_use(hit);
        self.remesh(affected, renderer);
        self.cooldown = REPEAT_DELAY;
    }

    pub fn do_use(&mut self, hit: Hit) -> Vec<(i32, i32)> {
        let mut fx = Vec::new();
        let affected = rules::run_trigger(&mut self.world, hit.cell, &mut self.rng, Trigger::Click, Some(Actor::Character), &mut fx);
        self.apply_effects(fx);
        affected
    }

    /// Do what rules asked for outside the world.
    pub fn apply_effects(&mut self, effects: Vec<Effect>) {
        for e in effects {
            match e {
                Effect::Teleport(t) => {
                    let (x, y, z) = t.resolve(self.player.pos);
                    self.teleport(x, y, z);
                }
                Effect::Damage(a) => {
                    self.damage(a);
                }
                Effect::Heal(a) => self.heal(a),
                Effect::Spawn { def, at } => {
                    if let Err(e) = self.spawn_entity(def, at) {
                        self.say_error(&e);
                    }
                }
                Effect::DamageEntities(ids, a) => self.damage_entities(&ids, a),
                Effect::HealEntities(ids, a) => self.heal_entities(&ids, a),
                Effect::SetNoAi(ids, value) => {
                    for id in &ids {
                        if let Some(e) = self.entities.get_mut(id) {
                            e.no_ai = value;
                        }
                    }
                    self.say(format!("{} entit{} set to no_ai = {}.", ids.len(), if ids.len() == 1 { "y" } else { "ies" }, value));
                }
            }
        }
    }

    /// Run `on_touch` rules for the blocks the player's hitbox touches. They fire when the
    /// contact starts and then once per second while it lasts.
    pub fn touch_tick(&mut self) {
        const SKIN: f32 = 0.03;
        const REPEAT_TICKS: u64 = 20;
        let (p, hw, h) = (self.player.pos, self.player.hitbox.half_width, self.player.height());
        let lo = [(p.x - hw - SKIN) / BLOCK, (p.y - SKIN) / BLOCK, (p.z - hw - SKIN) / BLOCK];
        let hi = [(p.x + hw + SKIN) / BLOCK, (p.y + h + SKIN) / BLOCK, (p.z + hw + SKIN) / BLOCK];
        let mut now: HashSet<[i32; 3]> = HashSet::new();
        for y in lo[1].floor() as i32..=hi[1].floor() as i32 {
            for z in lo[2].floor() as i32..=hi[2].floor() as i32 {
                for x in lo[0].floor() as i32..=hi[0].floor() as i32 {
                    let id = self.world.get(x, y, z);
                    if id != 0 && rules::has_rules(&self.world, [x, y, z], id, Trigger::Touch) {
                        now.insert([x, y, z]);
                    }
                }
            }
        }
        self.touching.retain(|c, _| now.contains(c));
        let mut fired = Vec::new();
        for c in now {
            let next = self.touching.entry(c).or_insert(self.ticks);
            if self.ticks >= *next {
                *next = self.ticks + REPEAT_TICKS;
                fired.push(c);
            }
        }
        for c in fired {
            let mut fx = Vec::new();
            let changed = rules::run_trigger(&mut self.world, c, &mut self.rng, Trigger::Touch, Some(Actor::Character), &mut fx);
            self.urgent.extend(changed);
            self.apply_effects(fx);
        }
    }

    /// The state a freshly placed block starts with: facing the player if it can face.
    pub(crate) fn placement_state(&self, id: u16) -> u16 {
        let states = &self.world.registry.blocks[id as usize].states;
        match states.index_of("facing", facing_toward_player(self.player.yaw)) {
            Some(v) => states.set(0, "facing", v),
            None => 0,
        }
    }

    pub fn place_block(&mut self, hit: Hit, renderer: &mut Renderer) {
        let affected = self.do_place(hit);
        self.remesh(affected, renderer);
        self.cooldown = REPEAT_DELAY;
    }

    /// Place the selected block next to the hit one and run its `on_place` rules.
    pub fn do_place(&mut self, hit: Hit) -> Vec<(i32, i32)> {
        let c = hit.prev;
        if c[1] < 0 || c[1] >= CH as i32 || self.overlaps_player(c) {
            return Vec::new();
        }
        let id = self.selected_id();
        let state = self.placement_state(id);
        let mut affected = self.world.set_cell(c[0], c[1], c[2], Cell { id, state });
        if rules::has_rules(&self.world, c, id, Trigger::Place) {
            let mut fx = Vec::new();
            affected.extend(rules::run_trigger(&mut self.world, c, &mut self.rng, Trigger::Place, Some(Actor::Character), &mut fx));
            self.apply_effects(fx);
            affected.sort_unstable();
            affected.dedup();
        }
        affected
    }

    pub fn autosave(&mut self) {
        if self.last_save.elapsed() >= AUTOSAVE {
            if let Err(e) = self.save() {
                log_error!("autosave failed: {e:#}");
            }
        }
    }

    pub fn save(&mut self) -> Result<()> {
        self.last_save = Instant::now();
        let p = &self.player;
        let data = SaveData {
            player: PlayerSave { x: p.pos.x, y: p.pos.y, z: p.pos.z, yaw: p.yaw, pitch: p.pitch, health: Some(self.health) },
            selected_block: self.world.registry.blocks[self.selected_id() as usize].id.clone(),
            time_ticks: self.ticks,
        };
        let (dirty, data_dirty) = (self.world.take_dirty(), self.world.take_data_dirty());
        // moving blocks are rewritten on every save while any are in the air (they keep moving)
        let entities_dirty = self.assemblies.take_dirty() | self.entities.take_dirty();
        let write_entities = entities_dirty || !self.assemblies.is_empty() || !self.entities.is_empty();
        let folder = self.dimension.folder_name();
        let custom_dirty = self.world.custom.take_dirty();
        let r = save::save_world(
            &self.meta,
            &data,
            &Persist {
                dimension: &folder,
                edits: self.world.edits(),
                blockdata: self.world.blockdata(),
                entities: save::EntitySave { assemblies: self.assemblies.list(), entities: self.entities.list(), unknown: self.entities.unknown() },
                registry: &self.world.registry,
                write_edits: dirty,
                write_data: data_dirty,
                write_entities,
            },
        );
        let r = r.and_then(|()| {
            if custom_dirty {
                save::write_custom(&self.meta, &folder, self.world.custom.to_saved(&self.world.registry))
            } else {
                Ok(())
            }
        });
        if r.is_err() {
            if custom_dirty {
                self.world.custom.mark_dirty();
            }
            // keep the "needs saving" flags so the next attempt writes everything again
            if dirty {
                self.world.mark_dirty();
            }
            if data_dirty {
                self.world.mark_data_dirty();
            }
            if entities_dirty {
                self.assemblies.mark_dirty();
                self.entities.mark_dirty();
            }
        }
        r
    }

    // ---------- console commands ----------

    /// Show warnings and errors from the log in the console, in their own colors.
    pub fn pull_log(&mut self) {
        for (level, msg) in crate::logging::drain_console_lines() {
            let tag = if level == Level::Error { "[ERROR]" } else { "[WARN]" };
            for (i, line) in msg.lines().enumerate() {
                self.say(if i == 0 { format!("{tag} {line}") } else { format!("  {line}") });
            }
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.console.lines.push((text.into(), 0.0));
        if self.console.lines.len() > 200 {
            self.console.lines.remove(0);
        }
    }

    /// Run one console line such as `/tp 10 40 -5`. Output goes to the console.
    pub fn run_command(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        if !self.meta.debug_enabled {
            return self.say("The console is off in this world (it was created without debug mode).");
        }
        self.say(format!("> {line}"));
        let tokens = match exe::tokenize(line.trim_start_matches('/')) {
            Ok(t) => t,
            Err(e) => return self.say_error(&e),
        };
        let cmd = tokens.first().map(|c| c.to_ascii_lowercase()).unwrap_or_default();
        let rest: &[String] = tokens.get(1..).unwrap_or(&[]);
        let args: Vec<&str> = rest.iter().map(String::as_str).collect();
        match cmd.as_str() {
            "tp" => self.cmd_tp(&args),
            "exe" => self.cmd_rules(false, rest),
            "clear" => self.cmd_rules(true, rest),
            // planned commands: the same refusal the function table gives everywhere else
            "damage" => self.cmd_health(false, &args),
            "regen" => self.cmd_health(true, &args),
            "spawn" => self.cmd_spawn(&args),
            "dimension" => self.say_error("/dimension is planned but not built yet (needs dimensions (step 7))"),
            "switch" => {
                self.debug_mode = !self.debug_mode;
                self.player.flying = self.debug_mode;
                self.player.vel_y = 0.0;
                self.breaking = None;
                if self.debug_mode {
                    self.say("Debug mode ON: flying (jump = up, sneak = down, sprint = faster),");
                    self.say("every block breaks at once, no damage, one-hit kills. /switch to leave.");
                } else {
                    self.say("Debug mode OFF: normal mode.");
                }
            }
            "help" => {
                self.say("/tp <x> <y> <z>   teleport (world units, ~ = relative)");
                self.say("/tp <x> <z>       teleport to the surface there");
                self.say("/switch           toggle debug mode (flying, instant breaking, no damage)");
                self.say("/exe [target] [trigger] [conditions] [action]   give a block a rule, e.g.");
                self.say("                  /exe 0 55 9 on_touch=0 tp=0,80,0   (also: list, restore)");
                self.say("/clear [target]   remove all rules from a block (/clear custom: only /exe ones)");
                self.say("/damage [target] <amount>   hurt the character directly (ignores all stats)");
                self.say("/regen [target] <amount>    heal the character");
                self.say("/spawn <type> [x y z]   create an entity (in front of you without a position)");
                self.say("planned: /dimension (needs dimensions)");
            }
            _ => self.say(format!("Unknown command '{cmd}'. Try /help")),
        }
    }

    fn cmd_tp(&mut self, args: &[&str]) {
        let usage = "Usage: /tp <x> <y> <z>  or  /tp <x> <z>   (numbers in world units, ~ is relative)";
        let Ok(target) = TpTarget::parse(args) else { return self.say(usage) };
        let (x, y, z) = target.resolve(self.player.pos);
        self.teleport(x, y, z);
    }

    /// Put the player at `x`, `y`, `z` (world units); without `y` on the surface there. The
    /// destination is loaded first, so nobody lands inside ungenerated ground, and the player
    /// rises to the first free spot if the target is inside terrain.
    pub fn teleport(&mut self, x: f32, y: Option<f32>, z: f32) {
        let at = self.place_player(x, y, z);
        self.say(format!("Teleported to {:.2} {:.2} {:.2}", at.x, at.y, at.z));
    }

    /// Make sure the chunks around a spot exist, so nothing lands inside ungenerated ground.
    fn load_around(&mut self, x: f32, z: f32) {
        let (cx, cz) = chunk_of(Vec3::new(x, 0.0, z));
        for dz in -1..=1 {
            for dx in -1..=1 {
                if !self.world.has_chunk((cx + dx, cz + dz)) {
                    self.world.generate((cx + dx, cz + dz));
                }
            }
        }
    }

    fn place_player(&mut self, x: f32, y: Option<f32>, z: f32) -> Vec3 {
        let (x, z) = (x.clamp(-MAX_COORD, MAX_COORD), z.clamp(-MAX_COORD, MAX_COORD));
        self.load_around(x, z);
        let height = self.player.height();
        let mut y = match y {
            Some(y) => y.max(0.0),
            None => {
                let (bx, bz) = ((x / BLOCK).floor() as i32, (z / BLOCK).floor() as i32);
                (self.world.height_at(bx, bz) as f32 + 1.0) * BLOCK
            }
        };
        let top = CH as f32 * BLOCK;
        while self.player.collides_at(&self.world, Vec3::new(x, y, z), height) && y < top {
            y += BLOCK;
        }
        self.player.pos = Vec3::new(x, y, z);
        self.player.vel_y = 0.0;
        self.player.pos
    }

    // ---- entities ----

    /// A new 12-character instance id, unused by every entity and moving block.
    fn fresh_instance_id(&mut self) -> String {
        loop {
            let id = crate::assembly::random_id(&mut self.rng);
            if !self.entities.has_id(&id) && !self.assemblies.list().iter().any(|a| a.id == id) {
                return id;
            }
        }
    }

    /// Create an entity of type `def` with its feet at `at` (world units).
    pub fn spawn_entity(&mut self, def: u16, at: Vec3) -> Result<String, String> {
        let id = self.fresh_instance_id();
        let entity = Entity::new(id.clone(), def, &self.world.registry, at).ok_or("that entity type does not exist")?;
        self.entities.spawn(entity)?;
        Ok(id)
    }

    /// The entities, for tests.
    #[cfg(test)]
    pub fn entities(&self) -> &[Entity] {
        self.entities.list()
    }

    /// How many entities exist right now.
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    /// `/spawn <type> [x y z | x z]`: with no position, in front of the player.
    fn cmd_spawn(&mut self, args: &[&str]) {
        let spawn_point = "/spawn with no type or with numbers will set the world's spawn point; that is planned but not built yet";
        let Some((name, rest)) = args.split_first() else {
            self.say("Usage: /spawn <entity type> [x y z]   (world units, ~ is relative; x z puts it on the surface)");
            return self.say(spawn_point);
        };
        if name.parse::<f32>().is_ok() || name.starts_with('~') {
            return self.say_error(spawn_point);
        }
        let reg = self.world.registry.clone();
        let Some(def) = reg.entities.resolve(name, crate::assets::BASE_NAMESPACE) else {
            let known: Vec<&str> = reg.entities.defs.iter().filter(|d| !d.missing).map(|d| d.id.strip_prefix("phaneuron:").unwrap_or(&d.id)).collect();
            let list = if known.is_empty() { "none installed".to_string() } else { known.join(", ") };
            return self.say_error(&format!("there is no entity type '{name}'. Known types: {list}"));
        };
        let (x, y, z) = if rest.is_empty() {
            let p = self.player.pos;
            (p.x + self.player.yaw.sin() * 1.5, None, p.z - self.player.yaw.cos() * 1.5)
        } else {
            match TpTarget::parse(rest) {
                Ok(t) => t.resolve(self.player.pos),
                Err(_) => return self.say("Usage: /spawn <entity type> [x y z]   (world units, ~ is relative; x z puts it on the surface)"),
            }
        };
        let (x, z) = (x.clamp(-MAX_COORD, MAX_COORD), z.clamp(-MAX_COORD, MAX_COORD));
        self.load_around(x, z);
        let y = y.map_or_else(|| (self.world.height_at((x / BLOCK).floor() as i32, (z / BLOCK).floor() as i32) as f32 + 1.0) * BLOCK, |y| y.max(0.0));
        match self.spawn_entity(def, Vec3::new(x, y, z)) {
            Ok(id) => {
                let n = reg.entities.get(def).map_or("entity", |d| d.name.as_str());
                self.say(format!("Spawned {n} ({id}) at {x:.2} {y:.2} {z:.2}"));
            }
            Err(e) => self.say_error(&e),
        }
    }

    fn entity_name(&self, def: u16) -> String {
        self.world.registry.entities.get(def).map_or_else(|| "entity".to_string(), |d| d.name.clone())
    }

    /// Hurt entities directly. Says what happened; those that reach 0 are removed.
    fn damage_entities(&mut self, ids: &[String], amount: f32) {
        let (mut hurt, mut died) = (0, 0);
        let mut lines = Vec::new();
        for id in ids {
            let Some(h) = self.entities.hurt(id, amount) else { continue };
            hurt += 1;
            let name = self.entity_name(h.def);
            if h.died {
                died += 1;
                lines.push(format!("{name} ({}) died", h.id));
            } else {
                let max = self.world.registry.entities.get(h.def).map_or(h.health, |d| d.stats.base_hp);
                lines.push(format!("{name} ({}): health {:.0} / {:.0}", h.id, h.health, max));
            }
        }
        if hurt > 3 {
            self.say(format!("Hurt {hurt} entities for {amount}; {died} died."));
        } else {
            for l in lines {
                self.say(l);
            }
        }
    }

    fn heal_entities(&mut self, ids: &[String], amount: f32) {
        let reg = self.world.registry.clone();
        let mut healed = 0;
        for id in ids {
            if self.entities.heal(&reg, id, amount).is_some() {
                healed += 1;
            }
        }
        self.say(format!("Healed {healed} entit{} by up to {amount}.", if healed == 1 { "y" } else { "ies" }));
    }

    // ---- health ----

    pub fn max_health(&self) -> f32 {
        self.character.stats.base_hp
    }

    /// Health as a fraction of full, 0 to 1 (what the bar shows).
    pub fn health_fraction(&self) -> f32 {
        (self.health / self.max_health()).clamp(0.0, 1.0)
    }

    /// Take `amount` off the character's health directly (stats are ignored). Nothing happens in
    /// debug mode. At 0 the character dies and returns to the spawn point with full health.
    /// Returns whether any damage was taken.
    pub fn damage(&mut self, amount: f32) -> bool {
        if self.debug_mode || !(amount > 0.0) {
            return false;
        }
        self.health = (self.health - amount).max(0.0);
        if self.health <= 0.0 {
            self.die();
        }
        true
    }

    /// Give health back, up to the maximum.
    pub fn heal(&mut self, amount: f32) {
        if amount > 0.0 {
            self.health = (self.health + amount).min(self.max_health());
        }
    }

    fn die(&mut self) {
        self.say("You died. Back at the spawn point with full health.");
        self.health = self.max_health();
        self.place_player(0.5 * BLOCK, None, 0.5 * BLOCK);
        self.breaking = None;
        self.touching.clear();
    }

    fn health_text(&self) -> String {
        let n = |v: f32| if (v - v.round()).abs() < 0.05 { format!("{}", v.round() as i64) } else { format!("{v:.1}") };
        format!("Health: {} / {}", n(self.health), n(self.max_health()))
    }

    /// `/damage [target] <amount>` and `/regen [target] <amount>`. A target is `0` (the character,
    /// the default), an entity id, an entity type or a `#tag`.
    fn cmd_health(&mut self, regen: bool, args: &[&str]) {
        let name = if regen { "regen" } else { "damage" };
        let (target, amount) = match args {
            [a] => (None, *a),
            [t, a] => (Some(*t), *a),
            _ => return self.say(format!("Usage: /{name} [target] <amount>   (target 0 is the character, the default)")),
        };
        let Some(amount) = amount.parse::<f32>().ok().filter(|a| a.is_finite() && *a >= 0.0) else {
            return self.say_error(&format!("'{amount}' is not an amount: use a number of 0 or more"));
        };
        if let Some(t) = target.filter(|t| *t != "0") {
            if self.assemblies.list().iter().any(|a| a.id == t) {
                return self.say_error("moving blocks have no health");
            }
            return match entity_lookup(&self.world.registry, &self.entities, t) {
                Some(Ok(ids)) if regen => self.heal_entities(&ids, amount),
                Some(Ok(ids)) => self.damage_entities(&ids, amount),
                Some(Err(e)) => self.say_error(&e),
                None => self.say_error(&format!("'{t}' is not a target: use 0 (the character), an entity id, an entity type or a #tag")),
            };
        }
        if regen {
            self.heal(amount);
            let text = self.health_text();
            self.say(text);
        } else if self.debug_mode {
            self.say("You take no damage in debug mode (/switch to leave it).");
        } else {
            let before = self.health;
            self.damage(amount);
            // dying says its own message and puts health back to full
            if amount < before {
                let text = self.health_text();
                self.say(text);
            }
        }
    }

    /// `/exe` and `/clear`: rules for single blocks, through the same functions as block files.
    fn cmd_rules(&mut self, clear: bool, tokens: &[String]) {
        let ids: Vec<String> = self.assemblies.list().iter().map(|a| a.id.clone()).collect();
        let p = self.player.pos;
        let cell = |v: f32| (v / BLOCK).floor() as i32;
        let reg = self.world.registry.clone();
        let ents = &self.entities;
        let lookup = |t: &str| entity_lookup(&reg, ents, t);
        let ctx = exe::Ctx { player_cell: [cell(p.x), cell(p.y), cell(p.z)], assembly_ids: &ids, entities: &lookup };
        let result = if clear { exe::clear(&mut self.world, &ctx, tokens) } else { exe::exe(&mut self.world, &mut self.rng, &ctx, tokens) };
        match result {
            Ok(report) => {
                for line in report.lines {
                    for part in exe::wrap_lines(&line, 76) {
                        self.say(part);
                    }
                }
                self.urgent.extend(report.changed);
                self.apply_effects(report.effects);
            }
            Err(e) => self.say_error(&e),
        }
    }

    /// An error line in the console: red, and wrapped so it fits on the screen.
    fn say_error(&mut self, msg: &str) {
        for part in exe::wrap_lines(msg, 70) {
            self.say(format!("[ERROR] {part}"));
        }
    }

    /// Typing, Enter and Esc for the console, then draw it. Call every frame.
    pub fn console_ui(&mut self, ui: &mut Ui, input: &Input) {
        if self.console.open {
            for c in input.typed.chars() {
                if (c.is_ascii_graphic() || c == ' ') && self.console.input.len() < 120 {
                    self.console.input.push(c);
                }
            }
            if input.backspace {
                self.console.input.pop();
            }
            if input.enter {
                let line = std::mem::take(&mut self.console.input);
                self.run_command(&line);
            }
            if input.escape {
                self.console.open = false;
            }
        }

        let max_chars = ((ui.w - 8.0) / GLYPH) as usize;
        let fit = |s: &str| -> String { s.chars().take(max_chars).collect() };
        let n = if self.console.open { CONSOLE_LINES } else { 6 };
        let visible: Vec<&String> = self
            .console
            .lines
            .iter()
            .filter(|l| self.console.open || l.1 < 6.0)
            .rev()
            .take(n)
            .map(|l| &l.0)
            .collect();

        let row = 10.0;
        let input_y = ui.h - 16.0;
        let base_y = if self.console.open { input_y - 4.0 } else { ui.h - 44.0 };
        if self.console.open {
            let top = base_y - visible.len() as f32 * row - 6.0;
            ui.dl.rect(0.0, top, ui.w, ui.h - top, col_a(0x000000, 0.72));
        }
        for (i, line) in visible.iter().enumerate() {
            let y = base_y - (i as f32 + 1.0) * row;
            let color = if line.starts_with("[ERROR]") {
                col(0xff8a80)
            } else if line.starts_with("[WARN]") {
                col(0xffd180)
            } else {
                col(0xe8eef8)
            };
            ui.dl.text_shadow(4.0, y, 1.0, &fit(line), color);
        }
        if self.console.open {
            let shown = fit(&format!("> {}", self.console.input));
            let w = ui.dl.text(4.0, input_y, 1.0, &shown, col(0xffffff));
            if (ui.time * 2.0) % 2.0 < 1.0 {
                ui.dl.text(4.0 + w, input_y, 1.0, "_", col(0xffe9a8));
            }
        }
    }

    // ---------- HUD ----------

    /// Lines for the F3 screen.
    pub fn debug_lines(&self, fps: f32, cfg: &Config) -> Vec<String> {
        let p = &self.player;
        let cell = |v: f32| (v / BLOCK).floor() as i32;
        let (ch_x, ch_z) = chunk_of(p.pos);
        let looking = match self.target {
            Some(h) => {
                let id = self.world.get(h.cell[0], h.cell[1], h.cell[2]);
                let b = &self.world.registry.blocks[id as usize];
                let state = self.world.state(h.cell[0], h.cell[1], h.cell[2]);
                let extra = if b.states.is_empty() { String::new() } else { format!(" [{}]", b.states.describe(state)) };
                format!("{} (id {}, \"{}\"){} at {} {} {}", b.name, id, b.id, extra, h.cell[0], h.cell[1], h.cell[2])
            }
            None => "nothing in reach".to_string(),
        };
        let mode = if p.flying {
            "flying"
        } else if p.sneaking {
            "sneaking"
        } else if p.on_ground {
            "walking"
        } else {
            "airborne"
        };
        let view = match self.view {
            View::First => "first person",
            View::Third => "third person",
        };
        let (day, hour) = clock(self.ticks, &self.dimension);
        let (gen_flight, mesh_flight) = self.loader.in_flight();
        vec![
            format!("Phaneuron  {fps:.0} fps"),
            format!("XYZ: {:.2} / {:.2} / {:.2}", p.pos.x, p.pos.y, p.pos.z),
            format!("Block: {} / {} / {}   Chunk: {} / {}", cell(p.pos.x), cell(p.pos.y), cell(p.pos.z), ch_x, ch_z),
            format!("Facing: yaw {:.0} deg, pitch {:.0} deg", p.yaw.to_degrees().rem_euclid(360.0), p.pitch.to_degrees()),
            format!("Looking at: {looking}"),
            format!("Mode: {mode}   View: {view}"),
            format!("Render distance: {} chunks   Loaded: {}", cfg.render.render_distance, self.world.chunk_count()),
            format!("World: {}   Seed: {}   Dimension: {} (shader {})", self.meta.name, self.meta.seed, self.dimension.id, self.dimension.shader),
            format!("Time: day {day} {:02}:{:02} (tick {})", hour as u32, (hour.fract() * 60.0) as u32, self.ticks),
            self.health_text(),
            format!("Mode: {}", if self.debug_mode { "DEBUG (flying, instant breaking)" } else { "normal" }),
            format!("Block updates waiting: {}   Moving blocks: {}   Entities: {}", self.world.pending_updates(), self.moving_blocks(), self.entity_count()),
            format!("Chunk workers: {} threads, {gen_flight} generating, {mesh_flight} meshing", self.loader.threads()),
        ]
    }

    pub fn debug_overlay(&self, ui: &mut Ui, fps: f32, cfg: &Config) {
        let lines = self.debug_lines(fps, cfg);
        let max_chars = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let w = (max_chars as f32 * GLYPH + 10.0).min(ui.w - 4.0);
        ui.dl.rect(2.0, 2.0, w, lines.len() as f32 * 11.0 + 6.0, col_a(0x000000, 0.55));
        for (i, l) in lines.iter().enumerate() {
            let color = if i == 0 { col(0xffe9a8) } else { col(0xffffff) };
            ui.dl.text(6.0, 5.0 + i as f32 * 11.0, 1.0, l, color);
        }
    }

    /// Crosshair and hotbar.
    pub fn hud(&self, ui: &mut Ui) {
        if let Some((cw, ch)) = ui.crosshair {
            let (cw, ch) = (cw as f32, ch as f32);
            ui.dl.quad(Tex::Crosshair, (ui.w - cw) / 2.0, (ui.h - ch) / 2.0, cw, ch, [0.0, 0.0], [1.0, 1.0], WHITE);
        }
        if let Some(f) = self.break_progress() {
            let (bw, bh) = (26.0, 4.0);
            let (bx, by) = ((ui.w - bw) / 2.0, ui.h / 2.0 + 14.0);
            ui.dl.panel(bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0, col_a(0x000000, 0.6), col(0x0b0d12));
            ui.dl.rect(bx, by, bw * f, bh, col(0xffe9a8));
        }
        // health: a plain vertical bar in the bottom left corner (to be made pretty later)
        {
            let (bw, bh) = (10.0, 80.0);
            let (bx, by) = (10.0, ui.h - 10.0 - bh);
            ui.dl.panel(bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0, col_a(0x000000, 0.6), col(0x0b0d12));
            let fill = bh * self.health_fraction();
            ui.dl.rect(bx, by + bh - fill, bw, fill, col(0xd9453b));
        }
        if self.debug_mode {
            ui.dl.text_shadow(6.0, 6.0, 1.0, "DEBUG MODE", col(0xff9a6a));
        }

        let n = self.block_count();
        let shown = n.min(HOTBAR_SLOTS);
        let start = self.selected.saturating_sub(HOTBAR_SLOTS / 2).min(n - shown);
        let (slot, gap) = (22.0, 2.0);
        let total = shown as f32 * slot + (shown as f32 - 1.0) * gap;
        let x0 = (ui.w - total) / 2.0;
        let y = ui.h - slot - 8.0;
        for i in 0..shown {
            let idx = start + i;
            let x = x0 + i as f32 * (slot + gap);
            let active = idx == self.selected;
            ui.dl.panel(x, y, slot, slot, col_a(0x10131b, 0.8), if active { col(0xffffff) } else { col(0x0b0d12) });
            let tile = self.world.registry.blocks[idx + 1].tiles[1];
            let (uv0, uv1) = self.atlas.tile_uv(tile);
            ui.dl.quad(Tex::Atlas, x + 3.0, y + 3.0, slot - 6.0, slot - 6.0, uv0, uv1, WHITE);
            if active {
                ui.dl.outline(x - 1.0, y - 1.0, slot + 2.0, slot + 2.0, col(0xffe9a8));
            }
            if idx < 9 && !active {
                ui.dl.text(x + 2.0, y + 2.0, 1.0, &(idx + 1).to_string(), col_a(0xffffff, 0.7));
            }
        }
        let name = &self.world.registry.blocks[self.selected_id() as usize].name;
        ui.dl.text_centered(ui.w / 2.0, y - 14.0, 1.0, name, col(0xffffff));
    }
}

/// Which entities a word names: an instance id, a `#tag` or a type name. `None` if the word is
/// not about entities (so the caller can try other meanings, like the character `0`).
fn entity_lookup(reg: &crate::blocks::Registry, entities: &Entities, word: &str) -> Option<Result<Vec<String>, String>> {
    let found = |ids: Vec<String>, none: String| Some(if ids.is_empty() { Err(none) } else { Ok(ids) });
    if let Some(tag) = word.strip_prefix('#') {
        return found(entities.matching(reg, &EntityTarget::Tag(tag.to_string())), format!("no entity carries the tag {word}"));
    }
    if crate::assembly::valid_id(word) {
        return entities.has_id(word).then(|| Ok(vec![word.to_string()]));
    }
    let def = reg.entities.resolve(word, crate::assets::BASE_NAMESPACE)?;
    found(entities.matching(reg, &EntityTarget::Type(def)), format!("there is no {word} right now"))
}
