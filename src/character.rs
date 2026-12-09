//! Character definitions (`characters/<name>.toml`): stats, hitbox and camera height.
//! For now the first character is the one you play; the roster comes later.

use serde::Deserialize;

use crate::assets::Assets;
use crate::stats::Stats;
use crate::schema::{self, CHARACTER_FIELDS};

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct CharacterDef {
    #[serde(skip)]
    pub id: String,
    pub name: String,
    pub walk_speed: f32,
    pub sprint_multiplier: f32,
    pub sneak_multiplier: f32,
    pub fly_speed: f32,
    pub jump_height: f32,
    pub eye_height: f32,
    pub reach: f32,
    /// Standing hitbox: [width, height] in world units.
    pub hitbox: [f32; 2],
    pub sneak_height: f32,
    /// Health and the numbers a damage formula needs (see `stats.rs`).
    pub stats: Stats,
}

impl Default for CharacterDef {
    fn default() -> Self {
        CharacterDef {
            id: "phaneuron:default".into(),
            name: "Default".into(),
            walk_speed: 4.5,
            sprint_multiplier: 1.7,
            sneak_multiplier: 0.35,
            fly_speed: 10.0,
            jump_height: 1.25,
            eye_height: 1.8,
            reach: 5.0,
            hitbox: [0.6, 2.0],
            sneak_height: 1.0,
            stats: Stats::default(),
        }
    }
}

impl CharacterDef {
    fn problem(&self) -> Option<&'static str> {
        let positive = [self.walk_speed, self.sprint_multiplier, self.sneak_multiplier, self.fly_speed, self.jump_height, self.eye_height, self.reach, self.hitbox[0], self.hitbox[1], self.sneak_height];
        if positive.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Some("every number must be above 0");
        }
        if let Some(p) = self.stats.problem() {
            return Some(p);
        }
        if self.hitbox[0] > 4.0 || self.hitbox[1] > 8.0 {
            return Some("hitbox is unreasonably large (max 4 wide, 8 tall)");
        }
        if self.sneak_height > self.hitbox[1] {
            return Some("sneak_height cannot be taller than the hitbox");
        }
        if self.eye_height > self.hitbox[1] {
            return Some("eye_height cannot be above the top of the hitbox");
        }
        None
    }
}

/// Every character of every root. Never empty: falls back to the built-in default.
pub fn load_all(assets: &Assets) -> Vec<CharacterDef> {
    let mut out = Vec::new();
    for def in assets.list_defs("characters", "toml") {
        let shown = def.path.display().to_string();
        let Ok(src) = std::fs::read_to_string(&def.path) else { continue };
        let parsed: Result<CharacterDef, _> = toml::from_str(&src);
        let mut c = match parsed {
            Ok(c) => c,
            Err(e) => {
                log_error!("{shown}: {e}");
                continue;
            }
        };
        if let Ok(t) = toml::from_str::<toml::Table>(&src) {
            schema::check_keys(&shown, &src, &t, CHARACTER_FIELDS);
            if let Some(st) = t.get("stats").and_then(|v| v.as_table()) {
                schema::check_names(&shown, &src, st, crate::stats::STATS_KEYS);
                if let Some(r) = st.get("resist").and_then(|v| v.as_table()) {
                    schema::check_names(&shown, &src, r, crate::stats::RESIST_KEYS);
                }
            }
        }
        if let Some(p) = c.problem() {
            log_error!("{shown}: {p}. The character is skipped.");
            continue;
        }
        c.id = def.id();
        if c.name == "Default" && def.name != "default" {
            c.name = def.name.clone();
        }
        out.push(c);
    }
    if out.is_empty() {
        log_warn!("no character found; using the built-in default");
        out.push(CharacterDef::default());
    }
    out
}
