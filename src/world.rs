//! One dimension's blocks: infinite chunks, the player's edits, per-block data, ray casting.
//!
//! Chunks are shared snapshots (`Arc<Chunk>`): worker threads can mesh a chunk while the game
//! keeps playing, and an edit copies the chunk it changes (copy-on-write) so a running job
//! never sees half an edit.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec3;

use crate::blocks::Registry;
use crate::dimension::DimensionDef;
use crate::exe::CustomStore;
use crate::terrain::Terrain;

pub const CW: usize = 16; // chunk width/depth in blocks
pub const CH: usize = 128; // world height in blocks
/// Edge length of one block in world units. The player is 2.0 units (4 blocks) tall.
pub const BLOCK: f32 = 0.5;

pub type ChunkKey = (i32, i32);

/// A block and its state (see `BlockStates`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Cell {
    pub id: u16,
    pub state: u16,
}

/// Player edits on top of the generated terrain: chunk -> (index inside chunk -> cell).
pub type Edits = HashMap<ChunkKey, HashMap<u32, Cell>>;

/// Free-form bytes attached to single cells (chest contents, ...): chunk -> (index -> bytes).
pub type BlockData = HashMap<ChunkKey, HashMap<u32, Vec<u8>>>;

/// Result of a block ray cast. `prev` is the empty cell the ray passed through
/// just before hitting `cell` (where a new block would be placed).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub cell: [i32; 3],
    pub prev: [i32; 3],
}

#[derive(Clone)]
pub struct Chunk {
    blocks: Vec<u16>,
    /// Only cells whose state is not the default 0.
    states: HashMap<u32, u16>,
    /// Highest y that contains a non-air block.
    pub max_y: usize,
    /// Bumped by every edit, so finished background jobs can tell they are out of date.
    pub version: u64,
}

impl Chunk {
    #[inline]
    pub fn idx(x: usize, y: usize, z: usize) -> usize {
        (y * CW + z) * CW + x
    }

    pub(crate) fn from_parts(blocks: Vec<u16>, states: HashMap<u32, u16>, max_y: usize) -> Chunk {
        Chunk { blocks, states, max_y, version: 0 }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> u16 {
        self.blocks[Self::idx(x, y, z)]
    }

    #[inline]
    pub fn state(&self, x: usize, y: usize, z: usize) -> u16 {
        self.states.get(&(Self::idx(x, y, z) as u32)).copied().unwrap_or(0)
    }
}

/// A chunk plus its four edge neighbours: everything the mesher needs, cheap to send to a thread.
#[derive(Clone)]
pub struct NeighborView {
    pub key: ChunkKey,
    pub center: Arc<Chunk>,
    pub xm: Option<Arc<Chunk>>,
    pub xp: Option<Arc<Chunk>>,
    pub zm: Option<Arc<Chunk>>,
    pub zp: Option<Arc<Chunk>>,
}

impl NeighborView {
    /// Block id at a local position, which may be one step outside the center chunk.
    /// None = that neighbour is not loaded. Above and below the world is air.
    pub fn id_at(&self, lx: i32, y: i32, lz: i32) -> Option<u16> {
        if y < 0 || y >= CH as i32 {
            return Some(0);
        }
        let (chunk, x, z) = match (lx, lz) {
            (0..=15, 0..=15) => (&self.center, lx, lz),
            (-1, 0..=15) => (self.xm.as_ref()?, 15, lz),
            (16, 0..=15) => (self.xp.as_ref()?, 0, lz),
            (0..=15, -1) => (self.zm.as_ref()?, lx, 15),
            (0..=15, 16) => (self.zp.as_ref()?, lx, 0),
            _ => return None,
        };
        Some(chunk.get(x as usize, y as usize, z as usize))
    }
}

/// How many game ticks pass between a change and the `on_neighbor_change` rules that react to it.
/// Reacting a little later (not inside the edit itself) spreads chain reactions over many ticks,
/// so a long column of sand falls step by step instead of freezing the game.
pub const NEIGHBOR_UPDATE_DELAY: u64 = 2;

/// Block updates that are due in a few ticks. Not saved: after a restart nothing is pending,
/// and the next change next to a block schedules it again.
#[derive(Default)]
pub struct UpdateQueue {
    now: u64,
    /// Oldest first (the delay is the same for everything, so insertion order is due order).
    due: std::collections::VecDeque<(u64, [i32; 3])>,
    queued: std::collections::HashSet<[i32; 3]>,
}

impl UpdateQueue {
    fn schedule(&mut self, p: [i32; 3]) {
        if self.queued.insert(p) {
            self.due.push_back((self.now + NEIGHBOR_UPDATE_DELAY, p));
        }
    }
}

pub struct World {
    pub registry: Arc<Registry>,
    terrain: Arc<Terrain>,
    chunks: HashMap<ChunkKey, Arc<Chunk>>,
    edits: Edits,
    blockdata: BlockData,
    edits_dirty: bool,
    data_dirty: bool,
    updates: UpdateQueue,
    /// Rules added to single blocks with `/exe` (see `exe.rs`).
    pub custom: CustomStore,
    dimension_id: String,
    hour: f32,
}

impl World {
    pub fn new(registry: Arc<Registry>, dimension: &DimensionDef, seed: u32) -> Self {
        let terrain = Arc::new(Terrain::new(dimension, &registry, seed));
        World {
            registry,
            terrain,
            chunks: HashMap::new(),
            edits: HashMap::new(),
            blockdata: HashMap::new(),
            edits_dirty: false,
            data_dirty: false,
            updates: UpdateQueue::default(),
            custom: CustomStore::default(),
            dimension_id: dimension.id.clone(),
            hour: 12.0,
        }
    }

    pub fn terrain(&self) -> &Arc<Terrain> {
        &self.terrain
    }

    pub fn edits(&self) -> &Edits {
        &self.edits
    }

    /// Install edits loaded from disk. Call before generating chunks.
    pub fn set_edits(&mut self, edits: Edits) {
        self.edits = edits;
    }

    pub fn edits_for(&self, key: ChunkKey) -> Option<HashMap<u32, Cell>> {
        self.edits.get(&key).cloned()
    }

    pub fn blockdata(&self) -> &BlockData {
        &self.blockdata
    }

    pub fn set_blockdata(&mut self, data: BlockData) {
        self.blockdata = data;
    }

    pub fn mark_dirty(&mut self) {
        self.edits_dirty = true;
    }

    pub fn mark_data_dirty(&mut self) {
        self.data_dirty = true;
    }

    /// True once if edits changed since the last call (used to skip needless saves).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.edits_dirty)
    }

    pub fn take_data_dirty(&mut self) -> bool {
        std::mem::take(&mut self.data_dirty)
    }

    /// Top solid block y of the terrain column.
    pub fn height_at(&self, x: i32, z: i32) -> i32 {
        self.terrain.height_at(x, z)
    }

    pub fn has_chunk(&self, key: ChunkKey) -> bool {
        self.chunks.contains_key(&key)
    }

    pub fn chunk(&self, key: ChunkKey) -> Option<&Arc<Chunk>> {
        self.chunks.get(&key)
    }

    pub fn generate(&mut self, key: ChunkKey) {
        let chunk = self.terrain.generate(key, self.edits.get(&key), self.registry.blocks.len());
        self.chunks.insert(key, Arc::new(chunk));
    }

    /// Add a chunk that a worker generated (ignored if the chunk already exists).
    pub fn insert_chunk(&mut self, key: ChunkKey, chunk: Chunk) {
        self.chunks.entry(key).or_insert_with(|| Arc::new(chunk));
    }

    pub fn neighbor_view(&self, key: ChunkKey) -> Option<NeighborView> {
        let get = |k: ChunkKey| self.chunks.get(&k).cloned();
        Some(NeighborView {
            key,
            center: get(key)?,
            xm: get((key.0 - 1, key.1)),
            xp: get((key.0 + 1, key.1)),
            zm: get((key.0, key.1 - 1)),
            zp: get((key.0, key.1 + 1)),
        })
    }

    fn locate(x: i32, z: i32) -> (ChunkKey, usize, usize) {
        let c = CW as i32;
        ((x.div_euclid(c), z.div_euclid(c)), x.rem_euclid(c) as usize, z.rem_euclid(c) as usize)
    }

    pub fn get(&self, x: i32, y: i32, z: i32) -> u16 {
        if y < 0 || y >= CH as i32 {
            return 0;
        }
        let (key, lx, lz) = Self::locate(x, z);
        self.chunks.get(&key).map_or(0, |c| c.get(lx, y as usize, lz))
    }

    pub fn state(&self, x: i32, y: i32, z: i32) -> u16 {
        if y < 0 || y >= CH as i32 {
            return 0;
        }
        let (key, lx, lz) = Self::locate(x, z);
        self.chunks.get(&key).map_or(0, |c| c.state(lx, y as usize, lz))
    }

    /// For collisions: unloaded chunks and the void below the world count as solid,
    /// so the player can never fall through ground that has not been generated yet.
    pub fn is_solid(&self, x: i32, y: i32, z: i32) -> bool {
        if y < 0 {
            return true;
        }
        if y >= CH as i32 {
            return false;
        }
        let (key, lx, lz) = Self::locate(x, z);
        match self.chunks.get(&key) {
            Some(c) => self.registry.blocks[c.get(lx, y as usize, lz) as usize].solid,
            None => true,
        }
    }

    /// Replace a block (state resets to the default). Returns the chunks whose meshes must be
    /// rebuilt: the edited chunk plus neighbours when the edit touches a chunk border.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, id: u16) -> Vec<ChunkKey> {
        self.set_cell(x, y, z, Cell { id, state: 0 })
    }

    /// Groundwork for block functions (doors, crops); covered by tests until those exist.
    #[allow(dead_code)]
    pub fn set_state(&mut self, x: i32, y: i32, z: i32, state: u16) -> Vec<ChunkKey> {
        let id = self.get(x, y, z);
        self.set_cell(x, y, z, Cell { id, state })
    }

    pub fn set_cell(&mut self, x: i32, y: i32, z: i32, cell: Cell) -> Vec<ChunkKey> {
        if y < 0 || y >= CH as i32 {
            return Vec::new();
        }
        let (key, lx, lz) = Self::locate(x, z);
        let idx = Chunk::idx(lx, y as usize, lz);
        let Some(arc) = self.chunks.get_mut(&key) else { return Vec::new() };
        let old = Cell { id: arc.get(lx, y as usize, lz), state: arc.state(lx, y as usize, lz) };
        if old == cell {
            return Vec::new();
        }
        let chunk = Arc::make_mut(arc);
        chunk.blocks[idx] = cell.id;
        if cell.state == 0 {
            chunk.states.remove(&(idx as u32));
        } else {
            chunk.states.insert(idx as u32, cell.state);
        }
        if cell.id != 0 {
            chunk.max_y = chunk.max_y.max(y as usize);
        }
        chunk.version += 1;

        self.edits.entry(key).or_default().insert(idx as u32, cell);
        self.edits_dirty = true;
        if old.id != cell.id {
            // rules added with /exe belong to the block that was there
            self.custom.remove([x, y, z]);
            // data belongs to the block that was there
            if let Some(m) = self.blockdata.get_mut(&key) {
                if m.remove(&(idx as u32)).is_some() {
                    self.data_dirty = true;
                }
            }
        }

        let mut affected = vec![key];
        if lx == 0 {
            affected.push((key.0 - 1, key.1));
        }
        if lx == CW - 1 {
            affected.push((key.0 + 1, key.1));
        }
        if lz == 0 {
            affected.push((key.0, key.1 - 1));
        }
        if lz == CW - 1 {
            affected.push((key.0, key.1 + 1));
        }
        // a border edit changes how the neighbours mesh: bump their versions so a mesh that is
        // being built in the background from the old data is dropped
        for k in affected.iter().skip(1) {
            if let Some(a) = self.chunks.get_mut(k) {
                Arc::make_mut(a).version += 1;
            }
        }
        // the block itself and its six face neighbours get to react (only those that have rules)
        for (dx, dy, dz) in [(0, 0, 0), (1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
            let p = [x + dx, y + dy, z + dz];
            let id = self.get(p[0], p[1], p[2]);
            if self.registry.blocks.get(id as usize).is_some_and(|b| b.fall) || crate::rules::has_rules(self, p, id, crate::rules::Trigger::NeighborChange) {
                self.updates.schedule(p);
            }
        }
        affected
    }

    /// Tell the world which game tick it is (the delay of scheduled updates counts from it).
    pub fn set_clock(&mut self, tick: u64) {
        self.updates.now = tick;
    }

    /// The hour of the day (0 to 24) for `time_of_day` conditions.
    pub fn set_hour(&mut self, hour: f32) {
        self.hour = hour;
    }

    pub fn hour(&self) -> f32 {
        self.hour
    }

    /// The full id of this world's dimension, e.g. `phaneuron:base`.
    pub fn dimension_id(&self) -> &str {
        &self.dimension_id
    }

    /// Ask for the `on_neighbor_change` rules of a block to run soon.
    pub fn schedule_update(&mut self, p: [i32; 3]) {
        self.updates.schedule(p);
    }

    /// Positions whose scheduled update is due now, at most `max`; the rest stay queued.
    pub fn take_due_updates(&mut self, max: usize) -> Vec<[i32; 3]> {
        let mut out = Vec::new();
        while out.len() < max {
            match self.updates.due.front() {
                Some((due, _)) if *due <= self.updates.now => {
                    let (_, p) = self.updates.due.pop_front().unwrap();
                    self.updates.queued.remove(&p);
                    out.push(p);
                }
                _ => break,
            }
        }
        out
    }

    pub fn pending_updates(&self) -> usize {
        self.updates.due.len()
    }

    /// Whether the chunk that holds this cell is loaded and the height is inside the world.
    pub fn cell_loaded(&self, x: i32, y: i32, z: i32) -> bool {
        y >= 0 && y < CH as i32 && self.chunks.contains_key(&Self::locate(x, z).0)
    }

    /// Groundwork for chests and other blocks with their own contents; covered by tests for now.
    #[allow(dead_code)]
    pub fn block_data(&self, x: i32, y: i32, z: i32) -> Option<&[u8]> {
        if y < 0 || y >= CH as i32 {
            return None;
        }
        let (key, lx, lz) = Self::locate(x, z);
        self.blockdata.get(&key)?.get(&(Chunk::idx(lx, y as usize, lz) as u32)).map(Vec::as_slice)
    }

    /// Attach (or with `None` remove) bytes to a cell. The cell must hold a block.
    #[allow(dead_code)]
    pub fn set_block_data(&mut self, x: i32, y: i32, z: i32, data: Option<Vec<u8>>) -> bool {
        if y < 0 || y >= CH as i32 || self.get(x, y, z) == 0 {
            return false;
        }
        let (key, lx, lz) = Self::locate(x, z);
        let idx = Chunk::idx(lx, y as usize, lz) as u32;
        match data {
            Some(d) => {
                self.blockdata.entry(key).or_default().insert(idx, d);
            }
            None => {
                if let Some(m) = self.blockdata.get_mut(&key) {
                    m.remove(&idx);
                }
            }
        }
        self.data_dirty = true;
        true
    }

    /// Walk a ray through the block grid (Amanatides & Woo) and return the first
    /// non-air block within `reach` world units. `origin` and `dir` are in world units.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, reach: f32) -> Option<Hit> {
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO {
            return None;
        }
        let o = origin / BLOCK;
        let max_t = reach / BLOCK;
        let mut cell = [o.x.floor() as i32, o.y.floor() as i32, o.z.floor() as i32];
        if self.get(cell[0], cell[1], cell[2]) != 0 {
            return None; // camera is inside a block
        }
        let mut step = [0i32; 3];
        let mut t_max = [f32::INFINITY; 3];
        let mut t_delta = [f32::INFINITY; 3];
        for i in 0..3 {
            if d[i] > 0.0 {
                step[i] = 1;
                t_delta[i] = 1.0 / d[i];
                t_max[i] = (cell[i] as f32 + 1.0 - o[i]) / d[i];
            } else if d[i] < 0.0 {
                step[i] = -1;
                t_delta[i] = -1.0 / d[i];
                t_max[i] = (o[i] - cell[i] as f32) / -d[i];
            }
        }
        loop {
            let axis = if t_max[0] <= t_max[1] && t_max[0] <= t_max[2] {
                0
            } else if t_max[1] <= t_max[2] {
                1
            } else {
                2
            };
            if t_max[axis] > max_t {
                return None;
            }
            let prev = cell;
            cell[axis] += step[axis];
            t_max[axis] += t_delta[axis];
            if self.get(cell[0], cell[1], cell[2]) != 0 {
                return Some(Hit { cell, prev });
            }
        }
    }

    /// Chunks inside the generation circle that are not loaded yet, nearest first.
    pub fn missing_chunks(&self, center: ChunkKey, render_distance: i32) -> Vec<ChunkKey> {
        let r = render_distance + 1;
        let mut wanted: Vec<(i32, ChunkKey)> = Vec::new();
        for dz in -r..=r {
            for dx in -r..=r {
                let d2 = dx * dx + dz * dz;
                let key = (center.0 + dx, center.1 + dz);
                if d2 <= r * r && !self.chunks.contains_key(&key) {
                    wanted.push((d2, key));
                }
            }
        }
        wanted.sort_unstable();
        wanted.into_iter().map(|(_, k)| k).collect()
    }

    /// Drop chunks far outside the view; returns the dropped keys.
    pub fn unload_far(&mut self, center: ChunkKey, render_distance: i32) -> Vec<ChunkKey> {
        let limit = render_distance + 3;
        let far: Vec<ChunkKey> = self
            .chunks
            .keys()
            .copied()
            .filter(|k| (k.0 - center.0).abs() > limit || (k.1 - center.1).abs() > limit)
            .collect();
        for k in &far {
            self.chunks.remove(k);
        }
        far
    }

    /// Generate up to `budget` missing chunks near `center` (nearest first) and
    /// drop chunks that are far away. Returns the keys that were dropped.
    #[cfg(test)]
    pub fn stream(&mut self, center: ChunkKey, render_distance: i32, budget: usize) -> Vec<ChunkKey> {
        for key in self.missing_chunks(center, render_distance).into_iter().take(budget) {
            self.generate(key);
        }
        self.unload_far(center, render_distance)
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Chunks inside the render circle that can be meshed (all 4 neighbours loaded), nearest first.
    pub fn mesh_candidates(&self, center: ChunkKey, render_distance: i32) -> Vec<ChunkKey> {
        let r = render_distance;
        let mut out: Vec<(i32, ChunkKey)> = Vec::new();
        for dz in -r..=r {
            for dx in -r..=r {
                let d2 = dx * dx + dz * dz;
                if d2 > r * r {
                    continue;
                }
                let k = (center.0 + dx, center.1 + dz);
                let ready = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .all(|(ox, oz)| self.chunks.contains_key(&(k.0 + ox, k.1 + oz)));
                if ready {
                    out.push((d2, k));
                }
            }
        }
        out.sort_unstable();
        out.into_iter().map(|(_, k)| k).collect()
    }
}
