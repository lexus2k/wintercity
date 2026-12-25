//! NPC traffic: cars follow the right-hand lanes of the road grid, turn at
//! intersections and stop for anything in front of them.

use crate::combat::*;
use crate::game::Game;
use crate::math::*;
use crate::scene::*;
use crate::world::*;

pub struct AiCar {
    pub tx: i32,
    pub tz: i32,
    pub dir: usize,
    /// Direction on the previous and the next tile. Where it changes, the
    /// car follows a curve instead of the tile centres.
    pub prev: usize,
    pub next: usize,
    /// Progress from the centre of tile (tx, tz) to the next one, 0..1.
    pub f: f32,
    pub speed: f32,
    pub cruise: f32,
    pub color: V3,
    pub roof_snow: bool,
    /// Rendered heading, eased towards the lane direction for smooth turns.
    pub yaw: f32,
    pub stuck: f32,
    /// While positive, other NPC cars are ignored (breaks rare gridlocks).
    pub ghost: f32,
    pub braking: bool,
    pub hp: f32,
    pub wrecked: bool,
    pub police: bool,
    /// Police: officers still in the car.
    pub officers: u8,
    /// Police: standing while the officers are out.
    pub halted: bool,
}

/// Distance ahead at which cars look for a traffic light, in tiles.
const LOOK_AHEAD: i32 = 6;

impl AiCar {
    /// Curve through a tile centre: directions in and out, and progress 0..1
    /// from half a tile before the centre to half a tile after it.
    fn bend(&self) -> Option<(V2, usize, usize, f32)> {
        let c = v2(self.tx as f32 + 0.5, self.tz as f32 + 0.5) * TILE;
        let turn = |a: usize, b: usize| a != b && a != (b + 2) % 4;
        if self.f < 0.5 && turn(self.prev, self.dir) {
            Some((c, self.prev, self.dir, self.f + 0.5))
        } else if self.f >= 0.5 && turn(self.dir, self.next) {
            let next = c + V2::from_yaw(dir_yaw(self.dir)) * TILE;
            Some((next, self.dir, self.next, self.f - 0.5))
        } else {
            None
        }
    }

    pub fn pos(&self) -> V2 {
        if let Some((c, a, b, t)) = self.bend() {
            let from = c - V2::from_yaw(dir_yaw(a)) * (TILE * 0.5);
            let to = c + V2::from_yaw(dir_yaw(b)) * (TILE * 0.5);
            return from * ((1.0 - t) * (1.0 - t)) + c * (2.0 * t * (1.0 - t)) + to * (t * t);
        }
        let (dx, dz) = DIRS[self.dir];
        v2(
            (self.tx as f32 + 0.5 + dx as f32 * self.f) * TILE,
            (self.tz as f32 + 0.5 + dz as f32 * self.f) * TILE,
        )
    }

    /// Heading along the path at the current position.
    fn heading(&self) -> f32 {
        match self.bend() {
            Some((_, a, b, t)) => (V2::from_yaw(dir_yaw(a)) * (1.0 - t) + V2::from_yaw(dir_yaw(b)) * t).yaw(),
            None => dir_yaw(self.dir),
        }
    }

    /// Metres to the stop line of a light this car has to stop for.
    fn red_light(&self, world: &World, t: f32) -> Option<f32> {
        let (dx, dz) = DIRS[self.dir];
        // On an intersection the way ahead has already been cleared.
        let k = (1..LOOK_AHEAD).find(|k| world.tile(self.tx + dx * k, self.tz + dz * k) == Tile::Cross)?;
        if world.tile(self.tx, self.tz) == Tile::Cross {
            return None;
        }
        let signal = world.signal(self.tx + dx * k, self.tz + dz * k)?;
        // The car's centre stops here, so its nose is before the zebra.
        let d = ((k - 1) as f32 - 0.5 - self.f) * TILE - CAR_HALF_LEN - 0.6;
        if d < -1.0 {
            return None; // already past the line
        }
        match signal.phase(dx != 0, t) {
            Phase::Green => None,
            // Too close to stop comfortably: go through.
            Phase::Yellow if d < self.speed * self.speed / 14.0 => None,
            _ => Some(d.max(0.0)),
        }
    }

    pub fn look(&self, lights_on: bool) -> CarLook {
        CarLook {
            color: if self.police { POLICE_WHITE } else { self.color },
            roof_snow: self.roof_snow,
            lights_on,
            braking: self.braking,
            wrecked: self.wrecked,
            police: self.police,
            flash: 0,
        }
    }
}

/// Pick a random lane tile: (x, z, direction).
pub fn random_lane(world: &World, rng: &mut Rng) -> (i32, i32, usize) {
    loop {
        // Not every place on the grid is a road: some of it is sea.
        let (x, z, d) = grid_lane(world, rng);
        if world.lane_ok(x, z, d) {
            return (x, z, d);
        }
    }
}

fn grid_lane(world: &World, rng: &mut Rng) -> (i32, i32, usize) {
    if rng.chance(0.5) {
        let z0 = rng.pick(&world.hroads);
        let x = rng.range(0, world.w);
        if rng.chance(0.5) {
            (x, z0 + 1, 0)
        } else {
            (x, z0, 2)
        }
    } else {
        let x0 = rng.pick(&world.vroads);
        let z = rng.range(0, world.h);
        if rng.chance(0.5) {
            (x0, z, 1)
        } else {
            (x0 + 1, z, 3)
        }
    }
}

/// Direction to take on arriving at the centre of tile (x, z) heading `dir`.
pub fn choose_dir(world: &World, rng: &mut Rng, x: i32, z: i32, dir: usize) -> Option<usize> {
    let mut opts: [(usize, f32); 3] = [(dir, 3.0), ((dir + 1) % 4, 1.5), ((dir + 3) % 4, 1.0)];
    for o in opts.iter_mut() {
        let (dx, dz) = DIRS[o.0];
        if !(world.lane_ok(x, z, o.0) && world.lane_ok(x + dx, z + dz, o.0)) {
            o.1 = 0.0;
        }
    }
    let total: f32 = opts.iter().map(|o| o.1).sum();
    if total <= 0.0 {
        return None;
    }
    let mut r = rng.f32() * total;
    for (d, w) in opts {
        r -= w;
        if r <= 0.0 && w > 0.0 {
            return Some(d);
        }
    }
    opts.iter().rev().find(|o| o.1 > 0.0).map(|o| o.0)
}

impl Game {
    pub(crate) fn spawn_ai_car(&mut self, near: V2, min_d: f32, max_d: f32) -> Option<AiCar> {
        for _ in 0..50 {
            let (x, z, dir) = random_lane(&self.world, &mut self.rng);
            let p = v2((x as f32 + 0.5) * TILE, (z as f32 + 0.5) * TILE);
            let d = (p - near).len();
            if d < min_d || d > max_d {
                continue;
            }
            let next = choose_dir(&self.world, &mut self.rng, x + DIRS[dir].0, z + DIRS[dir].1, dir).unwrap_or(dir);
            let clear = self.ai.iter().all(|c| (c.pos() - p).len() > 12.0)
                && (self.car.pos - p).len() > 8.0
                && self.standing_cars().all(|(w, _)| (w - p).len() > 5.0);
            if !clear {
                continue;
            }
            let cruise = self.rng.rangef(7.0, 11.0);
            return Some(AiCar {
                tx: x,
                tz: z,
                dir,
                prev: dir,
                next,
                f: 0.0,
                speed: cruise,
                cruise,
                color: self.rng.pick(&CAR_COLORS),
                roof_snow: self.world.season_at(x as f32 * TILE, z as f32 * TILE) == Season::Winter
                    && self.rng.chance(0.4),
                yaw: dir_yaw(dir),
                stuck: 0.0,
                ghost: 0.0,
                braking: false,
                hp: AI_CAR_HP,
                wrecked: false,
                police: false,
                officers: 2,
                halted: false,
            });
        }
        None
    }

    pub(crate) fn update_traffic(&mut self, dt: f32) {
        // Things NPC cars must not drive into: (position, is another NPC car index).
        let mut obstacles: Vec<(V2, Option<usize>)> = Vec::new();
        let player_car = car_circles(self.car.pos, self.car.yaw);
        for (k, c) in self.ai.iter().enumerate() {
            for p in car_circles(c.pos(), c.yaw) {
                obstacles.push((p, if c.wrecked { None } else { Some(k) }));
            }
        }
        for p in car_circles(self.car.pos, self.car.yaw) {
            obstacles.push((p, None));
        }
        for (pos, yaw) in self.standing_cars() {
            for p in car_circles(pos, yaw) {
                obstacles.push((p, None));
            }
        }
        if !self.in_car {
            obstacles.push((self.me.pos, None));
        }
        for p in &self.peds {
            obstacles.push((p.pos, None));
        }

        let alarm = self.police.wanted > 0.0;
        for i in 0..self.ai.len() {
            if self.ai[i].wrecked {
                if self.rng.chance(dt * 8.0) {
                    let p = self.ai[i].pos();
                    self.smoke(self.world.above(p, 1.3), true);
                }
                continue;
            }
            let pos = self.ai[i].pos();
            let fwd = V2::from_yaw(self.ai[i].yaw);
            let chasing = alarm && self.ai[i].police;
            let red = if chasing {
                None
            } else {
                self.ai[i].red_light(&self.world, self.t)
            };
            let right = fwd.right();
            let ghost = self.ai[i].ghost > 0.0;
            let blocked = obstacles.iter().any(|&(o, k)| {
                if k == Some(i) || (ghost && k.is_some()) {
                    return false;
                }
                let rel = o - pos;
                let ahead = rel.dot(fwd);
                ahead > 1.0 && ahead < 7.5 && rel.dot(right).abs() < 1.7
            }) || {
                // The player's car may stand at any angle, half in the lane:
                // never move any part of this car into it.
                let next = pos + fwd * 0.6;
                car_circles(next, self.ai[i].yaw)
                    .iter()
                    .any(|c| player_car.iter().any(|p| (*c - *p).len() < CAR_RADIUS * 2.0 + 0.2))
            };
            let car = &mut self.ai[i];
            // Slow down for corners and brake smoothly towards a red light.
            let corner = car.next != car.dir || (car.prev != car.dir && car.f < 0.5);
            let mut target = match (chasing, corner) {
                (true, true) => 8.0,
                (true, false) => 17.0,
                (false, true) => car.cruise.min(5.5),
                (false, false) => car.cruise,
            };
            if let Some(d) = red {
                target = target.min((2.0 * 4.0 * d).sqrt());
            }
            if blocked || car.halted {
                target = 0.0;
            }
            let rate = if target < car.speed { 12.0 } else { 3.5 };
            car.speed = approach(car.speed, target, rate * dt);
            car.braking = blocked && car.speed > 0.1 || target < car.cruise * 0.5;
            if blocked && car.speed < 0.2 {
                car.stuck += dt;
                if car.stuck > 5.0 {
                    car.ghost = 2.5;
                    car.stuck = 0.0;
                }
            } else {
                car.stuck = 0.0;
            }
            car.ghost -= dt;
            car.f += car.speed * dt / TILE;
            while self.ai[i].f >= 1.0 {
                let car = &mut self.ai[i];
                car.f -= 1.0;
                let (dx, dz) = DIRS[car.dir];
                car.tx += dx;
                car.tz += dz;
                (car.prev, car.dir) = (car.dir, car.next);
                // Decide one tile ahead, so the car can steer into the turn.
                let d = car.dir;
                let (x, z) = (car.tx + DIRS[d].0, car.tz + DIRS[d].1);
                let next = if chasing {
                    self.chase_dir(x, z, d)
                } else {
                    choose_dir(&self.world, &mut self.rng, x, z, d)
                };
                // Dead ends should not happen on a full grid: turn around.
                self.ai[i].next = next.unwrap_or((d + 2) % 4);
            }
            let car = &mut self.ai[i];
            car.yaw = car.heading();

            // Run over by an NPC car? People jump aside... mostly.
            let pos = car.pos();
            let speed = car.speed;
            if speed > 4.0 {
                for j in 0..self.peds.len() {
                    if self.peds[j].down <= 0.0 && (self.peds[j].pos - pos).len() < 1.0 {
                        self.knock_down_ped(j, fwd);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car_at(world: &World, rng: &mut Rng) -> AiCar {
        let (tx, tz, dir) = random_lane(world, rng);
        AiCar {
            tx,
            tz,
            dir,
            prev: dir,
            next: dir,
            f: 0.0,
            speed: 8.0,
            cruise: 8.0,
            color: CAR_COLORS[0],
            roof_snow: false,
            yaw: dir_yaw(dir),
            stuck: 0.0,
            ghost: 0.0,
            braking: false,
            hp: AI_CAR_HP,
            wrecked: false,
            police: false,
            officers: 2,
            halted: false,
        }
    }

    #[test]
    fn turns_are_smooth_curves() {
        let world = World::generate(21, 64);
        let c = car_at(&world, &mut Rng::new(5));
        for next in [(c.dir + 1) % 4, (c.dir + 3) % 4] {
            let mut last: Option<(V2, f32)> = None;
            for k in 0..200 {
                let mut a = AiCar {
                    ..car_at(&world, &mut Rng::new(5))
                };
                (a.next, a.f) = (next, k as f32 / 100.0);
                if a.f >= 1.0 {
                    a.f -= 1.0;
                    a.tx += DIRS[a.dir].0;
                    a.tz += DIRS[a.dir].1;
                    (a.prev, a.dir) = (a.dir, next);
                }
                let (p, yaw) = (a.pos(), a.heading());
                if let Some((q, y)) = last {
                    assert!((p - q).len() < 0.1, "jumped {} at {k}", (p - q).len());
                    assert!(wrap_angle(yaw - y).abs() < 0.1, "snapped at {k}");
                }
                last = Some((p, yaw));
            }
        }
    }

    #[test]
    fn cars_stop_at_red_and_go_at_green() {
        let world = World::generate(77, DEFAULT_SIZE);
        let s = *world.signals.first().expect("the city has traffic lights");
        // East-bound, 4 tiles before the crossing.
        let mut c = car_at(&world, &mut Rng::new(5));
        (c.tx, c.tz, c.dir, c.prev, c.next) = (s.x - 5, s.z + 1, 0, 0, 0);
        let when = |p: Phase| {
            (0..240)
                .map(|k| k as f32 * 0.1)
                .find(|&t| s.phase(true, t) == p)
                .unwrap()
        };
        assert_eq!(c.red_light(&world, when(Phase::Green)), None);
        let d = c.red_light(&world, when(Phase::Red)).expect("has to stop");
        // The nose stays before the zebra tile (s.x - 1).
        let nose = c.pos().x + d + CAR_HALF_LEN;
        assert!(nose < (s.x - 1) as f32 * TILE && nose > (s.x - 2) as f32 * TILE);
        // Only one direction is ever allowed through.
        for k in 0..240 {
            let t = k as f32 * 0.1;
            assert!(s.phase(true, t) == Phase::Red || s.phase(false, t) == Phase::Red);
        }
    }

    #[test]
    fn cars_stay_in_lane_forever() {
        let world = World::generate(21, DEFAULT_SIZE);
        let mut rng = Rng::new(5);
        for _ in 0..20 {
            let (mut x, mut z, mut d) = random_lane(&world, &mut rng);
            assert!(world.lane_ok(x, z, d));
            for _ in 0..2000 {
                let (dx, dz) = DIRS[d];
                x += dx;
                z += dz;
                assert!(world.lane_ok(x, z, d), "left the lane at {x},{z} dir {d}");
                d = choose_dir(&world, &mut rng, x, z, d).expect("always a way forward");
            }
        }
    }
}
