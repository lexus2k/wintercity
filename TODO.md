# TODO

Rough priority order within each section. Move items to "Done" (with a short
note) when they land, and add known issues as you find them.

## Known issues

- [ ] Without the kitty keyboard protocol a short tap counts as a 0.55 s hold
      (`input.rs` `FIRST_WINDOW`), and only the last pressed key auto-repeats.
      Steering while accelerating works only because the car coasts.
- [ ] NPC cars can block each other at intersections. After 5 s stuck they
      "ghost" through other NPC cars (`traffic.rs`), which is visible up close.
- [ ] Pedestrians in `Flee`/`Fight` mode move freely and can step onto roads
      away from crossings.
- [ ] `Target::Ped(i)` refers to a pedestrian by index. When a pedestrian is
      respawned, fights against that index are cancelled
      (`respawn_far_away`), but any new use of the index has to do the same.
- [ ] Loading a save spawns new traffic and pedestrians; NPC fights and
      positions are not saved.
- [ ] Cities generated before seasons existed (`WINTERCITY 1`) load as
      all-winter, 96-tile cities. Menu → New game → new random city gets the
      new world.
- [ ] 3D window: the first frame takes about 1 s on Windows and 8 s under WSL
      (the driver compiles the shaders); the window stays black meanwhile.
- [ ] 3D window: every pixel loops over all lights, so night scenes on weak
      graphics cards are the slowest case (use quality low).
- [ ] The Windows program is a console program, so starting it from the
      Explorer also opens a console window.
- [ ] Hills: NPC cars drive at the same speed uphill and downhill, and people
      walk up every slope.
- [ ] Police cars follow the road grid only; they cannot reach a player deep
      in a forest or field, officers walk the last 17 m.

## Gameplay

- [ ] Ammo and pickups for the pistol; a melee option.
- [ ] Sound in the 3D window (engine, horn, siren).
- [ ] Mouse look on foot in the 3D window.

## World and visuals

- [ ] More building shapes: L-shapes, shop fronts with lit signs.
- [ ] Bus stops, kiosks.
- [ ] Countryside roads are still the city grid; dirt tracks or fewer roads
      outside the centre would look more rural (traffic needs a lane graph).
- [ ] Walk on the frozen river in winter (water always blocks today).
- [ ] Distant crop rows shimmer (moiré) in the first-person view.

## Tech

- [ ] ASCII modes: optional ordered dithering of the wall ramp.
- [ ] 256-colour mode with `shade`: dither between two palette colours using
      `░▒▓` for more colour depth.
- [ ] CI running `make check`.

## Done

- [x] Sea coast with beaches; cars wade into shallow water instead of hitting a
      wall; unbreakable car by default.
- [x] Hills everywhere: driving physics on slopes, foundations, level water.
- [x] 3D accelerated window (`src/gpu`, wgpu) for Linux and Windows next to the
      terminal, switchable in the menu, with three quality levels and an
      ASCII look with small characters. Hardware only.
- [x] Traffic lights, curved turns, people stepping aside, horn.
- [x] Parked cars, taking any car, wanted level and police.
- [x] Minimap, tyre tracks and footprints, sun shadows from buildings, blizzards.
- [x] Shading on several threads, frustum culling of cars and people, golden
      picture test.
- [x] Procedural city with roads, zebra crossings, blocks, parks, plazas,
      lamps and a Christmas tree; saved to a text map on first start.
- [x] Isometric and first-person views; cutaway of buildings that hide the
      player; x-ray silhouette.
- [x] Car physics with snow drift, collisions, damage and replacement car.
- [x] Day/night cycle, street lamps, lit windows, headlights, stars, fog.
- [x] NPC traffic and pedestrians.
- [x] Snowballs and pistol for player and NPCs; NPC fights and fleeing.
- [x] Destructible lamps, snowmen, benches, windows and cars; slow repair.
- [x] Character sets (`C`, `--chars`): shade blocks, coloured ASCII and mono
      ASCII, with auto-levels and edge outlines. ASCII is the default.
- [x] Seasons by district (ground, trees, roofs, weather, river ice, grip),
      160-tile map with suburbs, forests, fields, ponds, a river and bridges.
- [x] Per-surface ASCII characters, so snow, grass and water are readable.
- [x] ASCII rework: dimmed scene colour as background, outlines from the
      geometry as connected lines, solid cars and people, `@` player, empty sky.
- [x] Shadows under cars and people, ring around the player, car pillars and
      plates, closer default zoom.
- [x] Car no longer wedges after a collision (overlap separation); forests
      have a grass verge along roads.
- [x] Menu (Esc): play/resume, new game (same or new city), load (autosave +
      5 slots), save, rendering options remembered in `settings.txt`, controls.
