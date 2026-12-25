//! Weapons, projectiles, particles and everything that can take damage.

use crate::game::Game;
use crate::math::*;
use crate::peds::{PedMode, Target};
use crate::render::Point;
use crate::scene::*;
use crate::world::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weapon {
    Snowball,
    Pistol,
    /// Explodes where it hits; only the player has one.
    Rocket,
}

impl Weapon {
    pub const ALL: [Weapon; 3] = [Weapon::Snowball, Weapon::Pistol, Weapon::Rocket];

    pub fn name(self) -> &'static str {
        match self {
            Weapon::Snowball => "Snowballs",
            Weapon::Pistol => "Pistol",
            Weapon::Rocket => "Rocket launcher",
        }
    }
    /// Seconds between shots.
    pub fn cooldown(self) -> f32 {
        match self {
            Weapon::Snowball => 0.45,
            Weapon::Pistol => 0.28,
            Weapon::Rocket => 1.3,
        }
    }
    /// Muzzle speed, m/s.
    pub fn speed(self) -> f32 {
        match self {
            Weapon::Snowball => 20.0,
            Weapon::Pistol => 75.0,
            Weapon::Rocket => 34.0,
        }
    }
    pub fn gravity(self) -> f32 {
        match self {
            Weapon::Snowball => 9.0,
            Weapon::Pistol | Weapon::Rocket => 0.0,
        }
    }
    /// Damage to people and props (a rocket's comes from the explosion).
    pub fn damage(self) -> f32 {
        match self {
            Weapon::Snowball => 1.0,
            Weapon::Pistol => 2.0,
            Weapon::Rocket => 0.0,
        }
    }
    /// Damage to cars.
    pub fn car_damage(self) -> f32 {
        match self {
            Weapon::Snowball | Weapon::Rocket => 0.0,
            Weapon::Pistol => 1.0,
        }
    }
    pub fn range(self) -> f32 {
        match self {
            Weapon::Snowball => 28.0,
            Weapon::Pistol => 60.0,
            Weapon::Rocket => 90.0,
        }
    }
    pub fn held(self) -> Held {
        match self {
            Weapon::Snowball => Held::Snowball,
            Weapon::Pistol => Held::Pistol,
            Weapon::Rocket => Held::Rocket,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Owner {
    Player,
    Ped(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Projectile {
    pub pos: V3,
    pub vel: V3,
    pub weapon: Weapon,
    pub owner: Owner,
    pub life: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub pos: V3,
    pub vel: V3,
    pub col: V3,
    pub life: f32,
    pub emissive: bool,
    pub big: bool,
    pub grav: f32,
}

/// Short-lived light (muzzle flash, explosion).
#[derive(Clone, Copy, Debug)]
pub struct Flash {
    pub light: Light,
    pub t: f32,
}

pub const PED_MAX_HP: f32 = 4.0;
pub const PLAYER_MAX_HP: f32 = 10.0;
pub const AI_CAR_HP: f32 = 8.0;
pub const PLAYER_CAR_HP: f32 = 15.0;
const MAX_PARTICLES: usize = 2000;

/// Initial velocity that sends a projectile from `from` to `to`, with a
/// random aiming error of up to `spread` radians.
pub fn launch_velocity(from: V3, to: V3, w: Weapon, spread: f32, rng: &mut Rng) -> V3 {
    let d = (to - from).xz();
    let dist = d.len().max(0.5);
    let s = w.speed();
    let t = dist / s;
    let vy = (to.y - from.y) / t + 0.5 * w.gravity() * t;
    let yaw = d.yaw() + rng.rangef(-spread, spread);
    let vy = vy + rng.rangef(-spread, spread) * s;
    (V2::from_yaw(yaw) * s).at(vy)
}

/// Is the straight line between two points free of buildings and hills?
pub fn line_clear(world: &World, a: V3, b: V3) -> bool {
    let d = b - a;
    let steps = (d.len() / 1.5).ceil() as i32;
    (1..steps).all(|k| {
        let p = a + d * (k as f32 / steps as f32);
        world.building_at_point(p.x, p.y, p.z).is_none() && p.y > world.height(p.x, p.z) - 0.1
    })
}

/// Collision circles of a car: back, middle and front.
pub fn car_circles(pos: V2, yaw: f32) -> [V2; 3] {
    let f = V2::from_yaw(yaw);
    [pos - f * 1.45, pos, pos + f * 1.45]
}
pub const CAR_RADIUS: f32 = 0.95;

/// `h` is the height of the point above the ground.
fn hits_car(p: V3, h: f32, pos: V2, yaw: f32) -> bool {
    h < 1.55
        && car_circles(pos, yaw)
            .iter()
            .any(|c| (*c - p.xz()).len() < CAR_RADIUS + 0.05)
}

impl Game {
    pub(crate) fn fire(&mut self, owner: Owner, weapon: Weapon, from: V3, to: V3, spread: f32) {
        let vel = launch_velocity(from, to, weapon, spread, &mut self.rng);
        self.shots.push(Projectile {
            pos: from,
            vel,
            weapon,
            owner,
            life: weapon.range() / weapon.speed() * 1.6,
        });
        if weapon == Weapon::Pistol {
            self.flashes.push(Flash {
                light: Light {
                    pos: from,
                    col: v3(1.0, 0.8, 0.4) * 2.0,
                    radius: 7.0,
                },
                t: 0.06,
            });
            self.burst(from + vel.norm() * 0.3, v3(1.0, 0.85, 0.4), 3, 2.0, true);
            // Gunfire scares nearby unarmed people.
            for p in self.peds.iter_mut() {
                if p.down <= 0.0
                    && p.weapon.is_none()
                    && (p.pos - from.xz()).len() < 14.0
                    && !matches!(p.mode, PedMode::Fight { .. })
                {
                    p.mode = PedMode::Flee { from: from.xz() };
                    p.mode_t = 6.0;
                }
            }
        }
    }

    pub(crate) fn burst(&mut self, pos: V3, col: V3, n: usize, speed: f32, emissive: bool) {
        for _ in 0..n {
            if self.parts.len() >= MAX_PARTICLES {
                self.parts.swap_remove(0);
            }
            let dir = v3(
                self.rng.rangef(-1.0, 1.0),
                self.rng.rangef(0.2, 1.4),
                self.rng.rangef(-1.0, 1.0),
            )
            .norm();
            let jitter = self.rng.rangef(0.7, 1.1);
            self.parts.push(Particle {
                pos,
                vel: dir * (speed * self.rng.rangef(0.3, 1.0)),
                col: col * jitter,
                life: self.rng.rangef(0.4, 1.2),
                emissive,
                big: self.rng.chance(0.3),
                grav: 9.0,
            });
        }
    }

    pub(crate) fn smoke(&mut self, pos: V3, dark: bool) {
        if self.parts.len() >= MAX_PARTICLES {
            return;
        }
        let g = if dark {
            self.rng.rangef(0.1, 0.25)
        } else {
            self.rng.rangef(0.5, 0.7)
        };
        self.parts.push(Particle {
            pos: pos + v3(self.rng.rangef(-0.3, 0.3), 0.0, self.rng.rangef(-0.3, 0.3)),
            vel: v3(
                self.rng.rangef(-0.3, 0.3) + 0.4,
                self.rng.rangef(1.0, 2.0),
                self.rng.rangef(-0.3, 0.3),
            ),
            col: v3(g, g, g * 1.05),
            life: self.rng.rangef(1.0, 2.2),
            emissive: false,
            big: true,
            grav: 0.0,
        });
    }

    pub(crate) fn update_particles(&mut self, dt: f32) {
        for p in self.parts.iter_mut() {
            p.vel.y -= p.grav * dt;
            p.pos += p.vel * dt;
            let ground = self.world.height(p.pos.x, p.pos.z) + 0.02;
            if p.pos.y < ground {
                p.pos.y = ground;
                p.vel = p.vel * 0.3;
            }
            p.life -= dt;
        }
        self.parts.retain(|p| p.life > 0.0);
        for f in self.flashes.iter_mut() {
            f.t -= dt;
        }
        self.flashes.retain(|f| f.t > 0.0);
    }

    pub(crate) fn particle_points(&self) -> Vec<Point> {
        let mut pts: Vec<Point> = self
            .parts
            .iter()
            .map(|p| Point {
                pos: p.pos,
                col: p.col,
                emissive: p.emissive,
                big: p.big,
            })
            .collect();
        for s in &self.shots {
            let (col, emissive) = match s.weapon {
                Weapon::Snowball => (v3(0.97, 0.98, 1.0), false),
                Weapon::Pistol => (v3(1.0, 0.9, 0.5), true),
                Weapon::Rocket => (v3(1.0, 0.6, 0.2), true),
            };
            pts.push(Point {
                pos: s.pos,
                col,
                emissive,
                big: s.weapon != Weapon::Pistol,
            });
            if s.weapon == Weapon::Pistol {
                // Tracer.
                pts.push(Point {
                    pos: s.pos - s.vel.norm() * 0.6,
                    col: col * 0.7,
                    emissive,
                    big: false,
                });
            }
        }
        pts
    }

    pub(crate) fn update_projectiles(&mut self, dt: f32) {
        let mut shots = std::mem::take(&mut self.shots);
        shots.retain_mut(|s| {
            s.life -= dt;
            let rocket = s.weapon == Weapon::Rocket;
            if s.life <= 0.0 {
                if rocket {
                    self.blast(s.pos, s.owner);
                }
                return false;
            }
            if rocket {
                // Smoke trail behind the flame.
                for k in 0..3 {
                    self.smoke(s.pos - s.vel * (dt * k as f32 / 3.0), false);
                }
            }
            let steps = ((s.vel.len() * dt) / 0.4).ceil().max(1.0) as i32;
            let h = dt / steps as f32;
            for _ in 0..steps {
                let prev = s.pos;
                s.vel.y -= s.weapon.gravity() * h;
                s.pos += s.vel * h;
                if self.projectile_hit(s, prev) {
                    if rocket {
                        // Just before the wall, not inside it.
                        self.blast(prev, s.owner);
                    }
                    return false;
                }
            }
            true
        });
        // Shots fired during hit handling (none today) are kept.
        shots.append(&mut self.shots);
        self.shots = shots;
    }

    /// Resolve collisions for one projectile step. Returns true if it stopped.
    fn projectile_hit(&mut self, s: &Projectile, prev: V3) -> bool {
        let p = s.pos;
        let size = self.world.size_m();
        if p.x < -MARGIN || p.z < -MARGIN || p.x > size.x + MARGIN || p.z > size.z + MARGIN {
            return true;
        }
        let splat = |g: &mut Game, at: V3| match s.weapon {
            Weapon::Snowball => g.burst(at, v3(0.95, 0.96, 1.0), 10, 3.0, false),
            Weapon::Pistol => g.burst(at, v3(1.0, 0.8, 0.4), 4, 4.0, true),
            Weapon::Rocket => {} // the explosion follows
        };
        let h = p.y - self.world.height(p.x, p.z);
        if h <= 0.0 {
            splat(self, self.world.above(p.xz(), 0.05));
            return true;
        }
        if let Some(bi) = self.world.building_at_point(p.x, p.y, p.z) {
            let b = &self.world.buildings[bi];
            let (ax, az, bx, bz) = (
                b.x0 as f32 * TILE,
                b.z0 as f32 * TILE,
                b.x1 as f32 * TILE,
                b.z1 as f32 * TILE,
            );
            let (n, at) = if prev.x < ax {
                (v3(-1.0, 0.0, 0.0), v3(ax, p.y, p.z))
            } else if prev.x > bx {
                (v3(1.0, 0.0, 0.0), v3(bx, p.y, p.z))
            } else if prev.z < az {
                (v3(0.0, 0.0, -1.0), v3(p.x, p.y, az))
            } else {
                (v3(0.0, 0.0, 1.0), v3(p.x, p.y, bz))
            };
            let window = crate::render::window_key(&self.world, at, n, (bi + 1) as u16);
            match (window, s.weapon) {
                (Some(key), Weapon::Pistol) if self.broken_windows.insert(key) => {
                    self.burst(at + n * 0.1, v3(0.7, 0.85, 1.0), 18, 4.0, false);
                }
                _ => splat(self, at + n * 0.1),
            }
            return true;
        }
        if let Some(pi) = self.world.prop_hit(p.x, p.z, 0.08) {
            let prop = self.world.props[pi].kind;
            if h < prop.height() {
                splat(self, p);
                if self.world.damage_prop(pi, s.weapon.damage()) {
                    self.on_prop_broken(pi);
                }
                return true;
            }
        }
        for j in 0..self.ai.len() {
            let (pos, yaw) = (self.ai[j].pos(), self.ai[j].yaw);
            if hits_car(p, h, pos, yaw) {
                splat(self, p);
                if s.owner == Owner::Player && s.weapon == Weapon::Pistol {
                    self.crime(0.3);
                }
                self.hit_ai_car(j, s.weapon.car_damage());
                return true;
            }
        }
        for w in &self.wrecks {
            if hits_car(p, h, w.pos, w.yaw) {
                splat(self, p);
                return true;
            }
        }
        for k in 0..self.parked.len() {
            if hits_car(p, h, self.parked[k].pos, self.parked[k].yaw) {
                splat(self, p);
                if s.owner == Owner::Player && s.weapon == Weapon::Pistol {
                    self.crime(0.2);
                }
                self.hit_parked(k, s.weapon.car_damage());
                return true;
            }
        }
        if hits_car(p, h, self.car.pos, self.car.yaw) {
            splat(self, p);
            self.hit_player_car(s.weapon.car_damage());
            if self.in_car && s.weapon == Weapon::Pistol && self.rng.chance(0.25) {
                self.hit_player(1.0);
            }
            return true;
        }
        for j in 0..self.peds.len() {
            let ped = &self.peds[j];
            if ped.down > 0.0 || s.owner == Owner::Ped(j) {
                continue;
            }
            if h < 1.9 && (ped.pos - p.xz()).len() < 0.42 {
                splat(self, p);
                self.hit_ped(j, s.weapon, s.owner, s.vel.xz());
                return true;
            }
        }
        if s.owner != Owner::Player
            && !self.in_car
            && self.me.ko <= 0.0
            && h < 1.9
            && (self.me.pos - p.xz()).len() < 0.45
        {
            splat(self, p);
            // The police aim for the legs.
            let officer = matches!(s.owner, Owner::Ped(k) if self.peds.get(k).is_some_and(|p| p.officer));
            self.hit_player(s.weapon.damage() * if officer { 0.5 } else { 1.0 });
            return true;
        }
        false
    }

    pub(crate) fn hit_ped(&mut self, j: usize, w: Weapon, owner: Owner, push: V2) {
        // Snowball fights between NPCs are just for fun.
        let dmg = if matches!(owner, Owner::Ped(_)) && w == Weapon::Snowball {
            0.0
        } else {
            w.damage()
        };
        let attacker_pos = match owner {
            Owner::Player => self.player_pos(),
            Owner::Ped(k) => self.peds[k].pos,
        };
        if owner == Owner::Player && (w == Weapon::Pistol || self.peds[j].officer) {
            self.crime(if w == Weapon::Pistol { 0.5 } else { 0.25 });
        }
        let ped = &mut self.peds[j];
        ped.hp -= dmg;
        if ped.hp <= 0.0 {
            ped.down = 10.0;
            ped.yaw = push.yaw();
            ped.mode = PedMode::Walk;
            return;
        }
        let target = match owner {
            Owner::Player => Target::Player,
            Owner::Ped(k) => Target::Ped(k),
        };
        match ped.weapon {
            // Pistols are only drawn against whoever started the trouble;
            // snowballs are answered with snowballs.
            Some(_) => {
                ped.mode = PedMode::Fight { target };
                ped.mode_t = 25.0;
            }
            None => {
                ped.mode = PedMode::Flee { from: attacker_pos };
                ped.mode_t = 7.0;
            }
        }
        if owner == Owner::Player && dmg > 0.0 {
            self.say("Hey! Watch it!");
        }
    }

    /// Knock a pedestrian over (hit by a car or caught in an explosion).
    pub(crate) fn knock_down_ped(&mut self, j: usize, dir: V2) {
        let ped = &mut self.peds[j];
        if ped.down > 0.0 {
            return;
        }
        ped.hp = 0.0;
        ped.down = 10.0;
        ped.yaw = dir.yaw();
        ped.mode = PedMode::Walk;
        let at = self.world.above(ped.pos, 1.0);
        self.burst(at, v3(0.95, 0.96, 1.0), 12, 3.0, false);
    }

    pub(crate) fn hit_player(&mut self, dmg: f32) {
        if self.me.ko > 0.0 {
            return;
        }
        self.me.hp -= dmg;
        self.me.regen_delay = 5.0;
        if self.me.hp <= 0.0 {
            self.me.hp = 0.0;
            self.me.ko = 4.0;
            if self.in_car {
                self.exit_car(true);
            }
            self.say("You were knocked out...");
        }
    }

    pub(crate) fn hit_ai_car(&mut self, j: usize, dmg: f32) {
        let car = &mut self.ai[j];
        if car.wrecked || dmg <= 0.0 {
            return;
        }
        car.hp -= dmg;
        if car.hp <= 0.0 {
            car.wrecked = true;
            car.speed = 0.0;
            let pos = car.pos();
            self.explode(pos);
        }
    }

    pub(crate) fn hit_parked(&mut self, k: usize, dmg: f32) {
        self.parked[k].hp -= dmg;
        if dmg > 0.0 && self.parked[k].hp <= 0.0 {
            let c = self.parked.swap_remove(k);
            self.add_wreck(c.pos, c.yaw);
            self.explode(c.pos);
        }
    }

    pub(crate) fn hit_player_car(&mut self, dmg: f32) {
        if !self.car_damage || self.car.hp <= 0.0 || dmg <= 0.0 {
            return;
        }
        self.car.hp -= dmg;
        if self.car.hp <= 0.0 {
            self.car.hp = 0.0;
            let pos = self.car.pos;
            self.explode(pos);
            if self.in_car {
                self.exit_car(true);
                self.hit_player(3.0);
            }
            self.car_respawn = 8.0;
            self.say("Your car is wrecked! A new one will be delivered soon.");
        }
    }

    /// A rocket goes off: everything within a few metres suffers.
    pub(crate) fn blast(&mut self, at: V3, owner: Owner) {
        const REACH: f32 = 6.0;
        let c = at.xz();
        self.burst(at, v3(1.0, 0.75, 0.25), 60, 13.0, true);
        for _ in 0..12 {
            self.smoke(at, true);
        }
        let mut victims = self
            .peds
            .iter()
            .filter(|p| p.down <= 0.0 && (p.pos - c).len() < REACH)
            .count();
        // High up on a wall nobody on the ground is hurt.
        let low = at.y - self.world.height(c.x, c.z) < REACH;
        if low {
            for j in 0..self.peds.len() {
                let d = self.peds[j].pos - c;
                if d.len() < REACH {
                    self.knock_down_ped(j, d);
                }
            }
            for j in 0..self.ai.len() {
                if !self.ai[j].wrecked && (self.ai[j].pos() - c).len() < REACH {
                    victims += 1;
                    self.hit_ai_car(j, 100.0);
                }
            }
            for k in (0..self.parked.len()).rev() {
                if (self.parked[k].pos - c).len() < REACH {
                    victims += 1;
                    self.hit_parked(k, 100.0);
                }
            }
            if (self.car.pos - c).len() < REACH {
                self.hit_player_car(8.0);
            }
            self.explode(c);
        } else {
            victims = 0;
            self.flashes.push(Flash {
                light: Light {
                    pos: at,
                    col: v3(1.0, 0.6, 0.25) * 3.0,
                    radius: 20.0,
                },
                t: 0.5,
            });
        }
        // Windows facing the explosion.
        for n in [v2(1.0, 0.0), v2(-1.0, 0.0), v2(0.0, 1.0), v2(0.0, -1.0)] {
            for a in -4..=4 {
                for b in -4..=4 {
                    let q = at + (n.right() * (a as f32 * 1.2)).at(b as f32 * 1.2);
                    let (inside, outside) = (q - n.at(0.0) * 1.2, q + n.at(0.0) * 0.4);
                    if (q - at).len() > REACH || self.world.building_at_point(outside.x, outside.y, outside.z).is_some()
                    {
                        continue;
                    }
                    let Some(bi) = self.world.building_at_point(inside.x, inside.y, inside.z) else {
                        continue;
                    };
                    let key = crate::render::window_key(&self.world, q, n.at(0.0), (bi + 1) as u16);
                    if key.is_some_and(|k| self.broken_windows.insert(k)) {
                        self.burst(q, v3(0.7, 0.85, 1.0), 6, 5.0, false);
                    }
                }
            }
        }
        // The wall that was hit cracks.
        let hit = [v2(1.0, 0.0), v2(-1.0, 0.0), v2(0.0, 1.0), v2(0.0, -1.0)]
            .iter()
            .map(|&d| at + d.at(0.0) * 1.2)
            .find_map(|q| self.world.building_at_point(q.x, q.y, q.z));
        if let Some(b) = hit.filter(|&b| !self.world.razed[b]) {
            self.crack_building(b);
        }
        if owner == Owner::Player {
            self.crime(if victims > 0 { 1.0 } else { 0.5 });
        }
    }

    /// Rockets a building stands before it collapses.
    pub(crate) fn building_strength(&self, b: usize) -> u32 {
        // Houses fall quickly, tower blocks take a few more.
        (2 + (self.world.buildings[b].height / 12.0) as u32).min(6)
    }

    fn crack_building(&mut self, b: usize) {
        let hits = self.cracks.entry(b).or_insert(0);
        *hits += 1;
        let (hits, need) = (*hits, self.building_strength(b));
        if hits < need {
            self.say(&format!("The building shakes! {} more", need - hits));
        } else {
            self.collapse(b);
        }
    }

    /// The building comes down in a cloud of dust.
    fn collapse(&mut self, b: usize) {
        self.cracks.remove(&b);
        let bl = self.world.buildings[b].clone();
        let (base, id) = (self.world.base(b), b as u64 + 1);
        let (lo, hi) = (
            v2(bl.x0 as f32, bl.z0 as f32) * TILE,
            v2(bl.x1 as f32, bl.z1 as f32) * TILE,
        );
        let spot = |rng: &mut Rng| v2(rng.rangef(lo.x, hi.x), rng.rangef(lo.z, hi.z)).at(base + rng.f32() * bl.height);
        for _ in 0..70 {
            let p = spot(&mut self.rng);
            self.burst(p, bl.color * 0.8, 6, 7.0, false);
        }
        for _ in 0..160 {
            let p = spot(&mut self.rng);
            self.smoke(p, false);
        }
        // Whoever stands right next to it is buried in dust.
        let near = |p: V2| p.x > lo.x - 4.0 && p.z > lo.z - 4.0 && p.x < hi.x + 4.0 && p.z < hi.z + 4.0;
        let middle = (lo + hi) * 0.5;
        for j in 0..self.peds.len() {
            if near(self.peds[j].pos) {
                let away = self.peds[j].pos - middle;
                self.knock_down_ped(j, away);
            }
        }
        if !self.in_car && near(self.me.pos) {
            self.hit_player(2.0);
        }
        self.set_razed(b, true);
        self.broken_windows.retain(|k| k >> 32 != id);
        self.say("The building collapses!");
    }

    fn set_razed(&mut self, b: usize, razed: bool) {
        self.world.set_razed(b, razed);
        let ci = self.grid.index(building_anchor(&self.world.buildings[b]));
        self.chunks[ci] = build_chunk(&self.world, &self.grid, ci);
    }

    fn explode(&mut self, at: V2) {
        self.burst(self.world.above(at, 1.0), v3(1.0, 0.55, 0.15), 50, 9.0, true);
        self.burst(self.world.above(at, 1.0), v3(0.2, 0.2, 0.2), 30, 5.0, false);
        self.flashes.push(Flash {
            light: Light {
                pos: self.world.above(at, 2.0),
                col: v3(1.0, 0.6, 0.25) * 3.0,
                radius: 20.0,
            },
            t: 0.5,
        });
        for j in 0..self.peds.len() {
            let d = self.peds[j].pos - at;
            if d.len() < 4.5 {
                self.knock_down_ped(j, d);
            }
        }
        if !self.in_car && (self.me.pos - at).len() < 4.5 {
            self.hit_player(4.0);
        }
        // Break nearby props and windows-height doesn't matter here.
        for pi in 0..self.world.props.len() {
            let p = &self.world.props[pi];
            if (v2(p.x, p.z) - at).len() < 3.5 && self.world.damage_prop(pi, 10.0) {
                self.on_prop_broken(pi);
            }
        }
    }

    pub(crate) fn on_prop_broken(&mut self, pi: usize) {
        let p = &self.world.props[pi];
        let pos = v2(p.x, p.z);
        let (col, h) = match p.kind {
            PropKind::Lamp => (v3(1.0, 0.8, 0.5), 5.2),
            PropKind::Snowman => (v3(0.95, 0.96, 1.0), 1.2),
            _ => (v3(0.45, 0.3, 0.2), 0.6),
        };
        let kind = p.kind;
        self.burst(self.world.above(pos, h), col, 25, 5.0, kind == PropKind::Lamp);
        let ci = self.grid.index(pos);
        self.chunks[ci] = build_chunk(&self.world, &self.grid, ci);
        self.lights = static_lights(&self.world);
    }

    /// Bring props back that were broken far from the player, so the city
    /// slowly repairs itself.
    pub(crate) fn repair_city(&mut self) {
        let focus = self.player_pos();
        let mut dirty = Vec::new();
        for pi in 0..self.world.props.len() {
            if !self.world.prop_broken[pi] {
                continue;
            }
            let p = &self.world.props[pi];
            if (v2(p.x, p.z) - focus).len() > 160.0 {
                self.world.prop_broken[pi] = false;
                self.world.prop_hp[pi] = p.kind.max_hp().unwrap_or(f32::INFINITY);
                dirty.push(self.grid.index(v2(p.x, p.z)));
            }
        }
        for b in 0..self.world.razed.len() {
            let far = (building_anchor(&self.world.buildings[b]) - focus).len() > 200.0;
            if self.world.razed[b] && far {
                self.set_razed(b, false);
            }
        }
        if !dirty.is_empty() {
            dirty.sort_unstable();
            dirty.dedup();
            for ci in dirty {
                self.chunks[ci] = build_chunk(&self.world, &self.grid, ci);
            }
            self.lights = static_lights(&self.world);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ballistic_launch_reaches_target() {
        let mut rng = Rng::new(1);
        let from = v3(0.0, 1.4, 0.0);
        let to = v3(15.0, 1.0, 5.0);
        let w = Weapon::Snowball;
        let mut p = from;
        let mut v = launch_velocity(from, to, w, 0.0, &mut rng);
        let dt = 0.001;
        let mut best = f32::MAX;
        for _ in 0..5000 {
            v.y -= w.gravity() * dt;
            p += v * dt;
            best = best.min((p - to).len());
        }
        assert!(best < 0.2, "closest approach {best}");
    }

    #[test]
    fn a_rocket_wrecks_cars_and_breaks_windows() {
        let mut g = Game::new(World::generate(77, DEFAULT_SIZE), 77);
        g.exit_car(true);
        // At a parked car.
        let target = g.parked[0].pos;
        let n = g.parked.len();
        g.peds = vec![crate::peds::Ped::at(target + v2(3.0, 0.0))];
        g.ai.clear();
        let to = g.world.above(target, 0.8);
        g.blast(to + v3(0.0, 0.2, 0.0), Owner::Player);
        assert!(g.parked.len() < n && !g.wrecks.is_empty());
        assert!(g.peds[0].down > 0.0);
        assert!(g.police.stars() >= 1);
        // At a wall: windows near the hit are gone.
        let b = &g.world.buildings[0];
        let z = (b.z0 + b.z1) as f32 * 0.5 * TILE;
        let wall = v3(b.x0 as f32 * TILE - 0.3, g.world.base(0) + 1.7, z);
        let before = g.broken_windows.len();
        g.blast(wall, Owner::Player);
        assert!(g.broken_windows.len() > before);
    }

    #[test]
    fn rockets_fly_and_explode_where_they_hit() {
        let mut g = Game::new(World::generate(77, DEFAULT_SIZE), 77);
        g.exit_car(true);
        g.peds.clear();
        g.ai.clear();
        g.action(crate::input::Action::Weapon(2));
        assert_eq!(g.weapon(), Weapon::Rocket);
        g.action(crate::input::Action::Fire);
        assert_eq!(g.shots.len(), 1);
        let mut flash = false;
        for _ in 0..200 {
            g.update(1.0 / 30.0, Default::default());
            flash |= g.flashes.iter().any(|f| f.light.radius > 15.0);
        }
        assert!(g.shots.is_empty() && flash, "it has gone off");
        assert_eq!(g.me.ko, 0.0, "far enough away from the player");
    }

    #[test]
    fn enough_rockets_bring_a_building_down() {
        let mut g = Game::new(World::generate(77, DEFAULT_SIZE), 77);
        g.exit_car(true);
        g.peds.clear();
        let b = (0..g.world.buildings.len())
            .max_by(|&a, &b| g.world.buildings[a].height.total_cmp(&g.world.buildings[b].height))
            .unwrap();
        let bl = g.world.buildings[b].clone();
        let mid = v2((bl.x0 + bl.x1) as f32, (bl.z0 + bl.z1) as f32) * (TILE * 0.5);
        let inside = mid.at(g.world.base(b) + bl.height * 0.5);
        let wall = v3(bl.x0 as f32 * TILE - 0.3, g.world.base(b) + 4.0, mid.z);
        let need = g.building_strength(b);
        assert!((3..=6).contains(&need));
        for k in 0..need {
            assert_eq!(
                g.world.building_at_point(inside.x, inside.y, inside.z),
                Some(b),
                "after {k} rockets"
            );
            g.blast(wall, Owner::Player);
        }
        assert!(g.world.razed[b]);
        assert_eq!(
            g.world.building_at_point(inside.x, inside.y, inside.z),
            None,
            "the way is clear"
        );
        assert!(g.world.circle_blocked(mid.x, mid.z, 0.5), "rubble still blocks cars");
        // The save remembers it.
        let back = crate::save::from_text(&crate::save::to_text(&g, 1)).unwrap();
        assert!(back.world.razed[b]);
        // Far away from the player it is rebuilt.
        g.me.pos = mid + v2(if mid.x > 320.0 { -300.0 } else { 300.0 }, 0.0);
        g.repair_city();
        assert!(!g.world.razed[b]);
    }

    #[test]
    fn line_of_sight_blocked_by_buildings() {
        let w = World::generate(4, DEFAULT_SIZE);
        let b = &w.buildings[0];
        let z = (b.z0 + b.z1) as f32 * 0.5 * TILE;
        let a = w.above(v2(b.x0 as f32 * TILE - 2.0, z), 1.5);
        let c = w.above(v2(b.x1 as f32 * TILE + 2.0, z), 1.5);
        assert!(!line_clear(&w, a, c));
        assert!(line_clear(&w, a, a + v3(0.0, 0.0, 0.5)));
    }
}
