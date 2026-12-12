//! Rules: a trigger, optional conditions and one action.
//!
//! ```toml
//! [[on_random_tick]]
//! when   = { adjacent_to = "#grass_like", above = "#transparent" }
//! chance = 0.05
//! do     = { become = "phaneuron:grass" }
//! ```
//!
//! Names and what each works on come from the shared table in `functions.rs`, so block files
//! and the console (`/exe`) accept exactly the same things and refuse planned ones with the same
//! message. Rules are compiled once when the blocks load (names become ids) and run on the main
//! thread against the `World` during the game tick. Actions that change something outside the
//! world (teleporting the player) do not do it themselves: they leave an `Effect` for the game.

use std::collections::HashSet;

use glam::Vec3;

use crate::blocks::{BlockStates, Registry};
use crate::functions::{self, Kind, Target};
use crate::schema::{self, Field};
use crate::world::{Cell, ChunkKey, World, CW};

// ---------------------------------------------------------------------------
// triggers
// ---------------------------------------------------------------------------

/// What can start a rule on a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    RandomTick = 0,
    NeighborChange = 1,
    Click = 2,
    Break = 3,
    Place = 4,
    Touch = 5,
}

pub const TRIGGERS: [Trigger; 6] =
    [Trigger::RandomTick, Trigger::NeighborChange, Trigger::Click, Trigger::Break, Trigger::Place, Trigger::Touch];

impl Trigger {
    pub fn name(self) -> &'static str {
        match self {
            Trigger::RandomTick => "on_random_tick",
            Trigger::NeighborChange => "on_neighbor_change",
            Trigger::Click => "on_click",
            Trigger::Break => "on_break",
            Trigger::Place => "on_place",
            Trigger::Touch => "on_touch",
        }
    }
    pub fn from_name(s: &str) -> Option<Trigger> {
        TRIGGERS.iter().copied().find(|t| t.name() == s)
    }
    /// Does the trigger know who caused it (so actions can change that entity)?
    pub fn has_actor(self) -> bool {
        functions::find(self.name()).is_some_and(|f| f.actor)
    }
}

/// Triggers that are in the shared table but cannot be used on blocks yet.
pub fn planned_block_triggers() -> Vec<&'static str> {
    functions::FUNCTIONS.iter().filter(|f| f.kind == Kind::Trigger && !f.built.contains(&Target::Block)).map(|f| f.name).collect()
}

/// The rule lists of one block type, one per trigger.
#[derive(Clone, Default, Debug)]
pub struct TriggerRules([Vec<Rule>; 6]);

impl TriggerRules {
    pub fn get(&self, t: Trigger) -> &Vec<Rule> {
        &self.0[t as usize]
    }
    pub fn set(&mut self, t: Trigger, rules: Vec<Rule>) {
        self.0[t as usize] = rules;
    }
    pub fn any(&self, t: Trigger) -> bool {
        !self.0[t as usize].is_empty()
    }
    /// Has rules for any trigger.
    pub fn any_rules(&self) -> bool {
        self.0.iter().any(|v| !v.is_empty())
    }
}

pub const RULE_KEYS: &[Field] = &[
    Field { name: "when", ty: "table of conditions", default: "{}", doc: "All conditions must hold (see the function table). Leave it out to always match." },
    Field { name: "chance", ty: "number 0 to 1", default: "1.0", doc: "Probability that the rule fires when the conditions hold." },
    Field { name: "actor", ty: "text", default: "anyone", doc: "Only for triggers that know who caused them (`on_click`, `on_touch`, `on_break`, `on_place`): `\"0\"` means only the character." },
    Field { name: "do", ty: "table with one action", default: "required", doc: "What happens. Exactly one action per rule; write several rules for several effects. Arguments are written as one text (`place_block = \"stone 0 1 0\"`)." },
];

/// Built-in tags every block has without declaring them.
pub const BUILTIN_TAGS: &[(&str, &str)] = &[
    ("transparent", "does not hide neighbouring faces (air, glass, models)"),
    ("solid", "blocks movement"),
];

/// A tag is lowercase letters, digits and `_`. In rules and commands it is always written with a
/// `#`, and entities have 12-character ids, so a tag never needs to avoid looking like either.
pub fn valid_tag(t: &str) -> Result<(), String> {
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(format!("tag '{t}' may only use a-z, 0-9 and _"));
    }
    Ok(())
}

/// The part of the generated reference that describes rules.
pub fn reference_markdown(table: impl Fn(&[Field]) -> String) -> String {
    let mut s = String::from("\n### Rules\n\n");
    s += "A rule is a trigger, optional conditions and one action:\n\n```toml\n[[on_random_tick]]\nwhen   = { adjacent_to = \"#grass_like\", above = \"#transparent\" }\nchance = 0.05\ndo     = { become = \"phaneuron:grass\" }\n```\n\n";
    s += "The trigger is the name of the list (`on_random_tick`, `on_neighbor_change`, `on_click`, `on_break`, `on_place`, `on_touch`). Keys of one rule:\n\n";
    s += &table(RULE_KEYS);
    s += "\nEvery trigger, condition and action is listed in the function table below, with what it works on and what already works. ";
    s += "A *block* is written like block ids elsewhere: `\"stone\"` (your namespace, then the base game) or `\"gems:ruby\"`. ";
    s += "A *#tag* matches every block that lists it in `tags`. Built-in tags: ";
    s += &BUILTIN_TAGS.iter().map(|(n, d)| format!("`#{n}` ({d})")).collect::<Vec<_>>().join(", ");
    s += ".\n\nA rule with a mistake (unknown or planned function, unknown block, bad number) is skipped and reported in `log.txt` with file and line; the block itself still loads.\n\n";
    s += "### Console: `/exe` and `/clear`\n\n";
    s += "The console uses the same functions. `/exe [target] [trigger] [conditions] [action]` gives one thing a rule that is not in its file:\n\n";
    s += "```\n/exe 0 55 9 on_touch=0 tp=0,80,0        the block at 0 55 9 teleports the character that touches it\n/exe 0 55 9 on_break chance=0.5 become=sand  breaking it leaves sand half of the time\n/exe 0 55 9 become=stone                    no trigger: do it now\n/exe 0 55 9 list                            show the rules of the block\n/exe 0 55 9 restore                         switch the file rules back on after /clear\n/clear [target]                             remove all rules (file rules are switched off for that one block)\n/clear custom [target]                      remove only the rules added with /exe\n```\n\n";
    s += "- The **target** is everything before the first function name: three numbers (or `~`) are a block, `0` is the character, a 12-character id is an entity. Leave it out and the character is meant when the functions can work on entities; otherwise the command says \"no valid target\".\n";
    s += "- Which part is the trigger, a condition or the action is decided by the **name**, not by the position, so the order does not matter and anything can be left out. Without a trigger the action runs once, now.\n";
    s += "- Arguments follow `=`; several values are separated by commas (`tp=0,80,0`) or written in quotes. A trigger's value says who may trigger it (`on_touch=0`).\n";
    s += "- Rules added with `/exe` belong to that one block, are saved with the world, and disappear when the block there is broken or replaced.\n";
    s += "- A function that cannot work on the target (`on_break` on an entity) is refused with \"cannot be applied to ...\"; a planned one with \"planned but not built yet (needs ...)\".\n";
    s += &functions::reference_markdown();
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

#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    AdjacentTo(Matcher),
    Above(Matcher),
    Below(Matcher),
    /// The block itself has the tag.
    HasTag(Matcher),
    /// Hours of the day, `from` to `to`; wraps over midnight when `from > to`.
    TimeOfDay(f32, f32),
    InDimension(String),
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

/// One coordinate of a teleport: a number, or `~` / `~n` relative to where the entity is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coord {
    Abs(f32),
    Rel(f32),
}

impl Coord {
    fn parse(s: &str) -> Option<Coord> {
        let v = if let Some(rest) = s.strip_prefix('~') {
            Coord::Rel(if rest.is_empty() { 0.0 } else { rest.parse::<f32>().ok()? })
        } else {
            Coord::Abs(s.parse::<f32>().ok()?)
        };
        let n = match v {
            Coord::Abs(n) | Coord::Rel(n) => n,
        };
        n.is_finite().then_some(v)
    }
    fn at(self, current: f32) -> f32 {
        match self {
            Coord::Abs(n) => n,
            Coord::Rel(n) => current + n,
        }
    }
}

/// Where `tp` sends someone. Without `y` the surface at x, z is meant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TpTarget {
    pub x: Coord,
    pub y: Option<Coord>,
    pub z: Coord,
}

pub const TP_USAGE: &str = "Usage: tp x y z  or  tp x z   (numbers in world units, ~ is relative)";

impl TpTarget {
    pub fn parse<S: AsRef<str>>(args: &[S]) -> Result<TpTarget, String> {
        let a: Vec<Option<Coord>> = args.iter().map(|s| Coord::parse(s.as_ref())).collect();
        if a.iter().any(|c| c.is_none()) {
            return Err(TP_USAGE.into());
        }
        match a.as_slice() {
            [Some(x), Some(y), Some(z)] => Ok(TpTarget { x: *x, y: Some(*y), z: *z }),
            [Some(x), Some(z)] => Ok(TpTarget { x: *x, y: None, z: *z }),
            _ => Err(TP_USAGE.into()),
        }
    }
    /// The destination for someone standing at `cur`; `None` for y means "the surface".
    pub fn resolve(&self, cur: Vec3) -> (f32, Option<f32>, f32) {
        (self.x.at(cur.x), self.y.map(|y| y.at(cur.y)), self.z.at(cur.z))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Become(u16),
    Move(Dir),
    /// (field, value index) pairs, checked against the block's own states when compiled.
    SetState(Vec<(String, u16)>),
    /// Step the field to its next value, wrapping.
    ToggleState(String),
    PlaceBlock { id: u16, off: [i32; 3] },
    BreakBlock { off: [i32; 3] },
    /// Teleport whoever triggered the rule.
    Tp(TpTarget),
    /// Hurt whoever triggered the rule, directly (stats are ignored).
    Damage(f32),
    /// Create an entity of a type at an offset from the block.
    Spawn { def: u16, off: [i32; 3] },
    /// Heal whoever triggered the rule.
    Regen(f32),
}

/// Who may trigger a rule that knows who caused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorFilter {
    Any,
    /// Only the character the player controls (`0`).
    Character,
}

/// Who caused a trigger. Only the character exists until entities are built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    Character,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub when: Vec<Cond>,
    pub chance: f32,
    pub actor: ActorFilter,
    pub action: Action,
}

/// What a rule wants done outside the world; the game applies it.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Teleport(TpTarget),
    Damage(f32),
    Heal(f32),
    /// Create an entity of this type with its feet at `at` (world units).
    Spawn { def: u16, at: Vec3 },
    /// Commands on other entities, by instance id.
    DamageEntities(Vec<String>, f32),
    HealEntities(Vec<String>, f32),
    SetNoAi(Vec<String>, bool),
}

// ---------------------------------------------------------------------------
// compiling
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

/// Split arguments written as one text: separated by commas or spaces.
pub fn split_args(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(String::from).collect()
}

fn args_of(v: &toml::Value, what: &str) -> Result<Vec<String>, String> {
    Ok(match v {
        toml::Value::String(s) => split_args(s),
        toml::Value::Integer(i) => vec![i.to_string()],
        toml::Value::Float(f) => vec![f.to_string()],
        toml::Value::Boolean(b) => vec![b.to_string()],
        toml::Value::Array(a) => {
            let mut out = Vec::new();
            for x in a {
                out.extend(args_of(x, what)?);
            }
            out
        }
        _ => return Err(format!("{what} must be text or numbers")),
    })
}

fn one_arg(args: &[String], what: &str, hint: &str) -> Result<String, String> {
    match args {
        [a] => Ok(a.clone()),
        _ => Err(format!("{what} needs exactly one value, {hint}")),
    }
}

fn offset_of(args: &[String], what: &str) -> Result<[i32; 3], String> {
    match args {
        [] => Ok([0, 1, 0]),
        [x, y, z] => {
            let p = |s: &String| s.parse::<i32>().ok().filter(|v| v.abs() <= 64);
            match (p(x), p(y), p(z)) {
                (Some(x), Some(y), Some(z)) => Ok([x, y, z]),
                _ => Err(format!("{what}: the offset must be three whole numbers up to 64, like `0 1 0`")),
            }
        }
        _ => Err(format!("{what}: write the offset as three numbers, like `0 1 0`, or leave it out for directly above")),
    }
}

fn time_range(text: &str, what: &str) -> Result<(f32, f32), String> {
    match text {
        "day" => return Ok((6.0, 18.0)),
        "night" => return Ok((18.0, 6.0)),
        _ => {}
    }
    let bad = || format!("{what}: time_of_day must be `day`, `night` or hours like `20-23.5`");
    let (a, b) = text.split_once('-').ok_or_else(bad)?;
    let (a, b) = (a.trim().parse::<f32>().map_err(|_| bad())?, b.trim().parse::<f32>().map_err(|_| bad())?);
    if !(0.0..=24.0).contains(&a) || !(0.0..=24.0).contains(&b) {
        return Err(bad());
    }
    Ok((a, b))
}

/// Check an action's name for use in a rule with or without an actor.
pub fn check_action(name: &str, has_actor: bool) -> Result<&'static functions::Function, String> {
    let Some(func) = functions::find(name) else {
        return Err(functions::check(name, Target::Block).unwrap_err());
    };
    if func.kind != Kind::Action {
        return Err(format!("'{name}' is a {}, not an action", func.kind.word()));
    }
    if func.targets.contains(&Target::Block) {
        return if func.built.contains(&Target::Block) { Ok(func) } else { Err(functions::not_built(func, Target::Block)) };
    }
    if func.targets.contains(&Target::Entity) {
        if !func.built.contains(&Target::Entity) {
            return Err(functions::not_built(func, Target::Entity));
        }
        if !has_actor {
            return Err(format!(
                "'{name}' needs an entity to act on: use it with a trigger that knows who caused it (on_click, on_touch, on_break, on_place)"
            ));
        }
        return Ok(func);
    }
    Err(format!("'{name}' cannot be applied to a block"))
}

/// Compile one rule table (`when`, `chance`, `actor`, `do`). `trigger` is `None` for a rule that
/// is run once at once (`/exe` without a trigger). `label` names the rule in messages.
pub fn compile_rule(
    entry: &toml::Table,
    ns: &str,
    reg: &Registry,
    own: &BlockStates,
    trigger: Option<Trigger>,
    label: &str,
) -> Result<Rule, String> {
    let what = label.to_string();
    let has_actor = trigger.is_some_and(|t| t.has_actor());

    let actor = match entry.get("actor") {
        None => ActorFilter::Any,
        Some(v) => {
            if !has_actor {
                return Err(format!("{what}: 'actor' only works with a trigger that knows who caused it (on_click, on_touch, on_break, on_place)"));
            }
            match v.as_str() {
                Some("0") => ActorFilter::Character,
                _ => return Err(format!("{what}: 'actor' can only be \"0\" (the character) until entities exist (step 3)")),
            }
        }
    };

    let mut when = Vec::new();
    if let Some(w) = entry.get("when") {
        let t = w.as_table().ok_or_else(|| format!("{what}: 'when' must be a table, like {{ above = \"air\" }}"))?;
        for (k, v) in t {
            if k == "chance" {
                return Err(format!("{what}: 'chance' goes next to 'when', not inside it"));
            }
            let func = functions::check(k, Target::Block).map_err(|e| format!("{what}: {e}"))?;
            if func.kind != Kind::Condition {
                return Err(format!("{what}: '{k}' is a {}, not a condition", func.kind.word()));
            }
            let text = args_of(v, &format!("{what}: '{k}'"))?.join(" ");
            let m = || matcher(&text, ns, reg, &what);
            when.push(match k.as_str() {
                "adjacent_to" => Cond::AdjacentTo(m()?),
                "above" => Cond::Above(m()?),
                "below" => Cond::Below(m()?),
                "has_tag" => {
                    if !text.starts_with('#') {
                        return Err(format!("{what}: has_tag needs a tag written with #, like `#grass_like`"));
                    }
                    Cond::HasTag(m()?)
                }
                "time_of_day" => {
                    let (a, b) = time_range(&text, &what)?;
                    Cond::TimeOfDay(a, b)
                }
                "in_dimension" => {
                    if text.is_empty() {
                        return Err(format!("{what}: in_dimension needs a dimension id, like `phaneuron:base`"));
                    }
                    Cond::InDimension(text)
                }
                other => return Err(format!("{what}: the condition '{other}' has no code yet")),
            });
        }
    }

    let chance = match entry.get("chance") {
        None => 1.0,
        Some(v) => {
            let c = v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()));
            match c {
                Some(c) if (0.0..=1.0).contains(&c) => c as f32,
                _ => return Err(format!("{what}: 'chance' must be a number from 0 to 1")),
            }
        }
    };

    let Some(d) = entry.get("do") else { return Err(format!("{what}: missing 'do'")) };
    let Some(d) = d.as_table() else {
        return Err(format!("{what}: 'do' must be a table with one action, like {{ become = \"dirt\" }}"));
    };
    if d.len() != 1 {
        return Err(format!("{what}: 'do' needs exactly one action (found {}). Write one rule per effect", d.len()));
    }
    let (name, val) = d.iter().next().unwrap();
    check_action(name, has_actor).map_err(|e| format!("{what}: {e}"))?;
    let aw = format!("{what}: '{name}'");
    let action = match name.as_str() {
        "become" => {
            let target = one_arg(&args_of(val, &aw)?, &aw, "a block like `\"stone\"`")?;
            match reg.resolve(&target, ns) {
                Some(id) => Action::Become(id),
                None => return Err(format!("{what}: 'become' names an unknown block '{target}'")),
            }
        }
        "move" => {
            let word = one_arg(&args_of(val, &aw)?, &aw, "one of down, up, north, east, south, west")?;
            match Dir::parse(&word) {
                Some(d) => Action::Move(d),
                None => return Err(format!("{what}: 'move' needs one of down, up, north, east, south, west (found '{word}')")),
            }
        }
        "set_state" => {
            let pairs: Vec<(String, String)> = match val {
                toml::Value::Table(t) => {
                    let mut out = Vec::new();
                    for (field, v) in t {
                        out.push((field.clone(), args_of(v, &aw)?.join(" ")));
                    }
                    out
                }
                toml::Value::String(s) => {
                    let mut out = Vec::new();
                    for part in split_args(s) {
                        let (k, v) = part.split_once('=').ok_or_else(|| format!("{aw} needs field=value pairs, like `open=yes`"))?;
                        out.push((k.to_string(), v.to_string()));
                    }
                    out
                }
                _ => return Err(format!("{aw} must be a table or field=value pairs, like `open=yes`")),
            };
            if pairs.is_empty() {
                return Err(format!("{aw} is empty"));
            }
            let mut out = Vec::new();
            for (field, word) in pairs {
                match own.index_of(&field, &word) {
                    Some(i) => out.push((field, i)),
                    None => return Err(format!("{what}: this block has no state '{field}' with the value '{word}'")),
                }
            }
            Action::SetState(out)
        }
        "toggle_state" => {
            let field = one_arg(&args_of(val, &aw)?, &aw, "a state field name")?;
            if own.get(0, &field).is_none() {
                return Err(format!("{what}: this block has no state field '{field}'"));
            }
            Action::ToggleState(field)
        }
        "place_block" => {
            let args = args_of(val, &aw)?;
            let Some((first, rest)) = args.split_first() else { return Err(format!("{aw} needs a block")) };
            let id = reg.resolve(first, ns).ok_or_else(|| format!("{what}: 'place_block' names an unknown block '{first}'"))?;
            if id == 0 {
                return Err(format!("{what}: 'place_block' cannot place air; use break_block"));
            }
            Action::PlaceBlock { id, off: offset_of(rest, &aw)? }
        }
        "break_block" => Action::BreakBlock { off: offset_of(&args_of(val, &aw)?, &aw)? },
        "tp" => Action::Tp(TpTarget::parse(&args_of(val, &aw)?).map_err(|e| format!("{what}: {e}"))?),
        "spawn" => {
            let args = args_of(val, &aw)?;
            let Some((first, rest)) = args.split_first() else { return Err(format!("{aw} needs an entity type, like `dummy`")) };
            let def = reg.entities.resolve(first, ns).ok_or_else(|| format!("{what}: 'spawn' names an unknown entity type '{first}'"))?;
            Action::Spawn { def, off: offset_of(rest, &aw)? }
        }
        "damage" | "regen" => {
            let word = one_arg(&args_of(val, &aw)?, &aw, "a number, like 10")?;
            let amount = word.parse::<f32>().ok().filter(|a| a.is_finite() && *a >= 0.0);
            let Some(amount) = amount else { return Err(format!("{what}: '{name}' needs a number of 0 or more (found '{word}')")) };
            if name == "damage" { Action::Damage(amount) } else { Action::Regen(amount) }
        }
        other => return Err(format!("{what}: the action '{other}' has no code yet")),
    };
    Ok(Rule { when, chance, actor, action })
}

/// Compile the entries of one trigger key of one block file. A broken rule is logged with its
/// file and line and skipped; the other rules and the block itself still load.
pub fn compile(trigger: Trigger, shown: &str, text: &str, ns: &str, reg: &Registry, own: &BlockStates, value: &toml::Value) -> Vec<Rule> {
    let key = trigger.name();
    let line = schema::line_of_key(text, key).map(|l| l + 1).unwrap_or(1);
    let entries: Vec<&toml::Value> = match value {
        toml::Value::Array(a) => a.iter().collect(),
        t @ toml::Value::Table(_) => vec![t],
        _ => {
            log_error!("{shown}:{line}: {key} must be a list of rules, written [[{key}]]");
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let Some(t) = e.as_table() else {
            log_error!("{shown}:{line}: {key} rule {} is not a table", i + 1);
            continue;
        };
        schema::check_names(shown, text, t, &RULE_KEYS.iter().map(|f| f.name).collect::<Vec<_>>());
        match compile_rule(t, ns, reg, own, Some(trigger), &format!("{key} rule {}", i + 1)) {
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

fn cond_holds(world: &World, reg: &Registry, pos: [i32; 3], id: u16, c: &Cond) -> bool {
    let [x, y, z] = pos;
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
        Cond::HasTag(m) => m.matches(reg, id),
        Cond::TimeOfDay(from, to) => {
            let h = world.hour();
            if from <= to {
                h >= *from && h < *to
            } else {
                h >= *from || h < *to
            }
        }
        Cond::InDimension(d) => world.dimension_id() == d,
    }
}

/// The rules that apply to the block `id` at `pos` for a trigger: the ones from its file (unless
/// they were switched off for this block with `/clear`) and the ones added with `/exe`.
pub fn rules_for(world: &World, pos: [i32; 3], id: u16, trigger: Trigger) -> Vec<Rule> {
    let mut out = Vec::new();
    let custom = world.custom.get(pos).filter(|c| c.block == id);
    if !custom.is_some_and(|c| c.file_rules_off) {
        if let Some(info) = world.registry.blocks.get(id as usize) {
            out.extend(info.rules.get(trigger).iter().cloned());
        }
    }
    if let Some(c) = custom {
        out.extend(c.rules_for(trigger));
    }
    out
}

/// A cheap check for "does this block have any rule for this trigger?".
pub fn has_rules(world: &World, pos: [i32; 3], id: u16, trigger: Trigger) -> bool {
    let custom = world.custom.get(pos).filter(|c| c.block == id);
    let file = world.registry.blocks.get(id as usize).is_some_and(|b| b.rules.any(trigger)) && !custom.is_some_and(|c| c.file_rules_off);
    file || custom.is_some_and(|c| c.has(trigger))
}

fn cell_at(world: &World, p: [i32; 3]) -> Option<u16> {
    world.cell_loaded(p[0], p[1], p[2]).then(|| world.get(p[0], p[1], p[2]))
}

/// Do one action. Returns the chunks that changed.
fn apply(world: &mut World, reg: &Registry, pos: [i32; 3], id: u16, action: &Action, fx: &mut Vec<Effect>) -> Vec<ChunkKey> {
    let [x, y, z] = pos;
    match action {
        Action::Become(b) => world.set_cell(x, y, z, Cell { id: *b, state: 0 }),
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
            changed
        }
        Action::SetState(pairs) => {
            let Some(info) = reg.blocks.get(id as usize) else { return Vec::new() };
            let mut s = world.state(x, y, z);
            for (field, v) in pairs {
                s = info.states.set(s, field, *v);
            }
            world.set_cell(x, y, z, Cell { id, state: s })
        }
        Action::ToggleState(field) => {
            let Some(info) = reg.blocks.get(id as usize) else { return Vec::new() };
            let s = world.state(x, y, z);
            let Some(cur) = info.states.get(s, field) else { return Vec::new() };
            // the next value, wrapping: try cur+1 and fall back to 0 when set() clamps
            let next = info.states.set(s, field, cur + 1);
            let next = if info.states.get(next, field) == Some(cur) { info.states.set(s, field, 0) } else { next };
            world.set_cell(x, y, z, Cell { id, state: next })
        }
        Action::PlaceBlock { id: b, off } => {
            let t = [x + off[0], y + off[1], z + off[2]];
            if cell_at(world, t) != Some(0) {
                return Vec::new();
            }
            world.set_cell(t[0], t[1], t[2], Cell { id: *b, state: 0 })
        }
        Action::BreakBlock { off } => {
            let t = [x + off[0], y + off[1], z + off[2]];
            if t[1] <= 0 || cell_at(world, t).is_none_or(|b| b == 0) {
                return Vec::new();
            }
            world.set_cell(t[0], t[1], t[2], Cell::default())
        }
        Action::Tp(t) => {
            fx.push(Effect::Teleport(*t));
            Vec::new()
        }
        Action::Damage(a) => {
            fx.push(Effect::Damage(*a));
            Vec::new()
        }
        Action::Spawn { def, off } => {
            fx.push(Effect::Spawn { def: *def, at: crate::assembly::cell_feet([x + off[0], y + off[1], z + off[2]]) });
            Vec::new()
        }
        Action::Regen(a) => {
            fx.push(Effect::Heal(*a));
            Vec::new()
        }
    }
}

/// Run a list of rules for the block `id` at `pos`: every rule whose actor, conditions and
/// chance fit fires, in order. If a rule changed the block itself, the rest are skipped (they
/// belonged to the block that was there), except after `on_break`, where the block is already gone.
pub fn run_list(
    world: &mut World,
    pos: [i32; 3],
    id: u16,
    trigger: Option<Trigger>,
    rules: &[Rule],
    rng: &mut Rng,
    actor: Option<Actor>,
    fx: &mut Vec<Effect>,
) -> Vec<ChunkKey> {
    let reg = world.registry.clone();
    let mut changed = Vec::new();
    for rule in rules {
        if trigger != Some(Trigger::Break) && world.get(pos[0], pos[1], pos[2]) != id {
            break;
        }
        match (rule.actor, actor) {
            (ActorFilter::Character, a) if a != Some(Actor::Character) => continue,
            _ => {}
        }
        if !rule.when.iter().all(|c| cond_holds(world, &reg, pos, id, c)) {
            continue;
        }
        if rule.chance < 1.0 && rng.unit() >= rule.chance {
            continue;
        }
        changed.extend(apply(world, &reg, pos, id, &rule.action, fx));
    }
    changed.sort_unstable();
    changed.dedup();
    changed
}

/// Run one trigger on the block that is at `pos` now.
pub fn run_trigger(world: &mut World, pos: [i32; 3], rng: &mut Rng, trigger: Trigger, actor: Option<Actor>, fx: &mut Vec<Effect>) -> Vec<ChunkKey> {
    let id = world.get(pos[0], pos[1], pos[2]);
    let rules = rules_for(world, pos, id, trigger);
    if rules.is_empty() {
        return Vec::new();
    }
    run_list(world, pos, id, Some(trigger), &rules, rng, actor, fx)
}

/// Run the random-tick rules of the block at one position. Returns the chunks that changed.
#[cfg(test)]
pub fn tick_cell(world: &mut World, x: i32, y: i32, z: i32, rng: &mut Rng) -> Vec<ChunkKey> {
    run_trigger(world, [x, y, z], rng, Trigger::RandomTick, None, &mut Vec::new())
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

/// Run the `on_neighbor_change` rules of every block whose update is due.
pub fn run_scheduled(world: &mut World, rng: &mut Rng) -> Outcome {
    let mut out = Outcome::default();
    for [x, y, z] in world.take_due_updates(MAX_UPDATES_PER_TICK) {
        if crate::assembly::should_fall(world, x, y, z) {
            out.falls.push([x, y, z]);
            continue;
        }
        out.changed.extend(run_trigger(world, [x, y, z], rng, Trigger::NeighborChange, None, &mut Vec::new()));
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
                let pos = [x, y, z];
                let falls = world.registry.blocks.get(id as usize).is_some_and(|b| b.fall);
                if !falls && !has_rules(world, pos, id, Trigger::RandomTick) {
                    continue;
                }
                if crate::assembly::should_fall(world, x, y, z) {
                    // the safety net: a block left hanging (updates are not saved) is found here
                    out.falls.push(pos);
                    continue;
                }
                out.changed.extend(run_trigger(world, pos, rng, Trigger::RandomTick, None, &mut Vec::new()));
            }
        }
    }
    out
}
