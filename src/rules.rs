//! Block rules: `when` conditions and a `do` action that run on a trigger.
//!
//! ```toml
//! [[on_random_tick]]
//! when   = { adjacent_to = "#grass_like", above = "#transparent" }
//! chance = 0.05
//! do     = { become = "phaneuron:grass" }
//! ```
//!
//! The tables below are the one description of what rules accept: the parser, the unknown-name
//! messages and the generated reference all read them, so they cannot drift apart.
//! Rules are compiled once when the blocks load (names become ids) and run on the main thread
//! against the `World` during the game tick.

use std::collections::HashSet;

use crate::blocks::{BlockStates, Registry};
use crate::schema::{self, Field};
use crate::world::{Cell, ChunkKey, World, CW};

/// What can start a rule. Only the first exists so far.
pub const TRIGGERS: &[Field] = &[
    Field {
        name: "on_random_tick",
        ty: "list of rules",
        default: "none",
        doc: "Runs on randomly chosen blocks near the player, many times per second. Good for slow things: spreading, growing, decaying.",
    },
    Field {
        name: "on_neighbor_change",
        ty: "list of rules",
        default: "none",
        doc: "Runs 2 ticks (0.1 s) after this block was placed or one of the 6 blocks touching its faces changed (placed, broken or changed by a rule). Good for reacting at once: falling, breaking when unsupported.",
    },
];

/// The trigger keys a block file can have, in the order of `TRIGGERS`.
pub const TRIGGER_NAMES: &[&str] = &["on_random_tick", "on_neighbor_change"];

/// Triggers from the plan that are not built yet. A file that uses one gets a clear warning.
pub const PLANNED_TRIGGERS: &[&str] = &[
    "on_click", "on_break", "on_place", "on_signal", "on_touch", "on_death", "on_spawn",
];

pub const RULE_KEYS: &[Field] = &[
    Field { name: "when", ty: "table of conditions", default: "{}", doc: "All conditions must hold (see below). Leave it out to always match." },
    Field { name: "chance", ty: "number 0 to 1", default: "1.0", doc: "Probability that the rule fires when the conditions hold." },
    Field { name: "do", ty: "table with one action", default: "required", doc: "What happens (see below). Exactly one action per rule; write several rules for several effects." },
];

pub const CONDITIONS: &[Field] = &[
    Field { name: "adjacent_to", ty: "block or #tag", default: "-", doc: "Any of the 26 blocks around this one (sides, edges and corners) matches." },
    Field { name: "above", ty: "block or #tag", default: "-", doc: "The block directly above matches. Air matches `\"air\"` and `#transparent`." },
    Field { name: "below", ty: "block or #tag", default: "-", doc: "The block directly below matches." },
];

pub const ACTIONS: &[Field] = &[
    Field { name: "become", ty: "block", default: "-", doc: "Replace this block with another one (its state resets). `\"air\"` removes it." },
    Field { name: "move", ty: "direction", default: "-", doc: "Move this block one step (`down`, `up`, `north`, `east`, `south` or `west`) if the block there is air and its chunk is loaded; its state comes along, otherwise nothing happens. Block data (chests) does not move yet." },
    Field { name: "set_state", ty: "table field = value", default: "-", doc: "Change fields of this block's own `state`, e.g. `{ growth = 3 }` or `{ open = \"yes\" }`." },
];

/// Built-in tags every block has without declaring them.
pub const BUILTIN_TAGS: &[(&str, &str)] = &[
    ("transparent", "does not hide neighbouring faces (air, glass, models)"),
    ("solid", "blocks movement"),
];

/// A tag is lowercase letters, digits and `_`, and must not look like an instance id
/// (exactly 12 letters and digits), so commands never have to guess what a word means.
pub fn valid_tag(t: &str) -> Result<(), String> {
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(format!("tag '{t}' may only use a-z, 0-9 and _"));
    }
    if t.len() == 12 && t.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("tag '{t}' looks like an instance id (12 letters and digits); pick another name"));
    }
    Ok(())
}

/// The part of the generated reference that describes rules.
pub fn reference_markdown(table: impl Fn(&[Field]) -> String) -> String {
    let mut s = String::from("\n### Rules\n\n");
    s += "A rule is a trigger, optional conditions and one action:\n\n```toml\n[[on_random_tick]]\nwhen   = { adjacent_to = \"#grass_like\", above = \"#transparent\" }\nchance = 0.05\ndo     = { become = \"phaneuron:grass\" }\n```\n\n";
    s += "Triggers (keys of the block file):\n\n";
    s += &table(TRIGGERS);
    s += "\nKeys of one rule:\n\n";
    s += &table(RULE_KEYS);
    s += "\nConditions (inside `when`):\n\n";
    s += &table(CONDITIONS);
    s += "\nActions (inside `do`):\n\n";
    s += &table(ACTIONS);
    s += "\nA *block* is written like block ids elsewhere: `\"stone\"` (your namespace, then the base game) or `\"gems:ruby\"`. ";
    s += "A *#tag* matches every block that lists it in `tags`. Built-in tags: ";
    s += &BUILTIN_TAGS.iter().map(|(n, d)| format!("`#{n}` ({d})")).collect::<Vec<_>>().join(", ");
    s += ".\n\nA rule with a mistake (unknown condition, unknown block, bad number) is skipped and reported in `log.txt` with file and line; the block itself still loads. ";
    s += "These triggers are planned but not built yet and only produce a warning: ";
    s += &PLANNED_TRIGGERS.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", ");
    s += ".\n";
    s
}

// ---------------------------------------------------------------------------
// compiled rules
// ---------------------------------------------------------------------------

/// Something a block can be compared with: one block, or everything with a tag.
#[derive(Clone, Debug, PartialEq)]
pub enum Matcher {
    Block(u16),
    Tag(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    AdjacentTo(Matcher),
    Above(Matcher),
    Below(Matcher),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Become(u16),
    Move(Dir),
    /// (field, value index) pairs, checked against the block's own states when compiled.
    SetState(Vec<(String, u16)>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dir {
    Down,
    Up,
    North,
    East,
    South,
    West,
}

impl Dir {
    pub fn parse(s: &str) -> Option<Dir> {
        Some(match s {
            "down" => Dir::Down,
            "up" => Dir::Up,
            "north" => Dir::North,
            "east" => Dir::East,
            "south" => Dir::South,
            "west" => Dir::West,
            _ => return None,
        })
    }
    /// North is -z and east is +x, the same as `facing`.
    pub fn offset(self) -> [i32; 3] {
        match self {
            Dir::Down => [0, -1, 0],
            Dir::Up => [0, 1, 0],
            Dir::North => [0, 0, -1],
            Dir::East => [1, 0, 0],
            Dir::South => [0, 0, 1],
            Dir::West => [-1, 0, 0],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub when: Vec<Cond>,
    pub chance: f32,
    pub action: Action,
}

impl Matcher {
    pub fn matches(&self, reg: &Registry, id: u16) -> bool {
        match self {
            Matcher::Block(b) => *b == id,
            Matcher::Tag(t) => {
                let Some(info) = reg.blocks.get(id as usize) else { return false };
                match t.as_str() {
                    "transparent" => !info.occluding,
                    "solid" => info.solid,
                    _ => info.tags.iter().any(|x| x == t),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// compiling a block file's rules
// ---------------------------------------------------------------------------

fn matcher(text: &str, ns: &str, reg: &Registry, what: &str) -> Result<Matcher, String> {
    let Some(s) = text.strip_prefix('#') else {
        return match reg.resolve(text, ns) {
            Some(id) => Ok(Matcher::Block(id)),
            None => Err(format!("{what}: unknown block '{text}'")),
        };
    };
    if let Err(e) = valid_tag(s) {
        return Err(format!("{what}: {e}"));
    }
    let known = BUILTIN_TAGS.iter().any(|(n, _)| *n == s) || reg.blocks.iter().any(|b| b.tags.iter().any(|t| t == s));
    if !known {
        log_warn!("{what}: no block has the tag '#{s}' (a typo?). The rule can never match it.");
    }
    Ok(Matcher::Tag(s.to_string()))
}

fn text_of(v: &toml::Value, what: &str) -> Result<String, String> {
    v.as_str().map(str::to_string).ok_or_else(|| format!("{what} must be text, like \"stone\" or \"#tag\""))
}

fn compile_rule(
    entry: &toml::Table,
    ns: &str,
    reg: &Registry,
    own: &BlockStates,
    trigger: &str,
    n: usize,
) -> Result<Rule, String> {
    let what = format!("{trigger} rule {n}");
    let mut when = Vec::new();
    if let Some(w) = entry.get("when") {
        let t = w.as_table().ok_or_else(|| format!("{what}: 'when' must be a table, like {{ above = \"air\" }}"))?;
        for (k, v) in t {
            let m = |reg: &Registry| matcher(&text_of(v, &format!("{what}: '{k}'"))?, ns, reg, &what);
            when.push(match k.as_str() {
                "adjacent_to" => Cond::AdjacentTo(m(reg)?),
                "above" => Cond::Above(m(reg)?),
                "below" => Cond::Below(m(reg)?),
                other => {
                    let names: Vec<&str> = CONDITIONS.iter().map(|c| c.name).collect();
                    return Err(format!("{what}: unknown condition '{other}'. Known conditions: {}", names.join(", ")));
                }
            });
        }
    }
    let chance = match entry.get("chance") {
        None => 1.0,
        Some(v) => {
            let c = v.as_float().or_else(|| v.as_integer().map(|i| i as f64));
            match c {
                Some(c) if (0.0..=1.0).contains(&c) => c as f32,
                _ => return Err(format!("{what}: 'chance' must be a number from 0 to 1")),
            }
        }
    };
    let Some(d) = entry.get("do") else { return Err(format!("{what}: missing 'do'")) };
    let Some(d) = d.as_table() else {
        return Err(format!("{what}: 'do' must be a table with one action, like {{ become = \"dirt\" }}. Console-command strings are not available in block rules yet"));
    };
    if d.len() != 1 {
        return Err(format!("{what}: 'do' needs exactly one action (found {}). Write one rule per effect", d.len()));
    }
    let (name, val) = d.iter().next().unwrap();
    let action = match name.as_str() {
        "become" => {
            let target = text_of(val, &format!("{what}: 'become'"))?;
            match reg.resolve(&target, ns) {
                Some(id) => Action::Become(id),
                None => return Err(format!("{what}: 'become' names an unknown block '{target}'")),
            }
        }
        "move" => {
            let word = text_of(val, &format!("{what}: 'move'"))?;
            match Dir::parse(&word) {
                Some(d) => Action::Move(d),
                None => return Err(format!("{what}: 'move' needs one of down, up, north, east, south, west (found '{word}')")),
            }
        }
        "set_state" => {
            let t = val.as_table().ok_or_else(|| format!("{what}: 'set_state' must be a table, like {{ growth = 3 }}"))?;
            if t.is_empty() {
                return Err(format!("{what}: 'set_state' is empty"));
            }
            let mut pairs = Vec::new();
            for (field, v) in t {
                let word = match v {
                    toml::Value::String(s) => s.clone(),
                    toml::Value::Integer(i) => i.to_string(),
                    toml::Value::Boolean(b) => b.to_string(),
                    _ => return Err(format!("{what}: set_state value of '{field}' must be a name or a number")),
                };
                match own.index_of(field, &word) {
                    Some(i) => pairs.push((field.clone(), i)),
                    None => return Err(format!("{what}: this block has no state '{field}' with the value '{word}'")),
                }
            }
            Action::SetState(pairs)
        }
        other => {
            let names: Vec<&str> = ACTIONS.iter().map(|a| a.name).collect();
            return Err(format!("{what}: unknown action '{other}'. Known actions: {}", names.join(", ")));
        }
    };
    Ok(Rule { when, chance, action })
}

/// Compile the entries of one trigger key (`on_random_tick`, `on_neighbor_change`) of one block
/// file. A broken rule is logged with its file and line and skipped; the other rules and the
/// block itself still load.
pub fn compile(
    trigger: &str,
    shown: &str,
    text: &str,
    ns: &str,
    reg: &Registry,
    own: &BlockStates,
    value: &toml::Value,
) -> Vec<Rule> {
    let line = schema::line_of_key(text, trigger).map(|l| l + 1).unwrap_or(1);
    let entries: Vec<&toml::Value> = match value {
        toml::Value::Array(a) => a.iter().collect(),
        t @ toml::Value::Table(_) => vec![t],
        _ => {
            log_error!("{shown}:{line}: {trigger} must be a list of rules, written [[{trigger}]]");
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let Some(t) = e.as_table() else {
            log_error!("{shown}:{line}: {trigger} rule {} is not a table", i + 1);
            continue;
        };
        schema::check_names(shown, text, t, &RULE_KEYS.iter().map(|f| f.name).collect::<Vec<_>>());
        match compile_rule(t, ns, reg, own, trigger, i + 1) {
            Ok(r) => out.push(r),
            Err(e) => log_error!("{shown}:{line}: {e}. The rule is skipped."),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// running rules
// ---------------------------------------------------------------------------

/// A small, fast random generator (splitmix64). Rules do not need anything stronger.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u32) -> u32 {
        ((self.next_u64() >> 32) * n as u64 >> 32) as u32
    }
    /// A number in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn cond_holds(world: &World, reg: &Registry, x: i32, y: i32, z: i32, c: &Cond) -> bool {
    match c {
        Cond::Above(m) => m.matches(reg, world.get(x, y + 1, z)),
        Cond::Below(m) => m.matches(reg, world.get(x, y - 1, z)),
        Cond::AdjacentTo(m) => {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        if (dx, dy, dz) != (0, 0, 0) && m.matches(reg, world.get(x + dx, y + dy, z + dz)) {
                            return true;
                        }
                    }
                }
            }
            false
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    RandomTick,
    NeighborChange,
}

/// Run the random-tick rules of the block at one position. Returns the chunks that changed.
pub fn tick_cell(world: &mut World, x: i32, y: i32, z: i32, rng: &mut Rng) -> Vec<ChunkKey> {
    run_rules(world, x, y, z, rng, Trigger::RandomTick)
}

fn run_rules(world: &mut World, x: i32, y: i32, z: i32, rng: &mut Rng, trigger: Trigger) -> Vec<ChunkKey> {
    let reg = world.registry.clone();
    let id = world.get(x, y, z);
    let Some(info) = reg.blocks.get(id as usize) else { return Vec::new() };
    let list = match trigger {
        Trigger::RandomTick => &info.random_tick,
        Trigger::NeighborChange => &info.neighbor_change,
    };
    for rule in list {
        if !rule.when.iter().all(|c| cond_holds(world, &reg, x, y, z, c)) {
            continue;
        }
        if rule.chance < 1.0 && rng.unit() >= rule.chance {
            continue;
        }
        let cell = match &rule.action {
            Action::Become(b) => Cell { id: *b, state: 0 },
            Action::Move(dir) => {
                let [dx, dy, dz] = dir.offset();
                let (tx, ty, tz) = (x + dx, y + dy, z + dz);
                if !world.cell_loaded(tx, ty, tz) || world.get(tx, ty, tz) != 0 {
                    return Vec::new();
                }
                let moved = Cell { id, state: world.state(x, y, z) };
                let mut changed = world.set_cell(tx, ty, tz, moved);
                changed.extend(world.set_cell(x, y, z, Cell::default()));
                changed.sort_unstable();
                changed.dedup();
                return changed;
            }
            Action::SetState(pairs) => {
                let mut s = world.state(x, y, z);
                for (field, v) in pairs {
                    s = info.states.set(s, field, *v);
                }
                Cell { id, state: s }
            }
        };
        return world.set_cell(x, y, z, cell);
    }
    Vec::new()
}

/// What a batch of rule runs did: which chunks changed, and which blocks should now start to
/// fall (the game turns those into assemblies, see `assembly.rs`).
#[derive(Default)]
pub struct Outcome {
    pub changed: HashSet<ChunkKey>,
    pub falls: Vec<[i32; 3]>,
}

/// Most scheduled updates handled in one game tick; the rest wait for the next one, so a huge
/// chain reaction can never freeze the game.
pub const MAX_UPDATES_PER_TICK: usize = 2000;

/// Run the `on_neighbor_change` rules of every block whose update is due. Returns the chunks
/// that changed.
pub fn run_scheduled(world: &mut World, rng: &mut Rng) -> Outcome {
    let mut out = Outcome::default();
    for [x, y, z] in world.take_due_updates(MAX_UPDATES_PER_TICK) {
        if crate::assembly::should_fall(world, x, y, z) {
            out.falls.push([x, y, z]);
            continue;
        }
        out.changed.extend(run_rules(world, x, y, z, rng, Trigger::NeighborChange));
    }
    out
}

/// One game tick of random ticks: `per_chunk` random positions in every loaded chunk within
/// `radius` chunks of `center`.
pub fn random_tick(world: &mut World, center: ChunkKey, radius: i32, per_chunk: u32, rng: &mut Rng) -> Outcome {
    let mut out = Outcome::default();
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            let key = (center.0 + dx, center.1 + dz);
            let Some(max_y) = world.chunk(key).map(|c| c.max_y) else { continue };
            for _ in 0..per_chunk {
                let (lx, lz) = (rng.below(CW as u32) as i32, rng.below(CW as u32) as i32);
                let y = rng.below(max_y as u32 + 1) as i32;
                let (x, z) = (key.0 * CW as i32 + lx, key.1 * CW as i32 + lz);
                // skip blocks without rules cheaply (most of the world)
                let id = world.get(x, y, z);
                if world.registry.blocks.get(id as usize).is_some_and(|b| b.random_tick.is_empty() && !b.fall) {
                    continue;
                }
                if crate::assembly::should_fall(world, x, y, z) {
                    // the safety net: a block left hanging (updates are not saved) is found here
                    out.falls.push([x, y, z]);
                    continue;
                }
                out.changed.extend(tick_cell(world, x, y, z, rng));
            }
        }
    }
    out
}
