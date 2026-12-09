//! Stats of a character (and, later, of every entity): the numbers a damage formula needs.
//!
//! ```toml
//! [stats]
//! base_hp = 100
//! base_attack = 10
//! crit_rate = 5        # percent
//! crit_damage = 50     # percent extra damage on a crit
//! [stats.resist]
//! physical = 0         # percent; negative = weakness; no cap
//! fire = 25
//! ```
//!
//! Nothing here does damage yet. Health and the commands `/damage` and `/regen` use `base_hp`;
//! the rest waits for attacks (items and weapons), where the formula
//! `base_attack x (1 + crit_damage if it crits) x (1 - resistance of the damage type)` applies.
//! `/damage` itself applies its number directly and ignores every stat.

use serde::Deserialize;

use crate::schema::Field;

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct Resist {
    pub physical: f32,
    pub explosion: f32,
    pub fire: f32,
    pub poison: f32,
    pub magic: f32,
}

impl Default for Resist {
    fn default() -> Self {
        Resist { physical: 0.0, explosion: 0.0, fire: 0.0, poison: 0.0, magic: 0.0 }
    }
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(default)]
pub struct Stats {
    pub base_hp: f32,
    pub base_attack: f32,
    pub crit_rate: f32,
    pub crit_damage: f32,
    pub resist: Resist,
}

impl Default for Stats {
    fn default() -> Self {
        Stats { base_hp: 100.0, base_attack: 10.0, crit_rate: 0.0, crit_damage: 50.0, resist: Resist::default() }
    }
}

impl Stats {
    /// What is wrong with these numbers, if anything.
    pub fn problem(&self) -> Option<&'static str> {
        let all = [
            self.base_hp, self.base_attack, self.crit_rate, self.crit_damage, self.resist.physical, self.resist.explosion, self.resist.fire,
            self.resist.poison, self.resist.magic,
        ];
        if all.iter().any(|v| !v.is_finite()) {
            return Some("stats must be numbers");
        }
        if self.base_hp <= 0.0 {
            return Some("base_hp must be above 0");
        }
        if self.base_attack < 0.0 || self.crit_damage < 0.0 {
            return Some("base_attack and crit_damage cannot be negative");
        }
        if !(0.0..=100.0).contains(&self.crit_rate) {
            return Some("crit_rate is a percentage from 0 to 100");
        }
        None
    }
}

const fn f(name: &'static str, ty: &'static str, default: &'static str, doc: &'static str) -> Field {
    Field { name, ty, default, doc }
}

pub const STATS_FIELDS: &[Field] = &[
    f("base_hp", "number", "100", "Health at full. The health bar and `/regen` use it."),
    f("base_attack", "number", "10", "Damage of an attack before crits and resistance (used once attacks exist)."),
    f("crit_rate", "percent", "0", "Chance of a critical hit, 0 to 100."),
    f("crit_damage", "percent", "50", "Extra damage of a critical hit."),
    f("resist", "table", "all 0", "Resistances, see below."),
];

pub const RESIST_FIELDS: &[Field] = &[
    f("physical", "percent", "0", "The base resistance. Negative means weakness. There is no cap: at 100% or more no damage is taken (it never heals)."),
    f("explosion", "percent", "0", "Against explosions."),
    f("fire", "percent", "0", "Against fire."),
    f("poison", "percent", "0", "Against poison."),
    f("magic", "percent", "0", "Against magic."),
];

pub const STATS_KEYS: &[&str] = &["base_hp", "base_attack", "crit_rate", "crit_damage", "resist"];
pub const RESIST_KEYS: &[&str] = &["physical", "explosion", "fire", "poison", "magic"];
