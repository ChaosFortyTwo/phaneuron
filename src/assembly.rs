//! Assemblies: groups of blocks that move as one thing (plan section 10).
//!
//! An assembly is the first kind of entity. It has an instance id, a physics body (the same code
//! the player walks with), and a small grid of blocks. Today the only assemblies are falling
//! blocks: a block with `fall = true` that has nothing solid below leaves the world, becomes a
//! one-block assembly, accelerates with the dimension's gravity and turns back into a block when
//! it lands. Pistons and motors will use the same type with bigger grids.
//!
//! Assemblies live in `Assemblies` (owned by the game session), are saved in `entities.bin`
//! and are drawn every frame, smoothly between the 20 Hz game ticks.

use glam::Vec3;

use crate::blocks::{AtlasInfo, Registry};
use crate::mesh::{self, MeshData};
use crate::physics::{self, Body};
use crate::rules::Rng;
use crate::world::{Cell, ChunkKey, World, BLOCK, CH};

/// Most assemblies at once. More blocks than this simply wait where they are and fall later
/// (the random-tick check finds them again), so a huge collapse cannot slow the game down.
pub const MAX_ASSEMBLIES: usize = 1000;
/// Terminal speed in world units per second (the player's limit is the same).
pub const MAX_FALL_SPEED: f32 = 60.0;
/// How many cells above its target a landing block looks for a free cell.
const LAND_SEARCH: i32 = 16;

const ID_LENGTH: usize = 12;
const ID_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// A random instance id: 12 characters from `a-z A-Z 0-9`. Instance ids are saved and stay the
/// same for the whole life of the entity. The caller makes sure it is not taken yet.
pub fn random_id(rng: &mut Rng) -> String {
    (0..ID_LENGTH).map(|_| ID_CHARS[rng.below(ID_CHARS.len() as u32) as usize] as char).collect()
}

/// Is this a well-formed instance id?
pub fn valid_id(s: &str) -> bool {
    s.len() == ID_LENGTH && s.bytes().all(|b| ID_CHARS.contains(&b))
}

/// The point at the bottom center of a cell, in world units.
pub fn cell_feet(c: [i32; 3]) -> Vec3 {
    Vec3::new((c[0] as f32 + 0.5) * BLOCK, c[1] as f32 * BLOCK, (c[2] as f32 + 0.5) * BLOCK)
}

#[derive(Clone, Debug)]
pub struct Assembly {
    /// Instance id (see `random_id`).
    pub id: String,
    /// Feet, centered. The block grid hangs on this point.
    pub body: Body,
    /// Where the body was one tick ago, for smooth drawing.
    pub prev: Vec3,
    /// Blocks as (offset in cells from the cell the feet are in, block and state).
    pub cells: Vec<([i32; 3], Cell)>,
}

impl Assembly {
    /// A one-block assembly with its feet at `feet` (world units).
    pub fn block(id: String, cell: Cell, feet: Vec3) -> Assembly {
        // a hair smaller than the block, so resting on a cell never counts as a collision
        let body = Body::new(feet, BLOCK / 2.0 - 0.002, BLOCK - 0.004);
        Assembly { id, prev: feet, body, cells: vec![([0, 0, 0], cell)] }
    }

    /// The cell the feet are in (where the block lands).
    pub fn feet_cell(&self) -> [i32; 3] {
        let p = self.body.pos / BLOCK;
        [p.x.floor() as i32, (p.y + 0.01).floor() as i32, p.z.floor() as i32]
    }

    /// Where to draw it, `alpha` (0 to 1) of the way from the last tick to this one.
    pub fn draw_pos(&self, alpha: f32) -> Vec3 {
        self.prev.lerp(self.body.pos, alpha.clamp(0.0, 1.0))
    }
}

/// Would the block at this position fall right now?
pub fn should_fall(world: &World, x: i32, y: i32, z: i32) -> bool {
    let id = world.get(x, y, z);
    world.registry.blocks.get(id as usize).is_some_and(|b| b.fall) && !world.is_solid(x, y - 1, z)
}

#[derive(Default)]
pub struct Assemblies {
    list: Vec<Assembly>,
    dirty: bool,
}

impl Assemblies {
    pub fn from_saved(list: Vec<Assembly>) -> Assemblies {
        Assemblies { list, dirty: false }
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn list(&self) -> &[Assembly] {
        &self.list
    }
    /// Has anything been added or removed since the last save? (Moving does not count: a
    /// block in flight is written when the world is saved anyway if the file is written.)
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn fresh_id(&self, rng: &mut Rng) -> String {
        loop {
            let id = random_id(rng);
            if !self.list.iter().any(|a| a.id == id) {
                return id;
            }
        }
    }

    /// Turn the falling block at `pos` into an assembly. Returns the chunks whose meshes changed
    /// (empty if nothing happened: the block is gone, rests on something or there are too many).
    pub fn start_fall(&mut self, world: &mut World, pos: [i32; 3], rng: &mut Rng) -> Vec<ChunkKey> {
        let [x, y, z] = pos;
        if self.list.len() >= MAX_ASSEMBLIES || !should_fall(world, x, y, z) {
            return Vec::new();
        }
        let cell = Cell { id: world.get(x, y, z), state: world.state(x, y, z) };
        let changed = world.set_cell(x, y, z, Cell::default());
        let id = self.fresh_id(rng);
        self.list.push(Assembly::block(id, cell, cell_feet(pos)));
        self.dirty = true;
        changed
    }

    /// One game tick of `dt` seconds. `blocked` says whether a cell must stay free (the player
    /// stands in it); a block that would land there waits until the player moves away.
    /// Returns the chunks whose meshes changed because something landed.
    pub fn tick(&mut self, world: &mut World, gravity: f32, dt: f32, blocked: &dyn Fn([i32; 3]) -> bool) -> Vec<ChunkKey> {
        let mut changed: Vec<ChunkKey> = Vec::new();
        let mut landed: Vec<usize> = Vec::new();
        for (i, a) in self.list.iter_mut().enumerate() {
            a.prev = a.body.pos;
            let c = a.feet_cell();
            // frozen while the world around it is not loaded (the player went far away)
            if !world.cell_loaded(c[0], c[1], c[2]) || (c[1] > 0 && !world.cell_loaded(c[0], c[1] - 1, c[2])) {
                continue;
            }
            a.body.vel_y = (a.body.vel_y - gravity * dt).max(-MAX_FALL_SPEED);
            let v = Vec3::new(0.0, a.body.vel_y, 0.0);
            physics::move_body(world, &mut a.body, v, dt, false);
            if !a.body.on_ground {
                continue;
            }
            match try_land(world, a, blocked) {
                Landing::Landed(keys) => {
                    changed.extend(keys);
                    landed.push(i);
                }
                Landing::Waiting => {}
                Landing::Lost => landed.push(i),
            }
        }
        if !landed.is_empty() {
            let mut i = 0;
            self.list.retain(|_| {
                let keep = !landed.contains(&i);
                i += 1;
                keep
            });
            self.dirty = true;
        }
        changed.sort_unstable();
        changed.dedup();
        changed
    }

    /// Add every assembly to `mesh`, `alpha` of the way between ticks. Stops before the mesh
    /// would grow past `max_verts` / `max_indices` (the renderer's fixed buffers).
    pub fn append_mesh(&self, registry: &Registry, atlas: &AtlasInfo, alpha: f32, mesh: &mut MeshData, max_verts: usize, max_indices: usize) {
        for a in &self.list {
            let base = a.draw_pos(alpha) - Vec3::new(BLOCK / 2.0, 0.0, BLOCK / 2.0);
            for (off, cell) in &a.cells {
                let (v, i) = (mesh.vertices.len(), mesh.indices.len());
                let corner = base + Vec3::new(off[0] as f32, off[1] as f32, off[2] as f32) * BLOCK;
                mesh::push_block(mesh, registry, atlas, *cell, corner);
                if mesh.vertices.len() > max_verts || mesh.indices.len() > max_indices {
                    mesh.vertices.truncate(v);
                    mesh.indices.truncate(i);
                    return;
                }
            }
        }
    }
}

enum Landing {
    Landed(Vec<ChunkKey>),
    /// A target cell is not loaded or the player stands in it: try again next tick.
    Waiting,
    /// There was no free cell near the target: the blocks are gone.
    Lost,
}

/// Put the blocks of a resting assembly back into the world, at the lowest free place.
fn try_land(world: &mut World, a: &Assembly, blocked: &dyn Fn([i32; 3]) -> bool) -> Landing {
    let base = a.feet_cell();
    for dy in 0..=LAND_SEARCH {
        let at = |off: &[i32; 3]| [base[0] + off[0], base[1] + dy + off[1], base[2] + off[2]];
        let mut free = true;
        for (off, _) in &a.cells {
            let c = at(off);
            if c[1] >= CH as i32 || c[1] < 0 {
                free = false;
                break;
            }
            if !world.cell_loaded(c[0], c[1], c[2]) {
                return Landing::Waiting;
            }
            if world.is_solid(c[0], c[1], c[2]) {
                free = false;
                break;
            }
            if blocked(c) {
                return Landing::Waiting;
            }
        }
        if free {
            let mut changed = Vec::new();
            for (off, cell) in &a.cells {
                let c = at(off);
                changed.extend(world.set_cell(c[0], c[1], c[2], *cell));
            }
            return Landing::Landed(changed);
        }
    }
    log_warn!("a falling block ({}) found no free place to land and was lost", a.id);
    Landing::Lost
}
