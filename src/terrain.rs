//! Terrain generation: noise layers -> height map -> a chunk of blocks.
//! Everything here is immutable and `Send + Sync`, so worker threads can share it.

use std::collections::HashMap;
use std::f32::consts::TAU;

use crate::blocks::Registry;
use crate::dimension::{DimensionDef, NoiseLayer, NoiseType};
use crate::world::{Cell, Chunk, ChunkKey, CH, CW};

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

/// Fractal sum of `f` over `octaves`; `f` returns values in the range the caller expects.
fn fractal(x: f32, z: f32, seed: u32, octaves: u32, f: impl Fn(f32, f32, u32) -> f32) -> f32 {
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octaves.max(1) {
        sum += amp * f(x * freq, z * freq, seed.wrapping_add(o * 101));
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

fn gradient_dot(ix: i32, iz: i32, dx: f32, dz: f32, seed: u32) -> f32 {
    let a = hash2(ix, iz, seed ^ 0x5bd1_e995) * TAU;
    a.cos() * dx + a.sin() * dz
}

/// Classic 2D gradient noise, roughly -1 to 1.
fn perlin(x: f32, z: f32, seed: u32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(fx), fade(fz));
    let (ix, iz) = (x0 as i32, z0 as i32);
    let n00 = gradient_dot(ix, iz, fx, fz, seed);
    let n10 = gradient_dot(ix + 1, iz, fx - 1.0, fz, seed);
    let n01 = gradient_dot(ix, iz + 1, fx, fz - 1.0, seed);
    let n11 = gradient_dot(ix + 1, iz + 1, fx - 1.0, fz - 1.0, seed);
    let top = n00 + (n10 - n00) * u;
    let bot = n01 + (n11 - n01) * u;
    ((top + (bot - top) * v) / 0.7071).clamp(-1.0, 1.0)
}

/// 2D simplex noise, roughly -1 to 1.
fn simplex(x: f32, z: f32, seed: u32) -> f32 {
    const F2: f32 = 0.366_025_4;
    const G2: f32 = 0.211_324_87;
    let s = (x + z) * F2;
    let (i, j) = ((x + s).floor(), (z + s).floor());
    let t = (i + j) * G2;
    let (x0, z0) = (x - (i - t), z - (j - t));
    let (i1, j1) = if x0 > z0 { (1.0, 0.0) } else { (0.0, 1.0) };
    let (x1, z1) = (x0 - i1 + G2, z0 - j1 + G2);
    let (x2, z2) = (x0 - 1.0 + 2.0 * G2, z0 - 1.0 + 2.0 * G2);
    let corner = |dx: f32, dz: f32, gi: f32, gj: f32| {
        let t = 0.5 - dx * dx - dz * dz;
        if t < 0.0 {
            0.0
        } else {
            let t2 = t * t;
            t2 * t2 * gradient_dot(gi as i32, gj as i32, dx, dz, seed)
        }
    };
    let n = corner(x0, z0, i, j) + corner(x1, z1, i + i1, j + j1) + corner(x2, z2, i + 1.0, j + 1.0);
    (n * 70.0).clamp(-1.0, 1.0)
}

/// One layer's noise value at a block column, 0 to 1.
pub fn noise01(layer: &NoiseLayer, x: f32, z: f32, seed: u32) -> f32 {
    let (fx, fz) = (x * layer.frequency, z * layer.frequency);
    match layer.kind {
        // exactly the terrain of versions 0.1 to 0.4
        NoiseType::Value => fractal(fx, fz, seed, layer.octaves, value_noise),
        NoiseType::Perlin => 0.5 + 0.5 * fractal(fx, fz, seed, layer.octaves, perlin),
        NoiseType::Simplex => 0.5 + 0.5 * fractal(fx, fz, seed, layer.octaves, simplex),
        NoiseType::Ridged => {
            let s = fractal(fx, fz, seed, layer.octaves, perlin);
            (1.0 - s.abs()).powf(layer.sharpness.max(0.1)).clamp(0.0, 1.0)
        }
    }
}

// ---------- terrain ----------

pub struct Terrain {
    seed: u32,
    layers: Vec<NoiseLayer>,
    surface: u16,
    subsurface: u16,
    deep: u16,
    subsurface_depth: i32,
}

impl Terrain {
    pub fn new(dim: &DimensionDef, registry: &Registry, seed: u32) -> Terrain {
        let find = |name: &str| -> u16 {
            match registry.resolve(name, &dim.namespace) {
                Some(id) if id != 0 => id,
                _ => {
                    log_warn!("dimension {}: block '{name}' not found, using a fallback", dim.id);
                    registry.first_solid()
                }
            }
        };
        Terrain {
            seed,
            layers: dim.terrain.noise.clone(),
            surface: find(&dim.terrain.surface),
            subsurface: find(&dim.terrain.subsurface),
            deep: find(&dim.terrain.deep),
            subsurface_depth: dim.terrain.subsurface_depth,
        }
    }

    /// Top solid block y of the terrain column.
    pub fn height_at(&self, x: i32, z: i32) -> i32 {
        let (mut sum, mut weights) = (0.0, 0.0);
        for (i, l) in self.layers.iter().enumerate() {
            // layer 0 uses the world seed unchanged, so single-layer worlds match older versions
            let seed = self.seed.wrapping_add(i as u32 * 7919);
            let n = noise01(l, x as f32, z as f32, seed);
            sum += (l.base_height + (n - 0.5) * 2.0 * l.amplitude) * l.weight;
            weights += l.weight;
        }
        ((sum / weights).round() as i32).clamp(1, CH as i32 - 2)
    }

    /// Build a chunk, then lay the player's edits for it on top.
    pub fn generate(&self, key: ChunkKey, edits: Option<&HashMap<u32, Cell>>, block_count: usize) -> Chunk {
        let mut blocks = vec![0u16; CW * CW * CH];
        let mut max_y = 0;
        for lz in 0..CW {
            for lx in 0..CW {
                let h = self.height_at(key.0 * CW as i32 + lx as i32, key.1 * CW as i32 + lz as i32);
                for y in 0..=h {
                    let id = if y == h {
                        self.surface
                    } else if y >= h - self.subsurface_depth {
                        self.subsurface
                    } else {
                        self.deep
                    };
                    blocks[Chunk::idx(lx, y as usize, lz)] = id;
                }
                max_y = max_y.max(h as usize);
            }
        }
        let mut states = HashMap::new();
        if let Some(edits) = edits {
            for (&idx, &cell) in edits {
                if (idx as usize) < blocks.len() && (cell.id as usize) < block_count {
                    blocks[idx as usize] = cell.id;
                    if cell.state == 0 {
                        states.remove(&idx);
                    } else {
                        states.insert(idx, cell.state);
                    }
                    if cell.id != 0 {
                        max_y = max_y.max(idx as usize / (CW * CW));
                    }
                }
            }
        }
        Chunk::from_parts(blocks, states, max_y)
    }
}
