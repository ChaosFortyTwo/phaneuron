# Phaneuron

A tiny, moddable, procedurally generated voxel world. One Rust code base (wgpu + winit), three builds:
Linux x86_64, Windows x86_64 and macOS Apple Silicon. A finished build is a few MB, so it fits on any drive.

The design plan lives in `docs/PLAN.md`; the modding reference (generated from the game itself) in `docs/REFERENCE.md`.

## Playing

Start the game, then use the menu:

- **New World**: pick a name and a seed (empty = random; numbers are used as-is, other text is hashed).
- **Load World**: lists every folder in `saves/`, newest first. Click a world to select it: a slowly rotating 3D view of the 3x3 chunks around where you last stood
  appears on the right (your chunk in the middle, your edits included, and the player figure where you left off), together with the seed, your last position and
  how many blocks you changed. Press **Play** (or Enter) to start it.
- **Game Files**: opens the game folder (`assets/`, `mods/`, `saves/`) in your file manager.
- **Settings**: render distance, mouse speed, field of view, and every key binding (also reachable from the pause menu).

Default controls (all of the ones in *italics* can be rebound in Settings > Controls):

| Key / button | Action |
| --- | --- |
| *W A S D* | walk (one-block ledges are stepped up automatically) |
| Mouse | look |
| *Space* | jump (fly up while flying) |
| *Left Shift* | sprint (2x faster while flying) |
| *C* | sneak: the hitbox shrinks from 4 blocks to 2 and you move slowly; you only stand up when there is headroom (fly down while flying) |
| *Left Alt* (hold) | free the mouse cursor; the camera stops turning and clicks do not edit blocks |
| Left click (hold) | break the targeted block |
| Right click (hold) | place the selected block (blocks with a `facing` state face you) |
| 1 to 9 / mouse wheel | choose the block to place |
| *F2* | console (see below) |
| *F3* | debug screen: FPS, coordinates, chunk, facing, the block under the crosshair (name, id, state), the world clock and the chunk workers |
| *F4* | camera: switch between first person and third person (from behind) |
| *Mouse wheel button* | third person: swing the camera back to the way the character faces (the camera orbits freely; the character only turns when it walks) |
| Esc | pause: Resume, Settings, or Save and Quit to the menu |

**Normal and debug mode.** Every world starts in normal mode: you walk, and breaking a block takes as long as its hardness (hold the left button; the bar under the crosshair shows the progress). When you create a world you can tick **Enable debug mode**. Only then does the console exist (without it, F2 does nothing), and `/switch` toggles **debug mode**: you fly, every block breaks at once, and (once there are enemies) you take no damage and everything dies in one hit. The world always starts in normal mode again.

Console commands (only in worlds with debug mode enabled; F2, type, Enter; Esc closes it). Warnings and errors from the log also appear there, in color:

```
/tp <x> <y> <z>   teleport; numbers are world units, ~ means "relative to me" (/tp ~ ~10 ~)
/tp <x> <z>       teleport to the surface at x, z
/switch           toggle debug mode (flying with no gravity, W/S fly along your view direction; instant breaking)
/spawn <type> [x y z]   create an entity (try: dummy, slime); /damage and /regen also take an entity id, a type or a #tag
/damage [target] <amount>   hurt the character directly (target 0, the default; ignores all stats)
/regen [target] <amount>    heal the character
/exe [target] [trigger] [conditions] [action]   give a block a rule, e.g.
                  /exe 0 55 9 on_touch=0 tp=0,80,0      (also: <target> list, <target> restore)
/clear [target]   remove all rules of a block; /clear custom [target]: only the /exe ones
/help
```

Teleporting loads the destination immediately, and a target inside the ground is lifted to the first free spot.
Flying still collides with blocks, so you can fly and build without falling.

Worlds autosave every minute and when you quit to the menu or close the window.

## Saves

```
saves/<world folder>/world.toml                              name, seed, game time, player position (readable text)
saves/<world folder>/dimensions/<dimension>/edits.bin        every block you changed, with its state
saves/<world folder>/dimensions/<dimension>/blockdata.bin    bytes attached to single blocks (for chests and the like)
saves/<world folder>/dimensions/<dimension>/entities.bin     moving blocks in the air and entities
saves/<world folder>/dimensions/<dimension>/rules.toml        rules added to single blocks with /exe
```

Terrain is never stored. It is regenerated from the seed, so a world is tiny and copying a folder between machines or
drives just works. Ids are stored with their namespace (`phaneuron:grass`), so adding or removing mods does not scramble an old world:
**a block from a mod that is not installed is kept in the save and shown as a magenta block**, and comes back when the mod does.

Worlds from 0.2 to 0.4 (`edits.bin` next to `world.toml`) load as they are and are upgraded the first time they are saved
(the old file is kept as `edits.bin.v1`). Terrain settings are read from `world.toml` when chunks are generated, not stored in the save,
so changing them changes chunks you have not visited yet, which can leave seams in an old world.

Your preferences are in `settings.toml` next to the game (render distance, mouse speed, field of view, key bindings);
it is written whenever you change something in Settings and overrides `assets/config.toml`.

## Logs and crashes

Everything noteworthy is written to **`log.txt`** next to the game, with timestamps. The previous two runs are kept as `log.1.txt` and `log.2.txt`.
A broken mod or data file never stops the game: the file is skipped and the log says which file, which line and why
(unknown keys get a "did you mean" hint). If the game itself crashes it writes `crash-<time>.txt` with the message and a backtrace; please send it along with `log.txt`.

## Run from a drive

Each drive gets one folder from `dist/` (the binary, `assets/`, an empty `mods/` and `saves/`, `examples/`, `docs/`).
FAT32 works: the binary is a few MB and nothing comes close to the 4 GiB per-file limit.

- **Windows:** double-click `phaneuron.exe`. SmartScreen may warn about an unsigned app: **More info -> Run anyway**.
- **macOS:** in Terminal, `cd` into the folder, then `chmod +x phaneuron && xattr -dr com.apple.quarantine . && ./phaneuron`.
- **Linux:** FAT32 has no executable bit and is often mounted `noexec`. Copy the folder to your home directory, then
  `chmod +x phaneuron && ./phaneuron`. You need a Vulkan-capable GPU driver.

Keep `assets/` next to the executable; that is how the game finds its files. Worlds are saved in the `saves/` folder next to it.

## Build

```sh
cargo run --release                      # run from the project folder
cargo test                               # 70+ logic tests: terrain, saves, mods, physics, loader, menus, ...
cargo run -- --write-docs                # regenerate docs/REFERENCE.md (a test fails if it is stale)
./package.sh                             # build + assemble dist/<your-os>/
```

The included GitHub Actions workflow (`.github/workflows/build.yml`) builds all three platforms: push the project and
download the three artifacts. Building macOS natively (on a Mac or in CI) is far easier than cross-compiling.

## Block size

A block is **half a world unit**. The player's hitbox is exactly **4 blocks** tall (2.0 units) and **2 blocks** while sneaking.
Terrain numbers in `world.toml` are in blocks; character numbers (speed, jump height, reach) are in world units.
glTF models still use "1 unit = 1 block" and are scaled automatically.

## Modding

Everything the game shows is a plain file. **`docs/REFERENCE.md`** lists every key of every file and is generated from the game itself,
so it cannot go out of date. `docs/asset-mapping.svg` shows how PNG files map onto the game. The short version:

- **Mods live in `mods/<name>/`** and use the same folder layout as `assets/`. An optional `mod.toml` gives the mod an `id`
  (otherwise the folder name is used). Everything a mod defines becomes `<id>:<name>`: a block in `mods/gems/blocks/ruby.toml` is
  `gems:ruby`. The base game is `phaneuron:`. Two mods can never collide, and a mod can list `requires = ["othermod"]`.
- **To replace something that belongs to another namespace**, say so explicitly: put the file under `override/<namespace>/` in your mod,
  e.g. `mods/reskin/override/phaneuron/textures/blocks/grass.png`. Global files (`config.toml`, `world.toml`'s own dimensions aside, `textures/ui/*`, `textures/sky/sky.png`, `textures/player/*`) are replaced by the last mod that has them.
- `blocks/<name>.toml` defines a block: colors, `solid`, `opaque`, an optional glTF `model`, and optional `[state.*]` fields (a `facing` field turns models and makes placed blocks face you).
- Rules (`[[on_touch]]`, `[[on_click]]`, `[[on_break]]`, `[[on_place]]`, ...) use the functions listed in the table at the end of `docs/REFERENCE.md`; planned functions are refused with a clear message. The console's `/exe` writes the same rules for one block.
- `entities/<name>.toml` defines an entity type (tags, hitbox, color, `[stats]`, `no_ai`); see `assets/entities/` and `docs/REFERENCE.md`. Entities are drawn as colored boxes for now and have no behavior yet.
- A character file can have a `[stats]` table (health and the numbers of a damage formula; see `docs/REFERENCE.md`). The red bar in the bottom left shows health out of `base_hp`; debug mode takes no damage.
- `hardness` is the number of seconds it takes to break the block by hand (0 = at once, -1 = unbreakable).
- `fall = true` makes a block fall (as a moving block that lands again) when nothing solid is below it; sand and gravel use it.
- Blocks can have `tags` and **rules**: `[[on_random_tick]]` and `[[on_neighbor_change]]` with `when` conditions, a `chance` and one `do` action (for example dirt turning into grass next to grass, or sand falling; see `assets/blocks/dirt.toml` and the Rules section of `docs/REFERENCE.md`).
- A PNG named `textures/blocks/<name>.png` (or `_top` / `_side` / `_bottom`) replaces that block's flat color.
- `characters/<name>.toml` defines a playable character: speeds, jump height, eye height, reach and hitbox. The first one found is played.
- `world.toml` defines dimensions: terrain from stacked noise layers (`value`, `perlin`, `simplex`, `ridged`), sky and fog, gravity and day length.
- `textures/ui/crosshair.png`, `banner.png`, `font.png` and `textures/sky/sky.png` reskin the UI and sky.
  The font is a 16x6 grid of 8x8 glyphs for ASCII 32 to 127 (the bundled one is Press Start 2P, SIL OFL; see `FONT-LICENSE.txt`).
- `textures/player/{head,body,arm,leg,eye}.png` re-skin the player model (shown with F4). Parts without a PNG keep their flat color.
- `textures/{npc,enemy}/` and `sounds/` are reserved with the same lookup rules for when those features land. There is no audio code yet.
- `config.toml` holds game defaults (window, render, mouse); Settings overrides them.

`examples/crystal/` is a ready-made mod (id `gems`: a glTF model block with a PNG): copy it into `mods/` and follow its README.

glTF notes: origin is the bottom-center of the block, 1 unit = 1 block, triangle meshes only, embedded images are
ignored (textures come from PNG by name), flat shaded. Models do not hide neighbouring faces and collide as full cubes.

## Code map

| File | Job |
| --- | --- |
| `src/app.rs` | window, input, screen flow (menu, playing, paused) |
| `src/menu.rs`, `src/settings_ui.rs`, `src/ui.rs` | menus, the Settings screen, a tiny immediate-mode UI with text from `font.png` |
| `src/game.rs` | one running world: the game clock, streaming, camera views, breaking/placing, hotbar, debug screen, console, saving |
| `src/world.rs`, `src/terrain.rs` | chunks as shared snapshots, block state and data, edits, ray casting; terrain and noise |
| `src/loader.rs` | worker threads that generate and mesh chunks in the background |
| `src/mesh.rs` | chunk meshing (hidden-face culling, models turn with `facing`) |
| `src/physics.rs`, `src/player.rs`, `src/player_model.rs` | the shared physics body, the player on top of it, the blocky third-person figure |
| `src/entity_def.rs`, `src/entity.rs` | entity types from `entities/*.toml`, and the living entities (health, gravity, drawing, saving) |
| `src/stats.rs` | the numbers of a character (health and the damage formula's inputs) |
| `src/functions.rs` | the table of every function of the game (built or planned), used by files, the console and the docs |
| `src/rules.rs` | block rules (triggers, conditions, actions, tags), random ticks and scheduled updates |
| `src/exe.rs` | `/exe` and `/clear`: rules added to single blocks from the console, saved in `rules.toml` |
| `src/problems.rs` | the startup screen for files that stop the game (an entity called `custom`) |
| `src/assembly.rs` | moving blocks (assemblies): falling, landing, drawing |
| `src/save.rs`, `src/preview.rs` | save files and migration; the 3D slab on the Load World screen |
| `src/assets.rs`, `src/blocks.rs`, `src/model.rs` | mods, namespaces and overrides; blocks, states and the atlas; glTF loading |
| `src/dimension.rs`, `src/character.rs`, `src/config.rs`, `src/settings.rs`, `src/keys.rs` | `world.toml`, characters, `config.toml`, `settings.toml`, rebindable keys |
| `src/schema.rs` | one description of every TOML file: validation hints and the generated reference |
| `src/logging.rs` | `log.txt`, console mirroring, crash reports |
| `src/render.rs` + `src/shaders/` | wgpu sky, terrain, block outline, world preview and UI passes |

## Not yet

Block rules and functions, audio, entities (NPCs, enemies), items and inventory, in-game menus, characters beyond the one you play,
lighting and shadows, more than one dimension in play, biomes, water and caves. See `docs/PLAN.md`.

## Notes

- **Render distance** goes up to 32 chunks (256 units). Each step costs memory (about 64 KB per loaded chunk) and GPU time. Chunks are built on background
  threads, so far views fill in gradually without stalling the game.
- **Alt on Linux:** some window managers use Alt+click to drag windows. If yours does, rebind "Free mouse" in Settings > Controls.
- **F-keys on a Mac laptop** may need the Fn key; rebind them if that is annoying.
