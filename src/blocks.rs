//! Block definitions (`blocks/<name>.toml`) and the texture atlas.
//!
//! A block's full id is `<namespace>:<name>`. Resolution rule for every face, first hit wins:
//!   1. textures/blocks/<name>_<top|side|bottom>.png
//!   2. the `texture = "..."` path from the block's TOML
//!   3. textures/blocks/<name>.png
//!   4. a flat color: color_<face>, else color, else the glTF material color, else gray

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{bail, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::Deserialize;

use crate::assets::{Assets, BASE_NAMESPACE};
use crate::config::Rgb;
use crate::entity_def::EntityDefs;
use crate::model::{self, ModelMesh};
use crate::rules::{self, Trigger, TriggerRules};
use crate::schema::{self, BLOCK_FIELDS};

const GRAY: [u8; 3] = [180, 180, 180];
const ATLAS_COLUMNS: u32 = 16;

// ---------------------------------------------------------------------------
// block state
// ---------------------------------------------------------------------------

#[derive(Deserialize, Debug)]
#[serde(untagged)]
enum StateValues {
    Count(u32),
    Names(Vec<String>),
}

#[derive(Deserialize, Debug)]
struct StateSpec {
    values: StateValues,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateField {
    pub name: String,
    pub values: Vec<String>,
    shift: u32,
    bits: u32,
}

/// The named values a block can carry, packed into one `u16`. Value 0 of every field is the
/// default, so an untouched block has state 0 and costs nothing to store.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockStates {
    pub fields: Vec<StateField>,
}

const FACINGS: [&str; 4] = ["north", "east", "south", "west"];

impl BlockStates {
    fn parse(specs: &BTreeMap<String, StateSpec>) -> Result<BlockStates, String> {
        let mut fields = Vec::new();
        let mut shift = 0;
        for (name, spec) in specs {
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
                return Err(format!("state field '{name}' may only contain a-z, 0-9 and _"));
            }
            let values: Vec<String> = match &spec.values {
                StateValues::Count(n) => (0..*n).map(|i| i.to_string()).collect(),
                StateValues::Names(v) => v.clone(),
            };
            if !(2..=256).contains(&values.len()) {
                return Err(format!("state field '{name}' needs between 2 and 256 values"));
            }
            for (i, v) in values.iter().enumerate() {
                if v.is_empty() || values[..i].contains(v) {
                    return Err(format!("state field '{name}' has an empty or repeated value"));
                }
            }
            if name == "facing" {
                let mut sorted = values.clone();
                sorted.sort();
                let mut expect: Vec<String> = FACINGS.iter().map(|s| s.to_string()).collect();
                expect.sort();
                if sorted != expect {
                    return Err("state field 'facing' must have exactly the values north, east, south and west".into());
                }
            }
            let bits = 32 - (values.len() as u32 - 1).leading_zeros();
            fields.push(StateField { name: name.clone(), values, shift, bits });
            shift += bits;
        }
        if shift > 16 {
            return Err(format!("the state fields need {shift} bits together; the limit is 16"));
        }
        Ok(BlockStates { fields })
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    fn field(&self, name: &str) -> Option<&StateField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Index of the field's current value (0 = default).
    pub fn get(&self, state: u16, field: &str) -> Option<u16> {
        let f = self.field(field)?;
        Some(((state >> f.shift) & ((1 << f.bits) - 1)).min(f.values.len() as u16 - 1))
    }

    pub fn set(&self, state: u16, field: &str, value: u16) -> u16 {
        let Some(f) = self.field(field) else { return state };
        let mask = ((1u16 << f.bits) - 1) << f.shift;
        (state & !mask) | ((value.min(f.values.len() as u16 - 1)) << f.shift)
    }

    pub fn value_name(&self, state: u16, field: &str) -> Option<&str> {
        let f = self.field(field)?;
        f.values.get(self.get(state, field)? as usize).map(String::as_str)
    }

    pub fn index_of(&self, field: &str, value: &str) -> Option<u16> {
        self.field(field)?.values.iter().position(|v| v == value).map(|i| i as u16)
    }

    /// e.g. `facing=east growth=3`
    pub fn describe(&self, state: u16) -> String {
        self.fields
            .iter()
            .filter_map(|f| self.value_name(state, &f.name).map(|v| format!("{}={}", f.name, v)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// 0 = north, 1 = east, 2 = south, 3 = west (0 if the block has no `facing`).
    pub fn quarter_turns(&self, state: u16) -> u8 {
        match self.value_name(state, "facing") {
            Some(name) => FACINGS.iter().position(|f| *f == name).unwrap_or(0) as u8,
            None => 0,
        }
    }
}

// ---------------------------------------------------------------------------
// definitions
// ---------------------------------------------------------------------------

#[derive(Deserialize, Debug)]
#[serde(default)]
pub struct BlockDef {
    pub name: Option<String>,
    pub color: Option<Rgb>,
    pub color_top: Option<Rgb>,
    pub color_side: Option<Rgb>,
    pub color_bottom: Option<Rgb>,
    /// Blocks movement.
    pub solid: bool,
    /// Hides faces of neighbouring blocks. Models are never treated as opaque.
    pub opaque: bool,
    pub texture: Option<String>,
    pub model: Option<String>,
    pub tags: Vec<String>,
    pub fall: bool,
    pub hardness: f32,
    state: BTreeMap<String, StateSpec>,
}
impl Default for BlockDef {
    fn default() -> Self {
        Self {
            name: None,
            color: None,
            color_top: None,
            color_side: None,
            color_bottom: None,
            solid: true,
            opaque: true,
            texture: None,
            model: None,
            tags: Vec::new(),
            fall: false,
            hardness: 0.0,
            state: BTreeMap::new(),
        }
    }
}

#[derive(Clone)]
pub struct BlockInfo {
    /// Full id, e.g. `phaneuron:grass`. This is the key used in save files.
    pub id: String,
    /// Display name.
    pub name: String,
    pub solid: bool,
    /// True when this block hides neighbouring faces (opaque full cube).
    pub occluding: bool,
    /// Atlas tile index for [top, side, bottom].
    pub tiles: [u32; 3],
    pub model: Option<ModelMesh>,
    pub states: BlockStates,
    /// Sorted tags, e.g. `grass_like`; rules refer to them as `#grass_like`.
    pub tags: Vec<String>,
    /// Falls as an assembly when nothing solid is below (see `assembly.rs`).
    pub fall: bool,
    /// Seconds to break it by hand; 0 = at once, -1 = cannot be broken (except in debug mode).
    pub hardness: f32,
    /// The block's rules, one list per trigger (see `rules.rs`).
    pub rules: TriggerRules,
    /// A stand-in for a block whose mod is not installed. It is kept in saves untouched.
    pub missing: bool,
}

/// Colors of the player model parts (head, body, arm, leg, eye) when no PNG is supplied.
const PLAYER_PARTS: [(&str, [u8; 3]); 5] = [
    ("head", [232, 184, 148]),
    ("body", [58, 123, 213]),
    ("arm", [232, 184, 148]),
    ("leg", [59, 63, 140]),
    ("eye", [32, 32, 40]),
];

#[derive(Clone)]
pub struct Registry {
    /// Index 0 is always air. Stand-ins for missing blocks come after the real ones.
    pub blocks: Vec<BlockInfo>,
    by_name: HashMap<String, u16>,
    /// Atlas tiles for the player model: head, body, arm, leg, eye.
    pub player_tiles: [u32; 5],
    /// Number of real blocks including air (blocks from here on are stand-ins).
    pub real_count: usize,
    /// The entity types (`entities/*.toml`).
    pub entities: EntityDefs,
}

impl Registry {
    /// Look up a full id (`phaneuron:grass`). `air` is always 0.
    pub fn id_of(&self, full: &str) -> Option<u16> {
        if full == "air" {
            return Some(0);
        }
        self.by_name.get(full).copied()
    }

    /// Look up a name written in a file of namespace `ns`: `a:b` is exact, a bare `b` means
    /// `ns:b` first and then the base game (which also makes old saves without prefixes work).
    pub fn resolve(&self, name: &str, ns: &str) -> Option<u16> {
        if name.contains(':') || name == "air" {
            return self.id_of(name);
        }
        self.id_of(&format!("{ns}:{name}")).or_else(|| self.id_of(&format!("{BASE_NAMESPACE}:{name}")))
    }

    pub fn first_solid(&self) -> u16 {
        self.blocks.iter().position(|b| b.solid && !b.missing).unwrap_or(0) as u16
    }

    /// Number of blocks a player can choose from (not counting air or stand-ins).
    pub fn selectable(&self) -> usize {
        self.real_count - 1
    }

    /// A copy with a magenta stand-in block for every name that is not installed, so a save
    /// that uses a block from a missing mod keeps it instead of turning it into air.
    /// Like `with_missing`, for entity types.
    pub fn with_missing_entities(&self, names: &[String]) -> Registry {
        let mut r = self.clone();
        r.entities = self.entities.with_missing(names);
        r
    }

    pub fn with_missing(&self, names: &[String]) -> Registry {
        let mut r = self.clone();
        for n in names {
            let full = if n.contains(':') { n.clone() } else { format!("{BASE_NAMESPACE}:{n}") };
            if r.id_of(&full).is_some() {
                continue;
            }
            r.by_name.insert(full.clone(), r.blocks.len() as u16);
            r.blocks.push(BlockInfo {
                id: full.clone(),
                name: format!("Missing: {full}"),
                solid: true,
                occluding: true,
                tiles: [0; 3],
                model: None,
                states: BlockStates::default(),
                tags: Vec::new(),
                fall: false,
                hardness: 0.0,
                rules: TriggerRules::default(),
                missing: true,
            });
        }
        r
    }
}

#[derive(Clone)]
pub struct Atlas {
    pub image: RgbaImage,
    pub tile_size: u32,
    pub cols: u32,
}

/// Just the numbers needed to find a tile (cheap to copy to worker threads).
#[derive(Clone, Copy, Debug)]
pub struct AtlasInfo {
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
    pub cols: u32,
}

impl AtlasInfo {
    /// (uv_min, uv_max) of a tile, inset a hair so nearest sampling never bleeds.
    pub fn tile_uv(&self, idx: u32) -> ([f32; 2], [f32; 2]) {
        let (col, row) = (idx % self.cols, idx / self.cols);
        let (w, h) = (self.width as f32, self.height as f32);
        let ts = self.tile_size as f32;
        let e = 0.02;
        (
            [(col as f32 * ts + e) / w, (row as f32 * ts + e) / h],
            [((col + 1) as f32 * ts - e) / w, ((row + 1) as f32 * ts - e) / h],
        )
    }
}

impl Atlas {
    pub fn info(&self) -> AtlasInfo {
        AtlasInfo { width: self.image.width(), height: self.image.height(), tile_size: self.tile_size, cols: self.cols }
    }
}

struct TileSet {
    size: u32,
    tiles: Vec<RgbaImage>,
    keys: HashMap<String, u32>,
}

impl TileSet {
    fn push(&mut self, key: String, img: RgbaImage) -> u32 {
        let i = self.tiles.len() as u32;
        self.tiles.push(img);
        self.keys.insert(key, i);
        i
    }
    fn solid(&mut self, c: [u8; 3]) -> u32 {
        let key = format!("solid:{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        if let Some(&i) = self.keys.get(&key) {
            return i;
        }
        let img = RgbaImage::from_pixel(self.size, self.size, Rgba([c[0], c[1], c[2], 255]));
        self.push(key, img)
    }
    fn png(&mut self, path: &Path) -> Option<u32> {
        let key = format!("png:{}", path.display());
        if let Some(&i) = self.keys.get(&key) {
            return Some(i);
        }
        let img = match image::open(path) {
            Ok(i) => i.to_rgba8(),
            Err(e) => {
                log_warn!("cannot read {}: {e}", path.display());
                return None;
            }
        };
        let img = if img.dimensions() == (self.size, self.size) {
            img
        } else {
            imageops::resize(&img, self.size, self.size, imageops::FilterType::Nearest)
        };
        Some(self.push(key, img))
    }
}

pub fn load(assets: &Assets, tile_size: u32) -> Result<(Registry, Atlas)> {
    let mut ts = TileSet { size: tile_size, tiles: Vec::new(), keys: HashMap::new() };
    let missing = ts.solid([255, 0, 255]); // tile 0: "missing" magenta, also used for air

    let mut blocks = vec![BlockInfo {
        id: "air".into(),
        name: "Air".into(),
        solid: false,
        occluding: false,
        tiles: [missing; 3],
        model: None,
        states: BlockStates::default(),
        tags: Vec::new(),
        fall: false,
        hardness: 0.0,
        rules: TriggerRules::default(),
        missing: false,
    }];
    let mut by_name = HashMap::new();
    let mut pending: Vec<(usize, String, String, String, Vec<(Trigger, toml::Value)>)> = Vec::new();

    for def in assets.list_defs("blocks", "toml") {
        let id = def.id();
        let shown = def.path.display().to_string();
        let ns = def.namespace.as_str();
        let text = match std::fs::read_to_string(&def.path) {
            Ok(t) => t,
            Err(e) => {
                log_error!("{shown}: {e}. The block {id} is skipped.");
                continue;
            }
        };
        let parsed: BlockDef = match toml::from_str(&text) {
            Ok(d) => d,
            Err(e) => {
                log_error!("{shown}: {e}\nThe block {id} is skipped.");
                continue;
            }
        };
        let mut raw_rules: Vec<(Trigger, toml::Value)> = Vec::new();
        if let Ok(mut table) = toml::from_str::<toml::Table>(&text) {
            for t in rules::planned_block_triggers() {
                if table.remove(t).is_some() {
                    let why = crate::functions::find(t).map(|f| crate::functions::not_built(f, crate::functions::Target::Block)).unwrap_or_default();
                    log_warn!("{shown}: {why}; it is ignored.");
                }
            }
            for trigger in rules::TRIGGERS {
                if let Some(v) = table.get(trigger.name()) {
                    raw_rules.push((trigger, v.clone()));
                }
            }
            schema::check_keys(&shown, &text, &table, BLOCK_FIELDS);
        }
        let mut tags: Vec<String> = Vec::new();
        for t in &parsed.tags {
            match rules::valid_tag(t) {
                Ok(()) if !tags.contains(t) => tags.push(t.clone()),
                Ok(()) => {}
                Err(e) => log_warn!("{shown}: {e}. The tag is ignored."),
            }
        }
        tags.sort();
        let hardness = if parsed.hardness.is_finite() && parsed.hardness >= -1.0 { parsed.hardness } else {
            log_warn!("{shown}: hardness must be -1 (unbreakable), 0 (instant) or a number of seconds; got {}. Using 0.", parsed.hardness);
            0.0
        };
        let states = match BlockStates::parse(&parsed.state) {
            Ok(s) => s,
            Err(e) => {
                log_error!("{shown}: {e}. The block {id} is skipped.");
                continue;
            }
        };

        let model = match &parsed.model {
            Some(rel) => match assets.resolve_ref(ns, rel) {
                Some(p) => match model::load(&p) {
                    Ok(m) => Some(m),
                    Err(e) => {
                        log_warn!("{shown}: model '{rel}': {e:#}");
                        None
                    }
                },
                None => {
                    log_warn!("{shown}: model '{rel}' not found");
                    None
                }
            },
            None => None,
        };

        let base = parsed.color.map(|c| c.0).or_else(|| model.as_ref().and_then(|m| m.base_color)).unwrap_or(GRAY);
        let face_colors = [parsed.color_top, parsed.color_side, parsed.color_bottom];

        let mut tiles = [missing; 3];
        for (i, face) in ["top", "side", "bottom"].iter().enumerate() {
            let mut found = None;
            let own = [
                assets.resolve_in(ns, &format!("textures/blocks/{}_{face}.png", def.name)),
                parsed.texture.as_deref().and_then(|t| assets.resolve_ref(ns, t)),
                assets.resolve_in(ns, &format!("textures/blocks/{}.png", def.name)),
            ];
            for path in own.into_iter().flatten() {
                if let Some(t) = ts.png(&path) {
                    found = Some(t);
                    break;
                }
            }
            tiles[i] = match found {
                Some(t) => t,
                None => ts.solid(face_colors[i].map(|c| c.0).unwrap_or(base)),
            };
        }

        by_name.insert(id.clone(), blocks.len() as u16);
        blocks.push(BlockInfo {
            id,
            name: parsed.name.unwrap_or_else(|| def.name.clone()),
            solid: parsed.solid,
            occluding: parsed.opaque && model.is_none(),
            tiles,
            model,
            states,
            tags,
            fall: parsed.fall,
            hardness,
            rules: TriggerRules::default(),
            missing: false,
        });
        pending.push((blocks.len() - 1, ns.to_string(), shown, text, raw_rules));
    }

    if blocks.len() == 1 {
        bail!("no block definitions found in assets/blocks/*.toml");
    }

    // Player model parts: textures/player/<part>.png (a global file), else a flat color.
    let mut player_tiles = [missing; 5];
    for (i, (part, color)) in PLAYER_PARTS.iter().enumerate() {
        let png = assets.resolve(&format!("textures/player/{part}.png")).and_then(|p| ts.png(&p));
        player_tiles[i] = png.unwrap_or_else(|| ts.solid(*color));
    }

    // Entities are drawn as boxes of their color until models exist: one tile each.
    let mut entities = crate::entity_def::load(assets);
    entities.missing_tile = missing;
    for d in &mut entities.defs {
        d.tile = ts.solid(d.color);
    }

    // Pack tiles into one atlas image.
    let n = ts.tiles.len() as u32;
    let cols = ATLAS_COLUMNS.min(n);
    let rows = n.div_ceil(cols);
    let mut image = RgbaImage::new(cols * tile_size, rows * tile_size);
    for (i, tile) in ts.tiles.iter().enumerate() {
        let (cx, cy) = (i as u32 % cols, i as u32 / cols);
        imageops::replace(&mut image, tile, (cx * tile_size) as i64, (cy * tile_size) as i64);
    }

    let real_count = blocks.len();
    let mut registry = Registry { blocks, by_name, player_tiles, real_count, entities };

    // Rules name other blocks and tags, so they are compiled once every block is known.
    for (idx, ns, shown, text, raw) in pending {
        for (trigger, value) in raw {
            let compiled = rules::compile(trigger, &shown, &text, &ns, &registry, &registry.blocks[idx].states, &value);
            registry.blocks[idx].rules.set(trigger, compiled);
        }
    }
    Ok((registry, Atlas { image, tile_size, cols }))
}
