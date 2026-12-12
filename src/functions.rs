//! The shared pool of functions (plan section 3): one table for every property, trigger,
//! condition and action of the game, whether it works yet or not.
//!
//! This table is the single source for everything that has to know a function's name: the
//! block-file rule parser, the console (`/exe`, `/clear`), the error messages and the generated
//! `docs/REFERENCE.md`. When a later step builds a planned function, it changes one line here
//! (`built`) and writes the code; files and the console then accept it together.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Always on (`hardness`, `fall`).
    Property,
    /// *When* (`on_touch`).
    Trigger,
    /// *If* (`adjacent_to`).
    Condition,
    /// *What happens* (`become`).
    Action,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Property => "property",
            Kind::Trigger => "trigger",
            Kind::Condition => "condition",
            Kind::Action => "action",
        }
    }
}

/// The kinds of thing a function can belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Block,
    Entity,
    Item,
}

impl Target {
    /// With an article, for messages: "a block".
    pub fn a(self) -> &'static str {
        match self {
            Target::Block => "a block",
            Target::Entity => "an entity",
            Target::Item => "an item",
        }
    }
    pub fn plural(self) -> &'static str {
        match self {
            Target::Block => "blocks",
            Target::Entity => "entities",
            Target::Item => "items",
        }
    }
}

#[derive(Debug)]
pub struct Function {
    pub name: &'static str,
    pub kind: Kind,
    /// What the function is meant for. For a trigger or condition: what it can be attached to.
    /// For an action: what it can change (a rule on a block may change the block itself, or an
    /// entity that triggered it).
    pub targets: &'static [Target],
    /// The subset of `targets` for which it works today. Empty: planned, not built yet.
    pub built: &'static [Target],
    /// What a planned function waits for, e.g. "entities (step 3)".
    pub needs: &'static str,
    /// For a trigger: it knows who triggered it (the *actor*), so actions can change that entity.
    pub actor: bool,
    pub params: &'static str,
    pub doc: &'static str,
}

use Kind::*;
use Target::*;

const BEI: &[Target] = &[Block, Entity, Item];
const BE: &[Target] = &[Block, Entity];
const B: &[Target] = &[Block];
const E: &[Target] = &[Entity];
const NONE: &[Target] = &[];

const fn f(
    name: &'static str,
    kind: Kind,
    targets: &'static [Target],
    built: &'static [Target],
    needs: &'static str,
    actor: bool,
    params: &'static str,
    doc: &'static str,
) -> Function {
    Function { name, kind, targets, built, needs, actor, params, doc }
}

pub const FUNCTIONS: &[Function] = &[
    // ---- properties (always on; block files only for now) ----
    f("hardness", Property, B, B, "", false, "seconds", "Seconds to break by hand. 0 = at once, -1 = cannot be broken. Debug mode breaks everything at once."),
    f("fall", Property, B, B, "", false, "yes/no", "The block falls as a moving block when nothing solid is below it."),
    f("no_ai", Property, E, E, "", false, "yes/no", "The entity does not move, attack or think (there is no AI yet, so the flag only waits). Set in the entity file, or for one entity with `/exe <id> no_ai=yes`."),
    f("tags", Property, BEI, B, "", false, "list of text", "Groups the thing belongs to, e.g. `[\"grass_like\"]`; rules write them as `#grass_like`."),
    f("light", Property, BEI, NONE, "lighting (step 8)", false, "level", "The thing gives off light."),
    f("inventory", Property, BE, NONE, "items and menus (step 4)", false, "slots", "The thing holds items (chests, characters)."),
    f("explosive", Property, BEI, NONE, "explosions (step 3)", false, "power", "The thing explodes when it breaks or is lit."),
    f("tool", Property, &[Item], NONE, "items and menus (step 4)", false, "cut per tag", "The item speeds up breaking blocks with certain tags."),
    // ---- triggers (when) ----
    f("on_random_tick", Trigger, B, B, "", false, "-", "Runs on randomly chosen blocks near the player, many times per second. Good for slow things: spreading, growing, decaying."),
    f("on_neighbor_change", Trigger, B, B, "", false, "-", "Runs 2 ticks (0.1 s) after the block was placed or one of the 6 blocks touching its faces changed. Good for reacting at once: falling, breaking when unsupported."),
    f("on_click", Trigger, BEI, B, "entities and items (steps 3 and 4)", true, "-", "Runs when the player uses the block (right mouse button). While a block has such a rule, right-click uses it instead of placing a block; sneak to place."),
    f("on_break", Trigger, B, B, "", true, "-", "Runs after the player broke the block (the block is already gone; the rule still belongs to the block that was there)."),
    f("on_place", Trigger, B, B, "", true, "-", "Runs after the player placed the block."),
    f("on_touch", Trigger, BE, B, "entities (step 3)", true, "who (`0`)", "Runs when the player's hitbox touches the block (standing on it or walking against it): at once, then once per second while the contact lasts. `on_touch=0` means only the character; `on_touch` alone means anyone."),
    f("on_signal", Trigger, BE, NONE, "signals (step 5)", false, "-", "Runs when a signal reaches the thing."),
    f("on_death", Trigger, E, NONE, "entities and health (step 3)", false, "-", "Runs when the entity dies."),
    f("on_spawn", Trigger, E, NONE, "entities (step 3)", false, "-", "Runs when the entity appears."),
    // ---- conditions (if) ----
    f("adjacent_to", Condition, BE, B, "entities (step 3)", false, "block or #tag", "Any of the 26 blocks around this one (sides, edges and corners) matches."),
    f("above", Condition, B, B, "", false, "block or #tag", "The block directly above matches. Air matches `air` and `#transparent`."),
    f("below", Condition, B, B, "", false, "block or #tag", "The block directly below matches."),
    f("chance", Condition, BEI, B, "entities and items (steps 3 and 4)", false, "0 to 1", "Probability that the rule fires when everything else holds."),
    f("has_tag", Condition, BEI, B, "entities and items (steps 3 and 4)", false, "#tag", "The thing itself carries the tag."),
    f("time_of_day", Condition, BEI, B, "entities and items (steps 3 and 4)", false, "day, night or from-to", "The world clock is in the range: `day` (6-18), `night` (18-6) or hours like `20-23.5` (wraps over midnight)."),
    f("in_dimension", Condition, BEI, B, "entities and items (steps 3 and 4)", false, "dimension id", "The world is in this dimension, e.g. `phaneuron:base`."),
    f("light_level", Condition, BE, NONE, "lighting (step 8)", false, "from-to", "The light at the thing is in the range."),
    f("signal_frequency", Condition, BE, NONE, "signals (step 5)", false, "frequency", "The signal has this frequency."),
    f("sees", Condition, E, NONE, "entities (step 3)", false, "target", "The entity can see the target."),
    f("in_reach", Condition, E, NONE, "entities (step 3)", false, "target", "The target is within reach."),
    f("health_below", Condition, E, NONE, "health (step 3)", false, "amount", "The entity's health is below the amount."),
    // ---- actions (what happens) ----
    f("become", Action, B, B, "", false, "block", "Replace this block with another one (its state resets). `air` removes it."),
    f("move", Action, B, B, "", false, "direction", "Move this block one step (`down`, `up`, `north`, `east`, `south`, `west`) if the block there is air and its chunk is loaded; its state comes along. Block data (chests) does not move yet."),
    f("set_state", Action, B, B, "", false, "field=value, ...", "Change fields of this block's own state, e.g. `open=yes`."),
    f("toggle_state", Action, B, B, "", false, "field", "Step this block's state field to its next value (wrapping), e.g. `open` from `no` to `yes` and back."),
    f("place_block", Action, B, B, "", false, "block [dx dy dz]", "Place a block at an offset from this block (default: directly above). Only into air."),
    f("break_block", Action, B, B, "", false, "[dx dy dz]", "Remove the block at an offset from this block (default: directly above). The bottom layer stays."),
    f("tp", Action, E, E, "", false, "x y z or x z (~ = relative)", "Teleport the entity that triggered the rule (or the character). Numbers are world units."),
    f("damage", Action, E, E, "", false, "amount", "Hurt the entity that triggered the rule (or the character) directly: the number comes off its health and ignores every stat. No damage is taken in debug mode."),
    f("regen", Action, E, E, "", false, "amount", "Heal the entity that triggered the rule (or the character), up to its `base_hp`."),
    f("spawn", Action, BE, B, "spawning at entities (step 3)", false, "entity [dx dy dz]", "Create an entity of a type at an offset from this block (default: directly above)."),
    f("push", Action, BE, NONE, "pushing assemblies (step 5)", false, "direction", "Push blocks or entities along a direction."),
    f("explode", Action, BEI, NONE, "explosions (step 3)", false, "power", "Explode."),
    f("open_menu", Action, BE, NONE, "items and menus (step 4)", false, "menu", "Open a menu for the player."),
    f("give", Action, E, NONE, "items and menus (step 4)", false, "[target] item [count]", "Put items into an inventory."),
];

pub fn find(name: &str) -> Option<&'static Function> {
    FUNCTIONS.iter().find(|f| f.name == name)
}

/// Can this function be used with a thing of kind `target`? On success you get the function.
/// The errors are the messages shown to the player: unknown name, wrong kind of target, or
/// planned but not built yet.
pub fn check(name: &str, target: Target) -> Result<&'static Function, String> {
    let Some(func) = find(name) else {
        let all: Vec<&str> = FUNCTIONS.iter().map(|f| f.name).collect();
        return Err(format!("unknown function '{name}'. Known functions: {}", all.join(", ")));
    };
    if !func.targets.contains(&target) {
        return Err(format!("'{name}' cannot be applied to {}", target.a()));
    }
    if !func.built.contains(&target) {
        return Err(not_built(func, target));
    }
    Ok(func)
}

pub fn not_built(func: &Function, target: Target) -> String {
    let needs = if func.needs.is_empty() { "a later step" } else { func.needs };
    format!("'{}' for {} is planned but not built yet (needs {needs})", func.name, target.plural())
}

/// The part of the generated reference that lists every function.
pub fn reference_markdown() -> String {
    let mut s = String::from("\n### All functions\n\n");
    s += "Every function of the game, built or planned. *Works on* is what it is meant for; *Today* is what already works. ";
    s += "Planned functions are refused with a clear message, in block files and in the console alike.\n\n";
    s += "| Kind | Name | Works on | Today | Parameters | Meaning |\n| --- | --- | --- | --- | --- | --- |\n";
    for func in FUNCTIONS {
        let list = |t: &[Target]| -> String {
            if t.is_empty() {
                return "-".into();
            }
            t.iter().map(|x| x.plural()).collect::<Vec<_>>().join(", ")
        };
        let today = if func.built.is_empty() { format!("planned, needs {}", func.needs) } else { list(func.built) };
        s += &format!("| {} | `{}` | {} | {} | {} | {} |\n", func.kind.word(), func.name, list(func.targets), today, func.params.replace('|', "\\|"), func.doc);
    }
    s
}
