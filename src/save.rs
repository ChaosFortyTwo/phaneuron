//! Worlds on disk.
//!
//!   saves/<folder>/world.toml                         name, seed, time, player (human readable)
//!   saves/<folder>/dimensions/<dimension>/edits.bin   every changed block and its state
//!   saves/<folder>/dimensions/<dimension>/blockdata.bin   bytes attached to single blocks
//!
//! Terrain itself is never stored: it is regenerated from the seed, so a world with a few
//! edits is a few kilobytes. Block ids are stored as full names (`phaneuron:grass`), so adding
//! or removing mods never scrambles an old world. A block whose mod is missing is kept as a
//! stand-in and written back unchanged, so it returns when the mod does.
//!
//! Older saves (0.2 to 0.4: `edits.bin` next to `world.toml`, ids without a prefix) still load
//! and are upgraded the first time they are saved.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::assembly::Assembly;
use crate::entity::Entity;
use crate::assets::BASE_NAMESPACE;
use crate::blocks::Registry;
use crate::world::{BlockData, Cell, Edits};

const EDITS_MAGIC: &[u8; 4] = b"PHED";
const EDITS_VERSION: u8 = 2;
const ENTITIES_MAGIC: &[u8; 4] = b"PHEN";
const ENTITIES_VERSION: u8 = 1;
const DATA_MAGIC: &[u8; 4] = b"PHBD";
const DATA_VERSION: u8 = 1;
const MAX_DATA_LEN: usize = 1 << 20;

/// f32 -> f64 without the noise (0.616 stays 0.616 instead of 0.6159999966621399).
fn ser_f32<S: serde::Serializer>(v: &f32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f64(format!("{v}").parse().unwrap_or(*v as f64))
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct PlayerSave {
    #[serde(serialize_with = "ser_f32")]
    pub x: f32,
    #[serde(serialize_with = "ser_f32")]
    pub y: f32,
    #[serde(serialize_with = "ser_f32")]
    pub z: f32,
    #[serde(serialize_with = "ser_f32")]
    pub yaw: f32,
    #[serde(serialize_with = "ser_f32")]
    pub pitch: f32,
    /// Current health; a world from before health existed has none and starts at full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct WorldFile {
    name: String,
    seed: u32,
    created: u64,
    last_played: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_block: Option<String>,
    /// Game ticks since the world was created (20 per second).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time_ticks: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    player: Option<PlayerSave>,
    /// Chosen when the world was created: the console and debug mode exist in this world.
    /// A missing value (a world from before this option) means off.
    #[serde(default)]
    debug: bool,
}

#[derive(Clone, Debug)]
pub struct WorldMeta {
    pub folder: PathBuf,
    pub name: String,
    pub seed: u32,
    pub last_played: u64,
    /// The console (F2) and `/switch` are available. Every world starts in normal mode anyway.
    pub debug_enabled: bool,
}

pub struct Saved {
    pub player: Option<PlayerSave>,
    pub selected_block: Option<String>,
    pub time_ticks: u64,
    pub edits: Edits,
    pub blockdata: BlockData,
    /// Moving blocks that were in the air when the world was saved.
    pub entities: EntityFile,
    /// The block registry to play with: the installed one plus stand-ins for missing blocks.
    pub registry: Arc<Registry>,
}

pub struct SaveData {
    pub player: PlayerSave,
    pub selected_block: String,
    pub time_ticks: u64,
}

/// What to write for one dimension.
pub struct Persist<'a> {
    /// Folder name inside `dimensions/`, e.g. `phaneuron_base`.
    pub dimension: &'a str,
    pub edits: &'a Edits,
    pub blockdata: &'a BlockData,
    pub entities: EntitySave<'a>,
    pub registry: &'a Registry,
    pub write_edits: bool,
    pub write_data: bool,
    pub write_entities: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `<game folder>/saves`, created if missing.
pub fn saves_dir(base: &Path) -> PathBuf {
    let dir = base.join("saves");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Seed field text -> seed. Empty = random, digits = that number, anything else = hashed text.
pub fn seed_from_text(text: &str) -> u32 {
    let t = text.trim();
    if t.is_empty() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
        return fnv(&nanos.to_le_bytes());
    }
    if let Ok(n) = t.parse::<i64>() {
        return n as u32;
    }
    fnv(t.as_bytes())
}

fn fnv(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn folder_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        "World".into()
    } else {
        s
    }
}

#[cfg(test)]
pub fn create_world(saves: &Path, name: &str, seed: u32) -> Result<WorldMeta> {
    create_world_with(saves, name, seed, false)
}

pub fn create_world_with(saves: &Path, name: &str, seed: u32, debug_enabled: bool) -> Result<WorldMeta> {
    let name = if name.trim().is_empty() { "New World" } else { name.trim() };
    let base = folder_name(name);
    let mut folder = saves.join(&base);
    let mut n = 2;
    while folder.exists() {
        folder = saves.join(format!("{base} ({n})"));
        n += 1;
    }
    fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let file = WorldFile {
        name: name.to_string(),
        seed,
        created: now(),
        last_played: now(),
        selected_block: None,
        time_ticks: None,
        player: None,
        debug: debug_enabled,
    };
    write_world_file(&folder, &file)?;
    Ok(WorldMeta { folder, name: name.to_string(), seed, last_played: file.last_played, debug_enabled })
}

fn write_world_file(folder: &Path, file: &WorldFile) -> Result<()> {
    let text = toml::to_string_pretty(file)?;
    atomic_write(&folder.join("world.toml"), text.as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

fn read_world_file(folder: &Path) -> Result<WorldFile> {
    let p = folder.join("world.toml");
    let text = fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?;
    toml::from_str(&text).with_context(|| format!("while parsing {}", p.display()))
}

/// All worlds in `saves/`, most recently played first.
pub fn list_worlds(saves: &Path) -> Vec<WorldMeta> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(saves) else { return out };
    for entry in rd.flatten() {
        let folder = entry.path();
        if !folder.is_dir() {
            continue;
        }
        match read_world_file(&folder) {
            Ok(f) => out.push(WorldMeta { folder, name: f.name, seed: f.seed, last_played: f.last_played, debug_enabled: f.debug }),
            Err(e) => log_warn!("skipping {}: {e:#}", folder.display()),
        }
    }
    out.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.name.cmp(&b.name)));
    out
}

fn dimension_dir(meta: &WorldMeta, dimension: &str) -> PathBuf {
    meta.folder.join("dimensions").join(dimension)
}

/// The file with the rules added to single blocks with `/exe`.
pub fn custom_path(meta: &WorldMeta, dimension: &str) -> PathBuf {
    dimension_dir(meta, dimension).join("rules.toml")
}

/// Read `rules.toml` (no file means no rules). A damaged file is reported and treated as empty:
/// the world still loads, and the next save writes a fresh file.
pub fn read_custom(meta: &WorldMeta, dimension: &str) -> Vec<crate::exe::SavedBlock> {
    let path = custom_path(meta, dimension);
    let Ok(text) = fs::read_to_string(&path) else { return Vec::new() };
    match toml::from_str::<crate::exe::RulesFile>(&text) {
        Ok(f) => f.block,
        Err(e) => {
            log_error!("{}: {e}. The rules added with /exe in this world are ignored.", path.display());
            Vec::new()
        }
    }
}

pub fn write_custom(meta: &WorldMeta, dimension: &str, blocks: Vec<crate::exe::SavedBlock>) -> Result<()> {
    let path = custom_path(meta, dimension);
    if blocks.is_empty() {
        if path.exists() {
            fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
        }
        return Ok(());
    }
    let text = toml::to_string(&crate::exe::RulesFile { block: blocks })?;
    atomic_write(&path, text.as_bytes())
}

/// Load one dimension of a world.
pub fn load_world(meta: &WorldMeta, registry: &Arc<Registry>, dimension: &str) -> Result<Saved> {
    load_world_inner(meta, registry, dimension, true)
}

/// Same, without warnings in the log (the Load World preview loads worlds just to look at them).
pub fn load_world_quiet(meta: &WorldMeta, registry: &Arc<Registry>, dimension: &str) -> Result<Saved> {
    load_world_inner(meta, registry, dimension, false)
}

fn load_world_inner(meta: &WorldMeta, registry: &Arc<Registry>, dimension: &str, report: bool) -> Result<Saved> {
    let f = read_world_file(&meta.folder)?;
    let dir = dimension_dir(meta, dimension);

    // the old layout kept a single edits.bin next to world.toml (it was the base dimension)
    let legacy = meta.folder.join("edits.bin");
    let edits_path = [dir.join("edits.bin")]
        .into_iter()
        .chain((dimension == format!("{BASE_NAMESPACE}_base")).then_some(legacy))
        .find(|p| p.is_file());

    let edits_bytes = match &edits_path {
        Some(path) => Some((path.clone(), fs::read(path).with_context(|| format!("cannot read {}", path.display()))?)),
        None => None,
    };
    let entities_path = dir.join("entities.bin");
    let entities_bytes = if entities_path.is_file() { Some(fs::read(&entities_path)?) } else { None };

    // every block name the save uses, from both files, so stand-ins are made once for all
    let mut names: Vec<String> = Vec::new();
    if let Some((path, bytes)) = &edits_bytes {
        names.extend(palette_names(bytes).with_context(|| format!("while reading {}", path.display()))?);
    }
    if let Some(bytes) = &entities_bytes {
        names.extend(entity_palette_names(bytes).with_context(|| format!("while reading {}", entities_path.display()))?);
    }
    let mut missing: Vec<String> = Vec::new();
    for n in names {
        if registry.resolve(&n, BASE_NAMESPACE).is_none() && !missing.contains(&n) {
            missing.push(n);
        }
    }
    for m in missing.iter().filter(|_| report) {
        log_warn!(
            "world '{}' uses the block '{m}', which is not installed (a missing mod?). It is kept in the save and shown as a magenta block.",
            meta.name
        );
    }
    let registry = if missing.is_empty() { registry.clone() } else { Arc::new(registry.with_missing(&missing)) };
    // entity types that are not installed (a missing mod) get a stand-in too
    let mut missing_types: Vec<String> = Vec::new();
    if let Some(bytes) = &entities_bytes {
        for n in entity_type_names(bytes).with_context(|| format!("while reading {}", entities_path.display()))? {
            if registry.entities.resolve(&n, BASE_NAMESPACE).is_none() && !missing_types.contains(&n) {
                missing_types.push(n);
            }
        }
    }
    for m in missing_types.iter().filter(|_| report) {
        log_warn!("world '{}' has entities of the type '{m}', which is not installed (a missing mod?). They are kept in the save and shown as magenta boxes.", meta.name);
    }
    let registry = if missing_types.is_empty() { registry } else { Arc::new(registry.with_missing_entities(&missing_types)) };
    let edits = match &edits_bytes {
        Some((path, bytes)) => decode_edits(bytes, &registry).with_context(|| format!("while reading {}", path.display()))?,
        None => HashMap::new(),
    };
    let entities = match &entities_bytes {
        Some(bytes) => decode_entities(bytes, &registry).with_context(|| format!("while reading {}", entities_path.display()))?,
        None => EntityFile::default(),
    };

    let data_path = dir.join("blockdata.bin");
    let blockdata = if data_path.is_file() {
        let bytes = fs::read(&data_path)?;
        decode_blockdata(&bytes).with_context(|| format!("while reading {}", data_path.display()))?
    } else {
        HashMap::new()
    };

    Ok(Saved {
        player: f.player,
        selected_block: f.selected_block,
        time_ticks: f.time_ticks.unwrap_or(0),
        edits,
        blockdata,
        entities,
        registry,
    })
}

/// Write world.toml always; write the dimension's files only when asked.
pub fn save_world(meta: &WorldMeta, data: &SaveData, p: &Persist) -> Result<()> {
    let old = read_world_file(&meta.folder)?;
    let file = WorldFile {
        name: old.name,
        seed: old.seed,
        created: old.created,
        last_played: now(),
        selected_block: Some(data.selected_block.clone()),
        time_ticks: Some(data.time_ticks),
        player: Some(data.player),
        debug: old.debug,
    };
    write_world_file(&meta.folder, &file)?;
    let dir = dimension_dir(meta, p.dimension);
    if p.write_edits {
        atomic_write(&dir.join("edits.bin"), &encode_edits(p.edits, p.registry))?;
        // the upgrade is done: keep the old file out of the way (but do not delete it)
        let legacy = meta.folder.join("edits.bin");
        if legacy.is_file() && p.dimension == format!("{BASE_NAMESPACE}_base") {
            let _ = fs::rename(&legacy, meta.folder.join("edits.bin.v1"));
        }
    }
    if p.write_data {
        atomic_write(&dir.join("blockdata.bin"), &encode_blockdata(p.blockdata))?;
    }
    if p.write_entities {
        atomic_write(&dir.join("entities.bin"), &encode_entities(p.entities, p.registry))?;
    }
    Ok(())
}

// ---------- edits.bin ----------
// "PHED" | version u8 | palette_len u16 | palette_len x (len u8, utf8) |
// chunk_count u32 | chunk_count x (cx i32, cz i32, n u32, n x (index u32, palette u16, state u16))
// (little endian; version 1 had no state field and bare names without a prefix)

pub fn encode_edits(edits: &Edits, registry: &Registry) -> Vec<u8> {
    let mut palette: Vec<&str> = vec!["air"];
    let mut pal_index: HashMap<u16, u16> = HashMap::new();
    pal_index.insert(0, 0);
    for per_chunk in edits.values() {
        for cell in per_chunk.values() {
            if !pal_index.contains_key(&cell.id) {
                pal_index.insert(cell.id, palette.len() as u16);
                palette.push(registry.blocks[cell.id as usize].id.as_str());
            }
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(EDITS_MAGIC);
    out.push(EDITS_VERSION);
    out.extend_from_slice(&(palette.len() as u16).to_le_bytes());
    for name in &palette {
        let b = name.as_bytes();
        out.push(b.len().min(255) as u8);
        out.extend_from_slice(&b[..b.len().min(255)]);
    }
    let chunks: Vec<_> = edits.iter().filter(|(_, e)| !e.is_empty()).collect();
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    for ((cx, cz), per_chunk) in chunks {
        out.extend_from_slice(&cx.to_le_bytes());
        out.extend_from_slice(&cz.to_le_bytes());
        out.extend_from_slice(&(per_chunk.len() as u32).to_le_bytes());
        for (&idx, cell) in per_chunk {
            out.extend_from_slice(&idx.to_le_bytes());
            out.extend_from_slice(&pal_index[&cell.id].to_le_bytes());
            out.extend_from_slice(&cell.state.to_le_bytes());
        }
    }
    out
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.b.len() {
            bail!("file is truncated");
        }
        let s = &self.b[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}

fn edits_header(r: &mut Reader) -> Result<(u8, Vec<String>)> {
    if r.take(4)? != EDITS_MAGIC {
        bail!("not a Phaneuron edits file");
    }
    let version = r.u8()?;
    if version != 1 && version != 2 {
        bail!("unsupported edits version {version}");
    }
    let n_pal = r.u16()? as usize;
    let mut names = Vec::with_capacity(n_pal);
    for _ in 0..n_pal {
        let len = r.u8()? as usize;
        names.push(String::from_utf8_lossy(r.take(len)?).to_string());
    }
    Ok((version, names))
}

/// The block names an edits file uses (including `air`).
pub fn palette_names(bytes: &[u8]) -> Result<Vec<String>> {
    let (_, names) = edits_header(&mut Reader { b: bytes, pos: 0 })?;
    Ok(names.into_iter().filter(|n| n != "air").collect())
}

/// Every name in the file must resolve in `registry` (use `Registry::with_missing` first).
pub fn decode_edits(bytes: &[u8], registry: &Registry) -> Result<Edits> {
    let mut r = Reader { b: bytes, pos: 0 };
    let (version, names) = edits_header(&mut r)?;
    let palette: Vec<u16> = names
        .iter()
        .map(|n| registry.resolve(n, BASE_NAMESPACE).with_context(|| format!("block '{n}' is not in the registry")))
        .collect::<Result<_>>()?;
    let mut edits: Edits = HashMap::new();
    let n_chunks = r.u32()?;
    for _ in 0..n_chunks {
        let (cx, cz, n) = (r.i32()?, r.i32()?, r.u32()?);
        let per_chunk = edits.entry((cx, cz)).or_default();
        for _ in 0..n {
            let (idx, p) = (r.u32()?, r.u16()? as usize);
            let state = if version >= 2 { r.u16()? } else { 0 };
            per_chunk.insert(idx, Cell { id: *palette.get(p).context("bad palette index")?, state });
        }
    }
    Ok(edits)
}

// ---------- entities.bin ----------
// "PHEN" | version u8 | palette_len u16 | palette_len x (len u8, utf8) | count u32 |
// count x (kind u8, length u32, kind data)         (little endian)
// kind 1 = moving blocks: id 12 bytes | x, y, z, vel_y f32 | cell_count u16 |
//                         cell_count x (dx i16, dy i16, dz i16, palette u16, state u16)
// kind 2 = entity:        id 12 bytes | type name (len u8, utf8) | x, y, z, vel_y, health f32 |
//                         flags u8 (bit 0 = no_ai)
// The length lets a reader skip a kind it does not know; the record is kept and written back.

/// What `entities.bin` holds, as read from disk.
#[derive(Default, Debug)]
pub struct EntityFile {
    pub assemblies: Vec<Assembly>,
    pub entities: Vec<Entity>,
    /// Records of kinds this version does not know.
    pub unknown: Vec<(u8, Vec<u8>)>,
}

/// What to write to `entities.bin`.
#[derive(Clone, Copy)]
pub struct EntitySave<'a> {
    pub assemblies: &'a [Assembly],
    pub entities: &'a [Entity],
    pub unknown: &'a [(u8, Vec<u8>)],
}

impl Default for EntitySave<'_> {
    fn default() -> Self {
        EntitySave { assemblies: &[], entities: &[], unknown: &[] }
    }
}

pub fn encode_entities(save: EntitySave, registry: &Registry) -> Vec<u8> {
    let mut palette: Vec<&str> = vec!["air"];
    let mut pal_index: HashMap<u16, u16> = HashMap::new();
    pal_index.insert(0, 0);
    for a in save.assemblies {
        for (_, cell) in &a.cells {
            if !pal_index.contains_key(&cell.id) {
                pal_index.insert(cell.id, palette.len() as u16);
                palette.push(registry.blocks[cell.id as usize].id.as_str());
            }
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(ENTITIES_MAGIC);
    out.push(ENTITIES_VERSION);
    out.extend_from_slice(&(palette.len() as u16).to_le_bytes());
    for name in &palette {
        let b = name.as_bytes();
        out.push(b.len().min(255) as u8);
        out.extend_from_slice(&b[..b.len().min(255)]);
    }
    out.extend_from_slice(&((save.assemblies.len() + save.entities.len() + save.unknown.len()) as u32).to_le_bytes());
    let mut record = |kind: u8, body: &[u8]| {
        out.push(kind);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
    };
    for a in save.assemblies {
        let mut body = Vec::new();
        body.extend_from_slice(a.id.as_bytes());
        for v in [a.body.pos.x, a.body.pos.y, a.body.pos.z, a.body.vel_y] {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&(a.cells.len() as u16).to_le_bytes());
        for (off, cell) in &a.cells {
            for o in off {
                body.extend_from_slice(&(*o as i16).to_le_bytes());
            }
            body.extend_from_slice(&pal_index[&cell.id].to_le_bytes());
            body.extend_from_slice(&cell.state.to_le_bytes());
        }
        record(1, &body);
    }
    for e in save.entities {
        let name = registry.entities.get(e.def).map_or("missing", |d| d.id.as_str()).as_bytes();
        let mut body = Vec::new();
        body.extend_from_slice(e.id.as_bytes());
        body.push(name.len().min(255) as u8);
        body.extend_from_slice(&name[..name.len().min(255)]);
        for v in [e.body.pos.x, e.body.pos.y, e.body.pos.z, e.body.vel_y, e.health] {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.push(e.no_ai as u8);
        record(2, &body);
    }
    for (kind, body) in save.unknown {
        record(*kind, body);
    }
    out
}

fn entities_header(r: &mut Reader) -> Result<Vec<String>> {
    if r.take(4)? != ENTITIES_MAGIC {
        bail!("not a Phaneuron entities file");
    }
    let version = r.u8()?;
    if version != ENTITIES_VERSION {
        bail!("unsupported entities version {version}");
    }
    let n_pal = r.u16()? as usize;
    let mut names = Vec::with_capacity(n_pal);
    for _ in 0..n_pal {
        let len = r.u8()? as usize;
        names.push(String::from_utf8_lossy(r.take(len)?).to_string());
    }
    Ok(names)
}

/// The block names an entities file uses (without `air`).
pub fn entity_palette_names(bytes: &[u8]) -> Result<Vec<String>> {
    Ok(entities_header(&mut Reader { b: bytes, pos: 0 })?.into_iter().filter(|n| n != "air").collect())
}

/// The header and then every record as (kind, data).
fn entity_records(bytes: &[u8]) -> Result<(Vec<String>, Vec<(u8, &[u8])>)> {
    let mut r = Reader { b: bytes, pos: 0 };
    let names = entities_header(&mut r)?;
    let count = r.u32()?;
    let mut records = Vec::new();
    for _ in 0..count {
        let kind = r.u8()?;
        let len = r.u32()? as usize;
        records.push((kind, r.take(len)?));
    }
    Ok((names, records))
}

/// The entity type names an entities file uses (`phaneuron:dummy`).
pub fn entity_type_names(bytes: &[u8]) -> Result<Vec<String>> {
    let (_, records) = entity_records(bytes)?;
    let mut out = Vec::new();
    for (kind, data) in records {
        if kind == 2 {
            let mut e = Reader { b: data, pos: 0 };
            e.take(12)?;
            let len = e.u8()? as usize;
            out.push(String::from_utf8_lossy(e.take(len)?).to_string());
        }
    }
    Ok(out)
}

/// Every block and entity type name in the file must resolve in `registry` (use
/// `Registry::with_missing` and `with_missing_entities` first).
pub fn decode_entities(bytes: &[u8], registry: &Registry) -> Result<EntityFile> {
    let (names, records) = entity_records(bytes)?;
    let palette: Vec<u16> = names
        .iter()
        .map(|n| registry.resolve(n, BASE_NAMESPACE).with_context(|| format!("block '{n}' is not in the registry")))
        .collect::<Result<_>>()?;
    let mut out = EntityFile::default();
    let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let f32_of = |e: &mut Reader| -> Result<f32> { Ok(f32::from_le_bytes(e.take(4)?.try_into().unwrap())) };
    for (kind, data) in records {
        if kind != 1 && kind != 2 {
            out.unknown.push((kind, data.to_vec()));
            continue;
        }
        let mut e = Reader { b: data, pos: 0 };
        let id = String::from_utf8_lossy(e.take(12)?).to_string();
        if !crate::assembly::valid_id(&id) || !ids.insert(id.clone()) {
            bail!("bad or repeated entity id '{id}'");
        }
        if kind == 1 {
            let (x, y, z, vel_y) = (f32_of(&mut e)?, f32_of(&mut e)?, f32_of(&mut e)?, f32_of(&mut e)?);
            let n = e.u16()? as usize;
            let mut cells = Vec::with_capacity(n);
            for _ in 0..n {
                let i16_of = |e: &mut Reader| -> Result<i32> { Ok(i16::from_le_bytes(e.take(2)?.try_into().unwrap()) as i32) };
                let off = [i16_of(&mut e)?, i16_of(&mut e)?, i16_of(&mut e)?];
                let (p, state) = (e.u16()? as usize, e.u16()?);
                cells.push((off, Cell { id: *palette.get(p).context("bad palette index")?, state }));
            }
            if cells.is_empty() || !(x.is_finite() && y.is_finite() && z.is_finite() && vel_y.is_finite()) {
                bail!("entity '{id}' is damaged");
            }
            let mut a = Assembly::block(id, cells[0].1, glam::Vec3::new(x, y, z));
            a.cells = cells;
            a.body.vel_y = vel_y;
            out.assemblies.push(a);
        } else {
            let len = e.u8()? as usize;
            let name = String::from_utf8_lossy(e.take(len)?).to_string();
            let def = registry.entities.resolve(&name, BASE_NAMESPACE).with_context(|| format!("entity type '{name}' is not in the registry"))?;
            let (x, y, z, vel_y, health) = (f32_of(&mut e)?, f32_of(&mut e)?, f32_of(&mut e)?, f32_of(&mut e)?, f32_of(&mut e)?);
            let flags = e.u8()?;
            if ![x, y, z, vel_y, health].iter().all(|v| v.is_finite()) || health <= 0.0 {
                bail!("entity '{id}' is damaged");
            }
            let mut ent = Entity::new(id, def, registry, glam::Vec3::new(x, y, z)).context("entity type vanished")?;
            ent.body.vel_y = vel_y;
            ent.health = health;
            ent.no_ai = flags & 1 != 0;
            out.entities.push(ent);
        }
    }
    Ok(out)
}

// ---------- blockdata.bin ----------
// "PHBD" | version u8 | chunk_count u32 | chunk_count x (cx i32, cz i32, n u32, n x (index u32, len u32, bytes))

pub fn encode_blockdata(data: &BlockData) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(DATA_MAGIC);
    out.push(DATA_VERSION);
    let chunks: Vec<_> = data.iter().filter(|(_, m)| !m.is_empty()).collect();
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    for ((cx, cz), cells) in chunks {
        out.extend_from_slice(&cx.to_le_bytes());
        out.extend_from_slice(&cz.to_le_bytes());
        out.extend_from_slice(&(cells.len() as u32).to_le_bytes());
        for (&idx, bytes) in cells {
            out.extend_from_slice(&idx.to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
    }
    out
}

pub fn decode_blockdata(bytes: &[u8]) -> Result<BlockData> {
    let mut r = Reader { b: bytes, pos: 0 };
    if r.take(4)? != DATA_MAGIC {
        bail!("not a Phaneuron block data file");
    }
    let version = r.u8()?;
    if version != DATA_VERSION {
        bail!("unsupported block data version {version}");
    }
    let mut out: BlockData = HashMap::new();
    for _ in 0..r.u32()? {
        let (cx, cz, n) = (r.i32()?, r.i32()?, r.u32()?);
        let cells = out.entry((cx, cz)).or_default();
        for _ in 0..n {
            let (idx, len) = (r.u32()?, r.u32()? as usize);
            if len > MAX_DATA_LEN {
                bail!("a block data entry is implausibly large ({len} bytes)");
            }
            cells.insert(idx, r.take(len)?.to_vec());
        }
    }
    Ok(out)
}
