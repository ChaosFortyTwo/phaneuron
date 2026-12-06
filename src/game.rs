//! One running world: player, terrain streaming, block editing, camera, HUD,
//! debug screen, console, saving, and the game clock.

use std::collections::HashSet;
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
use crate::mesh::{self, MeshData};
use crate::player::{Keys, Player};
use crate::player_model;
use crate::render::{Camera, Renderer, DYN_INDICES, DYN_VERTS};
use crate::rules::{self, Rng};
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
    ThirdBack,
    ThirdFront,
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
    /// The block being broken right now (hold the button until its hardness time has passed).
    breaking: Option<Breaking>,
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
        if let Some(s) = saved {
            assemblies = Assemblies::from_saved(s.entities);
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

        let player = match saved_player {
            Some(p) => {
                let mut pl = Player::with_character(Vec3::new(p.x, p.y, p.z), character);
                pl.yaw = p.yaw;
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
            breaking: None,
            view: View::First,
            console: Console::default(),
            ticks,
            tick_accum: 0.0,
            rng: Rng::new(ticks.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)),
            stale: HashSet::new(),
            assemblies,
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
            View::ThirdBack => {
                let d = self.free_distance(eye, -fwd, THIRD_PERSON_DISTANCE);
                Camera { eye: eye - fwd * d, forward: fwd }
            }
            View::ThirdFront => {
                let d = self.free_distance(eye, fwd, THIRD_PERSON_DISTANCE);
                Camera { eye: eye + fwd * d, forward: -fwd }
            }
        }
    }

    pub fn cycle_view(&mut self) {
        self.view = match self.view {
            View::First => View::ThirdBack,
            View::ThirdBack => View::ThirdFront,
            View::ThirdFront => View::First,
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
                return Some(Interaction::Place(hit));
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
        if hit.cell[1] <= 0 {
            return; // keep the bottom layer so nobody falls out of the world
        }
        let affected = self.world.set_block(hit.cell[0], hit.cell[1], hit.cell[2], 0);
        self.remesh(affected, renderer);
        self.cooldown = REPEAT_DELAY;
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
        let c = hit.prev;
        if c[1] < 0 || c[1] >= CH as i32 || self.overlaps_player(c) {
            return;
        }
        let id = self.selected_id();
        let state = self.placement_state(id);
        let affected = self.world.set_cell(c[0], c[1], c[2], Cell { id, state });
        self.remesh(affected, renderer);
        self.cooldown = REPEAT_DELAY;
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
            player: PlayerSave { x: p.pos.x, y: p.pos.y, z: p.pos.z, yaw: p.yaw, pitch: p.pitch },
            selected_block: self.world.registry.blocks[self.selected_id() as usize].id.clone(),
            time_ticks: self.ticks,
        };
        let (dirty, data_dirty) = (self.world.take_dirty(), self.world.take_data_dirty());
        // moving blocks are rewritten on every save while any are in the air (they keep moving)
        let entities_dirty = self.assemblies.take_dirty();
        let write_entities = entities_dirty || !self.assemblies.is_empty();
        let folder = self.dimension.folder_name();
        let r = save::save_world(
            &self.meta,
            &data,
            &Persist {
                dimension: &folder,
                edits: self.world.edits(),
                blockdata: self.world.blockdata(),
                entities: self.assemblies.list(),
                registry: &self.world.registry,
                write_edits: dirty,
                write_data: data_dirty,
                write_entities,
            },
        );
        if r.is_err() {
            // keep the "needs saving" flags so the next attempt writes everything again
            if dirty {
                self.world.mark_dirty();
            }
            if data_dirty {
                self.world.mark_data_dirty();
            }
            if entities_dirty {
                self.assemblies.mark_dirty();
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
        let mut parts = line.trim_start_matches('/').split_whitespace();
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let args: Vec<&str> = parts.collect();
        match cmd.as_str() {
            "tp" => self.cmd_tp(&args),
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
            }
            _ => self.say(format!("Unknown command '{cmd}'. Try /help")),
        }
    }

    fn cmd_tp(&mut self, args: &[&str]) {
        let usage = "Usage: /tp <x> <y> <z>  or  /tp <x> <z>   (numbers in world units, ~ is relative)";
        if args.len() != 2 && args.len() != 3 {
            return self.say(usage);
        }
        let cur = self.player.pos;
        let parse = |s: &str, base: f32| -> Option<f32> {
            let v = if let Some(rest) = s.strip_prefix('~') {
                base + if rest.is_empty() { 0.0 } else { rest.parse::<f32>().ok()? }
            } else {
                s.parse::<f32>().ok()?
            };
            v.is_finite().then_some(v)
        };
        let (x, y, z) = if args.len() == 3 {
            (parse(args[0], cur.x), parse(args[1], cur.y).map(Some), parse(args[2], cur.z))
        } else {
            (parse(args[0], cur.x), Some(None), parse(args[1], cur.z))
        };
        let (Some(x), Some(y), Some(z)) = (x, y, z) else { return self.say(usage) };
        let (x, z) = (x.clamp(-MAX_COORD, MAX_COORD), z.clamp(-MAX_COORD, MAX_COORD));

        // Load the destination right away so we never land inside ungenerated ground.
        let (cx, cz) = chunk_of(Vec3::new(x, 0.0, z));
        for dz in -1..=1 {
            for dx in -1..=1 {
                if !self.world.has_chunk((cx + dx, cz + dz)) {
                    self.world.generate((cx + dx, cz + dz));
                }
            }
        }
        let height = self.player.height();
        let mut y = match y {
            Some(y) => y.max(0.0),
            None => {
                let (bx, bz) = ((x / BLOCK).floor() as i32, (z / BLOCK).floor() as i32);
                (self.world.height_at(bx, bz) as f32 + 1.0) * BLOCK
            }
        };
        // If the target is inside terrain, rise to the first free spot.
        let top = CH as f32 * BLOCK;
        while self.player.collides_at(&self.world, Vec3::new(x, y, z), height) && y < top {
            y += BLOCK;
        }
        self.player.pos = Vec3::new(x, y, z);
        self.player.vel_y = 0.0;
        self.say(format!("Teleported to {:.2} {:.2} {:.2}", x, y, z));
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
            View::ThirdBack => "third person (back)",
            View::ThirdFront => "third person (front)",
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
            format!("Mode: {}", if self.debug_mode { "DEBUG (flying, instant breaking)" } else { "normal" }),
            format!("Block updates waiting: {}   Moving blocks: {}", self.world.pending_updates(), self.moving_blocks()),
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
