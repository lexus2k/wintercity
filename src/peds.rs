//! Pedestrians: they stroll along sidewalks and zebra crossings, run away
//! when frightened, and the armed ones fight back (or start snowball fights).

use crate::combat::*;
use crate::game::Game;
use crate::math::*;
use crate::scene::*;
use crate::world::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Player,
    Ped(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PedMode {
    Walk,
    Flee { from: V2 },
    Fight { target: Target },
}

pub struct Ped {
    pub pos: V2,
    /// Tile currently walked towards.
    pub tgt: (i32, i32),
    pub dir: usize,
    pub speed: f32,
    /// Personal offset from the tile centre so people don't walk in a line.
    pub off: V2,
    pub look: PersonLook,
    pub phase: f32,
    pub idle: f32,
    pub yaw: f32,
    pub moving: bool,
    pub hp: f32,
    /// Seconds left lying in the snow after being knocked down.
    pub down: f32,
    pub weapon: Option<Weapon>,
    pub mode: PedMode,
    pub mode_t: f32,
    pub cooldown: f32,
    pub officer: bool,
    /// Doesn't notice approaching cars (but does hear the horn).
    pub dozy: bool,
}

pub const PED_RADIUS: f32 = 0.3;

impl Ped {
    /// Somebody standing at `pos`; callers fill in the details.
    pub fn at(pos: V2) -> Ped {
        Ped {
            pos,
            tgt: tile_of(pos),
            dir: 0,
            speed: 1.3,
            off: v2(0.0, 0.0),
            look: PersonLook {
                coat: COATS[0],
                hat: COATS[1],
            },
            phase: 0.0,
            idle: 0.0,
            yaw: 0.0,
            moving: false,
            hp: PED_MAX_HP,
            down: 0.0,
            weapon: None,
            mode: PedMode::Walk,
            mode_t: 0.0,
            cooldown: 0.0,
            officer: false,
            dozy: false,
        }
    }

    /// Go back to walking around.
    pub fn stroll(&mut self) {
        self.mode = PedMode::Walk;
        self.tgt = tile_of(self.pos);
    }

    /// Run away from `from` for `t` seconds.
    pub fn flee(&mut self, from: V2, t: f32) {
        self.mode = PedMode::Flee { from };
        self.mode_t = t;
    }

    pub fn pose(&self) -> Pose {
        let fighting = matches!(self.mode, PedMode::Fight { .. });
        Pose {
            phase: self.phase,
            moving: self.moving,
            down: self.down > 0.0,
            held: match (fighting, self.weapon) {
                (true, Some(w)) => w.held(),
                _ => Held::Nothing,
            },
        }
    }
}

fn tile_of(p: V2) -> (i32, i32) {
    ((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32)
}

fn tile_center(t: (i32, i32)) -> V2 {
    v2((t.0 as f32 + 0.5) * TILE, (t.1 as f32 + 0.5) * TILE)
}

/// Move a circle with wall sliding.
pub fn slide(world: &World, pos: V2, delta: V2, r: f32) -> V2 {
    let full = pos + delta;
    if !world.circle_blocked(full.x, full.z, r) {
        return full;
    }
    let xs = pos + v2(delta.x, 0.0);
    if !world.circle_blocked(xs.x, xs.z, r) {
        return xs;
    }
    let zs = pos + v2(0.0, delta.z);
    if !world.circle_blocked(zs.x, zs.z, r) {
        return zs;
    }
    pos
}

impl Game {
    pub(crate) fn spawn_ped(&mut self, near: V2, min_d: f32, max_d: f32) -> Option<Ped> {
        for _ in 0..60 {
            let a = self.rng.rangef(0.0, std::f32::consts::TAU);
            let d = self.rng.rangef(min_d, max_d);
            let p = near + V2::from_yaw(a) * d;
            let t = tile_of(p);
            if !self.world.ped_walkable(t.0, t.1) || self.world.tile(t.0, t.1).is_road() {
                continue;
            }
            let off = v2(self.rng.rangef(-1.0, 1.0), self.rng.rangef(-1.0, 1.0));
            let pos = tile_center(t) + off;
            if self.world.circle_blocked(pos.x, pos.z, PED_RADIUS)
                || self.standing_cars().any(|(c, _)| (c - pos).len() < 3.0)
            {
                continue;
            }
            let roll = self.rng.f32();
            let weapon = if roll < 0.08 {
                Some(Weapon::Pistol)
            } else if roll < 0.35 {
                Some(Weapon::Snowball)
            } else {
                None
            };
            let coat = self.rng.pick(&COATS);
            let hat = self.rng.pick(&COATS) * 0.8;
            return Some(Ped {
                dir: self.rng.range(0, 4) as usize,
                speed: self.rng.rangef(1.1, 1.6),
                off,
                look: PersonLook { coat, hat },
                phase: self.rng.rangef(0.0, 6.0),
                weapon,
                dozy: self.rng.chance(0.15),
                ..Ped::at(pos)
            });
        }
        None
    }

    fn target_pos(&self, t: Target) -> Option<V2> {
        match t {
            Target::Player => {
                if self.me.ko > 0.0 {
                    None
                } else {
                    Some(self.player_pos())
                }
            }
            Target::Ped(k) => {
                let p = self.peds.get(k)?;
                (p.down <= 0.0).then_some(p.pos)
            }
        }
    }

    /// Put someone else in place of pedestrian `i`. Fights against the old
    /// person at this index stop.
    pub(crate) fn replace_ped(&mut self, i: usize, p: Ped) {
        self.peds[i] = p;
        for q in self.peds.iter_mut() {
            if q.mode == (PedMode::Fight { target: Target::Ped(i) }) {
                q.stroll();
            }
        }
    }

    /// People in the way of the player's car step aside. `loud` = the horn:
    /// it reaches further and wakes up the dozy ones.
    pub(crate) fn clear_the_way(&mut self, loud: bool) -> usize {
        let dir = V2::from_yaw(self.car.yaw) * if self.car.speed < 0.0 { -1.0 } else { 1.0 };
        let speed = self.car.speed.abs();
        let (reach, width) = if loud { (18.0, 3.0) } else { (speed * 1.1 + 3.0, 1.9) };
        let pos = self.car.pos;
        let mut n = 0;
        for p in self.peds.iter_mut() {
            if p.down > 0.0 || p.mode != PedMode::Walk || (p.dozy && !loud) {
                continue;
            }
            let d = p.pos - pos;
            let (ahead, side) = (d.dot(dir), d.dot(dir.right()));
            if ahead > 0.0 && ahead < reach && side.abs() < width {
                let out = dir.right() * if side < 0.0 { -1.0 } else { 1.0 };
                p.flee(p.pos - out, if loud { 0.8 } else { 0.5 });
                n += 1;
            }
        }
        n
    }

    pub(crate) fn update_peds(&mut self, dt: f32) {
        if self.in_car && self.car.speed.abs() > 3.0 {
            self.clear_the_way(false);
        }
        let mut shots: Vec<(usize, Weapon, V3, V3, f32)> = Vec::new();
        let mut challenges: Vec<(usize, usize)> = Vec::new();
        for i in 0..self.peds.len() {
            if self.peds[i].down > 0.0 {
                let p = &mut self.peds[i];
                p.down -= dt;
                p.moving = false;
                if p.down <= 0.0 {
                    p.hp = PED_MAX_HP;
                    p.mode = PedMode::Walk;
                    p.tgt = tile_of(p.pos);
                }
                continue;
            }
            let mode = self.peds[i].mode;
            match mode {
                PedMode::Walk => {
                    self.walk_ped(i, dt);
                    // Now and then, people with snowballs pick on a neighbour.
                    let p = &self.peds[i];
                    if p.weapon == Some(Weapon::Snowball) && self.rng.chance(dt * 0.015) {
                        if let Some(j) = (0..self.peds.len())
                            .find(|&j| j != i && self.peds[j].down <= 0.0 && (self.peds[j].pos - p.pos).len() < 12.0)
                        {
                            challenges.push((i, j));
                        }
                    }
                }
                PedMode::Flee { from } => {
                    let p = &mut self.peds[i];
                    let away = (p.pos - from).norm();
                    let away = if away.len() < 0.5 { V2::from_yaw(p.yaw) } else { away };
                    p.pos = slide(&self.world, p.pos, away * (4.0 * dt), PED_RADIUS);
                    p.yaw = away.yaw();
                    p.moving = true;
                    p.phase += dt * 14.0;
                    p.mode_t -= dt;
                    if p.mode_t <= 0.0 {
                        p.mode = PedMode::Walk;
                        p.tgt = tile_of(p.pos);
                    }
                }
                PedMode::Fight { target } => {
                    let Some(tp) = self.target_pos(target) else {
                        let p = &mut self.peds[i];
                        p.mode = PedMode::Walk;
                        p.tgt = tile_of(p.pos);
                        continue;
                    };
                    let world = &self.world;
                    let p = &mut self.peds[i];
                    let Some(weapon) = p.weapon else {
                        p.mode = PedMode::Walk;
                        continue;
                    };
                    let to = tp - p.pos;
                    let dist = to.len();
                    p.mode_t -= dt;
                    if p.mode_t <= 0.0 || dist > 45.0 {
                        p.mode = PedMode::Walk;
                        p.tgt = tile_of(p.pos);
                        continue;
                    }
                    p.yaw = to.yaw();
                    let (near, far, pace) = match weapon {
                        // Officers come close enough to make an arrest.
                        _ if p.officer => (0.0, 1.2, 2.6),
                        Weapon::Snowball => (5.0, 14.0, 2.6),
                        Weapon::Pistol | Weapon::Rocket => (7.0, 22.0, 2.6),
                    };
                    let step = if dist > far {
                        to.norm() * (pace * dt)
                    } else if dist < near {
                        to.norm() * (-1.8 * dt)
                    } else {
                        v2(0.0, 0.0)
                    };
                    p.moving = step.len() > 0.0;
                    if p.moving {
                        p.pos = slide(world, p.pos, step, PED_RADIUS);
                        p.phase += dt * 10.0;
                    }
                    p.cooldown -= dt;
                    if p.cooldown <= 0.0 && dist < weapon.range() {
                        let from = world.above(p.pos + V2::from_yaw(p.yaw) * 0.5, 1.4);
                        let aim = world.above(tp, 1.1);
                        if line_clear(world, from, aim) {
                            p.cooldown = weapon.cooldown() * 3.5 + self.rng.rangef(0.0, 1.2);
                            let mut spread = if weapon == Weapon::Pistol { 0.06 } else { 0.04 };
                            if p.officer {
                                // Officers take their time and mostly miss.
                                p.cooldown += 1.5;
                                spread = 0.11;
                            }
                            shots.push((i, weapon, from, aim, spread));
                        }
                    }
                }
            }
        }
        for (i, j) in challenges {
            self.peds[i].mode = PedMode::Fight { target: Target::Ped(j) };
            self.peds[i].mode_t = 12.0;
            let from = self.peds[i].pos;
            let other = &mut self.peds[j];
            if other.mode == PedMode::Walk {
                if other.weapon == Some(Weapon::Snowball) {
                    other.mode = PedMode::Fight { target: Target::Ped(i) };
                    other.mode_t = 12.0;
                } else {
                    other.mode = PedMode::Flee { from };
                    other.mode_t = 4.0;
                }
            }
        }
        for (i, w, from, to, spread) in shots {
            self.fire(Owner::Ped(i), w, from, to, spread);
        }
    }

    /// Tile-to-tile stroll along walkable tiles.
    fn walk_ped(&mut self, i: usize, dt: f32) {
        let p = &mut self.peds[i];
        if p.idle > 0.0 {
            p.idle -= dt;
            p.moving = false;
            return;
        }
        let mut goal = tile_center(p.tgt) + p.off;
        // Pass cars parked on the kerb on the side away from the road.
        if let Some(c) = self.parked.iter().find(|c| (c.pos - goal).len() < 5.5) {
            let away = V2::from_yaw(c.yaw).right();
            let lane = tile_center(p.tgt);
            if (goal - c.pos).dot(away).abs() < 3.0 {
                goal = lane + away * 1.2 + V2::from_yaw(c.yaw) * (p.off.x * 0.5);
            }
        }
        let d = goal - p.pos;
        let dist = d.len();
        if dist > 0.12 {
            let step = (p.speed * dt).min(dist);
            p.pos = p.pos + d * (step / dist);
            p.yaw = d.yaw();
            p.moving = true;
            p.phase += dt * 8.0;
            return;
        }
        // Reached the tile: pick the next one, preferring to go straight.
        let mut options: Vec<(usize, f32)> = Vec::new();
        for (nd, &(dx, dz)) in DIRS.iter().enumerate() {
            let t = (p.tgt.0 + dx, p.tgt.1 + dz);
            if !self.world.ped_walkable(t.0, t.1) {
                continue;
            }
            // Wait at the kerb while the cars have a green light.
            if !self.world.tile(p.tgt.0, p.tgt.1).is_road() && self.world.tile(t.0, t.1).is_road() {
                let cars_along_x = dx == 0;
                let cross = DIRS.iter().find_map(|&(cx, cz)| self.world.signal(t.0 + cx, t.1 + cz));
                if cross.is_some_and(|s| s.phase(cars_along_x, self.t) != Phase::Red) {
                    continue;
                }
            }
            let w = if nd == p.dir {
                6.0
            } else if nd == (p.dir + 2) % 4 {
                0.3
            } else {
                2.0
            };
            options.push((nd, w));
        }
        if self.rng.chance(0.04) {
            p.idle = self.rng.rangef(1.0, 4.0);
        }
        let total: f32 = options.iter().map(|o| o.1).sum();
        if total <= 0.0 {
            p.idle = 1.0;
            return;
        }
        let mut r = self.rng.f32() * total;
        for (nd, w) in options {
            r -= w;
            if r <= 0.0 {
                p.dir = nd;
                let (dx, dz) = DIRS[nd];
                p.tgt = (p.tgt.0 + dx, p.tgt.1 + dz);
                break;
            }
        }
    }
}
