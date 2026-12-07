//! The player: input -> velocity, crouching, flying, camera height and the walk cycle.
//! Collision and movement live in `physics`, shared with every other body.

use std::ops::{Deref, DerefMut};

use glam::Vec3;

use crate::character::CharacterDef;
use crate::physics::{self, Body};
use crate::world::{World, BLOCK};

/// Default hitbox: 0.6 wide, 2.0 tall (4 blocks), 1.0 tall (2 blocks) while sneaking.
pub const HALF_WIDTH: f32 = 0.3;
pub const HEIGHT: f32 = 2.0;
pub const SNEAK_HEIGHT: f32 = 1.0;

#[derive(Default, Clone, Copy)]
pub struct Keys {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sprint: bool,
    pub sneak: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Hitbox {
    pub half_width: f32,
    pub height: f32,
    pub sneak_height: f32,
}

impl Default for Hitbox {
    fn default() -> Self {
        Hitbox { half_width: HALF_WIDTH, height: HEIGHT, sneak_height: SNEAK_HEIGHT }
    }
}

pub struct Player {
    pub body: Body,
    pub hitbox: Hitbox,
    /// Where the camera looks (and what W, A, S, D are relative to).
    pub yaw: f32,
    /// Where the body faces. In first person it follows `yaw`; in third person it turns only
    /// toward the direction you walk, so moving the camera does not spin the character.
    pub body_yaw: f32,
    /// First person: the body follows the view. Set by the game from the camera mode.
    pub body_follows_view: bool,
    pub pitch: f32,
    pub sneaking: bool,
    pub flying: bool,
    /// Current eye height above the feet (eases when crouching).
    pub eye: f32,
    /// Camera offset that smooths out step-ups (<= 0, decays back to 0).
    pub visual_dy: f32,
    /// Walk-cycle state for the player model.
    pub walk_phase: f32,
    pub walk_amp: f32,
}

// `player.pos`, `player.vel_y` and `player.on_ground` live in the physics body.
impl Deref for Player {
    type Target = Body;
    fn deref(&self) -> &Body {
        &self.body
    }
}
impl DerefMut for Player {
    fn deref_mut(&mut self) -> &mut Body {
        &mut self.body
    }
}

impl Player {
    pub fn new(pos: Vec3) -> Self {
        let hitbox = Hitbox::default();
        Player {
            body: Body::new(pos, hitbox.half_width, hitbox.height),
            hitbox,
            yaw: 0.0,
            body_yaw: 0.0,
            body_follows_view: true,
            pitch: 0.0,
            sneaking: false,
            flying: false,
            eye: 1.8,
            visual_dy: 0.0,
            walk_phase: 0.0,
            walk_amp: 0.0,
        }
    }

    pub fn with_character(pos: Vec3, c: &CharacterDef) -> Self {
        let mut p = Player::new(pos);
        p.apply_character(c);
        p.eye = c.eye_height;
        p
    }

    /// Take the hitbox from a character definition.
    pub fn apply_character(&mut self, c: &CharacterDef) {
        self.hitbox = Hitbox { half_width: c.hitbox[0] / 2.0, height: c.hitbox[1], sneak_height: c.sneak_height };
        self.body.half_width = self.hitbox.half_width;
        self.body.height = self.height();
    }

    pub fn height(&self) -> f32 {
        if self.sneaking {
            self.hitbox.sneak_height
        } else {
            self.hitbox.height
        }
    }

    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(sy * cp, sp, -cy * cp)
    }

    /// Would this player's box, `height` tall, overlap a block when standing at `p`?
    pub fn collides_at(&self, world: &World, p: Vec3, height: f32) -> bool {
        physics::collides(world, p, self.hitbox.half_width, height)
    }

    /// Turn the body toward the way it walks (third person), or follow the view (first person).
    fn turn_body(&mut self, dt: f32, v: Vec3) {
        /// How fast the body turns, in radians per second.
        const TURN_RATE: f32 = 14.0;
        if self.body_follows_view {
            self.body_yaw = self.yaw;
            return;
        }
        if v.x * v.x + v.z * v.z < 1e-4 {
            return; // standing still: the body stays as it is while the camera moves
        }
        let target = v.x.atan2(-v.z);
        let tau = std::f32::consts::TAU;
        let mut delta = (target - self.body_yaw).rem_euclid(tau);
        if delta > std::f32::consts::PI {
            delta -= tau; // the short way round
        }
        let step = TURN_RATE * dt;
        self.body_yaw += delta.clamp(-step, step);
    }

    pub fn update(&mut self, dt: f32, keys: &Keys, world: &World, c: &CharacterDef, gravity: f32) {
        let (sy, cy) = self.yaw.sin_cos();
        let fwd_flat = Vec3::new(sy, 0.0, -cy);
        let right = Vec3::new(cy, 0.0, sy);
        let axis = |pos: bool, neg: bool| pos as i32 as f32 - neg as i32 as f32;

        // Crouching shrinks instantly, but standing back up needs headroom.
        if self.flying {
            self.sneaking = false;
        } else if keys.sneak {
            self.sneaking = true;
        } else if self.sneaking && !self.collides_at(world, self.body.pos, self.hitbox.height) {
            self.sneaking = false;
        }
        let height = self.height();
        self.body.height = height;
        let target_eye = c.eye_height * height / self.hitbox.height;
        self.eye += (target_eye - self.eye) * (14.0 * dt).min(1.0);

        let v;
        if self.flying {
            let wish = (self.forward() * axis(keys.forward, keys.back)
                + right * axis(keys.right, keys.left)
                + Vec3::Y * axis(keys.jump, keys.sneak))
            .normalize_or_zero();
            let speed = c.fly_speed * if keys.sprint { 2.0 } else { 1.0 };
            v = wish * speed;
            self.body.vel_y = 0.0;
        } else {
            let wish = (fwd_flat * axis(keys.forward, keys.back) + right * axis(keys.right, keys.left)).normalize_or_zero();
            let speed = c.walk_speed
                * if self.sneaking {
                    c.sneak_multiplier
                } else if keys.sprint {
                    c.sprint_multiplier
                } else {
                    1.0
                };
            if keys.jump && self.body.on_ground && !self.sneaking {
                self.body.vel_y = (2.0 * gravity * c.jump_height).sqrt();
                self.body.on_ground = false;
            }
            self.body.vel_y = (self.body.vel_y - gravity * dt).max(-60.0);
            v = Vec3::new(wish.x * speed, self.body.vel_y, wish.z * speed);
        }
        self.turn_body(dt, v);
        self.visual_dy = (self.visual_dy + 4.0 * dt).min(0.0);

        let stepped = physics::move_body(world, &mut self.body, v, dt, self.flying);
        if stepped > 0.0 {
            self.visual_dy = (self.visual_dy - stepped).max(-BLOCK * 1.5);
        }

        // walk cycle for the model
        let speed = (v.x * v.x + v.z * v.z).sqrt();
        let moving = speed > 0.1 && (self.body.on_ground || self.flying);
        let target = if moving { 1.0 } else { 0.0 };
        self.walk_amp += (target - self.walk_amp) * (10.0 * dt).min(1.0);
        self.walk_phase += speed * dt * 2.2;
    }
}
