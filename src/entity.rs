//! Entities defined in `entities/*.toml` (moving blocks are `assembly.rs`).
//!
//! An entity has an instance id (12 characters, shared with the ids of moving blocks), the
//! physics body the player walks with, health, and the switches of a single instance (`no_ai`).
//! It is drawn as a box of its color until models exist, saved in `entities.bin` (record kind 2)
//! and frozen while its chunk is not loaded. There is no AI yet: entities fall to the ground
//! and stand there.

use glam::Vec3;

use crate::blocks::{AtlasInfo, Registry};
use crate::mesh::{self, MeshData};
use crate::physics::{self, Body};
use crate::world::{World, BLOCK};

/// Most entities at once, so a runaway `spawn` rule cannot slow the game down.
pub const MAX_ENTITIES: usize = 500;

#[derive(Clone, Debug)]
pub struct Entity {
    pub id: String,
    /// Index into `registry.entities.defs`.
    pub def: u16,
    pub body: Body,
    /// Where the body was one tick ago, for smooth drawing.
    pub prev: Vec3,
    pub health: f32,
    /// Stops it from moving, attacking and thinking. Starts as the definition says and can be
    /// changed for this one entity with `/exe <id> no_ai=yes`.
    pub no_ai: bool,
}

impl Entity {
    /// A new entity of type `def` standing with its feet at `feet` (world units).
    pub fn new(id: String, def: u16, reg: &Registry, feet: Vec3) -> Option<Entity> {
        let d = reg.entities.get(def)?;
        Some(Entity {
            id,
            def,
            body: Body::new(feet, d.hitbox[0] / 2.0, d.hitbox[1]),
            prev: feet,
            health: d.stats.base_hp,
            no_ai: d.no_ai,
        })
    }

    pub fn draw_pos(&self, alpha: f32) -> Vec3 {
        self.prev.lerp(self.body.pos, alpha.clamp(0.0, 1.0))
    }

    /// The cell the feet are in.
    pub fn cell(&self) -> [i32; 3] {
        let p = self.body.pos / BLOCK;
        [p.x.floor() as i32, (p.y + 0.01).floor() as i32, p.z.floor() as i32]
    }
}

/// Who a command or rule is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Every entity of a type (`dummy`).
    Type(u16),
    /// Every entity carrying a tag (`#hostile`).
    Tag(String),
}

#[derive(Default)]
pub struct Entities {
    list: Vec<Entity>,
    dirty: bool,
    /// Records of kinds this version does not know: kept and written back unchanged.
    unknown: Vec<(u8, Vec<u8>)>,
}

/// What happened to an entity that was hurt.
#[derive(Debug, PartialEq)]
pub struct Hurt {
    pub id: String,
    pub def: u16,
    pub health: f32,
    pub died: bool,
}

impl Entities {
    pub fn from_saved(list: Vec<Entity>, unknown: Vec<(u8, Vec<u8>)>) -> Entities {
        Entities { list, dirty: false, unknown }
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn list(&self) -> &[Entity] {
        &self.list
    }
    pub fn unknown(&self) -> &[(u8, Vec<u8>)] {
        &self.unknown
    }
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Entity> {
        self.dirty = true;
        self.list.iter_mut().find(|e| e.id == id)
    }
    pub fn has_id(&self, id: &str) -> bool {
        self.list.iter().any(|e| e.id == id)
    }

    /// Add an entity. Refused when there are too many.
    pub fn spawn(&mut self, e: Entity) -> Result<(), String> {
        if self.list.len() >= MAX_ENTITIES {
            return Err(format!("there are already {MAX_ENTITIES} entities; that is the limit"));
        }
        self.list.push(e);
        self.dirty = true;
        Ok(())
    }

    /// The ids of every entity a target names, in the order they were created.
    pub fn matching(&self, reg: &Registry, target: &Target) -> Vec<String> {
        self.list
            .iter()
            .filter(|e| match target {
                Target::Type(def) => e.def == *def,
                Target::Tag(tag) => reg.entities.get(e.def).is_some_and(|d| d.tags.iter().any(|t| t == tag)),
            })
            .map(|e| e.id.clone())
            .collect()
    }

    /// Take `amount` off an entity's health directly. At 0 the entity is removed.
    pub fn hurt(&mut self, id: &str, amount: f32) -> Option<Hurt> {
        let i = self.list.iter().position(|e| e.id == id)?;
        let e = &mut self.list[i];
        e.health = (e.health - amount).max(0.0);
        let hurt = Hurt { id: e.id.clone(), def: e.def, health: e.health, died: e.health <= 0.0 };
        if hurt.died {
            self.list.remove(i);
        }
        self.dirty = true;
        Some(hurt)
    }

    /// Give health back, up to the type's `base_hp`. Returns the new health.
    pub fn heal(&mut self, reg: &Registry, id: &str, amount: f32) -> Option<f32> {
        let e = self.list.iter_mut().find(|e| e.id == id)?;
        let max = reg.entities.get(e.def).map_or(e.health, |d| d.stats.base_hp);
        e.health = (e.health + amount).min(max);
        self.dirty = true;
        Some(e.health)
    }

    /// One game tick of `dt` seconds: gravity. (The AI of entities without `no_ai` will go here.)
    pub fn tick(&mut self, world: &World, gravity: f32, dt: f32) {
        for e in &mut self.list {
            e.prev = e.body.pos;
            let c = e.cell();
            // frozen while the world around it is not loaded (the player went far away)
            if !world.cell_loaded(c[0], c[1], c[2]) || (c[1] > 0 && !world.cell_loaded(c[0], c[1] - 1, c[2])) {
                continue;
            }
            e.body.vel_y = (e.body.vel_y - gravity * dt).max(-crate::assembly::MAX_FALL_SPEED);
            let v = Vec3::new(0.0, e.body.vel_y, 0.0);
            physics::move_body(world, &mut e.body, v, dt, false);
        }
    }

    /// Add every entity to `mesh` as a box of its color, `alpha` of the way between ticks. Stops
    /// before the mesh would grow past the renderer's fixed buffers.
    pub fn append_mesh(&self, reg: &Registry, atlas: &AtlasInfo, alpha: f32, mesh: &mut MeshData, max_verts: usize, max_indices: usize) {
        for e in &self.list {
            let Some(d) = reg.entities.get(e.def) else { continue };
            let [w, h] = d.hitbox;
            let corner = e.draw_pos(alpha) - Vec3::new(w / 2.0, 0.0, w / 2.0);
            let (v, i) = (mesh.vertices.len(), mesh.indices.len());
            mesh::push_cuboid(mesh, atlas, d.tile, corner, Vec3::new(w, h, w));
            if mesh.vertices.len() > max_verts || mesh.indices.len() > max_indices {
                mesh.vertices.truncate(v);
                mesh.indices.truncate(i);
                return;
            }
        }
    }
}
