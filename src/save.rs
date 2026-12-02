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

use crate::assets::BASE_NAMESPACE;
use crate::blocks::Registry;
use crate::world::{BlockData, Cell, Edits};

const EDITS_MAGIC: &[u8; 4] = b"PHED";
const EDITS_VERSION: u8 = 2;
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
}

#[derive(Clone, Debug)]
pub struct WorldMeta {
    pub folder: PathBuf,
    pub name: String,
    pub seed: u32,
    pub last_played: u64,
}

pub struct Saved {
    pub player: Option<PlayerSave>,
    pub selected_block: Option<String>,
    pub time_ticks: u64,
    pub edits: Edits,
    pub blockdata: BlockData,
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
    pub registry: &'a Registry,
    pub write_edits: bool,
    pub write_data: bool,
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

pub fn create_world(saves: &Path, name: &str, seed: u32) -> Result<WorldMeta> {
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
    };
    write_world_file(&folder, &file)?;
    Ok(WorldMeta { folder, name: name.to_string(), seed, last_played: file.last_played })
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
            Ok(f) => out.push(WorldMeta { folder, name: f.name, seed: f.seed, last_played: f.last_played }),
            Err(e) => log_warn!("skipping {}: {e:#}", folder.display()),
        }
    }
    out.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.name.cmp(&b.name)));
    out
}

fn dimension_dir(meta: &WorldMeta, dimension: &str) -> PathBuf {
    meta.folder.join("dimensions").join(dimension)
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

    let (registry, edits) = match edits_path {
        Some(path) => {
            let bytes = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
            let wrap = || format!("while reading {}", path.display());
            let names = palette_names(&bytes).with_context(wrap)?;
            let missing: Vec<String> = names.iter().filter(|n| registry.resolve(n, BASE_NAMESPACE).is_none()).cloned().collect();
            for m in missing.iter().filter(|_| report) {
                log_warn!(
                    "world '{}' uses the block '{m}', which is not installed (a missing mod?). It is kept in the save and shown as a magenta block.",
                    meta.name
                );
            }
            let full = if missing.is_empty() { registry.clone() } else { Arc::new(registry.with_missing(&missing)) };
            let edits = decode_edits(&bytes, &full).with_context(wrap)?;
            (full, edits)
        }
        None => (registry.clone(), HashMap::new()),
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
