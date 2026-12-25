//! Game state: the player (in the car or on foot), cameras, time of day and
//! assembly of each frame.

use crate::combat::*;
use crate::input::{Action, Controls};
use crate::math::*;
use crate::peds::*;
use crate::police::Police;
use crate::render::*;
use crate::scene::*;
use crate::term::{dump_cells, Charset};
use crate::tracks::Tracks;
use crate::traffic::*;
use crate::world::*;
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};

/// Real seconds for a full 24-hour day.
pub const DAY_SECONDS: f32 = 720.0;
const AI_CARS: usize = 18;
const PEDS: usize = 34;
/// Flakes in calm weather; a blizzard uses all of them.
const SNOWFLAKES: usize = 700;
const SNOWFLAKES_MAX: usize = 2100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Iso,
    First,
}

pub struct PlayerCar {
    pub pos: V2,
    pub vel: V2,
    pub yaw: f32,
    /// Speed along the heading (negative = reversing), m/s.
    pub speed: f32,
    pub steer: f32,
    pub color: V3,
    pub braking: bool,
    pub hp: f32,
    /// A stolen patrol car.
    pub police: bool,
}

/// A car standing at the kerb. The player can take it.
#[derive(Clone, Copy, Debug)]
pub struct Parked {
    pub pos: V2,
    pub yaw: f32,
    pub color: V3,
    pub hp: f32,
    pub roof_snow: bool,
    pub police: bool,
}

pub struct Walker {
    pub pos: V2,
    pub yaw: f32,
    pub phase: f32,
    pub moving: bool,
    pub hp: f32,
    pub regen_delay: f32,
    /// Seconds left knocked out.
    pub ko: f32,
    pub weapon: usize,
    pub cooldown: f32,
    /// Keeps the weapon raised for a moment after firing.
    pub aim_t: f32,
}

pub struct Wreck {
    pub pos: V2,
    pub yaw: f32,
}

pub struct Game {
    /// Different for every game started in this process, so a renderer
    /// notices when it has to load a new city.
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub id: u64,
    pub world: World,
    pub grid: ChunkGrid,
    pub chunks: Vec<Chunk>,
    pub lights: Vec<StaticLight>,
    pub broken_windows: HashSet<u64>,
    /// Rocket hits taken by buildings that still stand.
    pub cracks: HashMap<usize, u32>,
    pub car: PlayerCar,
    /// Whether the player's car can be damaged (a setting; off by default).
    pub car_damage: bool,
    pub me: Walker,
    pub in_car: bool,
    pub car_respawn: f32,
    pub ai: Vec<AiCar>,
    pub peds: Vec<Ped>,
    pub wrecks: Vec<Wreck>,
    pub parked: Vec<Parked>,
    pub police: Police,
    pub shots: Vec<Projectile>,
    pub parts: Vec<Particle>,
    pub flashes: Vec<Flash>,
    pub hour: f32,
    pub view: View,
    pub iso_rot: i32,
    pub zoom: f32,
    snow: Vec<V3>,
    pub rng: Rng,
    msg: String,
    msg_t: f32,
    pub t: f32,
    /// Clock of the weather (saved, unlike `t`).
    pub weather_t: f32,
    /// Strength of the blizzard around the player, 0..1.
    pub storm: f32,
    /// How far the wind has carried the air so far, metres.
    pub drift: V2,
    pub tracks: Tracks,
    pub(crate) focus: V2,
    repair_t: f32,
    pub quit: bool,
}

/// Strength of the blizzard at a time on the weather clock.
fn storm_at(seed: u64, t: f32) -> f32 {
    // The first two minutes of a new game are always calm.
    smoothstep(90.0, 150.0, t) * smoothstep(0.62, 0.78, noise2(t * 0.008 + 0.5, (seed % 997) as f32 + 0.5))
}

/// How far from the shore a car can get, metres: the nose is well in the water,
/// but less than half the width of the narrowest river, so none can be crossed.
const MAX_WADING: f32 = 1.9;

struct TrackPoints {
    car: (V2, f32),
    ai: Vec<(V2, f32)>,
    me: f32,
    peds: Vec<f32>,
}

/// Cars along the kerbs of the town, the same ones every time a city is loaded.
fn parked_cars(world: &World) -> Vec<Parked> {
    let mut out = Vec::new();
    for j in 0..world.h {
        for i in 0..world.w {
            if world.tile(i, j) != Tile::Sidewalk {
                continue;
            }
            for (d, &(dx, dz)) in DIRS.iter().enumerate() {
                // Only along straight road, away from crossings and lamps.
                let straight = |k: i32| {
                    let (a, b) = (i + dx + dz.abs() * k, j + dz + dx.abs() * k);
                    let side = world.tile(a - dx, b - dz) == Tile::Sidewalk;
                    side && matches!(world.tile(a, b), Tile::RoadH | Tile::RoadV)
                };
                let along = if dx != 0 { j } else { i };
                let h = hash3(i, j, world.seed as i32);
                if along % 4 != 2 || h % 100 >= 22 || !(-2..=2).all(straight) {
                    continue;
                }
                let c = v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
                let pos = c + v2(dx as f32, dz as f32) * 1.3;
                out.push(Parked {
                    pos,
                    // Facing the way the traffic in the next lane goes.
                    yaw: dir_yaw((d + 1) % 4),
                    color: CAR_COLORS[(h / 100) as usize % CAR_COLORS.len()],
                    hp: AI_CAR_HP,
                    roof_snow: world.season_at(pos.x, pos.z) == Season::Winter && (h / 1000).is_multiple_of(2),
                    police: false,
                });
                break;
            }
        }
    }
    out
}

/// One frame, ready to be drawn by either renderer.
pub struct Scene {
    pub cam: Camera,
    pub env: Env,
    pub entities: Vec<Entity>,
    /// Marker under the player: centre and radius.
    pub ring: Option<(V2, f32)>,
    pub lights: Vec<Light>,
    pub spots: Vec<Spot>,
    pub points: Vec<Point>,
    /// Buildings (index + 1) cut away because they hide the player.
    pub hidden: HashSet<u16>,
    /// The player's car when it is seen from the driver's seat.
    pub cockpit: Option<CarLook>,
    pub crosshair: bool,
    pub knocked_out: bool,
}

impl Game {
    pub fn new(world: World, seed: u64) -> Game {
        let (grid, chunks) = build_static(&world);
        let lights = static_lights(&world);
        let mut rng = Rng::new(seed ^ 0x5EED);
        // Start in the car, on an east-bound lane near the middle of the map.
        let z0 = world.hroads[world.hroads.len() / 2];
        let mid = world.w / 2;
        let x = world
            .vroads
            .iter()
            .map(|&v| v + 3)
            .min_by_key(|&v| (v - mid).abs())
            .unwrap_or(mid);
        let pos = v2((x as f32 + 0.5) * TILE, (z0 as f32 + 1.5) * TILE);
        let car = PlayerCar {
            pos,
            vel: v2(0.0, 0.0),
            yaw: 0.0,
            speed: 0.0,
            steer: 0.0,
            color: v3(0.85, 0.12, 0.10),
            braking: false,
            hp: PLAYER_CAR_HP,
            police: false,
        };
        let me = Walker {
            pos,
            yaw: 0.0,
            phase: 0.0,
            moving: false,
            hp: PLAYER_MAX_HP,
            regen_delay: 0.0,
            ko: 0.0,
            weapon: 0,
            cooldown: 0.0,
            aim_t: 0.0,
        };
        let snow = (0..SNOWFLAKES_MAX)
            .map(|_| v3(rng.rangef(-40.0, 40.0), rng.rangef(0.0, 30.0), rng.rangef(-40.0, 40.0)))
            .collect();
        static ID: AtomicU64 = AtomicU64::new(1);
        let mut g = Game {
            id: ID.fetch_add(1, Ordering::Relaxed),
            tracks: Tracks::new(world.size_m()),
            world,
            grid,
            chunks,
            lights,
            broken_windows: HashSet::new(),
            cracks: HashMap::new(),
            car,
            car_damage: false,
            me,
            in_car: true,
            car_respawn: 0.0,
            ai: Vec::new(),
            peds: Vec::new(),
            wrecks: Vec::new(),
            parked: Vec::new(),
            police: Police::default(),
            shots: Vec::new(),
            parts: Vec::new(),
            flashes: Vec::new(),
            hour: 15.5,
            view: View::Iso,
            iso_rot: 0,
            zoom: 14.0,
            snow,
            rng,
            msg: String::new(),
            msg_t: 0.0,
            t: 0.0,
            weather_t: 0.0,
            storm: 0.0,
            drift: v2(0.0, 0.0),
            focus: pos,
            repair_t: 0.0,
            quit: false,
        };
        g.parked = parked_cars(&g.world);
        g.repopulate();
        g.say("Welcome to Winter City! Arrows drive, E gets out, Esc opens the menu.");
        g
    }

    /// Replace all NPC cars and pedestrians with new ones around the player.
    pub(crate) fn repopulate(&mut self) {
        let pos = self.player_pos();
        self.ai.clear();
        self.peds.clear();
        for _ in 0..AI_CARS {
            if let Some(c) = self.spawn_ai_car(pos, 15.0, 130.0) {
                self.ai.push(c);
            }
        }
        for _ in 0..PEDS {
            if let Some(p) = self.spawn_ped(pos, 6.0, 90.0) {
                self.peds.push(p);
            }
        }
    }

    pub fn say(&mut self, s: &str) {
        self.msg = s.to_string();
        self.msg_t = 4.0;
    }

    pub fn player_pos(&self) -> V2 {
        if self.in_car {
            self.car.pos
        } else {
            self.me.pos
        }
    }

    fn iso_azimuth(&self) -> f32 {
        (225.0f32 + 90.0 * self.iso_rot as f32).to_radians()
    }

    pub fn weapon(&self) -> Weapon {
        Weapon::ALL[self.me.weapon]
    }

    // ------------------------------------------------------------------
    // Update
    // ------------------------------------------------------------------

    pub fn action(&mut self, a: Action) {
        match a {
            Action::Quit => self.quit = true,
            // The terminal owns the charset; main.rs switches it.
            Action::CycleCharset => {}
            Action::Horn => {
                if self.in_car {
                    self.clear_the_way(true);
                    self.say("Beep beep!");
                }
            }
            Action::ToggleView => {
                self.view = if self.view == View::Iso { View::First } else { View::Iso };
            }
            Action::ToggleNight => {
                self.hour = if Env::at(self.hour).night > 0.5 { 11.0 } else { 22.0 };
                self.say(if self.hour < 12.0 {
                    "Fast forward to the day"
                } else {
                    "Fast forward to the night"
                });
            }
            Action::RotateCamera => self.iso_rot = (self.iso_rot + 1) % 4,
            Action::ZoomIn => self.zoom = (self.zoom / 1.25).max(8.0),
            Action::ZoomOut => self.zoom = (self.zoom * 1.25).min(60.0),
            Action::EnterExit => self.enter_exit(),
            Action::Fire => self.player_fire(),
            Action::NextWeapon => {
                self.me.weapon = (self.me.weapon + 1) % Weapon::ALL.len();
                self.say(&format!("Weapon: {}", self.weapon().name()));
            }
            Action::Weapon(i) => {
                if i < Weapon::ALL.len() {
                    self.me.weapon = i;
                    self.say(&format!("Weapon: {}", self.weapon().name()));
                }
            }
        }
    }

    fn enter_exit(&mut self) {
        if self.me.ko > 0.0 {
            return;
        }
        if self.in_car {
            if self.car.speed.abs() > 4.0 {
                self.say("Slow down before getting out!");
            } else {
                self.exit_car(false);
            }
        } else {
            self.enter_nearest_car();
        }
    }

    /// Get into the closest car within reach: the player's own, a parked one,
    /// or one in traffic (its driver won't be happy).
    fn enter_nearest_car(&mut self) {
        const REACH: f32 = 3.6;
        enum Which {
            Own,
            Parked(usize),
            Traffic(usize),
        }
        let me = self.me.pos;
        let own = (self.car.hp > 0.0).then_some((self.car.pos, Which::Own));
        let parked = self.parked.iter().enumerate().map(|(k, c)| (c.pos, Which::Parked(k)));
        let traffic = self
            .ai
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.wrecked && c.speed < 7.0)
            .map(|(k, c)| (c.pos(), Which::Traffic(k)));
        let best = own
            .into_iter()
            .chain(parked)
            .chain(traffic)
            .map(|(p, w)| ((p - me).len(), w))
            .filter(|c| c.0 < REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let found = best.is_some();
        match best {
            Some((_, Which::Own)) => self.say(""),
            Some((_, Which::Parked(k))) => {
                let c = self.parked.swap_remove(k);
                self.take_car(c);
                self.say("Nice car. Is it yours?");
                if c.police {
                    self.crime(1.0);
                } else if self.rng.chance(0.4) {
                    self.crime(0.5);
                    self.say("The alarm goes off!");
                }
            }
            Some((_, Which::Traffic(k))) => {
                let c = self.ai.swap_remove(k);
                self.take_car(Parked {
                    pos: c.pos(),
                    yaw: c.yaw,
                    color: c.color,
                    hp: PLAYER_CAR_HP * (c.hp / AI_CAR_HP),
                    roof_snow: false,
                    police: c.police,
                });
                // The driver ends up on the street and runs.
                let door = self.car.pos - V2::from_yaw(self.car.yaw).right() * 1.9;
                let mut driver = Ped {
                    look: PersonLook {
                        coat: self.rng.pick(&COATS),
                        hat: self.rng.pick(&COATS) * 0.8,
                    },
                    ..Ped::at(door)
                };
                driver.flee(self.car.pos, 7.0);
                self.peds.push(driver);
                self.say("Hey! That's my car!");
                self.crime(if c.police { 1.5 } else { 0.8 });
            }
            None if self.car.hp <= 0.0 => self.say("Your car is wrecked. A new one is on its way."),
            None => {
                let d = (me - self.car.pos).len();
                self.say(&format!("No car within reach. Yours is {d:.0} m away"));
            }
        }
        self.in_car = found;
    }

    /// Make `c` the player's car; the old one stays where it is.
    fn take_car(&mut self, c: Parked) {
        let old = &self.car;
        if old.hp > 0.0 {
            self.parked.push(Parked {
                pos: old.pos,
                yaw: old.yaw,
                color: old.color,
                hp: old.hp,
                roof_snow: false,
                police: old.police,
            });
        } else {
            self.add_wreck(old.pos, old.yaw);
        }
        self.car_respawn = 0.0;
        self.car = PlayerCar {
            pos: c.pos,
            vel: v2(0.0, 0.0),
            yaw: c.yaw,
            speed: 0.0,
            steer: 0.0,
            color: c.color,
            braking: false,
            hp: c.hp,
            police: c.police,
        };
    }

    pub(crate) fn add_wreck(&mut self, pos: V2, yaw: f32) {
        self.wrecks.push(Wreck { pos, yaw });
        if self.wrecks.len() > 8 {
            self.wrecks.remove(0);
        }
    }

    /// Position and heading of all cars nobody drives: wrecks and parked ones.
    pub(crate) fn standing_cars(&self) -> impl Iterator<Item = (V2, f32)> + '_ {
        let wrecks = self.wrecks.iter().map(|w| (w.pos, w.yaw));
        wrecks.chain(self.parked.iter().map(|c| (c.pos, c.yaw)))
    }

    /// Put the player on the street next to the car.
    pub(crate) fn exit_car(&mut self, forced: bool) {
        let f = V2::from_yaw(self.car.yaw);
        let r = f.right();
        let spots = [-r * 1.8, r * 1.8, -f * 3.3, f * 3.3, -r * 3.0, r * 3.0];
        let pos = spots
            .iter()
            .map(|&o| self.car.pos + o)
            .find(|p| !self.walker_blocked(*p))
            // E.g. in the water: wade to the nearest dry spot.
            .unwrap_or_else(|| self.walk_spot_near(self.car.pos));
        self.me.pos = pos;
        self.me.yaw = self.car.yaw;
        self.in_car = false;
        if !forced {
            self.car.speed = 0.0;
        }
    }

    fn player_fire(&mut self) {
        if self.in_car {
            self.say("Get out of the car to use a weapon (E)");
            return;
        }
        if self.me.ko > 0.0 || self.me.cooldown > 0.0 {
            return;
        }
        let w = self.weapon();
        self.me.cooldown = w.cooldown();
        self.me.aim_t = 1.5;
        let from = self.world.above(self.me.pos + V2::from_yaw(self.me.yaw) * 0.6, 1.4);
        let aim = self.auto_aim(w).unwrap_or_else(|| {
            let fwd = V2::from_yaw(self.me.yaw);
            self.world.above(
                self.me.pos + fwd * w.range() * 0.6,
                if w == Weapon::Snowball { 1.0 } else { 1.4 },
            )
        });
        self.me.yaw = (aim - from).xz().yaw();
        self.fire(Owner::Player, w, from, aim, 0.01);
    }

    /// Lock on to the most central target in front of the player.
    fn auto_aim(&self, w: Weapon) -> Option<V3> {
        let fwd = V2::from_yaw(self.me.yaw);
        let me = self.me.pos;
        let mut best: Option<(f32, V3)> = None;
        let consider = |p: V3, best: &mut Option<(f32, V3)>| {
            let d = p.xz() - me;
            let dist = d.len();
            if dist < 1.0 || dist > w.range() {
                return;
            }
            let ang = (d.norm().dot(fwd)).clamp(-1.0, 1.0).acos();
            if ang > 0.3 {
                return;
            }
            let score = ang + dist * 0.004;
            if best.is_none_or(|b| score < b.0) && line_clear(&self.world, self.world.above(me, 1.4), p) {
                *best = Some((score, p));
            }
        };
        for p in &self.peds {
            if p.down <= 0.0 {
                consider(self.world.above(p.pos, 1.2), &mut best);
            }
        }
        for c in &self.ai {
            consider(self.world.above(c.pos(), 0.8), &mut best);
        }
        for (pi, p) in self.world.props.iter().enumerate() {
            if !self.world.prop_broken[pi] && p.kind.max_hp().is_some() {
                let pp = v2(p.x, p.z);
                if (pp - me).len() < w.range() {
                    consider(self.world.above(pp, p.kind.height() * 0.5), &mut best);
                }
            }
        }
        best.map(|b| b.1)
    }

    pub fn update(&mut self, dt: f32, c: Controls) {
        self.t += dt;
        let before = self.track_points();
        self.hour = (self.hour + dt * 24.0 / DAY_SECONDS) % 24.0;
        self.msg_t -= dt;

        if self.me.ko > 0.0 {
            self.me.ko -= dt;
            if self.me.ko <= 0.0 {
                self.me.hp = PLAYER_MAX_HP;
                self.calm_everyone();
                self.say("You come round, feeling a bit cold.");
            }
        } else if self.in_car {
            self.drive(dt, c);
        } else {
            self.walk(dt, c);
        }
        if !self.in_car {
            self.coast_parked_car(dt);
        }
        self.me.cooldown -= dt;
        self.me.aim_t -= dt;
        self.me.regen_delay -= dt;
        if self.me.regen_delay <= 0.0 && self.me.ko <= 0.0 {
            self.me.hp = (self.me.hp + dt * 0.5).min(PLAYER_MAX_HP);
        }
        if !self.car_damage && self.car.hp > 0.0 {
            // Damage from before it was switched off is gone too.
            self.car.hp = PLAYER_CAR_HP;
        }
        if self.car.hp <= 0.0 {
            if self.rng.chance(dt * 8.0) {
                let p = self.car.pos;
                self.smoke(self.world.above(p, 1.3), true);
            }
            self.car_respawn -= dt;
            if self.car_respawn <= 0.0 {
                self.deliver_new_car();
            }
        } else if self.car.hp < PLAYER_CAR_HP * 0.35 && self.rng.chance(dt * 4.0) {
            let p = self.car.pos + V2::from_yaw(self.car.yaw) * 1.8;
            self.smoke(self.world.above(p, 1.0), false);
        }

        self.update_police(dt);
        self.update_traffic(dt);
        self.update_peds(dt);
        self.update_projectiles(dt);
        self.update_particles(dt);
        self.leave_tracks(&before, dt);
        self.respawn_far_away();
        self.repair_t -= dt;
        if self.repair_t <= 0.0 {
            self.repair_t = 5.0;
            self.repair_city();
        }
        self.update_snow(dt);
        let k = 1.0 - (-8.0 * dt).exp();
        self.focus = self.focus + (self.player_pos() - self.focus) * k;
    }

    /// Where wheels and feet are, to connect with where they are next.
    fn track_points(&self) -> TrackPoints {
        TrackPoints {
            car: (self.car.pos, self.car.yaw),
            ai: self.ai.iter().map(|c| (c.pos(), c.yaw)).collect(),
            me: self.me.phase,
            peds: self.peds.iter().map(|p| p.phase).collect(),
        }
    }

    /// How deep something heavy sinks in at a point (0 = leaves no track).
    fn softness(&self, p: V2) -> u8 {
        let tile = self
            .world
            .tile((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32);
        match (self.world.season_at(p.x, p.z), tile) {
            (_, Tile::Water | Tile::Building) => 0,
            (Season::Winter, _) => 210,
            (_, Tile::Ground | Tile::Field | Tile::Forest) => 120,
            (_, Tile::Sand) => 170,
            _ => 0,
        }
    }

    fn leave_tracks(&mut self, before: &TrackPoints, dt: f32) {
        let roll = |g: &mut Game, a: (V2, f32), b: (V2, f32)| {
            if (a.0 - b.0).len() < 1e-3 {
                return;
            }
            for (along, side) in [(-1.38, -0.8), (-1.38, 0.8), (1.38, -0.8), (1.38, 0.8)] {
                let wheel = |(p, yaw): (V2, f32)| {
                    let f = V2::from_yaw(yaw);
                    p + f * along + f.right() * side
                };
                let depth = g.softness(wheel(b));
                if depth > 0 {
                    g.tracks.line(wheel(a), wheel(b), depth);
                }
            }
        };
        roll(self, before.car, (self.car.pos, self.car.yaw));
        for (k, &a) in before.ai.iter().enumerate().take(self.ai.len()) {
            let b = (self.ai[k].pos(), self.ai[k].yaw);
            roll(self, a, b);
        }
        // A footprint whenever the walking cycle starts a new step.
        let step = |phase: f32| (phase / PI).floor() as i32;
        let mut feet = Vec::new();
        for (p, &old) in self.peds.iter().zip(&before.peds) {
            if p.moving && p.down <= 0.0 && step(p.phase) != step(old) {
                feet.push((p.pos, p.yaw, step(p.phase)));
            }
        }
        if !self.in_car && self.me.moving && step(self.me.phase) != step(before.me) {
            feet.push((self.me.pos, self.me.yaw, step(self.me.phase)));
        }
        for (p, yaw, n) in feet {
            let side = if n % 2 == 0 { 0.14 } else { -0.14 };
            let q = p + V2::from_yaw(yaw).right() * side;
            let depth = self.softness(q);
            self.tracks.stamp(q, depth / 5 * 4);
        }
        // Tracks last a few minutes, much less in a blizzard.
        let rows = self.tracks.h as f32 * dt * (0.8 + 3.0 * self.storm);
        self.tracks.fade(rows.ceil() as usize);
    }

    fn calm_everyone(&mut self) {
        for p in self.peds.iter_mut() {
            if matches!(p.mode, PedMode::Fight { target: Target::Player }) {
                p.mode = PedMode::Walk;
                p.tgt = ((p.pos.x / TILE).floor() as i32, (p.pos.z / TILE).floor() as i32);
            }
        }
    }

    fn deliver_new_car(&mut self) {
        let old = Wreck {
            pos: self.car.pos,
            yaw: self.car.yaw,
        };
        let near = self.player_pos();
        if let Some(c) = self.spawn_ai_car(near, 8.0, 40.0) {
            self.add_wreck(old.pos, old.yaw);
            self.car = PlayerCar {
                pos: c.pos(),
                vel: v2(0.0, 0.0),
                yaw: c.yaw,
                speed: 0.0,
                steer: 0.0,
                color: self.rng.pick(&CAR_COLORS),
                braking: false,
                hp: PLAYER_CAR_HP,
                police: false,
            };
            let d = (self.car.pos - near).len();
            self.say(&format!("A new car is waiting for you {:.0} m away.", d));
        } else {
            self.car_respawn = 2.0;
        }
    }

    /// Push the car out of anything it overlaps: away from other cars that
    /// drove into it, and out of trees or walls a turn swung it into.
    fn separate_car(&mut self, dt: f32) {
        let (pos, yaw) = (self.car.pos, self.car.yaw);
        let mine = car_circles(pos, yaw);
        let mut push = v2(0.0, 0.0);
        let others = self.ai.iter().map(|a| (a.pos(), a.yaw)).chain(self.standing_cars());
        for (p, y) in others {
            let touching = car_circles(p, y)
                .iter()
                .any(|o| mine.iter().any(|c| (*c - *o).len() < CAR_RADIUS * 2.0));
            if touching {
                let d = pos - p;
                push = push
                    + if d.len() > 0.1 {
                        d.norm()
                    } else {
                        V2::from_yaw(y).right()
                    };
            }
        }
        if push.len() > 1e-6 {
            self.car.pos = pos + push.norm() * (4.0 * dt);
            return;
        }
        let solid = |q: V2| -> f32 {
            car_circles(q, yaw)
                .iter()
                .map(|c| self.world.circle_penetration(c.x, c.z, CAR_RADIUS))
                .sum()
        };
        let overlap = solid(pos);
        if overlap < 0.01 {
            return;
        }
        const E: f32 = 0.05;
        let g = v2(
            solid(pos + v2(E, 0.0)) - solid(pos - v2(E, 0.0)),
            solid(pos + v2(0.0, E)) - solid(pos - v2(0.0, E)),
        );
        if g.len() > 1e-6 {
            self.car.pos = pos - g.norm() * (4.0 * dt).min(overlap);
        }
    }

    fn drive(&mut self, dt: f32, c: Controls) {
        self.separate_car(dt);
        let car = &mut self.car;
        if car.hp <= 0.0 {
            return;
        }
        if c.up {
            car.speed += if car.speed < -0.5 { 12.0 } else { 7.0 } * dt;
        }
        if c.down {
            car.speed -= if car.speed > 0.5 { 12.0 } else { 4.0 } * dt;
        }
        if c.space {
            car.speed = approach(car.speed, 0.0, 15.0 * dt);
        }
        // Hills slow the car down or speed it up. Standing, the brakes hold.
        if car.speed.abs() > 0.6 {
            let grade = self.world.grade(car.pos, V2::from_yaw(car.yaw));
            car.speed -= 9.8 * grade / (1.0 + grade * grade).sqrt() * dt;
        }
        // Snow is slippery, wet spring roads a little, dry roads not at all.
        let (drag, grip) = match self.world.season_at(car.pos.x, car.pos.z) {
            Season::Winter => (0.4, 5.0),
            Season::Spring => (0.7, 8.0),
            _ => (0.9, 11.0),
        };
        if !c.up && !c.down {
            // Coasting: very little drag on snow, more on dry asphalt.
            car.speed = approach(car.speed, 0.0, (drag + 0.008 * car.speed * car.speed) * dt);
        }
        car.speed = clamp(car.speed, -7.0, 28.0);
        car.braking = (c.down && car.speed > 0.3) || c.space;
        let target = c.right as i32 as f32 - c.left as i32 as f32;
        car.steer = approach(car.steer, target, 4.0 * dt);
        let max_angle = 0.55 / (1.0 + car.speed.abs() / 14.0);
        let yaw_rate = car.speed / 2.6 * (car.steer * max_angle).tan();
        let new_yaw = car.yaw + yaw_rate * dt;
        // The car slides a little before the tyres bite.
        let desired = V2::from_yaw(new_yaw) * car.speed;
        let grip = if c.space { grip * 0.3 } else { grip };
        let vel = car.vel + (desired - car.vel) * (1.0 - (-grip * dt).exp());
        let mut vel = vel;
        let depth = self.wading(self.car.pos, self.car.yaw);
        let ahead = self.wading(self.car.pos + vel * dt, new_yaw);
        if ahead > 0.0 {
            // Water brakes hard, the more the deeper it gets; coming out again
            // is slow work too.
            let deeper = ahead > depth;
            let limit = if deeper {
                15.0 * (1.0 - ahead / MAX_WADING).max(0.0)
            } else {
                4.0
            };
            let fast = vel.len();
            if fast > limit {
                if fast > 2.5 {
                    self.splash(fast);
                }
                vel = vel * (limit / fast);
                self.car.speed = clamp(self.car.speed, -limit, limit);
            }
            if deeper && ahead >= MAX_WADING {
                (self.car.speed, self.car.vel) = (0.0, v2(0.0, 0.0));
                if self.msg_t <= 0.0 {
                    self.say("Too deep! Back out of the water.");
                }
                return;
            }
        }
        let car = &mut self.car;
        let new_pos = car.pos + vel * dt;
        let (old_pos, old_yaw, speed) = (car.pos, car.yaw, car.speed);
        match self.car_hit(new_pos, new_yaw) {
            None => {
                self.car.pos = new_pos;
                self.car.yaw = new_yaw;
                self.car.vel = vel;
            }
            Some(CarHit::Wall) if ahead > 0.0 => {
                // The foot of a bridge, or a wall at the shore: just stop.
                (self.car.speed, self.car.vel) = (0.0, v2(0.0, 0.0));
            }
            Some(hit) => {
                let impact = vel.len();
                // Already touching something (another car pushed into us, or a
                // turn swung the car into a tree)? Any move that gets us
                // further out is allowed, so the car can never get wedged.
                let before = self.car_overlap(old_pos, old_yaw);
                if before > 0.01 && self.car_overlap(new_pos, new_yaw) < before - 1e-4 {
                    self.car.pos = new_pos;
                    self.car.yaw = new_yaw;
                    self.car.vel = vel * 0.5;
                    return;
                }
                let mut bounce = true;
                match hit {
                    CarHit::Prop(pi) => {
                        let kind = self.world.props[pi].kind;
                        if kind.max_hp().is_some() && impact > 4.0 {
                            if self.world.damage_prop(pi, 100.0) {
                                self.on_prop_broken(pi);
                            }
                            bounce = false;
                            self.car.speed *= 0.7;
                            self.car.vel = self.car.vel * 0.7;
                        }
                    }
                    CarHit::Ped(j) => {
                        self.crime(if self.peds[j].officer { 1.0 } else { 0.6 });
                        self.knock_down_ped(j, vel);
                        bounce = false;
                        self.car.speed *= 0.8;
                    }
                    CarHit::Ai(j) => {
                        if impact > 5.0 {
                            if impact > 9.0 || self.ai[j].police {
                                self.crime(0.3);
                            }
                            self.hit_ai_car(j, (impact - 5.0) * 0.6);
                        }
                    }
                    CarHit::Parked(k) => {
                        if impact > 5.0 {
                            self.hit_parked(k, (impact - 5.0) * 0.6);
                        }
                    }
                    CarHit::Wall => {}
                }
                if bounce {
                    self.car.pos = old_pos;
                    self.car.yaw = old_yaw;
                    self.car.speed = -speed * 0.25;
                    self.car.vel = vel * -0.2;
                    if impact > 6.0 {
                        self.hit_player_car((impact - 6.0) * 0.5);
                        let p = self.world.above(old_pos + V2::from_yaw(old_yaw) * 2.2, 0.8);
                        self.burst(p, v3(0.95, 0.96, 1.0), 14, 4.0, false);
                        if impact > 9.0 {
                            self.say("Crash!");
                        }
                    }
                }
            }
        }
    }

    /// How far from the shore the deepest part of the car would be.
    fn wading(&self, pos: V2, yaw: f32) -> f32 {
        car_circles(pos, yaw)
            .iter()
            .map(|&c| self.world.water_depth(c))
            .fold(0.0, f32::max)
    }

    /// Water (or broken ice) thrown up by the car.
    fn splash(&mut self, speed: f32) {
        for p in car_circles(self.car.pos, self.car.yaw) {
            if self.world.water_depth(p) > 0.0 || speed > 6.0 {
                let at = self.world.above(p, 0.3);
                self.burst(
                    at,
                    v3(0.80, 0.90, 0.97),
                    (speed * 1.2) as usize,
                    2.0 + speed * 0.3,
                    false,
                );
            }
        }
    }

    fn coast_parked_car(&mut self, dt: f32) {
        let car = &mut self.car;
        car.speed = 0.0;
        car.vel = car.vel * (-3.0 * dt).exp();
        let new_pos = car.pos + car.vel * dt;
        let yaw = car.yaw;
        if self.car_hit(new_pos, yaw).is_none() && self.wading(new_pos, yaw) < MAX_WADING {
            self.car.pos = new_pos;
        } else {
            self.car.vel = v2(0.0, 0.0);
        }
    }

    /// Total depth by which the player's car at this pose overlaps solid things
    /// and other cars (people are knocked aside, so they don't count).
    fn car_overlap(&self, pos: V2, yaw: f32) -> f32 {
        let circles = car_circles(pos, yaw);
        let mut total = 0.0;
        for c in circles {
            total += self.world.circle_penetration(c.x, c.z, CAR_RADIUS);
        }
        let others = self.ai.iter().map(|a| (a.pos(), a.yaw)).chain(self.standing_cars());
        for (p, y) in others {
            for o in car_circles(p, y) {
                for c in circles {
                    total += (CAR_RADIUS * 2.0 - (c - o).len()).max(0.0);
                }
            }
        }
        total
    }

    /// What the player's car would hit at this position and heading.
    fn car_hit(&self, pos: V2, yaw: f32) -> Option<CarHit> {
        let circles = car_circles(pos, yaw);
        for c in circles {
            if let Some(pi) = self.world.prop_hit(c.x, c.z, CAR_RADIUS) {
                return Some(CarHit::Prop(pi));
            }
            if self.world.car_blocked(c.x, c.z, CAR_RADIUS) {
                return Some(CarHit::Wall);
            }
        }
        for (j, a) in self.ai.iter().enumerate() {
            for p in car_circles(a.pos(), a.yaw) {
                if circles.iter().any(|c| (*c - p).len() < CAR_RADIUS * 2.0) {
                    return Some(CarHit::Ai(j));
                }
            }
        }
        for w in &self.wrecks {
            for p in car_circles(w.pos, w.yaw) {
                if circles.iter().any(|c| (*c - p).len() < CAR_RADIUS * 2.0) {
                    return Some(CarHit::Wall);
                }
            }
        }
        for (k, c) in self.parked.iter().enumerate() {
            for p in car_circles(c.pos, c.yaw) {
                if circles.iter().any(|c| (*c - p).len() < CAR_RADIUS * 2.0) {
                    return Some(CarHit::Parked(k));
                }
            }
        }
        for (j, p) in self.peds.iter().enumerate() {
            if p.down <= 0.0 && circles.iter().any(|c| (*c - p.pos).len() < CAR_RADIUS + PED_RADIUS) {
                return Some(CarHit::Ped(j));
            }
        }
        None
    }

    fn walker_blocked(&self, p: V2) -> bool {
        const R: f32 = 0.3;
        if self.world.circle_blocked(p.x, p.z, R) {
            return true;
        }
        let car_hit = |pos: V2, yaw: f32| car_circles(pos, yaw).iter().any(|c| (*c - p).len() < CAR_RADIUS + R);
        car_hit(self.car.pos, self.car.yaw)
            || self.ai.iter().any(|a| car_hit(a.pos(), a.yaw))
            || self.standing_cars().any(|(p, yaw)| car_hit(p, yaw))
    }

    fn walk(&mut self, dt: f32, c: Controls) {
        const SPEED: f32 = 3.2;
        if c.space {
            self.player_fire();
        }
        let mut mv = v2(0.0, 0.0);
        match self.view {
            View::Iso => {
                // Arrows move relative to the screen.
                let up = V2::from_yaw(self.iso_azimuth());
                let right = up.right();
                if c.up {
                    mv = mv + up;
                }
                if c.down {
                    mv = mv - up;
                }
                if c.right {
                    mv = mv + right;
                }
                if c.left {
                    mv = mv - right;
                }
                if mv.len() > 0.0 {
                    mv = mv.norm();
                    self.me.yaw = mv.yaw();
                }
            }
            View::First => {
                // Up/down walk, left/right turn.
                if c.left {
                    self.me.yaw -= 2.4 * dt;
                }
                if c.right {
                    self.me.yaw += 2.4 * dt;
                }
                let fwd = V2::from_yaw(self.me.yaw);
                if c.up {
                    mv = fwd;
                }
                if c.down {
                    mv = fwd * -0.6;
                }
            }
        }
        self.me.moving = mv.len() > 0.0;
        if self.me.moving {
            self.me.phase += dt * 9.0;
            let d = mv * (SPEED * dt);
            let p = self.me.pos;
            for cand in [p + d, p + v2(d.x, 0.0), p + v2(0.0, d.z)] {
                if !self.walker_blocked(cand) {
                    self.me.pos = cand;
                    break;
                }
            }
        }
    }

    fn respawn_far_away(&mut self) {
        let focus = self.player_pos();
        // Patrol cars are extra; take the place of cars the player took.
        while self.ai.len() < AI_CARS {
            match self.spawn_ai_car(focus, 60.0, 130.0) {
                Some(c) => self.ai.push(c),
                None => break,
            }
        }
        for i in 0..self.ai.len() {
            if (self.ai[i].pos() - focus).len() > 150.0 {
                if let Some(c) = self.spawn_ai_car(focus, 60.0, 130.0) {
                    self.ai[i] = c;
                }
            }
        }
        for i in 0..self.peds.len() {
            if (self.peds[i].pos - focus).len() > 110.0 {
                if let Some(p) = self.spawn_ped(focus, 40.0, 95.0) {
                    self.replace_ped(i, p);
                }
            }
        }
    }

    fn update_snow(&mut self, dt: f32) {
        let (center, half) = match self.view {
            View::Iso => (self.focus, self.zoom * 2.6),
            View::First => (self.player_pos(), 30.0),
        };
        self.weather_t += dt;
        let p = self.player_pos();
        // Blizzards come and go every few minutes, only in winter districts.
        let target = if self.world.season_at(p.x, p.z) == Season::Winter {
            storm_at(self.world.seed, self.weather_t)
        } else {
            0.0
        };
        self.storm = approach(self.storm, target, 0.25 * dt);
        let wind = (self.t * 0.15).sin() * 1.2 + self.storm * 9.0;
        self.drift = self.drift + v2(wind, wind * 0.2) * dt;
        for (k, f) in self.snow.iter_mut().enumerate() {
            // Snow drifts, rain falls fast, leaves flutter.
            let (fall, sway) = match self.world.season_at(f.x, f.z) {
                Season::Spring => (9.0 + (k % 5) as f32, 0.1),
                Season::Autumn => (0.7 + (k % 5) as f32 * 0.1, 1.4),
                _ => (1.0 + (k % 7) as f32 * 0.12 + self.storm * 2.5, 0.4),
            };
            f.y -= fall * dt;
            f.x += (wind + ((self.t + k as f32) * 0.9).sin() * sway) * dt;
            f.z += ((self.t * 0.7 + k as f32 * 1.3).cos() * sway * 0.5) * dt;
            let ground = self.world.height(f.x, f.z);
            if f.y < ground {
                f.y += 30.0;
            } else if f.y > ground + 34.0 {
                f.y -= 30.0;
            }
            let wrap = |v: f32, c: f32| c + (v - c + half).rem_euclid(2.0 * half) - half;
            f.x = wrap(f.x, center.x);
            f.z = wrap(f.z, center.z);
        }
    }

    // ------------------------------------------------------------------
    // Rendering
    // ------------------------------------------------------------------

    /// Everything visible from the current camera, independent of how it is
    /// drawn. `first_reach` is the viewing distance in first person, metres.
    pub fn scene(&self, aspect: f32, first_reach: f32) -> Scene {
        let env = Env::at(self.hour).stormy(self.storm);
        let cam = self.camera(aspect);
        let focus = match self.view {
            View::Iso => self.focus,
            View::First => cam.eye.xz(),
        };
        let reach = match self.view {
            View::Iso => self.zoom * aspect * 1.5 + 12.0,
            View::First => first_reach,
        };
        let visible = |p: V2, r: f32| (p - focus).len() < reach && sphere_visible(&cam, self.world.above(p, 1.0), r);
        let lights_on = env.lamps_on();

        let alarm = self.police.wanted > 0.0;
        let flash = 1 + ((self.t * 6.0) as i32 % 2) as u8;

        let mut entities = Vec::with_capacity(64);
        for &(pi, si) in &self.world.signal_posts {
            let p = &self.world.props[pi];
            let pos = v2(p.x, p.z);
            if !self.world.prop_broken[pi] && visible(pos, 4.0) {
                let along_x = V2::from_yaw(p.rot).x.abs() > 0.5;
                entities.push(Entity::Signal {
                    pos,
                    yaw: p.rot,
                    phase: self.world.signals[si].phase(along_x, self.t),
                });
            }
        }
        for c in &self.parked {
            if visible(c.pos, 3.0) {
                entities.push(Entity::Car {
                    pos: c.pos,
                    yaw: c.yaw,
                    look: CarLook {
                        color: if c.police { POLICE_WHITE } else { c.color },
                        roof_snow: c.roof_snow,
                        lights_on: false,
                        braking: false,
                        wrecked: false,
                        police: c.police,
                        flash: 0,
                    },
                    player: false,
                });
            }
        }
        for c in &self.ai {
            let pos = c.pos();
            if visible(pos, 3.0) {
                entities.push(Entity::Car {
                    pos,
                    yaw: c.yaw,
                    look: CarLook {
                        flash: if alarm && c.police && !c.wrecked { flash } else { 0 },
                        ..c.look(lights_on && !c.wrecked)
                    },
                    player: false,
                });
            }
        }
        for w in &self.wrecks {
            if visible(w.pos, 3.0) {
                entities.push(Entity::Car {
                    pos: w.pos,
                    yaw: w.yaw,
                    look: CarLook::wreck(),
                    player: false,
                });
            }
        }
        for p in &self.peds {
            if visible(p.pos, 1.5) {
                entities.push(Entity::Person {
                    pos: p.pos,
                    yaw: p.yaw,
                    look: p.look,
                    pose: p.pose(),
                    player: false,
                });
            }
        }
        let in_cockpit = self.in_car && self.view == View::First;
        let car_look = CarLook {
            color: if self.car.police { POLICE_WHITE } else { self.car.color },
            roof_snow: false,
            lights_on: lights_on && self.in_car,
            braking: self.car.braking && self.in_car,
            wrecked: self.car.hp <= 0.0,
            police: self.car.police,
            flash: 0,
        };
        if !in_cockpit {
            entities.push(Entity::Car {
                pos: self.car.pos,
                yaw: self.car.yaw,
                look: car_look,
                player: self.in_car,
            });
        }
        if !self.in_car && self.view == View::Iso {
            entities.push(Entity::Person {
                pos: self.me.pos,
                yaw: self.me.yaw,
                look: PersonLook {
                    coat: v3(0.1, 0.35, 0.75),
                    hat: v3(0.9, 0.85, 0.2),
                },
                pose: Pose {
                    phase: self.me.phase,
                    moving: self.me.moving,
                    down: self.me.ko > 0.0,
                    held: if self.me.aim_t > 0.0 {
                        self.weapon().held()
                    } else {
                        Held::Nothing
                    },
                },
                player: true,
            });
        }
        // A ring around the player, so they are easy to find.
        let marker = if self.in_car {
            (self.car.pos, CAR_HALF_LEN + 0.9)
        } else {
            (self.me.pos, 1.3)
        };
        let ring = (self.view == View::Iso).then_some(marker);
        Scene {
            lights: self.pick_lights(&env, &cam, focus, reach),
            spots: self.pick_spots(&env, focus),
            points: self.particle_points(),
            hidden: if self.view == View::Iso {
                self.occluders(&cam)
            } else {
                HashSet::new()
            },
            cam,
            env,
            entities,
            ring,
            cockpit: in_cockpit.then_some(car_look),
            crosshair: self.view == View::First && !self.in_car,
            knocked_out: self.me.ko > 0.0,
        }
    }

    /// The flakes in the air right now: more of them in a blizzard.
    fn snow(&self) -> &[V3] {
        let n = lerp(SNOWFLAKES as f32, SNOWFLAKES_MAX as f32, self.storm) as usize;
        &self.snow[..n.min(self.snow.len())]
    }

    /// Draw the frame with the software renderer (terminal and snapshots).
    pub fn render(&self, r: &mut Renderer) {
        let s = self.scene(r.w as f32 / r.h.max(1) as f32, 130.0);
        let mut dynamic = Vec::with_capacity(4096);
        for e in &s.entities {
            entity_mesh(&mut dynamic, &self.world, e);
        }
        if let Some((p, radius)) = s.ring {
            ring(&mut dynamic, &self.world, p, radius, v3(1.0, 0.82, 0.2));
        }
        let xray: Vec<Tri> = if self.view == View::Iso {
            dynamic.iter().filter(|t| t.id == PLAYER_ID).copied().collect()
        } else {
            Vec::new()
        };
        for &id in &s.hidden {
            building_stub(&mut dynamic, &self.world, id);
        }
        r.render(&Frame {
            cam: s.cam,
            env: s.env,
            world: &self.world,
            chunks: &self.chunks,
            dynamic: &dynamic,
            xray: &xray,
            lights: &s.lights,
            spots: &s.spots,
            snow: self.snow(),
            points: &s.points,
            broken_windows: &self.broken_windows,
            hidden: &s.hidden,
            time: self.t,
            tracks: &self.tracks,
        });
        if s.crosshair {
            draw_crosshair(r);
        }
        if let Some(look) = &s.cockpit {
            draw_hood(r, look.color, &s.env);
        }
        if s.knocked_out {
            for px in r.out.iter_mut() {
                for ch in px.iter_mut() {
                    *ch /= 3;
                }
            }
        }
    }

    /// Buildings standing between the iso camera and the player.
    fn occluders(&self, cam: &Camera) -> HashSet<u16> {
        let mut ids = HashSet::new();
        let back = -cam.fwd;
        let side = cam.right;
        let p = self.player_pos();
        for (s, h) in [(0.0, 0.3), (0.0, 1.5), (-2.5, 0.5), (2.5, 0.5), (-5.0, 0.5), (5.0, 0.5)] {
            let start = self.world.above(p, h) + side * s;
            for k in 0..140 {
                let q = start + back * (k as f32);
                if q.y > self.world.skyline {
                    break;
                }
                let hit = self.world.building_at_point(q.x, q.y, q.z);
                if let Some(b) = hit.filter(|&b| !self.world.razed[b]) {
                    ids.insert((b + 1) as u16);
                }
            }
        }
        ids
    }

    fn camera(&self, aspect: f32) -> Camera {
        match self.view {
            View::Iso => {
                let az = self.iso_azimuth();
                let pitch = 35.264f32.to_radians();
                let dir = v3(pitch.cos() * az.cos(), -pitch.sin(), pitch.cos() * az.sin());
                Camera::ortho(self.world.above(self.focus, 1.0), dir, self.zoom, aspect)
            }
            View::First => {
                let (eye, fwd) = if self.in_car {
                    // The driver tilts with the car.
                    let s = self.world.stand(self.car.pos, self.car.yaw, 1.4, 0.8);
                    (s.at(v3(-0.25, 1.3, -0.35)), s.dir(v3(1.0, -0.04, 0.0)))
                } else {
                    let (h, pitch) = if self.me.ko > 0.0 { (0.4, 0.5f32) } else { (1.65, -0.03) };
                    let f = V2::from_yaw(self.me.yaw);
                    // Look along the slope, so a hillside doesn't fill the view.
                    let slope = self.world.grade(self.me.pos + f * 3.0, f) * 0.6;
                    let fwd = (f * pitch.cos()).at(pitch.sin() + slope);
                    (self.world.above(self.me.pos, h), fwd)
                };
                Camera::perspective(eye, fwd, 65f32.to_radians(), aspect)
            }
        }
    }

    fn pick_lights(&self, env: &Env, cam: &Camera, focus: V2, reach: f32) -> Vec<Light> {
        let mut cands: Vec<(f32, Light)> = Vec::new();
        let day_dim = 1.0 - env.night;
        for sl in &self.lights {
            if !sl.always && !env.lamps_on() {
                continue;
            }
            let mut l = sl.light;
            let d = (l.pos.xz() - focus).len();
            if d > reach + l.radius {
                continue;
            }
            if !cam.ortho && (l.pos - cam.eye).dot(cam.fwd) < -l.radius {
                continue;
            }
            if sl.always {
                l.col = l.col * (1.0 - 0.7 * day_dim);
            }
            cands.push((d, l));
        }
        cands.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut lights: Vec<Light> = cands.into_iter().take(40).map(|c| c.1).collect();
        if self.police.wanted > 0.0 {
            // Light bars sweep the street in red and blue.
            let red = (self.t * 6.0) as i32 % 2 == 0;
            for c in self.ai.iter().filter(|c| c.police && !c.wrecked) {
                if (c.pos() - focus).len() < reach {
                    lights.push(Light {
                        pos: self.world.above(c.pos(), 2.0),
                        col: if red { v3(1.6, 0.15, 0.1) } else { v3(0.2, 0.4, 1.8) },
                        radius: 13.0,
                    });
                }
            }
        }
        // Rockets light up what they fly past.
        lights.extend(self.shots.iter().filter(|s| s.weapon == Weapon::Rocket).map(|s| Light {
            pos: s.pos,
            col: v3(1.0, 0.6, 0.25) * 1.6,
            radius: 9.0,
        }));
        lights.extend(self.flashes.iter().map(|f| f.light));
        lights
    }

    fn pick_spots(&self, env: &Env, focus: V2) -> Vec<Spot> {
        if !env.lamps_on() {
            return Vec::new();
        }
        let spot = |pos: V2, yaw: f32| {
            let s = self.world.stand(pos, yaw, 1.4, 0.8);
            Spot {
                pos: s.at(v3(2.3, 0.75, 0.0)),
                dir: s.dir(v3(1.0, -0.1, 0.0)).norm(),
                col: v3(1.0, 0.95, 0.85) * 2.2,
                range: 34.0,
                cos_in: 0.95,
                cos_out: 0.80,
            }
        };
        let mut spots = Vec::new();
        if self.in_car && self.car.hp > 0.0 {
            spots.push(spot(self.car.pos, self.car.yaw));
        }
        let mut ai: Vec<(f32, &AiCar)> = self
            .ai
            .iter()
            .filter(|c| !c.wrecked)
            .map(|c| ((c.pos() - focus).len(), c))
            .filter(|c| c.0 < 70.0)
            .collect();
        ai.sort_by(|a, b| a.0.total_cmp(&b.0));
        spots.extend(ai.iter().take(6).map(|(_, c)| spot(c.pos(), c.yaw)));
        spots
    }

    /// The walkable tile centre nearest to `p` (used to place the player).
    pub fn walk_spot_near(&self, p: V2) -> V2 {
        let (ci, cj) = ((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32);
        for r in 0..40i32 {
            for dj in -r..=r {
                for di in -r..=r {
                    if di.abs() != r && dj.abs() != r {
                        continue;
                    }
                    let (i, j) = (ci + di, cj + dj);
                    let c = v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
                    if self.world.ped_walkable(i, j) && !self.world.circle_blocked(c.x, c.z, 0.4) {
                        return c;
                    }
                }
            }
        }
        p
    }

    pub fn status(&self) -> String {
        let h = self.hour as u32;
        let m = ((self.hour - h as f32) * 60.0) as u32;
        let env = Env::at(self.hour);
        let phase = if env.night > 0.8 {
            "Night"
        } else if env.night < 0.2 {
            "Day"
        } else if self.hour < 12.0 {
            "Dawn"
        } else {
            "Dusk"
        };
        let view = if self.view == View::Iso { "ISO" } else { "1ST" };
        let hp = self.me.hp.ceil() as usize;
        let hearts = format!(
            "{}{}",
            "♥".repeat(hp),
            "·".repeat((PLAYER_MAX_HP as usize).saturating_sub(hp))
        );
        let who = if self.in_car {
            let mut who = format!("DRIVING {:>3.0} km/h", self.car.speed.abs() * 3.6);
            if self.car_damage {
                let pct = (self.car.hp / PLAYER_CAR_HP * 100.0).max(0.0);
                who += &format!("  car {pct:>3.0}%");
            }
            who
        } else {
            let d = self.car.pos - self.me.pos;
            let compass = compass(d, self.view, self.iso_azimuth(), self.me.yaw);
            format!(
                "ON FOOT {}  {}  car {:.0}m {}",
                hearts,
                self.weapon().name(),
                d.len(),
                compass
            )
        };
        let tail = if self.msg_t > 0.0 && !self.msg.is_empty() {
            self.msg.clone()
        } else if self.in_car {
            "←→ steer ↑↓ gas/brake Space handbrake E exit H horn V view M map N night Esc menu Q quit".into()
        } else {
            "arrows walk Space/F fire 1/2/3/W weapon E take car V view M map N night Esc menu Q quit".into()
        };
        let p = self.player_pos();
        let season = self.world.season_at(p.x, p.z).name();
        let weather = if self.storm > 0.4 { " BLIZZARD" } else { "" };
        let wanted = match self.police.stars() {
            0 => String::new(),
            n => format!(" │ WANTED {}{}", "★".repeat(n), "☆".repeat(3 - n)),
        };
        format!(" {h:02}:{m:02} {phase} │ {season}{weather}{wanted} │ {who} │ {view} │ {tail}")
    }
}

fn write_ppm(path: &std::path::Path, r: &Renderer) -> std::io::Result<()> {
    let mut data = format!("P6\n{} {}\n255\n", r.w, r.h).into_bytes();
    for px in &r.out {
        data.extend_from_slice(px);
    }
    std::fs::write(path, data)
}

/// Render the test scenes to `dir/*.ppm` with the software renderer.
pub fn snapshots(world: World, dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut r = Renderer::new(200, 112);
    scenes(world, &mut |g: &mut Game, name: &str| {
        let t = std::time::Instant::now();
        g.render(&mut r);
        eprintln!(
            "{name}: {:.1} ms, {} tris",
            t.elapsed().as_secs_f64() * 1000.0,
            r.tri_count
        );
        // The same frame as character cells, one file per text charset.
        for cs in [Charset::Shade, Charset::Ascii, Charset::Mono] {
            let cells = dump_cells(cs, &r.out, &r.tex, r.w, r.h);
            std::fs::write(dir.join(format!("{name}.{}.cells", cs.name())), cells)?;
        }
        write_ppm(&dir.join(format!("{name}.ppm")), &r)
    })
}

/// Set up a handful of scenes and hand each one to `draw` (development aid
/// for both renderers).
pub fn scenes(world: World, draw: &mut dyn FnMut(&mut Game, &str) -> std::io::Result<()>) -> std::io::Result<()> {
    let seed = world.seed;
    let mut g = Game::new(world, seed);
    let step = |g: &mut Game, secs: f32, c: Controls| {
        for _ in 0..(secs * 30.0) as i32 {
            g.update(1.0 / 30.0, c);
        }
    };
    let drive = Controls {
        up: true,
        ..Default::default()
    };
    step(&mut g, 2.0, drive);
    let mut shot = |g: &mut Game, name: &str, hour: f32, view: View| -> std::io::Result<()> {
        g.hour = hour;
        g.view = view;
        g.update(1.0 / 30.0, Controls::default());
        draw(g, name)
    };
    shot(&mut g, "iso_day", 12.0, View::Iso)?;
    shot(&mut g, "iso_dusk", 16.2, View::Iso)?;
    shot(&mut g, "iso_night", 22.0, View::Iso)?;
    shot(&mut g, "fp_car_day", 12.0, View::First)?;
    shot(&mut g, "fp_car_night", 22.0, View::First)?;
    // On foot near the Christmas tree.
    if let Some(x) = g.world.props.iter().find(|p| p.kind == PropKind::XmasTree) {
        let tree = v2(x.x, x.z);
        g.car.speed = 0.0;
        g.action(Action::EnterExit);
        g.me.pos = tree + v2(-14.0, 0.0);
        g.me.yaw = 0.0;
        g.focus = g.me.pos;
        shot(&mut g, "fp_walk_tree_night", 23.0, View::First)?;
        shot(&mut g, "iso_walk_tree_night", 23.0, View::Iso)?;
        g.action(Action::Weapon(1));
        for _ in 0..6 {
            g.me.cooldown = 0.0;
            g.action(Action::Fire);
            g.update(1.0 / 30.0, Controls::default());
        }
        shot(&mut g, "iso_fire_night", 23.0, View::Iso)?;
        g.action(Action::Weapon(2));
        g.me.cooldown = 0.0;
        g.action(Action::Fire);
        for _ in 0..12 {
            g.update(1.0 / 30.0, Controls::default());
        }
        shot(&mut g, "rocket_iso", 23.0, View::Iso)?;
        for _ in 0..90 {
            if g.flashes.iter().any(|f| f.light.radius > 15.0) {
                break;
            }
            g.update(1.0 / 30.0, Controls::default());
        }
        g.update(1.0 / 30.0, Controls::default());
        shot(&mut g, "rocket_blast", 23.0, View::Iso)?;
        // Bring down the building closest to the player.
        let me = g.me.pos;
        let centre = |g: &Game, b: usize| building_anchor(&g.world.buildings[b]);
        if let Some(b) = (0..g.world.buildings.len()).min_by(|&a, &b| {
            let d = |k: usize| (centre(&g, k) - me).len();
            d(a).total_cmp(&d(b))
        }) {
            let b0 = g.world.buildings[b].clone();
            let mid = centre(&g, b);
            let wall = v3(b0.x0 as f32 * TILE - 0.3, g.world.base(b) + 2.0, mid.z);
            g.me.pos = g.walk_spot_near(mid + (me - mid).norm() * ((me - mid).len().min(26.0)));
            g.focus = g.me.pos;
            for _ in 0..g.building_strength(b) {
                g.blast(wall, Owner::Player);
            }
            for _ in 0..8 {
                g.update(1.0 / 30.0, Controls::default());
            }
            shot(&mut g, "collapse", 13.0, View::Iso)?;
            for _ in 0..90 {
                g.update(1.0 / 30.0, Controls::default());
            }
            g.me.yaw = (mid - g.me.pos).yaw();
            shot(&mut g, "rubble_iso", 13.0, View::Iso)?;
            shot(&mut g, "rubble_fp", 13.0, View::First)?;
            g.me.pos = me;
            g.focus = me;
        }
        g.police = Police::default();
        g.me.hp = PLAYER_MAX_HP;

        // Close-up: a snowball fight, a knocked-over lamp and a wrecked car.
        let me = g.me.pos;
        g.peds.clear();
        for k in 0..2 {
            if let Some(mut p) = g.spawn_ped(me, 3.0, 9.0) {
                p.weapon = Some(Weapon::Snowball);
                p.mode = PedMode::Fight {
                    target: Target::Ped(1 - k),
                };
                p.mode_t = 30.0;
                g.peds.push(p);
            }
        }
        if let Some(pi) = (0..g.world.props.len())
            .filter(|&i| g.world.props[i].kind == PropKind::Lamp)
            .min_by(|&a, &b| {
                let d = |i: usize| (v2(g.world.props[i].x, g.world.props[i].z) - me).len();
                d(a).total_cmp(&d(b))
            })
        {
            g.world.damage_prop(pi, 100.0);
            g.on_prop_broken(pi);
        }
        g.wrecks.push(Wreck {
            pos: me + v2(6.0, 4.0),
            yaw: 0.4,
        });
        g.zoom = 9.0;
        g.me.aim_t = 2.0;
        for _ in 0..40 {
            g.update(1.0 / 30.0, Controls::default());
        }
        shot(&mut g, "iso_closeup_day", 12.5, View::Iso)?;
    }
    // Traffic lights, a parked car with tracks around it, a police chase and
    // a blizzard.
    let winter = |s: &&Signal| g.world.season_at(s.x as f32 * TILE, s.z as f32 * TILE) == Season::Winter;
    if let Some(&sig) = g.world.signals.iter().find(winter) {
        g.wrecks.clear();
        let c = v2((sig.x + 1) as f32, (sig.z + 1) as f32) * TILE;
        if g.in_car {
            g.action(Action::EnterExit);
        }
        g.me.pos = c + v2(-6.0, 9.0);
        g.me.yaw = -0.5;
        g.focus = g.me.pos;
        g.zoom = 16.0;
        g.repopulate();
        for _ in 0..900 {
            g.me.pos = c + v2(-6.0, 9.0);
            g.update(1.0 / 30.0, Controls::default());
        }
        g.me.yaw = -0.5;
        shot(&mut g, "signals_iso", 12.0, View::Iso)?;
        shot(&mut g, "signals_fp", 9.5, View::First)?;
        if let Some(car) = g
            .parked
            .iter()
            .copied()
            .min_by(|a, b| (a.pos - c).len().total_cmp(&(b.pos - c).len()))
        {
            g.me.pos = car.pos + V2::from_yaw(car.yaw).right() * 2.4 - V2::from_yaw(car.yaw) * 3.0;
            g.me.yaw = car.yaw - 0.5;
            g.focus = g.me.pos;
            shot(&mut g, "parked_fp", 10.5, View::First)?;
            g.police.wanted = 2.0;
            for _ in 0..450 {
                g.me.hp = PLAYER_MAX_HP;
                g.update(1.0 / 30.0, Controls::default());
                let close = g.ai.iter().any(|a| a.police && (a.pos() - g.me.pos).len() < 16.0);
                if close {
                    break;
                }
            }
            shot(&mut g, "police_iso", 21.5, View::Iso)?;
        }
        g.police = Police::default();
        g.storm = 1.0;
        shot(&mut g, "blizzard_iso", 13.0, View::Iso)?;
        g.storm = 1.0;
        shot(&mut g, "blizzard_fp", 13.0, View::First)?;
        g.storm = 0.0;
    }
    // The beach: from the air and looking out to sea.
    let w = &g.world;
    let beach = (0..w.h)
        .flat_map(|j| (0..w.w).map(move |i| (i, j)))
        .filter(|&(i, j)| w.tile(i, j) == Tile::Sand)
        .filter_map(|(i, j)| {
            let d = (0..4).find(|&d| (1..9).all(|k| w.tile(i + DIRS[d].0 * k, j + DIRS[d].1 * k) == Tile::Water))?;
            Some((v2(i as f32 + 0.5, j as f32 + 0.5) * TILE, d))
        })
        .filter(|(p, _)| w.season_at(p.x, p.z) != Season::Winter)
        .min_by(|a, b| {
            (a.0 - w.size_m() * 0.5)
                .len()
                .total_cmp(&(b.0 - w.size_m() * 0.5).len())
        });
    if let Some((p, d)) = beach {
        if g.in_car {
            g.action(Action::EnterExit);
        }
        g.zoom = 26.0;
        g.me.pos = p;
        g.me.yaw = dir_yaw(d) + 0.5;
        g.focus = p;
        for _ in 0..20 {
            g.update(1.0 / 30.0, Controls::default());
        }
        let f = V2::from_yaw(dir_yaw(d));
        (g.car.pos, g.car.yaw, g.car.speed) = (p - f * 3.0 + f.right() * 7.0, dir_yaw(d), 0.0);
        let up = Controls {
            up: true,
            ..Default::default()
        };
        for _ in 0..45 {
            g.drive(1.0 / 30.0, up);
        }
        g.car.speed = 0.0;
        shot(&mut g, "beach_iso", 12.0, View::Iso)?;
        shot(&mut g, "beach_fp", 12.0, View::First)?;
        shot(&mut g, "beach_sunset", 15.9, View::First)?;
    }
    // One look at each district, from the air and on the ground.
    g.zoom = 18.0;
    for d in g.world.districts.clone() {
        let name = d.season.name().to_lowercase();
        let spot = g.walk_spot_near(v2(d.x, d.z));
        if g.in_car {
            g.car.pos = spot;
        } else {
            g.me.pos = spot;
        }
        g.focus = spot;
        g.me.yaw = 0.3;
        for _ in 0..20 {
            g.update(1.0 / 30.0, Controls::default());
        }
        shot(&mut g, &format!("season_{name}_iso"), 11.0, View::Iso)?;
        shot(&mut g, &format!("season_{name}_fp"), 11.0, View::First)?;
    }
    Ok(())
}

enum CarHit {
    Wall,
    Prop(usize),
    Ai(usize),
    Parked(usize),
    Ped(usize),
}

/// Arrow pointing from the player towards `d`, relative to the screen.
fn compass(d: V2, view: View, iso_az: f32, yaw: f32) -> char {
    let up = match view {
        View::Iso => iso_az,
        View::First => yaw,
    };
    let a = wrap_angle(d.yaw() - up);
    let k = ((a + PI / 8.0).rem_euclid(2.0 * PI) / (PI / 4.0)) as usize % 8;
    // 0 = ahead/up, then clockwise.
    ['↑', '↗', '→', '↘', '↓', '↙', '←', '↖'][k]
}

/// A building cut down to its ground floor, showing the dark cut surface.
pub fn building_stub(out: &mut Vec<Tri>, world: &World, id: u16) {
    let b = &world.buildings[id as usize - 1];
    let (base, foot) = world.terrain.footing[id as usize - 1];
    let (ax, az) = (b.x0 as f32 * TILE, b.z0 as f32 * TILE);
    let (bx, bz) = (b.x1 as f32 * TILE, b.z1 as f32 * TILE);
    let c = v2((ax + bx) * 0.5, (az + bz) * 0.5);
    let mut m = Mesh { out, mat: M_WALL, id };
    m.obox(c, 0.0, (bx - ax) * 0.5, (bz - az) * 0.5, foot, base + 2.6, b.color);
    // Recolour the top as the cut section.
    let n = m.out.len();
    for t in &mut m.out[n - 10..n - 8] {
        t.mat = M_PLAIN;
        t.c = b.color * 0.35;
    }
}

/// Bonnet drawn over the bottom of the first-person driving view.
fn draw_hood(r: &mut Renderer, color: V3, env: &Env) {
    let light = env.ambient * 0.9 + env.sun_col * 0.5 + v3(0.12, 0.12, 0.13);
    let (w, h) = (r.w as f32, r.h as f32);
    for x in 0..r.w {
        let u = (x as f32 + 0.5) / w * 2.0 - 1.0;
        let top = h * (0.86 + 0.05 * u * u);
        for y in (top as usize)..r.h {
            let shade = 1.0 - 0.35 * ((y as f32 - top) / (h - top + 1.0)) + 0.15 * (1.0 - u.abs());
            let c = color.mulv(light) * shade;
            let q = |v: f32| (clamp(v, 0.0, 1.0) * 255.0) as u8;
            r.out[y * r.w + x] = [q(c.x), q(c.y), q(c.z)];
            r.tex[y * r.w + x] = 0;
        }
    }
}

fn draw_crosshair(r: &mut Renderer) {
    let (cx, cy) = (r.w / 2, r.h / 2);
    let col = [255, 255, 255];
    for d in 2..4usize {
        for (x, y) in [
            (cx + d, cy),
            (cx.wrapping_sub(d), cy),
            (cx, cy + d),
            (cx, cy.wrapping_sub(d)),
        ] {
            if x < r.w && y < r.h {
                r.out[y * r.w + x] = col;
                r.tex[y * r.w + x] = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare fixed scenes with the pictures in tests/golden. After a wanted
    /// change of the looks: `UPDATE_GOLDEN=1 cargo test golden`, then look at
    /// the new pictures.
    #[test]
    fn golden_pictures() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        let update = std::env::var_os("UPDATE_GOLDEN").is_some();
        let mut g = game();
        // Nothing random in the picture: only the city and the player's car.
        g.ai.clear();
        g.peds.clear();
        g.snow.clear();
        let mut r = Renderer::new(120, 68);
        for (name, hour, view, storm) in [
            ("iso_noon", 12.0, View::Iso, 0.0),
            ("iso_night", 22.0, View::Iso, 0.0),
            ("first_noon", 12.0, View::First, 0.0),
            ("first_storm", 13.0, View::First, 1.0),
        ] {
            (g.hour, g.view, g.storm) = (hour, view, storm);
            g.render(&mut r);
            let path = dir.join(format!("{name}.ppm"));
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                write_ppm(&path, &r).unwrap();
                continue;
            }
            let want = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let want = &want[want.len() - r.out.len() * 3..];
            let far = r
                .out
                .iter()
                .zip(want.chunks(3))
                .filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 24))
                .count();
            // Rounding may move an edge by a pixel on another processor.
            assert!(
                far * 100 < r.out.len(),
                "{name}: {far} of {} pixels differ from {}",
                r.out.len(),
                path.display()
            );
        }
    }

    fn game() -> Game {
        Game::new(World::generate(77, DEFAULT_SIZE), 77)
    }

    #[test]
    fn simulation_runs_without_panicking() {
        let mut g = game();
        let c = Controls {
            up: true,
            right: true,
            ..Default::default()
        };
        for i in 0..2000 {
            g.update(1.0 / 30.0, c);
            if i == 600 {
                g.action(Action::EnterExit);
            }
        }
        let mut r = Renderer::new(80, 46);
        g.render(&mut r);
        g.view = View::First;
        g.render(&mut r);
    }

    #[test]
    fn car_accelerates_on_the_road() {
        let mut g = game();
        let start = g.car.pos;
        for _ in 0..60 {
            g.update(
                1.0 / 30.0,
                Controls {
                    up: true,
                    ..Default::default()
                },
            );
        }
        assert!(g.car.speed > 4.0, "speed {}", g.car.speed);
        assert!((g.car.pos - start).len() > 2.0);
    }

    #[test]
    fn hills_slow_the_car_down_and_speed_it_up() {
        let mut g = game();
        g.peds.clear();
        g.ai.clear();
        g.parked.clear();
        // The steepest piece of road heading east.
        let w = &g.world;
        let tiles = (0..w.h).flat_map(|j| (4..w.w - 4).map(move |i| (i, j)));
        let up = v2(1.0, 0.0);
        let centre = |(i, j): (i32, i32)| v2(i as f32 + 0.5, j as f32 + 0.5) * TILE;
        let at = tiles
            .filter(|&(i, j)| w.tile(i, j) == Tile::RoadH)
            .max_by(|&a, &b| w.grade(centre(a), up).total_cmp(&w.grade(centre(b), up)))
            .map(centre)
            .unwrap();
        assert!(g.world.grade(at, up) > 0.08);
        let mut roll = |yaw: f32| {
            (g.car.pos, g.car.yaw, g.car.speed) = (at, yaw, 5.0);
            g.car.vel = V2::from_yaw(yaw) * 5.0;
            for _ in 0..10 {
                g.drive(1.0 / 30.0, Controls::default());
            }
            g.car.speed
        };
        let (climbing, descending) = (roll(0.0), roll(PI));
        assert!(climbing < 4.8 && descending > 5.0, "{climbing} up, {descending} down");
    }

    #[test]
    fn the_car_is_unbreakable_unless_damage_is_switched_on() {
        let mut g = game();
        g.hit_player_car(1000.0);
        assert_eq!(g.car.hp, PLAYER_CAR_HP);
        // Old damage, e.g. from a saved game, is repaired.
        g.car.hp = 2.0;
        g.update(1.0 / 30.0, Controls::default());
        assert_eq!(g.car.hp, PLAYER_CAR_HP);
        assert!(!g.status().contains('%'));
        g.car_damage = true;
        assert!(g.status().contains("car 100%"));
        g.hit_player_car(1000.0);
        assert_eq!(g.car.hp, 0.0);
    }

    /// Is any part of a circle around `p` over water?
    fn wet(w: &World, p: V2, r: f32) -> bool {
        [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)]
            .iter()
            .any(|&(x, z)| w.tile(((p.x + x) / TILE).floor() as i32, ((p.z + z) / TILE).floor() as i32) == Tile::Water)
    }

    #[test]
    fn nobody_gets_into_the_water() {
        let mut g = game();
        g.ai.clear();
        g.parked.clear();
        let up = Controls {
            up: true,
            ..Default::default()
        };
        // Every shore tile: drive and walk straight at the water.
        let w = &g.world;
        let shore: Vec<(V2, usize)> = (1..w.h - 1)
            .flat_map(|j| (1..w.w - 1).map(move |i| (i, j)))
            .filter(|&(i, j)| w.tile(i, j) != Tile::Water)
            .flat_map(|(i, j)| (0..4).map(move |d| (i, j, d)))
            .filter(|&(i, j, d)| w.tile(i + DIRS[d].0, j + DIRS[d].1) == Tile::Water)
            .map(|(i, j, d)| (v2(i as f32 + 0.5, j as f32 + 0.5) * TILE, d))
            .collect();
        assert!(shore.len() > 100);
        let mut bad = Vec::new();
        for &(p, d) in shore.iter().step_by(3) {
            let yaw = dir_yaw(d) + 0.3;
            g.peds.clear();
            g.in_car = true;
            g.me.ko = 0.0;
            let start = p - V2::from_yaw(yaw) * 2.0;
            if g.car_hit(start, yaw).is_none() {
                (g.car.pos, g.car.yaw, g.car.speed) = (start, yaw, 25.0);
                g.car.vel = V2::from_yaw(yaw) * 25.0;
                for _ in 0..60 {
                    g.drive(1.0 / 30.0, up);
                }
                if g.wading(g.car.pos, g.car.yaw) > MAX_WADING {
                    bad.push(("car too deep", p));
                }
                // Getting out must not end in the water either.
                g.car.speed = 0.0;
                g.exit_car(true);
                if wet(&g.world, g.me.pos, 0.1) {
                    bad.push(("getting out", p));
                }
            }
            g.in_car = false;
            g.view = View::First;
            (g.me.pos, g.me.yaw) = (p, yaw);
            for _ in 0..60 {
                g.walk(1.0 / 30.0, up);
            }
            if wet(&g.world, g.me.pos, 0.1) {
                bad.push(("walking", p));
            }
        }
        assert!(
            bad.is_empty(),
            "{} of {}: {:?}",
            bad.len(),
            shore.len() / 3,
            &bad[..bad.len().min(8)]
        );
    }

    #[test]
    fn the_car_wades_in_softly_and_can_back_out() {
        let mut g = game();
        g.ai.clear();
        g.peds.clear();
        g.parked.clear();
        // Open shores: 3 tiles of plain land facing 3 tiles of water.
        let w = &g.world;
        let land = |t: Tile| matches!(t, Tile::Ground | Tile::Sand | Tile::Field);
        let shores: Vec<(V2, usize)> = (3..w.h - 3)
            .flat_map(|j| (3..w.w - 3).map(move |i| (i, j)))
            .flat_map(|(i, j)| (0..4).map(move |d| (i, j, d)))
            .filter(|&(i, j, d)| {
                let (dx, dz) = DIRS[d];
                (0..3).all(|k| land(w.tile(i - dx * k, j - dz * k)))
                    && (1..4).all(|k| w.tile(i + dx * k, j + dz * k) == Tile::Water)
            })
            .map(|(i, j, d)| (v2(i as f32 + 0.5, j as f32 + 0.5) * TILE, d))
            .collect();
        assert!(shores.len() > 40, "{}", shores.len());
        let (mut tried, mut wet) = (0, 0);
        for &(p, d) in shores.iter().step_by(7) {
            let yaw = dir_yaw(d);
            let start = p - V2::from_yaw(yaw) * 5.0;
            if g.car_hit(start, yaw).is_some() || g.car_hit(p, yaw).is_some() {
                continue; // a tree in the way
            }
            tried += 1;
            (g.car.pos, g.car.yaw, g.car.speed) = (start, yaw, 15.0);
            g.car.vel = V2::from_yaw(yaw) * 15.0;
            let go = |up| Controls {
                up,
                down: !up,
                ..Default::default()
            };
            for _ in 0..90 {
                g.drive(1.0 / 30.0, go(true));
                assert!(g.car.speed >= 0.0, "bounced off the water at {p:?}");
            }
            let depth = g.wading(g.car.pos, yaw);
            wet += (depth > 1.0) as i32;
            // It comes out again in reverse, within a few seconds.
            let dry = (0..150).any(|_| {
                g.drive(1.0 / 30.0, go(false));
                g.wading(g.car.pos, g.car.yaw) == 0.0
            });
            assert!(dry, "stuck in the water at {p:?}");
        }
        assert!(
            tried > 5 && wet * 10 >= tried * 9,
            "{wet} of {tried} got into the shallows"
        );
    }

    #[test]
    fn rivers_cannot_be_crossed_in_the_water() {
        let mut g = game();
        g.ai.clear();
        g.peds.clear();
        g.parked.clear();
        let w = &g.world;
        // Straight across at least 2 tiles of water, from land to land.
        let mut fords = Vec::new();
        for j in 1..w.h - 1 {
            for i in 1..w.w - 1 {
                for (d, &(dx, dz)) in DIRS.iter().enumerate().take(2) {
                    let at = |k: i32| w.tile(i + dx * k, j + dz * k);
                    let width = (1..9).take_while(|&k| at(k) == Tile::Water).count() as i32;
                    let land = |t: Tile| !t.is_road() && t != Tile::Water && t != Tile::Building;
                    // Water on both sides too, or it is just the tip of a pond.
                    let open = (1..=width).all(|k| {
                        let (a, b) = (i + dx * k, j + dz * k);
                        w.tile(a + dz, b + dx) == Tile::Water && w.tile(a - dz, b - dx) == Tile::Water
                    });
                    if open && (2..8).contains(&width) && land(at(0)) && land(at(-1)) && land(at(width + 1)) {
                        fords.push((v2(i as f32 + 0.5, j as f32 + 0.5) * TILE, d, width));
                    }
                }
            }
        }
        assert!(fords.len() > 15, "{}", fords.len());
        let up = Controls {
            up: true,
            ..Default::default()
        };
        let mut crossed = Vec::new();
        for &(p, d, width) in fords.iter().step_by(2) {
            let f = V2::from_yaw(dir_yaw(d));
            (g.car.pos, g.car.yaw, g.car.speed) = (p - f * 2.0, dir_yaw(d), 28.0);
            g.car.vel = f * 28.0;
            if g.car_hit(g.car.pos, g.car.yaw).is_some() {
                continue;
            }
            for _ in 0..150 {
                g.drive(1.0 / 30.0, up);
            }
            if (g.car.pos - p).dot(f) > (width as f32 + 0.5) * TILE {
                crossed.push((p, d, width));
            }
        }
        assert!(crossed.is_empty(), "crossed {} rivers: {crossed:?}", crossed.len());
    }

    #[test]
    fn other_people_and_cars_keep_out_of_the_water() {
        let mut g = game();
        let pond = (0..g.world.h)
            .flat_map(|j| (0..g.world.w).map(move |i| (i, j)))
            .find(|&(i, j)| g.world.tile(i, j) == Tile::Water)
            .unwrap();
        let at = g.walk_spot_near(v2(pond.0 as f32, pond.1 as f32) * TILE);
        g.exit_car(true);
        g.me.pos = at;
        g.repopulate();
        for step in 0..3600 {
            g.me.pos = at;
            g.me.hp = PLAYER_MAX_HP;
            g.me.ko = 0.0;
            if step % 300 == 0 {
                g.crime(1.0);
                for p in g.peds.iter_mut() {
                    p.flee(at, 6.0);
                }
            }
            g.update(1.0 / 30.0, Controls::default());
            for p in &g.peds {
                assert!(!wet(&g.world, p.pos, 0.05), "in the water at {:?}: {:?}", p.pos, p.mode);
            }
            for c in &g.ai {
                assert!(!wet(&g.world, c.pos(), 0.3), "car in the water at {:?}", c.pos());
            }
        }
    }

    #[test]
    fn exit_and_enter_car() {
        let mut g = game();
        g.action(Action::EnterExit);
        assert!(!g.in_car);
        assert!((g.me.pos - g.car.pos).len() < 4.0);
        g.action(Action::EnterExit);
        assert!(g.in_car);
    }

    #[test]
    fn shooting_breaks_a_lamp() {
        let mut g = game();
        g.peds.clear();
        g.ai.clear();
        g.action(Action::EnterExit);
        g.action(Action::Weapon(1));
        let pi = g
            .world
            .props
            .iter()
            .enumerate()
            .find(|(_, p)| p.kind == PropKind::Lamp && (v2(p.x, p.z) - g.me.pos).len() < 40.0)
            .map(|(i, _)| i)
            .unwrap();
        let lamp = v2(g.world.props[pi].x, g.world.props[pi].z);
        // Stand next to it and keep firing.
        g.me.pos = lamp + v2(0.0, 3.0);
        for _ in 0..200 {
            g.me.yaw = (lamp - g.me.pos).yaw();
            g.action(Action::Fire);
            g.update(1.0 / 30.0, Controls::default());
            if g.world.prop_broken[pi] {
                break;
            }
        }
        assert!(g.world.prop_broken[pi], "lamp should break");
        assert!(g.lights.iter().all(|l| (l.light.pos.xz() - lamp).len() > 1.5));
    }

    #[test]
    fn blizzards_come_and_go() {
        assert_eq!(storm_at(7, 10.0), 0.0);
        let hours = (0..20_000).map(|k| storm_at(7, 150.0 + k as f32)).collect::<Vec<_>>();
        let part = hours.iter().filter(|&&s| s > 0.5).count() as f32 / hours.len() as f32;
        assert!((0.05..0.4).contains(&part), "stormy {part} of the time");
    }

    #[test]
    fn any_car_can_be_taken() {
        let mut g = game();
        g.action(Action::EnterExit);
        g.ai.truncate(1);
        assert!(g.parked.len() > 20, "{} parked cars", g.parked.len());
        // A parked one: the old car stays behind in its place.
        let (n, target) = (g.parked.len(), g.parked[0]);
        g.me.pos = target.pos + v2(2.0, 1.5);
        g.action(Action::EnterExit);
        assert!(g.in_car && (g.car.pos - target.pos).len() < 0.01);
        assert_eq!(g.parked.len(), n);
        // One in traffic: the driver runs and the police are called.
        g.car.speed = 0.0;
        g.action(Action::EnterExit);
        g.police.wanted = 0.0;
        g.ai[0].speed = 0.0;
        let (pos, people) = (g.ai[0].pos(), g.peds.len());
        g.me.pos = pos + V2::from_yaw(g.ai[0].yaw).right() * 1.5;
        g.action(Action::EnterExit);
        assert!(g.in_car && (g.car.pos - pos).len() < 0.01);
        assert_eq!(g.peds.len(), people + 1);
        assert!(g.police.stars() > 0);
    }

    #[test]
    fn people_step_aside_and_hear_the_horn() {
        let mut g = game();
        let ahead = g.car.pos + V2::from_yaw(g.car.yaw) * 8.0;
        let stand = |dozy| Ped {
            dozy,
            ..Ped::at(ahead + v2(0.0, 0.3))
        };
        g.peds = vec![stand(false), stand(true)];
        g.car.speed = 10.0;
        g.clear_the_way(false);
        assert!(matches!(g.peds[0].mode, PedMode::Flee { .. }));
        assert_eq!(g.peds[1].mode, PedMode::Walk, "the dozy one didn't notice");
        g.action(Action::Horn);
        assert!(matches!(g.peds[1].mode, PedMode::Flee { .. }));
    }

    #[test]
    fn the_car_leaves_tracks_in_snow() {
        let mut g = game();
        let p = g.car.pos;
        assert_eq!(g.world.season_at(p.x, p.z), Season::Winter);
        let up = Controls {
            up: true,
            ..Default::default()
        };
        for _ in 0..60 {
            g.update(1.0 / 30.0, up);
        }
        let wheel = p + V2::from_yaw(0.0).right() * 0.8 + v2(2.0, 0.0);
        assert!((-1..=1).any(|k| g.tracks.at(wheel.x, wheel.z + k as f32 * 0.25) > 0.5));
    }

    #[test]
    fn parked_cars_leave_the_lanes_free() {
        let g = game();
        for c in &g.parked {
            for q in car_circles(c.pos, c.yaw) {
                assert!(!g.world.circle_blocked(q.x, q.z, 0.8), "parked inside something");
            }
        }
        // Traffic keeps moving past them.
        let mut g = game();
        g.peds.clear();
        for _ in 0..1800 {
            g.update(1.0 / 30.0, Controls::default());
        }
        let moving = g.ai.iter().filter(|c| c.speed > 2.0).count();
        assert!(moving * 3 > g.ai.len(), "only {moving} of {} cars move", g.ai.len());
    }

    #[test]
    fn armed_ped_fights_back() {
        let mut g = game();
        g.action(Action::EnterExit);
        let mut ped = g.spawn_ped(g.me.pos, 5.0, 30.0).unwrap();
        ped.weapon = Some(Weapon::Snowball);
        g.peds = vec![ped];
        g.hit_ped(0, Weapon::Snowball, Owner::Player, v2(1.0, 0.0));
        assert!(matches!(g.peds[0].mode, PedMode::Fight { target: Target::Player }));
    }

    #[test]
    fn car_overlapping_another_car_can_drive_away() {
        let mut g = game();
        g.peds.clear();
        g.ai.truncate(1);
        g.in_car = true;
        let spot = g.car.pos;
        g.car.yaw = 0.0;
        g.car.speed = 0.0;
        g.car.vel = v2(0.0, 0.0);
        g.car.hp = PLAYER_CAR_HP;
        // An NPC car has pushed its nose into our side.
        let a = &mut g.ai[0];
        a.tx = (spot.x / TILE).floor() as i32;
        a.tz = (spot.z / TILE).floor() as i32;
        (a.dir, a.prev, a.next) = (1, 1, 1);
        a.f = 0.0;
        a.speed = 0.0;
        a.yaw = dir_yaw(1);
        let npc = g.ai[0].pos();
        g.car.pos = npc + v2(0.0, 1.2);
        assert!(g.car_hit(g.car.pos, g.car.yaw).is_some(), "set-up: the cars overlap");
        let start = g.car.pos;
        let back = Controls {
            down: true,
            ..Default::default()
        };
        for _ in 0..60 {
            g.drive(1.0 / 30.0, back);
        }
        assert!(
            (g.car.pos - start).len() > 1.5,
            "stuck: moved {}",
            (g.car.pos - start).len()
        );
    }

    #[test]
    fn car_wedged_into_a_tree_gets_free() {
        let mut g = game();
        g.peds.clear();
        g.ai.clear();
        g.in_car = true;
        let tree = g.world.props.iter().find(|p| p.kind == PropKind::Tree).unwrap();
        // The front of the car is inside the trunk.
        g.car.yaw = 0.0;
        g.car.pos = v2(tree.x - 1.45 - 0.5, tree.z);
        g.car.speed = 0.0;
        g.car.vel = v2(0.0, 0.0);
        g.car.hp = PLAYER_CAR_HP;
        assert!(g.car_hit(g.car.pos, g.car.yaw).is_some());
        let start = g.car.pos;
        let turn = Controls {
            down: true,
            left: true,
            ..Default::default()
        };
        for _ in 0..60 {
            g.drive(1.0 / 30.0, turn);
        }
        assert!((g.car.pos - start).len() > 1.0);
        assert!(g.car_hit(g.car.pos, g.car.yaw).is_none(), "still wedged");
    }

    #[test]
    fn status_names_the_season_and_snow_is_slippery() {
        let mut g = game();
        let p = g.player_pos();
        let season = g.world.season_at(p.x, p.z);
        assert!(g.status().contains(season.name()));
        // Same throttle and steering: on dry roads the car follows its nose
        // sooner than on snow.
        let slide = |g: &mut Game, s: Season| {
            let d = g.world.districts.iter().find(|d| d.season == s).copied().unwrap();
            let spot = g.walk_spot_near(v2(d.x, d.z));
            g.car.pos = spot;
            g.car.yaw = 0.0;
            g.car.speed = 15.0;
            g.car.vel = v2(0.0, 15.0); // sliding sideways
            g.drive(0.1, Controls::default());
            (g.car.vel - V2::from_yaw(g.car.yaw) * g.car.speed).len()
        };
        let snow = slide(&mut g, Season::Winter);
        let dry = slide(&mut g, Season::Summer);
        assert!(dry < snow, "dry {dry} vs snow {snow}");
    }

    #[test]
    fn random_long_session_is_stable() {
        let mut g = game();
        let mut rng = Rng::new(99);
        let mut r = Renderer::new(60, 34);
        let actions = [
            Action::EnterExit,
            Action::ToggleView,
            Action::ToggleNight,
            Action::RotateCamera,
            Action::Fire,
            Action::NextWeapon,
            Action::ZoomIn,
            Action::ZoomOut,
            Action::Horn,
        ];
        for step in 0..12_000 {
            let c = Controls {
                up: rng.chance(0.6),
                down: rng.chance(0.1),
                left: rng.chance(0.2),
                right: rng.chance(0.2),
                space: rng.chance(0.15),
            };
            if rng.chance(0.02) {
                g.action(rng.pick(&actions));
            }
            g.update(1.0 / 30.0, c);
            if step % 500 == 0 {
                g.render(&mut r);
            }
            let size = g.world.size_m();
            for p in [g.car.pos, g.me.pos] {
                assert!(
                    p.x >= 0.0 && p.z >= 0.0 && p.x <= size.x && p.z <= size.z,
                    "left the map: {p:?}"
                );
            }
        }
    }

    #[test]
    fn compass_points_ahead() {
        assert_eq!(compass(v2(1.0, 0.0), View::First, 0.0, 0.0), '↑');
        assert_eq!(compass(v2(0.0, 1.0), View::First, 0.0, 0.0), '→');
    }
}
