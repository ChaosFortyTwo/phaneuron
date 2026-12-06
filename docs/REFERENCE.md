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

Triggers (keys of the block file):

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `on_random_tick` | list of rules | none | Runs on randomly chosen blocks near the player, many times per second. Good for slow things: spreading, growing, decaying. |
| `on_neighbor_change` | list of rules | none | Runs 2 ticks (0.1 s) after this block was placed or one of the 6 blocks touching its faces changed (placed, broken or changed by a rule). Good for reacting at once: falling, breaking when unsupported. |

Keys of one rule:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `when` | table of conditions | {} | All conditions must hold (see below). Leave it out to always match. |
| `chance` | number 0 to 1 | 1.0 | Probability that the rule fires when the conditions hold. |
| `do` | table with one action | required | What happens (see below). Exactly one action per rule; write several rules for several effects. |

Conditions (inside `when`):

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `adjacent_to` | block or #tag | - | Any of the 26 blocks around this one (sides, edges and corners) matches. |
| `above` | block or #tag | - | The block directly above matches. Air matches `"air"` and `#transparent`. |
| `below` | block or #tag | - | The block directly below matches. |

Actions (inside `do`):

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `become` | block | - | Replace this block with another one (its state resets). `"air"` removes it. |
| `move` | direction | - | Move this block one step (`down`, `up`, `north`, `east`, `south` or `west`) if the block there is air and its chunk is loaded; its state comes along, otherwise nothing happens. Block data (chests) does not move yet. |
| `set_state` | table field = value | - | Change fields of this block's own `state`, e.g. `{ growth = 3 }` or `{ open = "yes" }`. |

A *block* is written like block ids elsewhere: `"stone"` (your namespace, then the base game) or `"gems:ruby"`. A *#tag* matches every block that lists it in `tags`. Built-in tags: `#transparent` (does not hide neighbouring faces (air, glass, models)), `#solid` (blocks movement).

A rule with a mistake (unknown condition, unknown block, bad number) is skipped and reported in `log.txt` with file and line; the block itself still loads. These triggers are planned but not built yet and only produce a warning: `on_click`, `on_break`, `on_place`, `on_signal`, `on_touch`, `on_death`, `on_spawn`.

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
