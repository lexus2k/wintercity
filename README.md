# Winter City

A small 3D game that runs in your terminal or in a 3D accelerated window: drive a car through a snowy,
procedurally generated city, get out and walk around, throw snowballs, and
watch the city light up at night.

In the terminal everything is drawn by a software renderer, as coloured
characters. In the window the same city is drawn by the graphics card, with
detailed models, shadows, reflections and glowing lights. It runs on Linux
and Windows (Vulkan, DirectX 12 or OpenGL) and needs real graphics hardware:
without it the game says so and stays in the terminal.

The window can also look like a terminal: with *Look* set to `ascii` or
`ascii-small` the graphics card draws the scene as coloured characters, much
smaller ones than a terminal could show.

| Sea coast | Rocket launcher |
| --- | --- |
| ![A town at the beach, with a red car standing in the surf](docs/screenshots/window-coast.jpg) | ![A rocket explodes next to the Christmas tree at night](docs/screenshots/window-rocket.jpg) |
| **Hills in autumn, first person** | **The central square at night** |
| ![A farmhouse on a stone foundation between hilly fields](docs/screenshots/window-hills.jpg) | ![The lit Christmas tree seen from the street](docs/screenshots/window-night.jpg) |
| **3D window, ASCII look** | **Terminal** |
| ![A summer suburb drawn with small coloured characters](docs/screenshots/window-ascii.jpg) | ![A snowy crossing as coloured characters in a terminal](docs/screenshots/terminal-ascii.jpg) |

## Running

```sh
cargo run --release                 # in the terminal
cargo run --release -- --window     # in a 3D window
```

The menu (Rendering → Display) switches between the two while you play, and
the choice is remembered. `make windows` builds `dist/winter-city.exe` from
Linux or WSL; it needs no installation and opens the window by default. From
WSL, `make run-windows` builds and starts it in one go.
`cargo build --release --no-default-features` builds only the terminal
version, without the graphics libraries.

The first start generates a city and saves it to
`~/.local/share/winter-city/world.txt` (on Windows
`%LOCALAPPDATA%\winter-city\world.txt`). Later starts load the same city.
The map is a plain text file you can look at or edit.

The game opens with its menu. Press `Esc` at any time to get back to it
(the game pauses):

| Menu item | What it does |
| --- | --- |
| Play / Resume | back to the game |
| New game | start over in this city, or in a new random city (which then becomes the city loaded at startup) |
| Load game | the autosave or one of 5 slots |
| Save game | save to one of 5 slots |
| Rendering | display (terminal, 3D window), view (isometric, first person), minimap; in the terminal characters (ascii, shade, blocks, mono) and colours (true, 256); in the window quality (low, medium, high) and look (normal, ascii, ascii-small) |
| Car damage | `off` (default): your car is unbreakable; `on`: crashes and bullets damage it until it is wrecked |
| Controls | key overview |
| Quit | leave the game |

A save holds the whole city plus your position, car, health, time of day
and everything that was broken. Traffic and pedestrians are spawned fresh
around you when you load. Quitting with `Q` or the menu writes the
autosave. Saves are in `~/.local/share/winter-city/saves/`. Your rendering
choices are remembered in `settings.txt` next to them.

| Option | Meaning |
| --- | --- |
| `--window`, `--3d` | play in a 3D window |
| `--terminal` | play in the terminal |
| `--quality Q` | detail in the window: `low`, `medium` (default), `high` |
| `--look L` | style of the window: `normal`, `ascii`, `ascii-small` |
| `--new` | generate a new city (replaces the saved one) |
| `--seed N` | generate the city from seed `N` |
| `--size N` | map size in tiles (default 160, each tile is 4 m) |
| `--map PATH` | use another map file |
| `--256` | 256-colour mode for terminals without true colour |
| `--chars MODE` | how pixels become characters: `ascii` (default), `shade`, `blocks`, `mono` (see below) |
| `--fps N` | frame-rate cap in the terminal (default 30) |

Use a large terminal window with a small font: the bigger the terminal, the
higher the resolution.

## Character sets

Every character cell shows two rendered pixels. Choose how they are drawn
in the menu (Rendering), with `C` while playing, or with `--chars`:

| Mode | Characters | Notes |
| --- | --- | --- |
| `blocks` | `▀` with two colours | sharpest picture |
| `shade` | `░▒▓█` in colour, `▀▄` at edges | density shows brightness |
| `ascii` (default) | characters per surface (below) on the scene's colours, dimmed | coloured ASCII art |
| `mono` | the same characters, no colours | works in any terminal |

In the ASCII modes each surface has its own characters, so you can tell
snow from grass without colour:

| Surface | Characters |
| --- | --- |
| snow | `` . ' ` `` (sparse) |
| grass, flowers | `, ' "`, `* o` |
| fallen leaves | `, . * o` |
| crop fields | `i l \|` |
| water, ice | `~`, `- _` |
| road | empty, between kerb lines; markings `=` |
| paving | `+ .` |
| trees and bushes | `% & @ 8` |
| falling snow, rain, leaves | `*`, `/`, `, ~` |

Object outlines (building edges, roof lines, kerbs, tree silhouettes) are
drawn as connected lines `_ - | / \`. Cars and people are drawn solid
(`o + # % @`), the player is `@`, and the sky stays empty except for the sun,
moon and stars. Walls and other things are drawn by brightness
` .:-=+*#%@`, stretched to the full range each frame. In `ascii` each cell's
background is the scene's colour, dimmed, so shapes stay readable; `mono`
uses the same characters without colour.

## Controls

| Key | In the car | On foot |
| --- | --- | --- |
| `↑` `↓` | accelerate / brake, reverse | walk (iso: screen directions; first person: forward/back) |
| `←` `→` | steer | iso: walk sideways; first person: turn |
| `Space` | handbrake (makes the car slide) | fire |
| `F` | – | fire |
| `1` `2` `3` / `W` | – | snowballs / pistol / rocket launcher, next weapon |
| `E` / `Enter` | get out (only when slow) | get into the nearest car: yours, a parked one, or one in slow traffic |
| `H` | horn: people ahead step aside | – |
| `V` / `Tab` | isometric ↔ first-person view | |
| `M` | minimap on / off | |
| `N` | jump to day / night | |
| `C` | terminal: cycle the character set (ascii → mono → blocks → shade); window: switch the look (normal → ascii → ascii-small) | |
| `Esc` | open the menu (pauses the game) | |
| `R` | rotate the isometric camera | |
| `+` `-` | zoom the isometric camera (in the window also the mouse wheel) | |
| `F11` | full screen (window only) | |
| `Q` | quit (writes the autosave) | |

Most terminals only report key presses, not releases. In that case a key
counts as held while the terminal auto-repeats it. The car keeps rolling
when you let go of `↑` (furthest on snow), so you can steer while it coasts. In
terminals that support the kitty keyboard protocol (kitty, WezTerm, foot,
recent Ghostty, …) holding several keys at once works too.

## What's in the city

- **Seasons by district**: winter holds the centre with the Christmas tree;
  spring, summer and autumn districts lie around it, with ragged borders where
  the snow melts away. The season changes the ground (snow, grass with flowers,
  fallen leaves), the trees (snowy pines and bare branches, blossom, green,
  orange), roofs, the weather (snow, rain, falling leaves, clear summer skies),
  rivers (frozen in winter) and the roads: snow is slippery, dry asphalt grips.
  The status line shows the season you are in.
- **Hills**: the whole map rolls up and down, streets included. Climbing slows
  the car, going down speeds it up, and on snow you had better brake early.
  Houses stand on stone foundations; rivers and ponds lie in their valleys. The
  minimap shades the slopes.
- **Sea coast**: one or two sides of every new city lie at the sea, with
  beaches, bays and breaking waves. Rivers flow into it.
- **Water stops you**: drive in and the car splashes into the shallows, sinks a
  little and comes to a halt. Reverse to get out. People stay on dry land.
- **City and countryside**: the map is 640 m across. Tall buildings in the
  centre give way to suburbs with houses and gardens, then forests, farm fields
  and meadows with ponds. A river winds through, and roads cross it on bridges.

- **Day and night**: a full day lasts 12 minutes. The low winter sun sets
  around 16:00. At night street lamps, lit windows, the stars and the
  Christmas tree in the central square light up, and cars switch on their
  headlights.
- **Traffic and people**: NPC cars keep to the right-hand lanes, stop at red
  traffic lights and for whatever is in front of them. Pedestrians walk the
  sidewalks, wait for the lights at zebra crossings and step out of your way,
  unless they are dreaming: use the horn.
- **Any car is yours**: get into a parked car or stop one in traffic. The car
  you leave stays where it is.
- **Police**: knocking people down, shooting, crashing hard into others and
  stealing cars raises your wanted level (up to three stars). Patrol cars with
  sirens come after you; an officer or two get out and throw snowballs; only at
  three stars do they draw pistols. They arrest you if they catch you standing
  still. Stay out of
  their sight for a while and they give up.
- **Tracks and blizzards**: wheels and boots leave tracks in the snow that
  fill in again after a few minutes. Now and then a blizzard sweeps the winter
  district.
- **Minimap**: north is up. White dots are cars, the red one is your car, the
  green one the Christmas tree; the police flash red and blue.
- **Weapons**: you have snowballs, a pistol and a rocket launcher. A rocket
  knocks down everyone near the hit, wrecks cars and shatters windows. A few
  rockets bring a whole building down (two for a house, up to six for a tower);
  it is rebuilt once you are far away. Keep
  your distance; the police take it personally. Some pedestrians are armed:
  they fight back when attacked, and now and then start snowball fights with
  each other. Unarmed people run away from trouble. If you get knocked out,
  you wake up a few seconds later.
- **Destruction**: you can shoot out windows, knock over street lamps (their
  light goes out), smash snowmen and benches, and wreck cars. Your own car
  is unbreakable unless you switch on *Car damage* in the menu; then crashes
  hurt it, and when it is wrecked, a new one is delivered nearby.
  Broken things far from the player are repaired after a while.
- **Isometric cutaway**: buildings that hide the player are cut down to their
  ground floor. Anything else that hides the player shows them as an orange
  silhouette.

## Code layout

| File | Contents |
| --- | --- |
| `src/app.rs` | what the terminal and the window share: menu, settings, saves, keys |
| `src/gpu/` | the 3D window: wgpu renderer, shaders, detailed models, text |
| `src/world.rs` | map generation, save/load, collision and lane queries |
| `src/scene.rs` | triangle meshes: city chunks, cars, people, props |
| `src/render.rs` | rasteriser, G-buffer, lighting, sky, fog, particles |
| `src/term.rs` | half-block terminal output that only resends changed cells |
| `src/game.rs` | player, cameras, time of day, frame assembly |
| `src/traffic.rs` | NPC cars |
| `src/peds.rs` | pedestrians and their combat behaviour |
| `src/police.rs` | wanted level, patrol cars, arrests |
| `src/minimap.rs` | the minimap for both displays |
| `src/terrain.rs` | hills: height of the ground everywhere |
| `src/tracks.rs` | tyre tracks and footprints |
| `src/menu.rs` | pause menu: pages, navigation, drawing as a text overlay |
| `src/save.rs` | save slots, autosave, remembered settings |
| `src/combat.rs` | weapons, projectiles, damage, particles |
| `src/input.rs` | key state, including the workaround for terminals without key-release events |

Run the tests with `cargo test`. `cargo run -- --snapshot DIR` renders a few
scenes to PPM images without starting the game, which is useful for checking
how changes look; add `--window` to render them with the graphics card.
