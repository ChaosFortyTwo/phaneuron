//! Entity definitions: `entities/<name>.toml`.
//!
//! ```toml
//! name = "Training Dummy"
//! tags = ["dummy"]          # `playable` makes it a character the player can switch to (later)
//! hitbox = [0.6, 1.9]       # width and height in world units
//! color = "#c9a66b"         # drawn as a box of this color until models exist
//! no_ai = false             # true: it does not move, attack or think (there is no AI yet)
//! [stats]
//! base_hp = 50
//! ```
//!
//! Like blocks, a definition is found as `<namespace>:<file name>` (`phaneuron:dummy`). The
//! word `custom` is reserved and cannot be used as a name (see `problems.rs`).

use std::collections::HashMap;

use serde::Deserialize;

use crate::assets::{Assets, BASE_NAMESPACE};
use crate::config::Rgb;
use crate::problems::RESERVED_ENTITY_NAMES;
use crate::schema::{self, Field};
use crate::stats::Stats;

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
struct EntityFile {
    name: String,
    tags: Vec<String>,
    hitbox: [f32; 2],
    color: Option<Rgb>,
    no_ai: bool,
    stats: Stats,
}

impl Default for EntityFile {
    fn default() -> Self {
        EntityFile { name: String::new(), tags: Vec::new(), hitbox: [0.6, 1.8], color: None, no_ai: false, stats: Stats::default() }
    }
}

#[derive(Clone, Debug)]
pub struct EntityDef {
    /// The full id, e.g. `phaneuron:dummy`.
    pub id: String,
    pub name: String,
    /// Sorted, valid tags.
    pub tags: Vec<String>,
    /// Width and height in world units.
    pub hitbox: [f32; 2],
    pub color: [u8; 3],
    /// Atlas tile of the color (set when the atlas is built).
    pub tile: u32,
    pub no_ai: bool,
    pub stats: Stats,
    /// A stand-in for an entity type that is not installed (a missing mod).
    pub missing: bool,
}

#[derive(Clone, Default)]
pub struct EntityDefs {
    pub defs: Vec<EntityDef>,
    by_name: HashMap<String, u16>,
    pub missing_tile: u32,
}

const fn f(name: &'static str, ty: &'static str, default: &'static str, doc: &'static str) -> Field {
    Field { name, ty, default, doc }
}

pub const ENTITY_FIELDS: &[Field] = &[
    f("name", "text", "file name", "Shown in messages."),
    f("tags", "list of text", "[]", "Groups the entity belongs to, e.g. `[\"hostile\"]`; commands and rules write them as `#hostile`. `playable` marks a character the player can control."),
    f("hitbox", "[width, height]", "[0.6, 1.8]", "Size in world units (a block is 0.5). Up to 4 wide and 8 tall."),
    f("color", "\"#rrggbb\"", "gray", "The box it is drawn as until models exist."),
    f("no_ai", "yes/no", "false", "It does not move, attack or think. Can be set for a single entity with `/exe <id> no_ai=yes`."),
    f("stats", "table", "see characters", "Health and damage numbers, the same table as for characters."),
];

impl EntityDef {
    fn problem(&self) -> Option<String> {
        let [w, h] = self.hitbox;
        if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 || w > 4.0 || h > 8.0 {
            return Some("hitbox must be [width, height] with 0 < width <= 4 and 0 < height <= 8".into());
        }
        self.stats.problem().map(String::from)
    }
}

impl EntityDefs {
    pub fn id_of(&self, full: &str) -> Option<u16> {
        self.by_name.get(full).copied()
    }

    /// `a:b` is exact; a bare `b` means `ns:b` first and then the base game.
    pub fn resolve(&self, name: &str, ns: &str) -> Option<u16> {
        if name.contains(':') {
            return self.id_of(name);
        }
        self.id_of(&format!("{ns}:{name}")).or_else(|| self.id_of(&format!("{BASE_NAMESPACE}:{name}")))
    }

    pub fn get(&self, i: u16) -> Option<&EntityDef> {
        self.defs.get(i as usize)
    }

    /// A copy with a magenta stand-in for every entity type that is not installed, so a save keeps
    /// the entities of a missing mod and writes them back unchanged.
    pub fn with_missing(&self, names: &[String]) -> EntityDefs {
        let mut r = self.clone();
        for n in names {
            let full = if n.contains(':') { n.clone() } else { format!("{BASE_NAMESPACE}:{n}") };
            if r.id_of(&full).is_some() {
                continue;
            }
            r.by_name.insert(full.clone(), r.defs.len() as u16);
            r.defs.push(EntityDef {
                id: full.clone(),
                name: format!("Missing: {full}"),
                tags: Vec::new(),
                hitbox: [0.6, 1.8],
                color: [255, 0, 255],
                tile: r.missing_tile,
                no_ai: true,
                stats: Stats::default(),
                missing: true,
            });
        }
        r
    }
}

/// Read every `entities/*.toml` of the base game and the mods. A broken file is reported and
/// skipped.
pub fn load(assets: &Assets) -> EntityDefs {
    let mut out = EntityDefs::default();
    for def in assets.list_defs("entities", "toml") {
        let shown = def.path.display().to_string();
        if RESERVED_ENTITY_NAMES.iter().any(|r| def.name.eq_ignore_ascii_case(r)) {
            log_error!("{shown}: an entity cannot be called '{}' (reserved). The entity is skipped.", def.name);
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&def.path) else { continue };
        let file: EntityFile = match toml::from_str(&src) {
            Ok(f) => f,
            Err(e) => {
                log_error!("{shown}: {e}");
                continue;
            }
        };
        if let Ok(t) = toml::from_str::<toml::Table>(&src) {
            schema::check_keys(&shown, &src, &t, ENTITY_FIELDS);
            if let Some(st) = t.get("stats").and_then(|v| v.as_table()) {
                schema::check_names(&shown, &src, st, crate::stats::STATS_KEYS);
                if let Some(r) = st.get("resist").and_then(|v| v.as_table()) {
                    schema::check_names(&shown, &src, r, crate::stats::RESIST_KEYS);
                }
            }
        }
        let mut tags: Vec<String> = Vec::new();
        for t in &file.tags {
            match crate::rules::valid_tag(t) {
                Ok(()) if !tags.contains(t) => tags.push(t.clone()),
                Ok(()) => {}
                Err(e) => log_warn!("{shown}: {e}. The tag is ignored."),
            }
        }
        tags.sort();
        let entity = EntityDef {
            id: def.id(),
            name: if file.name.is_empty() { def.name.clone() } else { file.name },
            tags,
            hitbox: file.hitbox,
            color: file.color.map_or([140, 140, 150], |c| c.0),
            tile: 0,
            no_ai: file.no_ai,
            stats: file.stats,
            missing: false,
        };
        if let Some(p) = entity.problem() {
            log_error!("{shown}: {p}. The entity is skipped.");
            continue;
        }
        out.by_name.insert(entity.id.clone(), out.defs.len() as u16);
        out.defs.push(entity);
    }
    out
}
