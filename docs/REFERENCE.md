# Phaneuron modding reference

*Generated from the game's own tables by `phaneuron --write-docs`. Do not edit by hand.*

## Mods and ids

Every folder in `mods/` is a mod. Its namespace is the `id` in `mod.toml` (or the folder name). Things a mod defines get ids like `gems:ruby`; the base game is `phaneuron:`. Two mods can never collide. Inside a mod's own files a bare name means "my own namespace, then the base game".

To replace something that belongs to another namespace, put the file under `override/<namespace>/` in your mod, for example `mods/reskin/override/phaneuron/textures/blocks/grass.png`. Global files (`config.toml`, `textures/ui/*`, `textures/sky/sky.png`) are replaced by the last mod that has them.

### mod.toml

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | text | folder name | Namespace of the mod: a-z, 0-9 and _. Everything the mod defines becomes `<id>:<name>`. |
| `name` | text | folder name | Display name. |
| `version` | text | ? | Version shown in the log. |
| `description` | text |  | Free text. |
| `requires` | list of ids | [] | Mods that must be installed. If one is missing, this mod is disabled and the log says why. |

## Blocks

`blocks/<name>.toml` defines the block `<namespace>:<name>`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | text | file name | Display name shown in the hotbar. |
| `color` | "#rrggbb" | "#b4b4b4" | Flat color of every face that has no PNG. For blocks with a glTF model and no color, the model's material color is used. |
| `color_top` | "#rrggbb" | color | Flat color of the top face. |
| `color_side` | "#rrggbb" | color | Flat color of the four side faces. |
| `color_bottom` | "#rrggbb" | color | Flat color of the bottom face. |
| `solid` | true/false | true | Blocks movement. |
| `opaque` | true/false | true | Hides the faces of neighbouring blocks. Blocks with a model are never opaque. |
| `texture` | path | none | PNG used for every face that has no more specific PNG. May name another namespace: `"phaneuron:textures/blocks/stone.png"`. |
| `model` | path | none | glTF model that replaces the cube. Origin is the bottom-center of the block, 1 unit = 1 block. |
| `state` | table | none | Extra per-block values, see the state section below. |
| `hardness` | number | 0 | Seconds to break the block by hand. 0 = at once, -1 = cannot be broken. Debug mode breaks everything at once. |
| `fall` | yes/no | false | The block falls (as a moving block that lands again) when nothing solid is below it. Sand and gravel use this. |
| `tags` | list of text | [] | Groups this block belongs to, e.g. `["grass_like"]`. Rules refer to them as `#grass_like`. Use a-z, 0-9 and _; not 12 letters/digits. |
| `on_random_tick` | list of rules | none | Rules that run on random blocks near the player, see Rules below. |
| `on_neighbor_change` | list of rules | none | Rules that run shortly after this block was placed or a block touching it changed, see Rules below. |
| `on_click` | list of rules | none | Rules that run when the player uses the block (right mouse button), see Rules below. |
| `on_break` | list of rules | none | Rules that run after the player broke the block, see Rules below. |
| `on_place` | list of rules | none | Rules that run after the player placed the block, see Rules below. |
| `on_touch` | list of rules | none | Rules that run while the player's hitbox touches the block, see Rules below. |

**Textures.** For every face the game looks for, in this order: `textures/blocks/<name>_<top|side|bottom>.png`, the `texture` key, `textures/blocks/<name>.png`, then the flat color.

### State

A block can carry a small value made of named fields:

```toml
[state.growth]
values = 8                      # 0 to 7
[state.facing]
values = ["north", "east", "south", "west"]
```

`values` is a count or a list of names. The first value is the default and costs nothing to store. All fields of one block together may use at most 16 bits.
A field called `facing` with exactly the values north, east, south and west is special: glTF models turn to match it, and a placed block faces the player.


### Rules

A rule is a trigger, optional conditions and one action:

```toml
[[on_random_tick]]
when   = { adjacent_to = "#grass_like", above = "#transparent" }
chance = 0.05
do     = { become = "phaneuron:grass" }
```

The trigger is the name of the list (`on_random_tick`, `on_neighbor_change`, `on_click`, `on_break`, `on_place`, `on_touch`). Keys of one rule:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `when` | table of conditions | {} | All conditions must hold (see the function table). Leave it out to always match. |
| `chance` | number 0 to 1 | 1.0 | Probability that the rule fires when the conditions hold. |
| `actor` | text | anyone | Only for triggers that know who caused them (`on_click`, `on_touch`, `on_break`, `on_place`): `"0"` means only the character. |
| `do` | table with one action | required | What happens. Exactly one action per rule; write several rules for several effects. Arguments are written as one text (`place_block = "stone 0 1 0"`). |

Every trigger, condition and action is listed in the function table below, with what it works on and what already works. A *block* is written like block ids elsewhere: `"stone"` (your namespace, then the base game) or `"gems:ruby"`. A *#tag* matches every block that lists it in `tags`. Built-in tags: `#transparent` (does not hide neighbouring faces (air, glass, models)), `#solid` (blocks movement).

A rule with a mistake (unknown or planned function, unknown block, bad number) is skipped and reported in `log.txt` with file and line; the block itself still loads.

### Console: `/exe` and `/clear`

The console uses the same functions. `/exe [target] [trigger] [conditions] [action]` gives one thing a rule that is not in its file:

```
/exe 0 55 9 on_touch=0 tp=0,80,0        the block at 0 55 9 teleports the character that touches it
/exe 0 55 9 on_break chance=0.5 become=sand  breaking it leaves sand half of the time
/exe 0 55 9 become=stone                    no trigger: do it now
/exe 0 55 9 list                            show the rules of the block
/exe 0 55 9 restore                         switch the file rules back on after /clear
/clear [target]                             remove all rules (file rules are switched off for that one block)
/clear custom [target]                      remove only the rules added with /exe
```

- The **target** is everything before the first function name: three numbers (or `~`) are a block, `0` is the character, a 12-character id is an entity. Leave it out and the character is meant when the functions can work on entities; otherwise the command says "no valid target".
- Which part is the trigger, a condition or the action is decided by the **name**, not by the position, so the order does not matter and anything can be left out. Without a trigger the action runs once, now.
- Arguments follow `=`; several values are separated by commas (`tp=0,80,0`) or written in quotes. A trigger's value says who may trigger it (`on_touch=0`).
- Rules added with `/exe` belong to that one block, are saved with the world, and disappear when the block there is broken or replaced.
- A function that cannot work on the target (`on_break` on an entity) is refused with "cannot be applied to ..."; a planned one with "planned but not built yet (needs ...)".

### All functions

Every function of the game, built or planned. *Works on* is what it is meant for; *Today* is what already works. Planned functions are refused with a clear message, in block files and in the console alike.

| Kind | Name | Works on | Today | Parameters | Meaning |
| --- | --- | --- | --- | --- | --- |
| property | `hardness` | blocks | blocks | seconds | Seconds to break by hand. 0 = at once, -1 = cannot be broken. Debug mode breaks everything at once. |
| property | `fall` | blocks | blocks | yes/no | The block falls as a moving block when nothing solid is below it. |
| property | `no_ai` | entities | entities | yes/no | The entity does not move, attack or think (there is no AI yet, so the flag only waits). Set in the entity file, or for one entity with `/exe <id> no_ai=yes`. |
| property | `tags` | blocks, entities, items | blocks | list of text | Groups the thing belongs to, e.g. `["grass_like"]`; rules write them as `#grass_like`. |
| property | `light` | blocks, entities, items | planned, needs lighting (step 8) | level | The thing gives off light. |
| property | `inventory` | blocks, entities | planned, needs items and menus (step 4) | slots | The thing holds items (chests, characters). |
| property | `explosive` | blocks, entities, items | planned, needs explosions (step 3) | power | The thing explodes when it breaks or is lit. |
| property | `tool` | items | planned, needs items and menus (step 4) | cut per tag | The item speeds up breaking blocks with certain tags. |
| trigger | `on_random_tick` | blocks | blocks | - | Runs on randomly chosen blocks near the player, many times per second. Good for slow things: spreading, growing, decaying. |
| trigger | `on_neighbor_change` | blocks | blocks | - | Runs 2 ticks (0.1 s) after the block was placed or one of the 6 blocks touching its faces changed. Good for reacting at once: falling, breaking when unsupported. |
| trigger | `on_click` | blocks, entities, items | blocks | - | Runs when the player uses the block (right mouse button). While a block has such a rule, right-click uses it instead of placing a block; sneak to place. |
| trigger | `on_break` | blocks | blocks | - | Runs after the player broke the block (the block is already gone; the rule still belongs to the block that was there). |
| trigger | `on_place` | blocks | blocks | - | Runs after the player placed the block. |
| trigger | `on_touch` | blocks, entities | blocks | who (`0`) | Runs when the player's hitbox touches the block (standing on it or walking against it): at once, then once per second while the contact lasts. `on_touch=0` means only the character; `on_touch` alone means anyone. |
| trigger | `on_signal` | blocks, entities | planned, needs signals (step 5) | - | Runs when a signal reaches the thing. |
| trigger | `on_death` | entities | planned, needs entities and health (step 3) | - | Runs when the entity dies. |
| trigger | `on_spawn` | entities | planned, needs entities (step 3) | - | Runs when the entity appears. |
| condition | `adjacent_to` | blocks, entities | blocks | block or #tag | Any of the 26 blocks around this one (sides, edges and corners) matches. |
| condition | `above` | blocks | blocks | block or #tag | The block directly above matches. Air matches `air` and `#transparent`. |
| condition | `below` | blocks | blocks | block or #tag | The block directly below matches. |
| condition | `chance` | blocks, entities, items | blocks | 0 to 1 | Probability that the rule fires when everything else holds. |
| condition | `has_tag` | blocks, entities, items | blocks | #tag | The thing itself carries the tag. |
| condition | `time_of_day` | blocks, entities, items | blocks | day, night or from-to | The world clock is in the range: `day` (6-18), `night` (18-6) or hours like `20-23.5` (wraps over midnight). |
| condition | `in_dimension` | blocks, entities, items | blocks | dimension id | The world is in this dimension, e.g. `phaneuron:base`. |
| condition | `light_level` | blocks, entities | planned, needs lighting (step 8) | from-to | The light at the thing is in the range. |
| condition | `signal_frequency` | blocks, entities | planned, needs signals (step 5) | frequency | The signal has this frequency. |
| condition | `sees` | entities | planned, needs entities (step 3) | target | The entity can see the target. |
| condition | `in_reach` | entities | planned, needs entities (step 3) | target | The target is within reach. |
| condition | `health_below` | entities | planned, needs health (step 3) | amount | The entity's health is below the amount. |
| action | `become` | blocks | blocks | block | Replace this block with another one (its state resets). `air` removes it. |
| action | `move` | blocks | blocks | direction | Move this block one step (`down`, `up`, `north`, `east`, `south`, `west`) if the block there is air and its chunk is loaded; its state comes along. Block data (chests) does not move yet. |
| action | `set_state` | blocks | blocks | field=value, ... | Change fields of this block's own state, e.g. `open=yes`. |
| action | `toggle_state` | blocks | blocks | field | Step this block's state field to its next value (wrapping), e.g. `open` from `no` to `yes` and back. |
| action | `place_block` | blocks | blocks | block [dx dy dz] | Place a block at an offset from this block (default: directly above). Only into air. |
| action | `break_block` | blocks | blocks | [dx dy dz] | Remove the block at an offset from this block (default: directly above). The bottom layer stays. |
| action | `tp` | entities | entities | x y z or x z (~ = relative) | Teleport the entity that triggered the rule (or the character). Numbers are world units. |
| action | `damage` | entities | entities | amount | Hurt the entity that triggered the rule (or the character) directly: the number comes off its health and ignores every stat. No damage is taken in debug mode. |
| action | `regen` | entities | entities | amount | Heal the entity that triggered the rule (or the character), up to its `base_hp`. |
| action | `spawn` | blocks, entities | blocks | entity [dx dy dz] | Create an entity of a type at an offset from this block (default: directly above). |
| action | `push` | blocks, entities | planned, needs pushing assemblies (step 5) | direction | Push blocks or entities along a direction. |
| action | `explode` | blocks, entities, items | planned, needs explosions (step 3) | power | Explode. |
| action | `open_menu` | blocks, entities | planned, needs items and menus (step 4) | menu | Open a menu for the player. |
| action | `give` | entities | planned, needs items and menus (step 4) | [target] item [count] | Put items into an inventory. |

## Entities

`entities/<n>.toml` defines `<namespace>:<n>`. The name `custom` is reserved. An entity is drawn as a box of its color until models exist, falls to the ground, and has health; there is no AI yet. `/spawn <type>` creates one; `/damage` and `/regen` take an entity id, a type name or a `#tag` as target.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | text | file name | Shown in messages. |
| `tags` | list of text | [] | Groups the entity belongs to, e.g. `["hostile"]`; commands and rules write them as `#hostile`. `playable` marks a character the player can control. |
| `hitbox` | [width, height] | [0.6, 1.8] | Size in world units (a block is 0.5). Up to 4 wide and 8 tall. |
| `color` | "#rrggbb" | gray | The box it is drawn as until models exist. |
| `no_ai` | yes/no | false | It does not move, attack or think. Can be set for a single entity with `/exe <id> no_ai=yes`. |
| `stats` | table | see characters | Health and damage numbers, the same table as for characters. |

The `[stats]` table is the same as for characters (see below).

## Characters

`characters/<name>.toml` defines `<namespace>:<name>`. The first character found is the one you play.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | text | file name | Display name. |
| `walk_speed` | number | 4.5 | World units per second. |
| `sprint_multiplier` | number | 1.7 | Speed factor while sprinting. |
| `sneak_multiplier` | number | 0.35 | Speed factor while sneaking. |
| `fly_speed` | number | 10.0 | Speed of free flying (`/switch`). |
| `jump_height` | number | 1.25 | World units. |
| `eye_height` | number | 1.8 | Height of the camera above the feet when standing. |
| `reach` | number | 5.0 | How far blocks can be broken and placed. |
| `hitbox` | [width, height] | [0.6, 2.0] | Standing hitbox in world units (a block is 0.5). |
| `sneak_height` | number | 1.0 | Hitbox height while sneaking. |
| `stats` | table | see below | Health and the numbers of a damage formula. |

### `[stats]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `base_hp` | number | 100 | Health at full. The health bar and `/regen` use it. |
| `base_attack` | number | 10 | Damage of an attack before crits and resistance (used once attacks exist). |
| `crit_rate` | percent | 0 | Chance of a critical hit, 0 to 100. |
| `crit_damage` | percent | 50 | Extra damage of a critical hit. |
| `resist` | table | all 0 | Resistances, see below. |

### `[stats.resist]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `physical` | percent | 0 | The base resistance. Negative means weakness. There is no cap: at 100% or more no damage is taken (it never heals). |
| `explosion` | percent | 0 | Against explosions. |
| `fire` | percent | 0 | Against fire. |
| `poison` | percent | 0 | Against poison. |
| `magic` | percent | 0 | Against magic. |

The health bar shows health out of `base_hp`. `/damage` and `/regen` change health directly and ignore every other stat; the formula `base_attack x (1 + crit_damage if it crits) x (1 - resistance)` is for attacks, which come with items and weapons.

## Dimensions

`world.toml` (in `assets/` or a mod) defines dimensions as `[dimension.<id>]`; the id becomes `<namespace>:<id>`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | text | id | Display name. |
| `shader` | text | "simple" | Lighting shader. Only `simple` exists so far; others fall back to it with a warning. |
| `effects` | list of text | [] | Post effects applied to the picture. None exist yet. |
| `day_length` | seconds | 1200.0 | Length of a full day. |
| `fixed_time` | 0.0 to 1.0 | none | Freeze the time of day (a fraction of the day) instead of letting it run. |
| `terrain` | table | see below | How the ground is generated. |
| `sky` | table | see below | Sky and fog colors. |
| `physics` | table | see below | World physics. |

### `[dimension.<id>.terrain]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `surface` | block id | "phaneuron:grass" | Top block of the ground. |
| `subsurface` | block id | "phaneuron:dirt" | Blocks just below the surface. |
| `subsurface_depth` | blocks | 6 | How deep the subsurface layer is. |
| `deep` | block id | "phaneuron:stone" | Everything below the subsurface. |
| `noise` | list of tables | one `value` layer | Height-map layers. Several layers are averaged (weighted by `weight`). |

### `[[dimension.<id>.terrain.noise]]`

Every layer needs a `kind`. These parameters work with every kind:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `kind` | text | required | Which noise to use, see the list below. |
| `weight` | number | 1.0 | How much this layer counts when layers are averaged. |
| `base_height` | blocks | 60.0 | Average ground level. |
| `amplitude` | blocks | 32.0 | How tall the hills get. |
| `frequency` | number | 0.006 | Smaller = broader hills. |
| `octaves` | 1 to 8 | 4 | More = more small-scale bumps. |

Kinds:

- **`value`**: Smoothed random values on a grid. The original terrain of versions 0.1 to 0.4.
- **`perlin`**: Classic gradient noise: smoother, more natural hills.
- **`simplex`**: Simplex gradient noise: like perlin with fewer directional artifacts.
- **`ridged`**: Sharp ridges and valleys made from perlin noise. Extra parameters: `sharpness` (Higher = narrower, sharper ridges.)

A parameter that a kind does not understand is reported in the log and ignored.

### `[dimension.<id>.sky]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `top` | "#rrggbb" | "#4f8fe0" | Color overhead. |
| `horizon` | "#rrggbb" | "#bfddf2" | Color at the horizon. |
| `fog_color` | "#rrggbb" | horizon | Fog color. |
| `fog_start` | 0.0 to 1.0 | 0.55 | Where fog begins, as a fraction of the view distance. |
| `fog_end` | 0.0 to 1.0 | 0.95 | Where the world is fully fogged. |

### `[dimension.<id>.physics]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `gravity` | number | 28.0 | World units per second squared. |

## config.toml

Game defaults. Player-specific values live in the Settings screen (`settings.toml`).

### `[window]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `title` | text | "Phaneuron" | Window title. |
| `width` | pixels | 1280 | Initial window width. |
| `height` | pixels | 720 | Initial window height. |

### `[render]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `render_distance` | chunks | 12 | Default view distance (the Settings screen can change it, up to 32). |
| `tile_size` | pixels | 32 | Every texture is resampled to this square size. |
| `ui_scale` | number | 0.0 | 0 = automatic (follows the window height). |
| `fov` | degrees | 75.0 | Default field of view. |

### `[input]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `mouse_sensitivity` | number | 0.0022 | Default mouse speed (the Settings screen can change it). |
