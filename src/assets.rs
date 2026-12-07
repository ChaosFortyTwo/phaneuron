//! Asset discovery with namespaces.
//!
//! * `assets/` is the base game and has the namespace `phaneuron`.
//! * Every folder in `mods/` is a mod. Its namespace is the `id` in its `mod.toml`
//!   (or the folder name). A block in `mods/gems/blocks/ruby.toml` is `gems:ruby`.
//! * Two mods can never collide, because their ids carry different prefixes.
//! * To deliberately replace something of another namespace, put the file under
//!   `override/<namespace>/...` inside your mod, e.g.
//!   `mods/reskin/override/phaneuron/textures/blocks/grass.png`.
//! * Global files that are not named things (`config.toml`, the UI images, the sky)
//!   are simply replaced by the last mod that has them.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

pub const BASE_NAMESPACE: &str = "phaneuron";

/// `mod.toml`: everything is optional.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct ModFile {
    pub id: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    /// Ids of mods that must be installed for this one to load.
    pub requires: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Root {
    pub dir: PathBuf,
    pub namespace: String,
    pub name: String,
    pub version: String,
    pub requires: Vec<String>,
}

/// One named piece of content (a block, a character, ...) found in a folder like `blocks/`.
#[derive(Debug, Clone)]
pub struct Def {
    pub namespace: String,
    pub name: String,
    pub path: PathBuf,
}

impl Def {
    /// The full id, e.g. `phaneuron:grass`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.namespace, self.name)
    }
}

pub struct Assets {
    /// Folder that holds the executable, `assets/`, `mods/` and `saves/`.
    pub base: PathBuf,
    roots: Vec<Root>,
}

/// Lowercase letters, digits and underscores only.
pub fn valid_namespace(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn sanitize_namespace(s: &str) -> String {
    let cleaned: String = s
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '_' })
        .collect();
    if cleaned.is_empty() {
        "mod".into()
    } else {
        cleaned
    }
}

/// Split `ns:name` into its parts.
pub fn split_id(id: &str) -> Option<(&str, &str)> {
    id.split_once(':')
}

impl Root {
    fn load(dir: &Path, is_base: bool) -> Option<Root> {
        if is_base {
            return Some(Root {
                dir: dir.to_path_buf(),
                namespace: BASE_NAMESPACE.into(),
                name: "Phaneuron".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                requires: Vec::new(),
            });
        }
        let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or("mod").to_string();
        let file_path = dir.join("mod.toml");
        let file: ModFile = match fs::read_to_string(&file_path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(f) => {
                    crate::schema::check_keys(&file_path.display().to_string(), &text, &f_table(&text), crate::schema::MOD_FIELDS);
                    f
                }
                Err(e) => {
                    log_error!("mod '{folder}' is skipped: {}: {e}", file_path.display());
                    return None;
                }
            },
            Err(_) => ModFile::default(),
        };
        let namespace = match &file.id {
            Some(id) if valid_namespace(id) => id.clone(),
            Some(id) => {
                log_error!("mod '{folder}' is skipped: id '{id}' in mod.toml may only contain a-z, 0-9 and _");
                return None;
            }
            None => sanitize_namespace(&folder),
        };
        if namespace == BASE_NAMESPACE {
            log_error!("mod '{folder}' is skipped: the id '{BASE_NAMESPACE}' belongs to the base game");
            return None;
        }
        Some(Root {
            dir: dir.to_path_buf(),
            namespace,
            name: file.name.unwrap_or(folder),
            version: file.version.unwrap_or_else(|| "?".into()),
            requires: file.requires,
        })
    }
}

fn f_table(text: &str) -> toml::Table {
    toml::from_str(text).unwrap_or_default()
}

fn build_roots(base_assets: &Path, mod_dirs: Vec<PathBuf>) -> Vec<Root> {
    let mut roots: Vec<Root> = Root::load(base_assets, true).into_iter().collect();
    for dir in mod_dirs {
        let Some(root) = Root::load(&dir, false) else { continue };
        if roots.iter().any(|r| r.namespace == root.namespace) {
            log_error!("mod in '{}' is skipped: the id '{}' is already used by another mod", dir.display(), root.namespace);
            continue;
        }
        roots.push(root);
    }
    // drop mods whose requirements are missing (repeat: removing one can break another)
    loop {
        let present: Vec<String> = roots.iter().map(|r| r.namespace.clone()).collect();
        let before = roots.len();
        roots.retain(|r| match r.requires.iter().find(|req| !present.contains(req)) {
            Some(missing) => {
                log_error!("mod '{}' is disabled: it requires '{missing}', which is not installed", r.namespace);
                false
            }
            None => true,
        });
        if roots.len() == before {
            break;
        }
    }
    for r in roots.iter().skip(1) {
        log_info!("mod '{}' ({}) version {} loaded from {}", r.namespace, r.name, r.version, r.dir.display());
    }
    roots
}

impl Assets {
    /// The folder that holds `assets/` (next to the executable, or the current folder).
    pub fn find_base() -> PathBuf {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.to_path_buf());
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd);
        }
        candidates.into_iter().find(|d| d.join("assets").is_dir()).unwrap_or_else(|| PathBuf::from("."))
    }

    #[cfg(test)]
    pub fn discover() -> Self {
        Self::discover_in(Self::find_base())
    }

    pub fn discover_in(base: PathBuf) -> Self {
        let mut mod_dirs: Vec<PathBuf> = match fs::read_dir(base.join("mods")) {
            Ok(rd) => rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect(),
            Err(_) => Vec::new(),
        };
        mod_dirs.sort();
        let roots = build_roots(&base.join("assets"), mod_dirs);
        Assets { base, roots }
    }

    /// Tests: the first folder is the base game, the rest are mods.
    #[cfg(test)]
    pub fn with_roots(dirs: Vec<PathBuf>) -> Self {
        let mut it = dirs.into_iter();
        let base_assets = it.next().expect("at least the base folder");
        Assets { base: PathBuf::from("."), roots: build_roots(&base_assets, it.collect()) }
    }

    pub fn has_namespace(&self, ns: &str) -> bool {
        self.roots.iter().any(|r| r.namespace == ns)
    }

    /// A global (non-namespaced) file such as `config.toml` or `textures/ui/font.png`.
    /// The last root that contains it wins.
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        self.roots.iter().rev().map(|r| r.dir.join(rel)).find(|p| p.is_file())
    }

    /// A file that belongs to namespace `ns`: an `override/<ns>/` copy in any mod
    /// (last wins), otherwise the file in the namespace's own folder.
    pub fn resolve_in(&self, ns: &str, rel: &str) -> Option<PathBuf> {
        let overridden = self.roots.iter().rev().map(|r| r.dir.join("override").join(ns).join(rel)).find(|p| p.is_file());
        overridden.or_else(|| self.roots.iter().find(|r| r.namespace == ns).map(|r| r.dir.join(rel)).filter(|p| p.is_file()))
    }

    /// Like `resolve_in`, but `spec` may name another namespace: `"phaneuron:textures/blocks/stone.png"`.
    pub fn resolve_ref(&self, default_ns: &str, spec: &str) -> Option<PathBuf> {
        match split_id(spec) {
            Some((ns, rest)) if self.has_namespace(ns) => self.resolve_in(ns, rest),
            _ => self.resolve_in(default_ns, spec),
        }
    }

    /// The file of every root for `rel` (each with its own override applied): base game first.
    pub fn files_in_roots(&self, rel: &str) -> Vec<(String, PathBuf)> {
        self.roots
            .iter()
            .filter_map(|r| self.resolve_in(&r.namespace, rel).map(|p| (r.namespace.clone(), p)))
            .collect()
    }

    /// All `dir/*.ext` files of every root as named definitions, base game first.
    /// An `override/<ns>/dir/<name>.ext` in a mod replaces that definition's file.
    /// The base game first, then the mods.
    pub fn roots(&self) -> &[Root] {
        &self.roots
    }

    pub fn list_defs(&self, dir: &str, ext: &str) -> Vec<Def> {
        let mut defs: Vec<Def> = Vec::new();
        for root in &self.roots {
            for (name, path) in list_dir(&root.dir.join(dir), ext) {
                defs.push(Def { namespace: root.namespace.clone(), name, path });
            }
        }
        for root in &self.roots {
            let Ok(spaces) = fs::read_dir(root.dir.join("override")) else { continue };
            for space in spaces.flatten() {
                let ns = space.file_name().to_string_lossy().to_string();
                for (name, path) in list_dir(&space.path().join(dir), ext) {
                    match defs.iter_mut().find(|d| d.namespace == ns && d.name == name) {
                        Some(def) => def.path = path,
                        None => log_warn!(
                            "mod '{}' overrides {ns}:{name}, which does not exist ({})",
                            root.namespace,
                            path.display()
                        ),
                    }
                }
            }
        }
        defs
    }
}

/// `(file stem, path)` of every `*.ext` file in `dir`, sorted by name.
fn list_dir(dir: &Path, ext: &str) -> Vec<(String, PathBuf)> {
    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    for entry in rd.flatten() {
        let path = entry.path();
        let ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext));
        if ok && path.is_file() {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                found.insert(stem.to_string(), path.clone());
            }
        }
    }
    found.into_iter().collect()
}
