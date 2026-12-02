//! `assets/config.toml` -> typed settings. Every field is optional.

use anyhow::{Context, Result};
use serde::{de, Deserialize, Deserializer};

use crate::assets::Assets;

/// A color written as `"#rrggbb"` in TOML.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub fn parse(s: &str) -> Option<Rgb> {
        let h = s.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Rgb([(v >> 16) as u8, (v >> 8) as u8, v as u8]))
    }
    pub fn linear(self) -> [f32; 3] {
        self.0.map(|c| srgb_to_linear(c as f32 / 255.0))
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgb::parse(&s).ok_or_else(|| de::Error::custom(format!("bad color '{s}', expected \"#rrggbb\"")))
    }
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb_u8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct WindowCfg {
    pub title: String,
    pub width: u32,
    pub height: u32,
}
impl Default for WindowCfg {
    fn default() -> Self {
        Self { title: "Phaneuron".into(), width: 1280, height: 720 }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct RenderCfg {
    /// View distance in chunks (16 blocks each).
    pub render_distance: i32,
    /// Every block/texture tile is resampled to this square size (pixels).
    pub tile_size: u32,
    /// UI size multiplier. 0 = automatic (follows the window height).
    pub ui_scale: f32,
    /// Vertical field of view in degrees.
    pub fov: f32,
}
impl Default for RenderCfg {
    fn default() -> Self {
        Self { render_distance: 12, tile_size: 32, ui_scale: 0.0, fov: 75.0 }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct InputCfg {
    pub mouse_sensitivity: f32,
}
impl Default for InputCfg {
    fn default() -> Self {
        Self { mouse_sensitivity: 0.0022 }
    }
}

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub window: WindowCfg,
    pub render: RenderCfg,
    pub input: InputCfg,
}

impl Config {
    /// Reads `config.toml`. Problems are logged and the defaults are used, never a crash.
    pub fn load(assets: &Assets) -> Result<Config> {
        let Some(path) = assets.resolve("config.toml") else { return Ok(Config::default()) };
        let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let shown = path.display().to_string();
        let table: toml::Table = match toml::from_str(&text) {
            Ok(t) => t,
            Err(e) => {
                log_error!("{shown}: {e}\nusing the built-in defaults instead");
                return Ok(Config::default());
            }
        };
        for (moved, to) in [("world", "world.toml"), ("sky", "world.toml (inside a dimension)"), ("player", "characters/default.toml")] {
            if table.contains_key(moved) {
                let line = crate::schema::line_of_key(&text, moved).map(|n| format!(" (line {n})")).unwrap_or_default();
                log_warn!("{shown}: [{moved}]{line} has moved to {to} and is ignored here");
            }
        }
        for (section, fields) in crate::schema::CONFIG_SECTIONS {
            if let Some(toml::Value::Table(t)) = table.get(*section) {
                crate::schema::check_keys(&format!("{shown} [{section}]"), &text, t, fields);
            }
        }
        let names: Vec<&str> = crate::schema::CONFIG_SECTIONS.iter().map(|(n, _)| *n).chain(["world", "sky", "player"]).collect();
        crate::schema::check_names(&shown, &text, &table, &names);
        match toml::from_str(&text) {
            Ok(c) => Ok(c),
            Err(e) => {
                log_error!("{shown}: {e}\nusing the built-in defaults instead");
                Ok(Config::default())
            }
        }
    }
}
