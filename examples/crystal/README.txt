Example mod: Crystal block (glTF model + PNG texture)

1. Copy this whole folder to  mods/crystal/   (next to the game, beside assets/).
   The block is called  gems:crystal  because mod.toml says  id = "gems".
2. Open assets/world.toml and change   surface = "phaneuron:grass"   to   surface = "gems:crystal"
3. Start the game and make a NEW world. Every hilltop is now covered in little crystals.
   (Terrain comes from world.toml, so an existing world would show a seam where the old
   terrain meets the new.)

You can also just pick the crystal block from the hotbar in any world once the mod is installed.

Experiments:
- Delete textures/blocks/crystal.png  -> the model falls back to its glTF material color.
- Delete the "model = ..." line       -> the block becomes a plain textured cube.
- Add  color = "#ff4080"  and delete the PNG and the model line -> a flat pink cube.
