//! A physics body: a box that falls, walks into walls, steps up one-block ledges and can fly.
//! The player uses it now; every entity will use the same code.

use glam::Vec3;

use crate::world::{World, BLOCK};

#[derive(Clone, Debug)]
pub struct Body {
    /// Feet, centered, in world units.
    pub pos: Vec3,
    pub vel_y: f32,
    pub on_ground: bool,
    pub half_width: f32,
    pub height: f32,
}

impl Body {
    pub fn new(pos: Vec3, half_width: f32, height: f32) -> Body {
        Body { pos, vel_y: 0.0, on_ground: false, half_width, height }
    }
}

/// Would a box of this size standing at feet position `p` overlap a solid block?
pub fn collides(world: &World, p: Vec3, half_width: f32, height: f32) -> bool {
    let inv = 1.0 / BLOCK;
    let eps = 1e-4;
    let (min, max) = (
        Vec3::new(p.x - half_width, p.y, p.z - half_width) * inv,
        Vec3::new(p.x + half_width, p.y + height, p.z + half_width) * inv,
    );
    for y in min.y.floor() as i32..=(max.y - eps).floor() as i32 {
        for z in min.z.floor() as i32..=(max.z - eps).floor() as i32 {
            for x in min.x.floor() as i32..=(max.x - eps).floor() as i32 {
                if world.is_solid(x, y, z) {
                    return true;
                }
            }
        }
    }
    false
}

/// Move `body` for `dt` seconds at velocity `v`. Walking bodies (`flying == false`) step up
/// one-block ledges and land exactly on top of the block below them. Returns the total height
/// that was stepped up (for smoothing the camera).
pub fn move_body(world: &World, body: &mut Body, v: Vec3, dt: f32, flying: bool) -> f32 {
    let (hw, height) = (body.half_width, body.height);
    let mut stepped = 0.0;

    // Small sub-steps keep fast movement from tunnelling and keep gaps to walls tiny.
    let longest = v.x.abs().max(v.y.abs()).max(v.z.abs()) * dt;
    let steps = ((longest / 0.05).ceil() as i32).max(1);
    let h = dt / steps as f32;
    let mut vy = v.y;

    for _ in 0..steps {
        for axis in 0..2 {
            let mut np = body.pos;
            if axis == 0 {
                np.x += v.x * h;
            } else {
                np.z += v.z * h;
            }
            if !collides(world, np, hw, height) {
                body.pos = np;
            } else if !flying && body.on_ground && body.vel_y <= 0.0 {
                // Blocked: try stepping up exactly one block.
                let mut up = np;
                up.y = body.pos.y + BLOCK;
                if !collides(world, up, hw, height) {
                    body.pos = up;
                    stepped += BLOCK;
                }
            }
        }
        let mut np = body.pos;
        np.y += vy * h;
        if !collides(world, np, hw, height) {
            body.pos = np;
        } else {
            if !flying {
                if body.vel_y < 0.0 {
                    body.pos.y = (body.pos.y / BLOCK).floor() * BLOCK; // rest exactly on the block below
                }
                body.vel_y = 0.0;
            }
            vy = 0.0;
        }
    }

    body.on_ground = !flying && collides(world, body.pos - Vec3::new(0.0, 0.01, 0.0), hw, height);
    stepped
}
