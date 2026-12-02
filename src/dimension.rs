//! `world.toml`: dimensions, with their terrain, sky and physics.
//! Every root (the base game and each mod) may have a `world.toml`; its dimensions get
//! the root's namespace, e.g. `[dimension.base]` in the base game is `phaneuron:base`.

use serde::Deserialize;

use crate::assets::{valid_namespace, Assets, BASE_NAMESPACE};
use crate::config::Rgb;
use crate::schema::{self, NOISE_COMMON};

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct SkyCfg {
    pub top: Rgb,
    pub horizon: Rgb,
    /// Fog is the horizon color unless set. Distances are fractions of the view distance.
    pub fog_color: Option<Rgb>,
    pub fog_start: f32,
    pub fog_end: f32,
}
impl Default for SkyCfg {
    fn default() -> Self {
        Self {
            top: Rgb([0x4f, 0x8f, 0xe0]),
            horizon: Rgb([0xbf, 0xdd, 0xf2]),
            fog_color: None,
            fog_start: 0.55,
            fog_end: 0.95,
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct PhysicsCfg {
    pub gravity: f32,
}
impl Default for PhysicsCfg {
    fn default() -> Self {
        Self { gravity: 28.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoiseType {
    Value,
    Perlin,
    Simplex,
    Ridged,
}

#[derive(Clone, Debug)]
pub struct NoiseLayer {
    pub kind: NoiseType,
    pub weight: f32,
    pub base_height: f32,
    pub amplitude: f32,
    pub frequency: f32,
    pub octaves: u32,
    pub sharpness: f32,
}

impl Default for NoiseLayer {
    /// The terrain of versions 0.1 to 0.4.
    fn default() -> Self {
        NoiseLayer {
            kind: NoiseType::Value,
            weight: 1.0,
            base_height: 60.0,
            amplitude: 32.0,
            frequency: 0.006,
            octaves: 4,
            sharpness: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TerrainDef {
    pub surface: String,
    pub subsurface: String,
    pub subsurface_depth: i32,
    pub deep: String,
    pub noise: Vec<NoiseLayer>,
}

impl Default for TerrainDef {
    fn default() -> Self {
        TerrainDef {
            surface: "phaneuron:grass".into(),
            subsurface: "phaneuron:dirt".into(),
            subsurface_depth: 6,
            deep: "phaneuron:stone".into(),
            noise: vec![NoiseLayer::default()],
        }
    }
}

#[derive(Clone, Debug)]
pub struct DimensionDef {
    /// Full id, e.g. `phaneuron:base`.
    pub id: String,
    /// The namespace the dimension was defined in (bare block names in it resolve there first).
    pub namespace: String,
    pub name: String,
    pub shader: String,
    pub effects: Vec<String>,
    pub day_length: f32,
    pub fixed_time: Option<f32>,
    pub terrain: TerrainDef,
    pub sky: SkyCfg,
    pub physics: PhysicsCfg,
}

impl DimensionDef {
    pub fn builtin() -> DimensionDef {
        DimensionDef {
            id: format!("{BASE_NAMESPACE}:base"),
            namespace: BASE_NAMESPACE.into(),
            name: "Base dimension".into(),
            shader: "simple".into(),
            effects: Vec::new(),
            day_length: 1200.0,
            fixed_time: None,
            terrain: TerrainDef::default(),
            sky: SkyCfg::default(),
            physics: PhysicsCfg::default(),
        }
    }

    /// Folder name for this dimension inside a save, e.g. `phaneuron_base`.
    pub fn folder_name(&self) -> String {
        self.id.replace(':', "_")
    }
}

fn num(t: &toml::Table, key: &str) -> Option<f64> {
    match t.get(key)? {
        toml::Value::Float(f) => Some(*f),
        toml::Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

fn text(t: &toml::Table, key: &str) -> Option<String> {
    t.get(key)?.as_str().map(str::to_string)
}

fn parse_noise(path: &str, src: &str, t: &toml::Table) -> Option<NoiseLayer> {
    let Some(kind_name) = text(t, "kind") else {
        log_error!("{path}: a noise layer needs a 'kind' ({}). The layer is skipped.", schema::NOISE_KINDS.iter().map(|k| k.name).collect::<Vec<_>>().join(", "));
        return None;
    };
    let Some(kind) = schema::noise_kind(&kind_name) else {
        log_error!(
            "{path}: unknown noise kind '{kind_name}' (available: {}). The layer is skipped.",
            schema::NOISE_KINDS.iter().map(|k| k.name).collect::<Vec<_>>().join(", ")
        );
        return None;
    };
    let allowed: Vec<&str> = NOISE_COMMON.iter().chain(kind.extra.iter()).map(|f| f.name).collect();
    schema::check_names(&format!("{path} (noise '{kind_name}')"), src, t, &allowed);
    let d = NoiseLayer::default();
    let layer = NoiseLayer {
        kind: match kind.name {
            "perlin" => NoiseType::Perlin,
            "simplex" => NoiseType::Simplex,
            "ridged" => NoiseType::Ridged,
            _ => NoiseType::Value,
        },
        weight: num(t, "weight").map_or(d.weight, |v| v as f32),
        base_height: num(t, "base_height").map_or(d.base_height, |v| v as f32),
        amplitude: num(t, "amplitude").map_or(d.amplitude, |v| v as f32),
        frequency: num(t, "frequency").map_or(d.frequency, |v| v as f32),
        octaves: num(t, "octaves").map_or(d.octaves, |v| v.clamp(1.0, 8.0) as u32),
        sharpness: num(t, "sharpness").map_or(d.sharpness, |v| v as f32),
    };
    if layer.weight <= 0.0 || layer.frequency <= 0.0 {
        log_error!("{path}: noise '{kind_name}' needs weight > 0 and frequency > 0. The layer is skipped.");
        return None;
    }
    Some(layer)
}

fn parse_dimension(namespace: &str, key: &str, path: &str, src: &str, t: &toml::Table) -> Option<DimensionDef> {
    if !valid_namespace(key) {
        log_error!("{path}: dimension id '{key}' may only contain a-z, 0-9 and _. It is skipped.");
        return None;
    }
    let here = format!("{path} [dimension.{key}]");
    schema::check_keys(&here, src, t, schema::DIMENSION_FIELDS);
    let mut d = DimensionDef::builtin();
    d.id = format!("{namespace}:{key}");
    d.namespace = namespace.into();
    d.name = text(t, "name").unwrap_or_else(|| key.to_string());
    if let Some(s) = text(t, "shader") {
        if s != "simple" {
            log_warn!("{here}: shader '{s}' is not available yet; using 'simple'");
        }
    }
    if let Some(toml::Value::Array(a)) = t.get("effects") {
        d.effects = a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        if !d.effects.is_empty() {
            log_warn!("{here}: post effects are not implemented yet and are ignored");
        }
    }
    if let Some(v) = num(t, "day_length") {
        if v > 0.0 {
            d.day_length = v as f32;
        } else {
            log_error!("{here}: day_length must be above 0; keeping {}", d.day_length);
        }
    }
    d.fixed_time = num(t, "fixed_time").map(|v| v.clamp(0.0, 1.0) as f32);

    if let Some(toml::Value::Table(terrain)) = t.get("terrain") {
        let there = format!("{here}.terrain");
        schema::check_keys(&there, src, terrain, schema::TERRAIN_FIELDS);
        if let Some(v) = text(terrain, "surface") {
            d.terrain.surface = v;
        }
        if let Some(v) = text(terrain, "subsurface") {
            d.terrain.subsurface = v;
        }
        if let Some(v) = text(terrain, "deep") {
            d.terrain.deep = v;
        }
        if let Some(v) = num(terrain, "subsurface_depth") {
            d.terrain.subsurface_depth = v.clamp(0.0, 64.0) as i32;
        }
        if let Some(toml::Value::Array(layers)) = terrain.get("noise") {
            let parsed: Vec<NoiseLayer> = layers
                .iter()
                .filter_map(|l| l.as_table())
                .filter_map(|l| parse_noise(&format!("{there}.noise"), src, l))
                .collect();
            if parsed.is_empty() {
                log_error!("{there}: no usable noise layer; using the default terrain");
            } else {
                d.terrain.noise = parsed;
            }
        }
    }
    if let Some(sky) = t.get("sky") {
        if let toml::Value::Table(st) = sky {
            schema::check_keys(&format!("{here}.sky"), src, st, schema::SKY_FIELDS);
        }
        match sky.clone().try_into::<SkyCfg>() {
            Ok(s) => d.sky = s,
            Err(e) => log_error!("{here}.sky: {e}; using the default sky"),
        }
    }
    if let Some(physics) = t.get("physics") {
        if let toml::Value::Table(pt) = physics {
            schema::check_keys(&format!("{here}.physics"), src, pt, schema::PHYSICS_FIELDS);
        }
        match physics.clone().try_into::<PhysicsCfg>() {
            Ok(p) => d.physics = p,
            Err(e) => log_error!("{here}.physics: {e}; using the default physics"),
        }
    }
    Some(d)
}

/// Every dimension of every root. Never empty: if nothing usable is found, the built-in
/// base dimension (the same terrain as versions 0.1 to 0.4) is returned.
pub fn load_all(assets: &Assets) -> Vec<DimensionDef> {
    let mut out: Vec<DimensionDef> = Vec::new();
    for (ns, path) in assets.files_in_roots("world.toml") {
        let shown = path.display().to_string();
        let Ok(src) = std::fs::read_to_string(&path) else { continue };
        let table: toml::Table = match toml::from_str(&src) {
            Ok(t) => t,
            Err(e) => {
                log_error!("{shown}: {e}");
                continue;
            }
        };
        schema::check_names(&shown, &src, &table, &["dimension"]);
        let Some(toml::Value::Table(dims)) = table.get("dimension") else { continue };
        for (key, value) in dims {
            let Some(t) = value.as_table() else {
                log_error!("{shown}: dimension '{key}' must be a table");
                continue;
            };
            if let Some(d) = parse_dimension(&ns, key, &shown, &src, t) {
                if out.iter().any(|o| o.id == d.id) {
                    log_error!("{shown}: dimension '{}' is defined twice; the second one is ignored", d.id);
                } else {
                    out.push(d);
                }
            }
        }
    }
    if out.is_empty() {
        log_warn!("no dimension found in any world.toml; using the built-in base dimension");
        out.push(DimensionDef::builtin());
    }
    out
}
