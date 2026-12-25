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
}

impl Weapon {
    pub const ALL: [Weapon; 2] = [Weapon::Snowball, Weapon::Pistol];

    pub fn name(self) -> &'static str {
        match self {
            Weapon::Snowball => "Snowballs",
            Weapon::Pistol => "Pistol",
        }
    }
    /// Seconds between shots.
    pub fn cooldown(self) -> f32 {
        match self {
            Weapon::Snowball => 0.45,
            Weapon::Pistol => 0.28,
        }
    }
    /// Muzzle speed, m/s.
    pub fn speed(self) -> f32 {
        match self {
            Weapon::Snowball => 20.0,
            Weapon::Pistol => 75.0,
        }
    }
    pub fn gravity(self) -> f32 {
        match self {
            Weapon::Snowball => 9.0,
            Weapon::Pistol => 0.0,
        }
    }
    /// Damage to people and props.
    pub fn damage(self) -> f32 {
        match self {
            Weapon::Snowball => 1.0,
            Weapon::Pistol => 2.0,
        }
    }
    /// Damage to cars.
    pub fn car_damage(self) -> f32 {
        match self {
            Weapon::Snowball => 0.0,
            Weapon::Pistol => 1.0,
        }
    }
    pub fn range(self) -> f32 {
        match self {
            Weapon::Snowball => 28.0,
            Weapon::Pistol => 60.0,
        }
    }
    pub fn held(self) -> Held {
        match self {
            Weapon::Snowball => Held::Snowball,
            Weapon::Pistol => Held::Pistol,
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
            };
            pts.push(Point {
                pos: s.pos,
                col,
                emissive,
                big: s.weapon == Weapon::Snowball,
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
            if s.life <= 0.0 {
                return false;
            }
            let steps = ((s.vel.len() * dt) / 0.4).ceil().max(1.0) as i32;
            let h = dt / steps as f32;
            for _ in 0..steps {
                let prev = s.pos;
                s.vel.y -= s.weapon.gravity() * h;
                s.pos += s.vel * h;
                if self.projectile_hit(s, prev) {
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
            self.hit_player(s.weapon.damage());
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
        if self.car.hp <= 0.0 || dmg <= 0.0 {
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
