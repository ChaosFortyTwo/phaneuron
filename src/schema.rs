//! One description of every TOML file the game reads.
//!
//! The same tables drive three things, so they cannot drift apart:
//!   1. warnings for unknown keys (with file, line and a "did you mean" hint),
//!   2. the per-noise-kind parameter check for dimensions,
//!   3. the generated modding reference (`docs/REFERENCE.md`).

pub struct Field {
    pub name: &'static str,
    pub ty: &'static str,
    pub default: &'static str,
    pub doc: &'static str,
}

const fn f(name: &'static str, ty: &'static str, default: &'static str, doc: &'static str) -> Field {
    Field { name, ty, default, doc }
}

pub const MOD_FIELDS: &[Field] = &[
    f("id", "text", "folder name", "Namespace of the mod: a-z, 0-9 and _. Everything the mod defines becomes `<id>:<name>`."),
    f("name", "text", "folder name", "Display name."),
    f("version", "text", "?", "Version shown in the log."),
    f("description", "text", "", "Free text."),
    f("requires", "list of ids", "[]", "Mods that must be installed. If one is missing, this mod is disabled and the log says why."),
];

pub const BLOCK_FIELDS: &[Field] = &[
    f("name", "text", "file name", "Display name shown in the hotbar."),
    f("color", "\"#rrggbb\"", "\"#b4b4b4\"", "Flat color of every face that has no PNG. For blocks with a glTF model and no color, the model's material color is used."),
    f("color_top", "\"#rrggbb\"", "color", "Flat color of the top face."),
    f("color_side", "\"#rrggbb\"", "color", "Flat color of the four side faces."),
    f("color_bottom", "\"#rrggbb\"", "color", "Flat color of the bottom face."),
    f("solid", "true/false", "true", "Blocks movement."),
    f("opaque", "true/false", "true", "Hides the faces of neighbouring blocks. Blocks with a model are never opaque."),
    f("texture", "path", "none", "PNG used for every face that has no more specific PNG. May name another namespace: `\"phaneuron:textures/blocks/stone.png\"`."),
    f("model", "path", "none", "glTF model that replaces the cube. Origin is the bottom-center of the block, 1 unit = 1 block."),
    f("state", "table", "none", "Extra per-block values, see the state section below."),
    f("hardness", "number", "0", "Seconds to break the block by hand. 0 = at once, -1 = cannot be broken. Debug mode breaks everything at once."),
    f("fall", "yes/no", "false", "The block falls (as a moving block that lands again) when nothing solid is below it. Sand and gravel use this."),
    f("tags", "list of text", "[]", "Groups this block belongs to, e.g. `[\"grass_like\"]`. Rules refer to them as `#grass_like`. Use a-z, 0-9 and _; not 12 letters/digits."),
    f("on_random_tick", "list of rules", "none", "Rules that run on random blocks near the player, see Rules below."),
    f("on_neighbor_change", "list of rules", "none", "Rules that run shortly after this block was placed or a block touching it changed, see Rules below."),
    f("on_click", "list of rules", "none", "Rules that run when the player uses the block (right mouse button), see Rules below."),
    f("on_break", "list of rules", "none", "Rules that run after the player broke the block, see Rules below."),
    f("on_place", "list of rules", "none", "Rules that run after the player placed the block, see Rules below."),
    f("on_touch", "list of rules", "none", "Rules that run while the player's hitbox touches the block, see Rules below."),
];

pub const CHARACTER_FIELDS: &[Field] = &[
    f("name", "text", "file name", "Display name."),
    f("walk_speed", "number", "4.5", "World units per second."),
    f("sprint_multiplier", "number", "1.7", "Speed factor while sprinting."),
    f("sneak_multiplier", "number", "0.35", "Speed factor while sneaking."),
    f("fly_speed", "number", "10.0", "Speed of free flying (`/switch`)."),
    f("jump_height", "number", "1.25", "World units."),
    f("eye_height", "number", "1.8", "Height of the camera above the feet when standing."),
    f("reach", "number", "5.0", "How far blocks can be broken and placed."),
    f("hitbox", "[width, height]", "[0.6, 2.0]", "Standing hitbox in world units (a block is 0.5)."),
    f("sneak_height", "number", "1.0", "Hitbox height while sneaking."),
    f("stats", "table", "see below", "Health and the numbers of a damage formula."),
];

pub const DIMENSION_FIELDS: &[Field] = &[
    f("name", "text", "id", "Display name."),
    f("shader", "text", "\"simple\"", "Lighting shader. Only `simple` exists so far; others fall back to it with a warning."),
    f("effects", "list of text", "[]", "Post effects applied to the picture. None exist yet."),
    f("day_length", "seconds", "1200.0", "Length of a full day."),
    f("fixed_time", "0.0 to 1.0", "none", "Freeze the time of day (a fraction of the day) instead of letting it run."),
    f("terrain", "table", "see below", "How the ground is generated."),
    f("sky", "table", "see below", "Sky and fog colors."),
    f("physics", "table", "see below", "World physics."),
];

pub const TERRAIN_FIELDS: &[Field] = &[
    f("surface", "block id", "\"phaneuron:grass\"", "Top block of the ground."),
    f("subsurface", "block id", "\"phaneuron:dirt\"", "Blocks just below the surface."),
    f("subsurface_depth", "blocks", "6", "How deep the subsurface layer is."),
    f("deep", "block id", "\"phaneuron:stone\"", "Everything below the subsurface."),
    f("noise", "list of tables", "one `value` layer", "Height-map layers. Several layers are averaged (weighted by `weight`)."),
];

/// Parameters every noise kind understands.
pub const NOISE_COMMON: &[Field] = &[
    f("kind", "text", "required", "Which noise to use, see the list below."),
    f("weight", "number", "1.0", "How much this layer counts when layers are averaged."),
    f("base_height", "blocks", "60.0", "Average ground level."),
    f("amplitude", "blocks", "32.0", "How tall the hills get."),
    f("frequency", "number", "0.006", "Smaller = broader hills."),
    f("octaves", "1 to 8", "4", "More = more small-scale bumps."),
];

pub struct NoiseKind {
    pub name: &'static str,
    pub doc: &'static str,
    /// Parameters only this kind understands (besides `NOISE_COMMON`).
    pub extra: &'static [Field],
}

pub const NOISE_KINDS: &[NoiseKind] = &[
    NoiseKind { name: "value", doc: "Smoothed random values on a grid. The original terrain of versions 0.1 to 0.4.", extra: &[] },
    NoiseKind { name: "perlin", doc: "Classic gradient noise: smoother, more natural hills.", extra: &[] },
    NoiseKind { name: "simplex", doc: "Simplex gradient noise: like perlin with fewer directional artifacts.", extra: &[] },
    NoiseKind {
        name: "ridged",
        doc: "Sharp ridges and valleys made from perlin noise.",
        extra: &[f("sharpness", "number", "1.0", "Higher = narrower, sharper ridges.")],
    },
];

pub fn noise_kind(name: &str) -> Option<&'static NoiseKind> {
    NOISE_KINDS.iter().find(|k| k.name == name)
}

pub const SKY_FIELDS: &[Field] = &[
    f("top", "\"#rrggbb\"", "\"#4f8fe0\"", "Color overhead."),
    f("horizon", "\"#rrggbb\"", "\"#bfddf2\"", "Color at the horizon."),
    f("fog_color", "\"#rrggbb\"", "horizon", "Fog color."),
    f("fog_start", "0.0 to 1.0", "0.55", "Where fog begins, as a fraction of the view distance."),
    f("fog_end", "0.0 to 1.0", "0.95", "Where the world is fully fogged."),
];

pub const PHYSICS_FIELDS: &[Field] = &[f("gravity", "number", "28.0", "World units per second squared.")];

pub const CONFIG_WINDOW_FIELDS: &[Field] = &[
    f("title", "text", "\"Phaneuron\"", "Window title."),
    f("width", "pixels", "1280", "Initial window width."),
    f("height", "pixels", "720", "Initial window height."),
];

pub const CONFIG_RENDER_FIELDS: &[Field] = &[
    f("render_distance", "chunks", "12", "Default view distance (the Settings screen can change it, up to 32)."),
    f("tile_size", "pixels", "32", "Every texture is resampled to this square size."),
    f("ui_scale", "number", "0.0", "0 = automatic (follows the window height)."),
    f("fov", "degrees", "75.0", "Default field of view."),
];

pub const CONFIG_INPUT_FIELDS: &[Field] = &[f("mouse_sensitivity", "number", "0.0022", "Default mouse speed (the Settings screen can change it).")];

pub const CONFIG_SECTIONS: &[(&str, &[Field])] = &[
    ("window", CONFIG_WINDOW_FIELDS),
    ("render", CONFIG_RENDER_FIELDS),
    ("input", CONFIG_INPUT_FIELDS),
];

// ---------------------------------------------------------------------------
// validation
// ---------------------------------------------------------------------------

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// 1-based line of the first line that defines `key` (as `key =`, `[key` or `[[key`).
pub fn line_of_key(text: &str, key: &str) -> Option<usize> {
    text.lines().position(|l| {
        let t = l.trim_start().trim_start_matches('[').trim_start();
        t.strip_prefix(key).is_some_and(|rest| {
            let rest = rest.trim_start();
            rest.starts_with('=') || rest.starts_with(']') || rest.starts_with('.')
        })
    })
    .map(|i| i + 1)
}

/// Warn about every key in `table` that is not in `fields`. Returns how many were found.
pub fn check_keys(path: &str, text: &str, table: &toml::Table, fields: &[Field]) -> usize {
    check_names(path, text, table, &fields.iter().map(|f| f.name).collect::<Vec<_>>())
}

pub fn check_names(path: &str, text: &str, table: &toml::Table, allowed: &[&str]) -> usize {
    let mut bad = 0;
    for key in table.keys() {
        if allowed.contains(&key.as_str()) {
            continue;
        }
        bad += 1;
        let line = line_of_key(text, key).map(|n| format!(" (line {n})")).unwrap_or_default();
        let hint = allowed
            .iter()
            .filter(|a| edit_distance(key, a) <= 2)
            .min_by_key(|a| edit_distance(key, a))
            .map(|a| format!(". Did you mean '{a}'?"))
            .unwrap_or_default();
        log_warn!("{path}: unknown key '{key}'{line}{hint}");
    }
    bad
}

// ---------------------------------------------------------------------------
// generated reference
// ---------------------------------------------------------------------------

fn table(fields: &[Field]) -> String {
    let mut s = String::from("| Key | Type | Default | Meaning |\n| --- | --- | --- | --- |\n");
    for f in fields {
        s += &format!("| `{}` | {} | {} | {} |\n", f.name, f.ty, f.default, f.doc);
    }
    s
}

/// The modding reference, generated from the same tables the game validates against.
/// Regenerate with `phaneuron --write-docs`; a test fails if `docs/REFERENCE.md` is stale.
pub fn reference_markdown() -> String {
    let mut s = String::new();
    s += "# Phaneuron modding reference\n\n";
    s += "*Generated from the game's own tables by `phaneuron --write-docs`. Do not edit by hand.*\n\n";
    s += "## Mods and ids\n\n";
    s += "Every folder in `mods/` is a mod. Its namespace is the `id` in `mod.toml` (or the folder name). ";
    s += "Things a mod defines get ids like `gems:ruby`; the base game is `phaneuron:`. ";
    s += "Two mods can never collide. Inside a mod's own files a bare name means \"my own namespace, then the base game\".\n\n";
    s += "To replace something that belongs to another namespace, put the file under `override/<namespace>/` in your mod, ";
    s += "for example `mods/reskin/override/phaneuron/textures/blocks/grass.png`. Global files (`config.toml`, `textures/ui/*`, `textures/sky/sky.png`) are replaced by the last mod that has them.\n\n";
    s += "### mod.toml\n\n";
    s += &table(MOD_FIELDS);
    s += "\n## Blocks\n\n`blocks/<name>.toml` defines the block `<namespace>:<name>`.\n\n";
    s += &table(BLOCK_FIELDS);
    s += "\n**Textures.** For every face the game looks for, in this order: `textures/blocks/<name>_<top|side|bottom>.png`, the `texture` key, `textures/blocks/<name>.png`, then the flat color.\n\n";
    s += "### State\n\n";
    s += "A block can carry a small value made of named fields:\n\n```toml\n[state.growth]\nvalues = 8                      # 0 to 7\n[state.facing]\nvalues = [\"north\", \"east\", \"south\", \"west\"]\n```\n\n";
    s += "`values` is a count or a list of names. The first value is the default and costs nothing to store. All fields of one block together may use at most 16 bits.\n";
    s += "A field called `facing` with exactly the values north, east, south and west is special: glTF models turn to match it, and a placed block faces the player.\n\n";
    s += &crate::rules::reference_markdown(table);
    s += "\n## Entities\n\n`entities/<n>.toml` defines `<namespace>:<n>`. The name `custom` is reserved. An entity is drawn as a box of its color until models exist, falls to the ground, and has health; there is no AI yet. `/spawn <type>` creates one; `/damage` and `/regen` take an entity id, a type name or a `#tag` as target.\n\n";
    s += &table(crate::entity_def::ENTITY_FIELDS);
    s += "\nThe `[stats]` table is the same as for characters (see below).\n";
    s += "\n## Characters\n\n`characters/<name>.toml` defines `<namespace>:<name>`. The first character found is the one you play.\n\n";
    s += &table(CHARACTER_FIELDS);
    s += "\n### `[stats]`\n\n";
    s += &table(crate::stats::STATS_FIELDS);
    s += "\n### `[stats.resist]`\n\n";
    s += &table(crate::stats::RESIST_FIELDS);
    s += "\nThe health bar shows health out of `base_hp`. `/damage` and `/regen` change health directly and ignore every other stat; the formula `base_attack x (1 + crit_damage if it crits) x (1 - resistance)` is for attacks, which come with items and weapons.\n";
    s += "\n## Dimensions\n\n`world.toml` (in `assets/` or a mod) defines dimensions as `[dimension.<id>]`; the id becomes `<namespace>:<id>`.\n\n";
    s += &table(DIMENSION_FIELDS);
    s += "\n### `[dimension.<id>.terrain]`\n\n";
    s += &table(TERRAIN_FIELDS);
    s += "\n### `[[dimension.<id>.terrain.noise]]`\n\nEvery layer needs a `kind`. These parameters work with every kind:\n\n";
    s += &table(NOISE_COMMON);
    s += "\nKinds:\n\n";
    for k in NOISE_KINDS {
        s += &format!("- **`{}`**: {}", k.name, k.doc);
        if !k.extra.is_empty() {
            s += " Extra parameters: ";
            s += &k.extra.iter().map(|e| format!("`{}` ({})", e.name, e.doc)).collect::<Vec<_>>().join("; ");
        }
        s += "\n";
    }
    s += "\nA parameter that a kind does not understand is reported in the log and ignored.\n";
    s += "\n### `[dimension.<id>.sky]`\n\n";
    s += &table(SKY_FIELDS);
    s += "\n### `[dimension.<id>.physics]`\n\n";
    s += &table(PHYSICS_FIELDS);
    s += "\n## config.toml\n\nGame defaults. Player-specific values live in the Settings screen (`settings.toml`).\n";
    for (section, fields) in CONFIG_SECTIONS {
        s += &format!("\n### `[{section}]`\n\n");
        s += &table(fields);
    }
    s
}
