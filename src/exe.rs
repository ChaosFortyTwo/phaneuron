//! Rules added from the console: `/exe` and `/clear`.
//!
//! `/exe [target] [trigger] [conditions] [action]` builds exactly the rule a block file would
//! contain (it goes through `rules::compile_rule`), so the console and the files cannot disagree.
//! Which word is the trigger, a condition or the action is decided by its name in the shared
//! function table (`functions.rs`), not by its position.
//!
//! Rules added to a block are kept in `CustomStore`, saved in `rules.toml` as the text that was
//! typed (so they are checked again against whatever the game knows when the world loads), and
//! forgotten when the block at that position is broken or replaced.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::assets::BASE_NAMESPACE;
use crate::blocks::Registry;
use crate::functions::{self, Kind, Target};
use crate::rules::{self, Effect, Rng, Rule, Trigger};
use crate::world::{ChunkKey, World};

/// Words that are not functions but are understood by `/exe`.
pub const KEYWORDS: &[&str] = &["list", "restore"];

// ---------------------------------------------------------------------------
// the store
// ---------------------------------------------------------------------------

/// What `/exe` added to one block.
pub struct CustomBlock {
    /// The block this was added to; the rules are ignored (and dropped) if the block changes.
    pub block: u16,
    /// `/clear` switched off the rules from the block's file for this one block.
    pub file_rules_off: bool,
    /// The `/exe` texts (without the target), as typed.
    pub lines: Vec<String>,
    rules: Vec<(Trigger, Rule)>,
}

impl CustomBlock {
    pub fn rules_for(&self, t: Trigger) -> Vec<Rule> {
        self.rules.iter().filter(|(x, _)| *x == t).map(|(_, r)| r.clone()).collect()
    }
    pub fn has(&self, t: Trigger) -> bool {
        self.rules.iter().any(|(x, _)| *x == t)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SavedBlock {
    pub at: [i32; 3],
    /// The block's full id, e.g. `phaneuron:stone`.
    pub block: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub file_rules_off: bool,
    #[serde(default)]
    pub lines: Vec<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Deserialize, Default)]
pub struct RulesFile {
    #[serde(default)]
    pub block: Vec<SavedBlock>,
}

#[derive(Default)]
pub struct CustomStore {
    blocks: HashMap<[i32; 3], CustomBlock>,
    /// Saved entries whose block is not installed: kept and written back unchanged.
    dormant: Vec<SavedBlock>,
    dirty: bool,
}

impl CustomStore {
    pub fn get(&self, pos: [i32; 3]) -> Option<&CustomBlock> {
        self.blocks.get(&pos)
    }
    /// The block at `pos` changed: everything that was added to it goes away.
    pub fn remove(&mut self, pos: [i32; 3]) {
        if self.blocks.remove(&pos).is_some() {
            self.dirty = true;
        }
    }
    fn entry(&mut self, pos: [i32; 3], block: u16) -> &mut CustomBlock {
        if self.blocks.get(&pos).is_some_and(|c| c.block != block) {
            self.blocks.remove(&pos);
        }
        self.dirty = true;
        self.blocks.entry(pos).or_insert(CustomBlock { block, file_rules_off: false, lines: Vec::new(), rules: Vec::new() })
    }
    pub fn add(&mut self, pos: [i32; 3], block: u16, line: String, rules: Vec<(Trigger, Rule)>) {
        let e = self.entry(pos, block);
        e.lines.push(line);
        e.rules.extend(rules);
    }
    /// Remove the rules added with `/exe`; returns how many `/exe` lines were removed.
    pub fn clear_custom(&mut self, pos: [i32; 3]) -> usize {
        let Some(e) = self.blocks.get_mut(&pos) else { return 0 };
        let n = e.lines.len();
        e.lines.clear();
        e.rules.clear();
        if !e.file_rules_off {
            self.blocks.remove(&pos);
        }
        if n > 0 {
            self.dirty = true;
        }
        n
    }
    pub fn set_file_rules_off(&mut self, pos: [i32; 3], block: u16, off: bool) {
        if off {
            self.entry(pos, block).file_rules_off = true;
        } else if let Some(e) = self.blocks.get_mut(&pos) {
            e.file_rules_off = false;
            self.dirty = true;
            if e.lines.is_empty() {
                self.blocks.remove(&pos);
            }
        }
    }
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Everything to write to `rules.toml`, in a stable order.
    pub fn to_saved(&self, reg: &Registry) -> Vec<SavedBlock> {
        let mut out: Vec<SavedBlock> = self
            .blocks
            .iter()
            .filter_map(|(at, c)| {
                let name = reg.blocks.get(c.block as usize)?.id.clone();
                Some(SavedBlock { at: *at, block: name, file_rules_off: c.file_rules_off, lines: c.lines.clone() })
            })
            .collect();
        out.sort_by_key(|s| s.at);
        out.extend(self.dormant.iter().cloned());
        out
    }

    /// Fill the store from a loaded `rules.toml`. A line that does not compile any more (a removed
    /// mod, a renamed function) stays in the file but does nothing, with a warning.
    pub fn load(&mut self, saved: Vec<SavedBlock>, reg: &Registry) {
        for s in saved {
            let Some(id) = reg.resolve(&s.block, BASE_NAMESPACE) else {
                log_warn!("rules.toml: the block '{}' at {} {} {} is not installed; its custom rules are kept but do nothing", s.block, s.at[0], s.at[1], s.at[2]);
                self.dormant.push(s);
                continue;
            };
            let mut rules = Vec::new();
            for line in &s.lines {
                match compile_line(reg, id, line) {
                    Ok(b) => rules.extend(b.rules.into_iter().map(|r| (b.trigger.unwrap_or(Trigger::Click), r))),
                    Err(e) => log_warn!("rules.toml: '{line}' at {} {} {}: {e}. The line is kept but does nothing.", s.at[0], s.at[1], s.at[2]),
                }
            }
            self.blocks.insert(s.at, CustomBlock { block: id, file_rules_off: s.file_rules_off, lines: s.lines, rules });
        }
    }
}

// ---------------------------------------------------------------------------
// parsing
// ---------------------------------------------------------------------------

/// Split a line into words; text in double quotes stays together (the quotes are dropped).
pub fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut started = false;
    for c in line.chars() {
        match c {
            '"' => {
                in_quote = !in_quote;
                started = true;
            }
            c if c.is_whitespace() && !in_quote => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if in_quote {
        return Err("a quote was opened but never closed".into());
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clause {
    pub name: String,
    pub value: Option<String>,
}

impl Clause {
    /// The text that was typed, written so that `tokenize` reads it back the same.
    pub fn text(&self) -> String {
        match &self.value {
            None => self.name.clone(),
            Some(v) if v.chars().any(char::is_whitespace) => format!("{}=\"{}\"", self.name, v),
            Some(v) => format!("{}={}", self.name, v),
        }
    }
}

fn clause_name(token: &str) -> &str {
    token.split('=').next().unwrap_or("")
}

fn is_clause(token: &str) -> bool {
    let name = clause_name(token);
    token.contains('=') || functions::find(name).is_some() || KEYWORDS.contains(&name)
}

/// Everything before the first function name is the target; the rest are clauses.
pub fn split_target(tokens: &[String]) -> (Vec<String>, Vec<Clause>) {
    let at = tokens.iter().position(|t| is_clause(t)).unwrap_or(tokens.len());
    let clauses = tokens[at..]
        .iter()
        .map(|t| match t.split_once('=') {
            Some((n, v)) => Clause { name: n.to_string(), value: Some(v.to_string()) },
            None => Clause { name: t.clone(), value: None },
        })
        .collect();
    (tokens[..at].to_vec(), clauses)
}

fn is_instance_id(s: &str) -> bool {
    crate::assembly::valid_id(s)
}

// ---------------------------------------------------------------------------
// targets
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    Block([i32; 3]),
    /// `0`: the character the player controls.
    Character,
    Assembly(String),
    /// One or more entities (by id, type or tag).
    Entities(Vec<String>),
}

/// Says which entities a word names: `None` if it is not about entities at all, else the ids or a
/// message why none match.
pub type EntityLookup<'a> = &'a dyn Fn(&str) -> Option<Result<Vec<String>, String>>;

/// A lookup for worlds without entities.
#[cfg(test)]
pub fn no_entities(_: &str) -> Option<Result<Vec<String>, String>> {
    None
}

pub struct Ctx<'a> {
    /// The cell the player stands in (for `~`).
    pub player_cell: [i32; 3],
    pub assembly_ids: &'a [String],
    pub entities: EntityLookup<'a>,
}

/// What a command line means: who it is about and what is said about them.
pub fn resolve_subject(target: &[String], clauses: &[Clause], ctx: &Ctx) -> Result<Subject, String> {
    match target {
        [] => {
            // the target was left out: the character if the function can work on entities,
            // else the held item (items do not exist yet), else there is no valid target
            let func = clauses.iter().find_map(|c| functions::find(&c.name));
            match func {
                Some(f) if f.targets.contains(&Target::Entity) => Ok(Subject::Character),
                Some(f) if f.targets.contains(&Target::Item) => Err("no valid target: you are not holding an item".into()),
                _ => Err("no valid target".into()),
            }
        }
        [x, y, z] => {
            let one = |s: &str, base: i32| -> Option<i32> {
                match s.strip_prefix('~') {
                    Some("") => Some(base),
                    Some(rest) => rest.parse::<i32>().ok().map(|d| base + d),
                    None => s.parse::<i32>().ok(),
                }
            };
            match (one(x, ctx.player_cell[0]), one(y, ctx.player_cell[1]), one(z, ctx.player_cell[2])) {
                (Some(x), Some(y), Some(z)) => Ok(Subject::Block([x, y, z])),
                _ => Err("a block target is three whole numbers (~ is relative to you), like `0 55 9`".into()),
            }
        }
        [one] => {
            if one == "0" {
                return Ok(Subject::Character);
            }
            if let Some(found) = (ctx.entities)(one) {
                return found.map(Subject::Entities);
            }
            if one.starts_with('#') {
                Err(format!("'{one}': tags as targets need entities (step 3)"))
            } else if is_instance_id(one) {
                if ctx.assembly_ids.iter().any(|a| a == one) {
                    Ok(Subject::Assembly(one.clone()))
                } else {
                    Err(format!("no entity has the id '{one}'"))
                }
            } else {
                Err(format!("'{one}' is not a target: use three numbers (a block), 0 (the character), an entity id or a #tag"))
            }
        }
        _ => Err("a target is three numbers (a block), 0 (the character), an entity id or a #tag".into()),
    }
}

// ---------------------------------------------------------------------------
// building rules from clauses
// ---------------------------------------------------------------------------

pub struct Built {
    pub trigger: Option<Trigger>,
    pub rules: Vec<Rule>,
}

/// The clauses of one `/exe`, sorted by what they are.
struct Classified<'a> {
    trigger: Option<(Trigger, Option<String>)>,
    conditions: Vec<&'a Clause>,
    chance: Option<&'a Clause>,
    actions: Vec<&'a Clause>,
}

/// Check every name against the function table for a block. This needs no block to exist, so
/// "that function is planned" is reported before "there is no block there".
fn classify(clauses: &[Clause]) -> Result<Classified<'_>, String> {
    let mut c = Classified { trigger: None, conditions: Vec::new(), chance: None, actions: Vec::new() };
    for cl in clauses {
        if KEYWORDS.contains(&cl.name.as_str()) {
            return Err(format!("'{}' stands alone: /exe <target> {}", cl.name, cl.name));
        }
        let func = functions::check(&cl.name, Target::Block).or_else(|e| {
            // a property is a known name but not something /exe can set
            match functions::find(&cl.name) {
                Some(f) if f.kind == Kind::Property => Err(format!("'{}' is a property; /exe cannot change properties yet, only add rules", cl.name)),
                Some(f) if f.kind == Kind::Action => Ok(f), // actions are checked with the trigger below
                _ => Err(e),
            }
        })?;
        match func.kind {
            Kind::Trigger => {
                if c.trigger.is_some() {
                    return Err("only one trigger per /exe (use a second /exe for another)".into());
                }
                let t = Trigger::from_name(&cl.name).ok_or_else(|| format!("'{}' has no code yet", cl.name))?;
                if cl.value.is_some() && !t.has_actor() {
                    return Err(format!("'{}' takes no value (it does not know who caused it)", cl.name));
                }
                c.trigger = Some((t, cl.value.clone()));
            }
            Kind::Condition if cl.name == "chance" => c.chance = Some(cl),
            Kind::Condition => {
                if cl.value.is_none() {
                    return Err(format!("'{}' needs a value, like {}={}", cl.name, cl.name, func.params));
                }
                c.conditions.push(cl);
            }
            Kind::Action => c.actions.push(cl),
            Kind::Property => return Err(format!("'{}' is a property; /exe cannot change properties yet", cl.name)),
        }
    }
    let has_actor = c.trigger.as_ref().is_some_and(|(t, _)| t.has_actor());
    for a in &c.actions {
        rules::check_action(&a.name, has_actor)?;
    }
    if c.actions.is_empty() {
        return Err("nothing to do: add an action, like become=stone or tp=0,80,0".into());
    }
    Ok(c)
}

/// Turn clauses into the rules a block file would contain, one per action.
pub fn build_block_rules(reg: &Registry, id: u16, clauses: &[Clause]) -> Result<Built, String> {
    let c = classify(clauses)?;
    let (t, actor_text) = match &c.trigger {
        Some((t, v)) => (Some(*t), v.clone()),
        None => (None, None),
    };
    let mut rules = Vec::new();
    for a in &c.actions {
        let mut entry = toml::Table::new();
        if !c.conditions.is_empty() {
            let mut when = toml::Table::new();
            for cond in &c.conditions {
                when.insert(cond.name.clone(), toml::Value::String(cond.value.clone().unwrap_or_default()));
            }
            entry.insert("when".into(), toml::Value::Table(when));
        }
        if let Some(ch) = c.chance {
            entry.insert("chance".into(), toml::Value::String(ch.value.clone().unwrap_or_default()));
        }
        if let Some(v) = &actor_text {
            entry.insert("actor".into(), toml::Value::String(v.clone()));
        }
        let mut d = toml::Table::new();
        d.insert(a.name.clone(), toml::Value::String(a.value.clone().unwrap_or_default()));
        entry.insert("do".into(), toml::Value::Table(d));
        let own = &reg.blocks[id as usize].states;
        let label = format!("/exe {}", a.name);
        // the label only matters in block files; in the console the message stands alone
        let rule = rules::compile_rule(&entry, BASE_NAMESPACE, reg, own, t, &label)
            .map_err(|e| e.strip_prefix(&format!("{label}: ")).map(String::from).unwrap_or(e))?;
        rules.push(rule);
    }
    Ok(Built { trigger: t, rules })
}

/// Compile one stored `/exe` text (without the target) for a block.
pub fn compile_line(reg: &Registry, id: u16, line: &str) -> Result<Built, String> {
    let tokens = tokenize(line)?;
    let (target, clauses) = split_target(&tokens);
    if !target.is_empty() {
        return Err("a stored line must not contain a target".into());
    }
    build_block_rules(reg, id, &clauses)
}

// ---------------------------------------------------------------------------
// the commands
// ---------------------------------------------------------------------------

#[derive(Default, Debug)]
pub struct Report {
    pub lines: Vec<String>,
    pub changed: Vec<ChunkKey>,
    pub effects: Vec<Effect>,
}

impl Report {
    fn say(text: impl Into<String>) -> Report {
        Report { lines: vec![text.into()], ..Report::default() }
    }
}

pub const EXE_USAGE: &str = "Usage: /exe [target] [trigger] [conditions] [action]   e.g. /exe 0 55 9 on_touch=0 tp=0,80,0   (see /help)";

fn pos_text(p: [i32; 3]) -> String {
    format!("{} {} {}", p[0], p[1], p[2])
}

/// `/exe ...` (`tokens` are the words after `/exe`).
pub fn exe(world: &mut World, rng: &mut Rng, ctx: &Ctx, tokens: &[String]) -> Result<Report, String> {
    let (target, clauses) = split_target(tokens);
    if clauses.is_empty() {
        return Err(EXE_USAGE.into());
    }
    match resolve_subject(&target, &clauses, ctx)? {
        Subject::Block(pos) => exe_block(world, rng, pos, &clauses),
        Subject::Character => exe_character(&clauses),
        Subject::Entities(ids) => exe_entities(ids, &clauses),
        Subject::Assembly(_) => Err("moving blocks do not take functions yet (planned with entities, step 3)".into()),
    }
}

/// Immediate things that work on entities today: `damage`, `regen` and the `no_ai` switch.
fn exe_entities(ids: Vec<String>, clauses: &[Clause]) -> Result<Report, String> {
    for c in clauses {
        if KEYWORDS.contains(&c.name.as_str()) {
            return Err(format!("'{}' works on blocks only for now", c.name));
        }
        if c.name != "no_ai" {
            functions::check(&c.name, Target::Entity)?;
        }
    }
    let mut effects = Vec::new();
    for c in clauses {
        match c.name.as_str() {
            "no_ai" => {
                let word = c.value.as_deref().unwrap_or("yes");
                let value = match word {
                    "yes" | "true" | "on" => true,
                    "no" | "false" | "off" => false,
                    other => return Err(format!("no_ai is yes or no (found '{other}')")),
                };
                effects.push(Effect::SetNoAi(ids.clone(), value));
            }
            name @ ("damage" | "regen") => {
                let text = c.value.as_deref().unwrap_or("");
                let amount = text.trim().parse::<f32>().ok().filter(|a| a.is_finite() && *a >= 0.0);
                let Some(amount) = amount else { return Err(format!("'{name}' needs a number of 0 or more, like {name}=10")) };
                effects.push(if name == "damage" { Effect::DamageEntities(ids.clone(), amount) } else { Effect::HealEntities(ids.clone(), amount) });
            }
            "tp" => return Err("'tp' moves the character only for now".into()),
            other => return Err(format!("'{other}' has no code for entities yet")),
        }
    }
    if effects.is_empty() {
        return Err("nothing to do: add an action or switch, like damage=5 or no_ai=yes".into());
    }
    Ok(Report { effects, ..Report::default() })
}

fn exe_block(world: &mut World, rng: &mut Rng, pos: [i32; 3], clauses: &[Clause]) -> Result<Report, String> {
    let [x, y, z] = pos;
    let keyword = matches!(clauses, [only] if KEYWORDS.contains(&only.name.as_str()));
    if !keyword {
        // is it something blocks can do at all? (before looking at the block)
        classify(clauses)?;
    }
    if !world.cell_loaded(x, y, z) {
        return Err(format!("the block at {} is not loaded (or outside the world); go closer", pos_text(pos)));
    }
    let id = world.get(x, y, z);
    if id == 0 {
        return Err(format!("there is no block at {} (air has no rules)", pos_text(pos)));
    }
    let reg = world.registry.clone();
    let name = reg.blocks[id as usize].id.clone();

    if let [only] = clauses {
        match only.name.as_str() {
            "list" => return Ok(list_block(world, pos, id)),
            "restore" => {
                let off = world.custom.get(pos).is_some_and(|c| c.file_rules_off);
                if !off {
                    return Ok(Report::say(format!("The block at {} still has its file rules; nothing to restore.", pos_text(pos))));
                }
                world.custom.set_file_rules_off(pos, id, false);
                return Ok(Report::say(format!("The rules from the file of {name} work again for the block at {}.", pos_text(pos))));
            }
            _ => {}
        }
    }

    let built = build_block_rules(&reg, id, clauses)?;
    match built.trigger {
        Some(t) => {
            let line = clauses.iter().map(Clause::text).collect::<Vec<_>>().join(" ");
            let n = built.rules.len();
            world.custom.add(pos, id, line, built.rules.into_iter().map(|r| (t, r)).collect());
            // a rule for on_neighbor_change should work from now on, without waiting for a change
            if t == Trigger::NeighborChange {
                world.schedule_update(pos);
            }
            Ok(Report {
                lines: vec![
                    format!("Added {n} rule{} to the {name} block at {}.", if n == 1 { "" } else { "s" }, pos_text(pos)),
                    "It stays until the block there is broken or replaced, or /clear.".to_string(),
                ],
                ..Report::default()
            })
        }
        None => {
            let mut fx = Vec::new();
            let changed = rules::run_list(world, pos, id, None, &built.rules, rng, None, &mut fx);
            let said = if changed.is_empty() && fx.is_empty() {
                "Nothing happened (a condition did not hold, or there was nothing to change).".to_string()
            } else {
                format!("Done at {}.", pos_text(pos))
            };
            Ok(Report { lines: vec![said], changed, effects: fx })
        }
    }
}

fn list_block(world: &World, pos: [i32; 3], id: u16) -> Report {
    let info = &world.registry.blocks[id as usize];
    let custom = world.custom.get(pos).filter(|c| c.block == id);
    let off = custom.is_some_and(|c| c.file_rules_off);
    let mut lines = vec![format!("Block at {}: {}", pos_text(pos), info.id)];
    let counts: Vec<String> = rules::TRIGGERS
        .iter()
        .filter(|t| info.rules.any(**t))
        .map(|t| format!("{} x{}", t.name(), info.rules.get(*t).len()))
        .collect();
    let file = if counts.is_empty() { "none".to_string() } else { counts.join(", ") };
    lines.push(format!("  rules from its file: {file}{}", if off { "  (switched off for this block; /exe {pos} restore)".replace("{pos}", &pos_text(pos)) } else { String::new() }));
    match custom.filter(|c| !c.lines.is_empty()) {
        None => lines.push("  rules added with /exe: none".into()),
        Some(c) => {
            lines.push(format!("  rules added with /exe: {}", c.lines.len()));
            lines.extend(c.lines.iter().map(|l| format!("    {l}")));
        }
    }
    Report { lines, ..Report::default() }
}

/// Immediate things that work on the character today (`tp`). Everything else the table refuses
/// with the same message a block file would get.
fn exe_character(clauses: &[Clause]) -> Result<Report, String> {
    let mut effects = Vec::new();
    for c in clauses {
        if KEYWORDS.contains(&c.name.as_str()) {
            return Err(format!("'{}' works on blocks only for now", c.name));
        }
        let func = functions::find(&c.name);
        if func.is_some_and(|f| f.kind == Kind::Property) {
            return Err(format!("'{}' is a property; /exe cannot change properties yet", c.name));
        }
        functions::check(&c.name, Target::Entity)?;
    }
    for c in clauses {
        match (functions::find(&c.name).map(|f| f.kind), c.name.as_str()) {
            (Some(Kind::Action), "tp") => {
                let args = rules::split_args(c.value.as_deref().unwrap_or(""));
                effects.push(Effect::Teleport(rules::TpTarget::parse(&args)?));
            }
            (Some(Kind::Action), name @ ("damage" | "regen")) => {
                let text = c.value.as_deref().unwrap_or("");
                let amount = text.trim().parse::<f32>().ok().filter(|a| a.is_finite() && *a >= 0.0);
                let Some(amount) = amount else { return Err(format!("'{name}' needs a number of 0 or more, like {name}=10")) };
                effects.push(if name == "damage" { Effect::Damage(amount) } else { Effect::Heal(amount) });
            }
            _ => return Err(format!("'{}' has no code for entities yet", c.name)),
        }
    }
    if effects.is_empty() {
        return Err("nothing to do: add an action, like tp=0,80,0 or regen=50".into());
    }
    Ok(Report { effects, ..Report::default() })
}

/// `/clear [custom] [target]` (`tokens` are the words after `/clear`).
pub fn clear(world: &mut World, ctx: &Ctx, tokens: &[String]) -> Result<Report, String> {
    let (custom_only, rest) = match tokens.split_first() {
        Some((first, rest)) if first == "custom" => (true, rest),
        _ => (false, tokens),
    };
    // no target: the character, like /exe
    let subject = if rest.is_empty() { Subject::Character } else { resolve_subject(rest, &[], ctx)? };
    match subject {
        Subject::Character | Subject::Assembly(_) | Subject::Entities(_) => Ok(Report::say("Nothing to clear: characters and entities cannot have rules yet (step 3).")),
        Subject::Block(pos) => {
            let [x, y, z] = pos;
            if !world.cell_loaded(x, y, z) {
                return Err(format!("the block at {} is not loaded (or outside the world); go closer", pos_text(pos)));
            }
            let id = world.get(x, y, z);
            if id == 0 {
                return Err(format!("there is no block at {} (air has no rules)", pos_text(pos)));
            }
            let n = world.custom.clear_custom(pos);
            let custom_text = format!("{n} rule line{} added with /exe", if n == 1 { "" } else { "s" });
            if custom_only {
                return Ok(Report::say(format!("Removed {custom_text} from the block at {}.", pos_text(pos))));
            }
            let has_file = world.registry.blocks[id as usize].rules.any_rules();
            if has_file {
                world.custom.set_file_rules_off(pos, id, true);
                Ok(Report::say(format!(
                    "Removed {custom_text} and switched off the rules from the file for the block at {}. /exe {} restore brings them back.",
                    pos_text(pos),
                    pos_text(pos)
                )))
            } else {
                Ok(Report::say(format!("Removed {custom_text} from the block at {}. Its file has no rules.", pos_text(pos))))
            }
        }
    }
}

/// Break a long message into lines that fit the console.
pub fn wrap_lines(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}
