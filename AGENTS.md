# AGENTS.md

Guide for AI coding agents working on Winter City, a 3D game that renders in
the terminal or in a 3D accelerated window (Rust; `crossterm`, plus `wgpu` and
`winit` behind the default feature `gpu`). Read this file first, then
`TODO.md`. `README.md` is the player-facing documentation.

## Commands

| Task | Command |
| --- | --- |
| Build | `make` (release) |
| Play | `make run`, `make run-window`, `make run ARGS="--seed 42"` |
| Windows program | `make windows` → `dist/winter-city.exe`, `make run-windows` also starts it from WSL (`LLVM_MINGW=` reuses a compiler) |
| All checks (run before handing work back) | `make check` = fmt-check + clippy `-D warnings` + tests |
| Format | `make fmt` |
| Look at the 3D window | `make snapshot-gpu`, then `snapshots/gpu/*.png` (also prints ms per quality level) |
| Look at the result | `make snapshot`, then open `snapshots/*.png` (pixels) and `snapshots/*.{shade,ascii,mono}.png` (character modes) |

The dev profile is built with `opt-level = 3` because the renderer is far too
slow without optimisation, so `cargo test` and `cargo build` are fast enough.

## Layout

| File | What lives there |
| --- | --- |
| `src/main.rs` | CLI, map load, terminal setup and loop, choice of front end |
| `src/app.rs` | `App`: what both front ends share (keys, menu commands, settings, saves) |
| `src/gpu/` | 3D window: `mod.rs` winit front end, `draw.rs` wgpu renderer, `models.rs` detailed meshes, `ui.rs` text atlas, `shader.wgsl`, `post.wgsl`, `ascii.wgsl` |
| `src/police.rs` | Wanted level, patrol cars, officers, arrests |
| `src/terrain.rs` | Hills: corner heights, water levels, road levelling, `Stand` (tilt), building foundations |
| `src/minimap.rs` | Minimap dots for both displays |
| `src/tracks.rs` | Map of tyre tracks and footprints |
| `src/game.rs` | `Game` state, player car + walker, cameras, cutaway, `Scene` assembly, status line, `scenes()` |
| `src/world.rs` | `World`: tile map, generation, text save format, collision, lane rules, prop damage |
| `src/scene.rs` | `Tri`, materials (`M_*`), mesh helpers, chunked static city, entity models |
| `src/render.rs` | Rasteriser → G-buffer → deferred shading; sky, fog, particles, ground/wall shaders, `Env::at(hour)` |
| `src/term.rs` | Pixels → characters (`Charset`: blocks, shade, ascii, mono; ASCII uses auto-levels + Sobel outlines), per-cell diffing, 256-colour fallback |
| `src/input.rs` | Held-key emulation for terminals without key-release events; `Action` enum |
| `src/traffic.rs` | NPC cars on the lane grid |
| `src/peds.rs` | Pedestrians: walk / flee / fight state machine |
| `src/menu.rs` | Pause menu: pages, items, key handling → `Command`, drawn into a `TextLayer` overlay |
| `src/save.rs` | Save slots (`saves/slotN.txt`, `autosave.txt`), `Settings` (`settings.txt`); a save embeds the whole world text |
| `src/combat.rs` | Weapons, projectiles, particles, damage, explosions, prop breaking, city repair |

`traffic.rs`, `peds.rs` and `combat.rs` add `impl Game` blocks, so `Game`
fields are `pub` or `pub(crate)` on purpose.

## Conventions

- **Two renderers, one scene**: `Game::scene()` returns a `Scene` (camera,
  light, `Entity` list, particles). `render.rs` turns entities into a few boxes
  (`scene::entity_mesh`), `gpu/models.rs` into detailed models. Anything new in
  the world needs both, and a look at both kinds of snapshots. The ground
  exists twice as well: `ground_albedo` in Rust and `ground` in `shader.wgsl`.
  Tile, season and material numbers in the shader mirror the Rust enums;
  `window_key` and `hash*` must stay identical (broken windows depend on it).
- **GPU copy of the city**: `Chunk::rev` is unique per build and `Game::id` per
  game; `Gpu::sync_city` compares them. Replace chunks only via `build_chunk`.
- **GPU limits**: WebGL 2 level only (no storage buffers), so old integrated
  graphics work. `Globals` in `draw.rs` mirrors the shader struct field by field.
- **The ground is not at 0.** Never write `pos.at(h)` for something above the
  ground; use `World::above(pos, h)`, and `World::stand` for things that tilt
  with the slope. Models are built around height 0 and moved with `scene::put`,
  `scene::lift` or an instance. `World::height` and `scene::ground_mesh` must
  split tiles the same way.
- **Heights follow from the seed** (`raise_hills`, called in `finalize`) and are
  not in the map file, so changing the formula changes existing cities. The
  order matters: hills, plateau of the Christmas tree, water, smoothing,
  `settle`, roads. `Building::height` counts from `World::base` (highest ground
  at its walls); walls reach down to `footing.1` as a foundation.
- **Sea**: `Coast` (from the seed) says how far inside the sea a tile is;
  `carve_sea` removes whole pieces of road between crossings, so the road grid
  has gaps: check `lane_ok` before assuming a road. `World::tile` continues
  water and sand beyond the map edge.
- **Water and cars**: water is not a wall. `Game::wading` measures the distance
  from the shore, `drive` brakes and stops at `MAX_WADING`; only bridges
  (`World::car_blocked`) are solid. People use `circle_blocked`, which is.
- **Shader size**: drivers inline every call. Call `light`, `sky`, `road` and
  `snow_surface` from one place only; calling `light` from every material made
  the first frame take 30 s.
- **Hardware only**: `Gpu::new` refuses software adapters (`is_software`), and
  the terminal takes over. Keep per-frame work on the graphics card: cars and
  people are instances of meshes uploaded once (`models::Mesh` is the key,
  `TINT_A`/`TINT_B` mark the per-instance colours), never rebuilt per frame.
- **ASCII look of the window**: the scene is drawn with 2 x 2 samples per
  character, `fs_main` puts `surface class * 16 + variant` (numbers as in
  `term::surf`) into alpha, and `ascii.wgsl` picks characters from
  `term::glyph_set` and finds outlines in the depth buffer.
- **Shaders** must also work through OpenGL: no `textureLoad` on depth textures.
  `shaders_are_valid` catches syntax and type errors, not such backend limits,
  so run `make snapshot-gpu` after every shader change.
- **Traffic lights** are props added in `finalize` after all saved props and
  never written to the map file; `Signal::phase` is a pure function of time.
- **NPC cars** know `prev`, `dir` and `next`; `AiCar::pos`/`heading` follow a
  Bezier curve where they differ. Set all three when placing a car.
- **Changing `peds[i]`** to someone else: use `replace_ped`, which ends fights
  against the old person. Standing cars (wrecks + parked) come from
  `standing_cars()`.
- **Units and axes**: metres; `x` east, `y` up, `z` south. A map tile is
  `TILE = 4.0` m, and a road is 2 tiles (one lane each way).
- **Heading**: `V2::from_yaw(yaw)` = `(cos, sin)`. Yaw 0 is east, and
  increasing yaw turns clockwise when seen from above, i.e. to the right.
  `V2::right()` is +90°.
- **Traffic is right-hand**. `World::lane_ok(x, z, dir)` is the single source
  of truth for lanes. `DIRS` index 0..3 = E, S, W, N.
- **Back-face culling uses the stored normal**, not the winding. Mesh helpers
  must give outward normals. The camera inside a box (the car cabin) sees
  nothing of it.
- **Materials** are decided per pixel in `Renderer::shade`. Lamps (`M_LAMP`)
  and windows switch on by `Env`, not by rebuilding meshes.
- **Static geometry** lives in a fixed `ChunkGrid`. When something static
  changes, rebuild only its chunk with `build_chunk` and refresh
  `static_lights` (see `Game::on_prop_broken`).
- **Building tris carry `id = building index + 1`**. The window pattern, broken
  windows (`window_key`, shared by the shader and the projectile code) and
  the iso cutaway (`Frame::hidden`) depend on it. Props use `id = 0`.
- **Character modes** are produced from the whole frame (`term::frame_glyphs`),
  not per cell. The ASCII modes need neighbours for outlines and frame
  statistics for auto-levels. `Term` keeps the smoothed `Levels` between frames.
- **Surface values**: next to `out`, the renderer fills `tex` (one `u16` per pixel:
  `term::surf` class in bits 0-4, position-hash variant in 5-8, flags `EDGE`,
  `ENTITY`, `PLAYER`, `ROADWAY` above). `Renderer::mark_edges` finds outlines from
  the G-buffer (depth jumps off the pixel's plane, creases, object and kerb
  boundaries); the ASCII modes turn edge cells into connected lines and never
  outline from brightness (that was unreadable noise). Anything that paints
  `Renderer::out` directly (hood, crosshair, particles) must also set `tex`
  (0 = plain), or the old surface's characters show through. Mesh materials
  `M_FOLIAGE` and `M_SNOW` exist only to give props a surface class; `M_SHADOW`
  darkens the ground under cars and people. The player's tris carry
  `id = PLAYER_ID` (drawn `@`).
- **Car collisions**: `drive` bounces off whatever the next pose hits, and
  `separate_car` first pushes the car out of anything it already overlaps (away
  from other cars' centres; down the penetration gradient for trees and walls).
  Without that, an NPC car that nosed into the player's car wedged both forever.
  NPC cars also stop when their next pose would touch the player's car.
- **Seasons**: `World::districts` (stored in the map) decide the season of every
  point via a noise-warped nearest-district lookup, precomputed per tile
  (`season_at`); the ground shader adds a finer wobble (`render::season_px`).
  Meshes take the season at build time, so it can't change at runtime without
  rebuilding chunks. Snowmen are only generated in winter (`decoration`).
- **Data files** live next to the map file (`--map`): `world.txt`, `settings.txt`,
  `saves/`. Tests and tmux runs must use a scratch `--map` so they never touch
  the player's saves. `app.rs` `App` owns the menu, settings and save commands;
  `Game` knows nothing about them.
- **Save format** (`save.rs`): `WINTERCITY-SAVE 1` header lines, then `world` and
  the full map text. Lines after `broken_windows` are optional and found by key,
  so old saves keep loading; add new state there. New `Game` state that should
  survive a reload must be added to `to_text`/`from_text` and to the round-trip
  test. NPCs are not saved; `repopulate` spawns them around the player.
- **Map file** (`World::to_text`): text with a `WINTERCITY 3` header (2 = no sand) and a
  `districts` line. `WINTERCITY 1` maps (no seasons) still load as an all-winter
  city. Changing the format means bumping the magic and keeping old maps either
  loadable or cleanly rejected. The loader falls back to generating a new city.
- **Generation zones** (`World::generate`): blocks are `City` / `Suburb` /
  `Country` by distance from the centre plus noise. The road grid always covers
  the whole map (traffic depends on it); the river is carved last and never
  replaces road tiles, which become bridges (`scene::railings`).
- **Borrowing inside `impl Game`**: borrow disjoint fields directly
  (`self.world` with `&mut self.peds[i]`). When a loop needs to call other
  `&mut self` methods, collect requests first and apply them after the loop
  (see `update_peds`: `shots`, `challenges`).
- Style: `rustfmt.toml` sets `max_width = 120`. Clippy must be clean.

## How to verify changes

1. `make check`. Every module has unit tests. `game::tests::random_long_session_is_stable`
   runs 12k random steps and catches panics and map escapes.
2. **Look at it.** Unit tests don't show broken visuals. Run `make snapshot` and
   open the PNGs. Add a scene to `game::scenes()` when you change something
   visual. Each scene is also written as `*.cells` per text charset and drawn
   with a monospace font by `tools/cells2png.py`. The `--snapshot` timings are a quick performance check: one frame
   at 200×112 px takes about 3–9 ms (8 threads).
   `golden_pictures` compares four scenes with `tests/golden/*.ppm`. After a
   wanted change: `UPDATE_GOLDEN=1 cargo test golden`, and look at them.
3. **Run it for real** in tmux when you touch input, terminal output or the loop:

   ```sh
   tmux new-session -d -s wc -x 160 -y 50 "./target/release/winter-city --map /tmp/w.txt; sleep 30"
   tmux send-keys -t wc Up Up Up; sleep 1
   tmux capture-pane -t wc -p | tail -1     # status line: mode, speed, fps
   tmux send-keys -t wc q
   ```

   Use `--map` with a scratch path so you don't overwrite the player's saved
   city at `~/.local/share/winter-city/world.txt`. The game starts in the menu:
   send `Enter` to play. Send `Escape` as its own `send-keys` call followed by a
   short sleep. Sent together with arrow keys, the terminal merges them into one
   escape sequence and the menu seems to ignore keys.

4. **The 3D window**: `make snapshot-gpu` needs no window. For keys, run it
   under XWayland (`env -u WAYLAND_DISPLAY`) and send XTEST events. Under WSL
   the first frame takes about 8 s, so wait before pressing anything.

## Performance budget

30 fps cap. Per-frame work is: raster (culled chunks + dynamic tris), one
shading pass per pixel (on up to 8 threads) with up to 40 point lights, 7
spotlights and a walk through the tile map for sun shadows, and the
terminal diff. Measure (snapshot timings or the fps in the status line)
before you add per-pixel loops or more lights. A 240×70 terminal in the
first-person view at night ran at about 29 fps.

## Pitfalls already hit

- The 3D car hood filled a third of the first-person screen. The cockpit now
  skips the car mesh and draws the hood as a 2D overlay (`draw_hood`).
- In the isometric view, tall buildings hid the player. This was solved by the
  cutaway (`occluders` + `building_stub`), and the x-ray silhouette covers
  other occluders.
- Terminals send no key releases. Don't design controls that need two keys
  held at once without the kitty protocol (`Input::enhanced`).
- A green spike above the Christmas tree's star turned out to be a normal
  tree behind it. Check what an odd shape is before "fixing" it.

## Housekeeping

- Update `README.md` when controls or options change, and `TODO.md` when you
  finish or discover something.
- Keep `target/`, `snapshots/`, `dist/` and `tools/cache/` out of commits (all
  are in `.gitignore`). `tests/golden/` and `assets/` belong in the repository.
