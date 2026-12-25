//! Crime and the police. Trouble raises the wanted level (0..3 stars); patrol
//! cars with sirens hunt the player, officers get out and try to make an
//! arrest. Keep out of their sight long enough and they give up.

use crate::combat::*;
use crate::game::Game;
use crate::math::*;
use crate::peds::*;
use crate::scene::PersonLook;
use crate::traffic::AiCar;
use crate::world::TILE;

pub const MAX_WANTED: f32 = 3.0;
/// The police see the player up to this far, metres.
const SIGHT: f32 = 55.0;
/// Seconds out of sight before the wanted level starts to fall.
const PATIENCE: f32 = 6.0;
/// Seconds an officer has to be next to the player for an arrest.
const ARREST: f32 = 2.5;

pub const OFFICER_LOOK: PersonLook = PersonLook {
    coat: v3(0.07, 0.12, 0.34),
    hat: v3(0.05, 0.07, 0.20),
};

#[derive(Default)]
pub struct Police {
    /// 0 = nobody cares; the number of stars is this rounded up.
    pub wanted: f32,
    /// Seconds since the police last saw the player.
    pub unseen: f32,
    arrest: f32,
    next_car: f32,
}

impl Police {
    pub fn stars(&self) -> usize {
        self.wanted.ceil() as usize
    }
}

impl Game {
    /// The player did something the police care about.
    pub(crate) fn crime(&mut self, amount: f32) {
        if self.police.wanted <= 0.0 {
            self.police.next_car = 2.0;
            self.say("Someone called the police!");
        }
        self.police.wanted = (self.police.wanted + amount).min(MAX_WANTED);
        self.police.unseen = 0.0;
    }

    /// Lane direction for a police car at a crossing: towards the player.
    pub(crate) fn chase_dir(&self, x: i32, z: i32, dir: usize) -> Option<usize> {
        let goal = self.player_pos();
        [dir, (dir + 1) % 4, (dir + 3) % 4]
            .into_iter()
            .filter(|&d| {
                let (dx, dz) = crate::world::DIRS[d];
                self.world.lane_ok(x, z, d) && self.world.lane_ok(x + dx, z + dz, d)
            })
            .min_by(|&a, &b| {
                let dist = |d: usize| {
                    let (dx, dz) = crate::world::DIRS[d];
                    let p = v2((x + dx * 3) as f32 + 0.5, (z + dz * 3) as f32 + 0.5) * TILE;
                    (p - goal).len()
                };
                dist(a).total_cmp(&dist(b))
            })
    }

    pub(crate) fn update_police(&mut self, dt: f32) {
        if self.police.wanted <= 0.0 {
            return;
        }
        let me = self.player_pos();
        let near = |p: V2| (p - me).len() < SIGHT;
        let seen = self
            .ai
            .iter()
            .filter(|c| c.police && !c.wrecked)
            .map(AiCar::pos)
            .chain(self.peds.iter().filter(|p| p.officer && p.down <= 0.0).map(|p| p.pos))
            .any(|p| near(p) && line_clear(&self.world, self.world.above(p, 1.5), self.world.above(me, 1.5)));
        self.police.unseen = if seen { 0.0 } else { self.police.unseen + dt };
        if self.police.unseen > PATIENCE {
            self.police.wanted -= dt * 0.18;
            if self.police.wanted <= 0.0 {
                self.stand_down();
                self.say("The police lost your trail.");
                return;
            }
        }

        // One patrol car; a second one only at three stars.
        let wanted_cars = if self.police.stars() >= 3 { 2 } else { 1 };
        self.police.next_car -= dt;
        let patrols = self.ai.iter().filter(|c| c.police && !c.wrecked).count();
        if self.police.next_car <= 0.0 && patrols < wanted_cars {
            self.police.next_car = 9.0;
            if let Some(mut c) = self.spawn_ai_car(me, 45.0, 110.0) {
                c.police = true;
                c.roof_snow = false;
                self.ai.push(c);
            }
        }

        // Officers get out when the player is close and slow.
        let slow = !self.in_car || self.car.speed.abs() < 3.0;
        for i in 0..self.ai.len() {
            let c = &mut self.ai[i];
            if !c.police || c.wrecked {
                continue;
            }
            let d = (c.pos() - me).len();
            if c.halted && d > 40.0 {
                (c.halted, c.officers) = (false, 2); // back in the car and after them
            } else if slow && d < 17.0 && c.officers > 0 {
                c.halted = true;
            }
            if c.halted && c.officers > 0 && c.speed < 0.5 {
                c.officers -= 1;
                let side = if c.officers == 0 { 1.9 } else { -1.9 };
                let (pos, yaw) = (c.pos(), c.yaw);
                self.deploy_officer(pos + V2::from_yaw(yaw).right() * side);
            }
        }

        let reach = if self.in_car { 3.4 } else { 1.7 };
        let caught = self.me.ko <= 0.0
            && (!self.in_car || self.car.speed.abs() < 1.0)
            && self
                .peds
                .iter()
                .any(|p| p.officer && p.down <= 0.0 && (p.pos - me).len() < reach);
        self.police.arrest = if caught { self.police.arrest + dt } else { 0.0 };
        if self.police.arrest > ARREST {
            if self.in_car {
                self.exit_car(true);
                self.car.speed = 0.0;
            }
            self.me.ko = 3.0;
            self.me.weapon = 0;
            self.stand_down();
            self.say("BUSTED! The police let you go with a warning.");
        }
    }

    fn deploy_officer(&mut self, pos: V2) {
        // Snowballs first; pistols only against the worst.
        let armed = self.police.stars() >= 3;
        let officer = Ped {
            officer: true,
            look: OFFICER_LOOK,
            weapon: Some(if armed { Weapon::Pistol } else { Weapon::Snowball }),
            mode: PedMode::Fight { target: Target::Player },
            mode_t: f32::INFINITY,
            cooldown: 2.5,
            ..Ped::at(pos)
        };
        // Take the place of someone far away, so the crowd stays the same size.
        let me = self.player_pos();
        let spare = (0..self.peds.len()).find(|&i| !self.peds[i].officer && (self.peds[i].pos - me).len() > 45.0);
        match spare {
            Some(i) => self.replace_ped(i, officer),
            None => self.peds.push(officer),
        }
    }

    /// The hunt is over: patrols go back to normal traffic.
    fn stand_down(&mut self) {
        self.police = Police::default();
        for c in self.ai.iter_mut().filter(|c| c.police) {
            c.halted = false;
            c.officers = 2;
        }
        for p in self.peds.iter_mut().filter(|p| p.officer) {
            p.stroll();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Action, Controls};
    use crate::world::{World, DEFAULT_SIZE};

    fn on_foot() -> Game {
        let mut g = Game::new(World::generate(77, DEFAULT_SIZE), 77);
        g.action(Action::EnterExit);
        assert!(!g.in_car);
        g
    }

    fn run(g: &mut Game, secs: f32, mut until: impl FnMut(&Game) -> bool) -> bool {
        for _ in 0..(secs * 30.0) as i32 {
            g.update(1.0 / 30.0, Controls::default());
            if until(g) {
                return true;
            }
        }
        false
    }

    #[test]
    fn police_come_and_arrest_a_player_who_stands_still() {
        let mut g = on_foot();
        g.crime(0.5);
        assert_eq!(g.police.stars(), 1);
        assert!(
            run(&mut g, 90.0, |g| g.ai.iter().any(|c| c.police)),
            "a patrol car appears"
        );
        assert!(run(&mut g, 120.0, |g| g.me.ko > 0.0), "arrested");
        assert_eq!(g.police.stars(), 0);
        assert!(g.peds.iter().all(|p| !p.officer || p.mode == PedMode::Walk));
    }

    #[test]
    fn a_shootout_with_the_police_is_survivable() {
        let mut worst = PLAYER_MAX_HP;
        let mut total = 0.0;
        for round in 0..10 {
            let mut g = on_foot();
            g.rng = Rng::new(round);
            g.peds.clear();
            g.ai.clear();
            g.crime(3.0);
            g.police.next_car = 1000.0;
            // Out in the open, four armed officers around the player.
            let at = g.me.pos;
            for k in 0..4 {
                let p = g.walk_spot_near(at + V2::from_yaw(k as f32 * 1.57) * 12.0);
                g.deploy_officer(p);
            }
            for _ in 0..300 {
                let far: Vec<V2> = g.peds.iter().map(|p| p.pos).collect();
                g.update(1.0 / 30.0, Controls::default());
                g.police.arrest = 0.0;
                for (p, q) in g.peds.iter_mut().zip(far) {
                    p.pos = q; // they keep their distance
                }
            }
            worst = worst.min(g.me.hp);
            total += g.me.hp;
        }
        println!("after 10 s: {:.1} hearts on average, {worst:.1} at worst", total / 10.0);
        assert!(total / 10.0 > PLAYER_MAX_HP * 0.5, "too deadly: {}", total / 10.0);
    }

    #[test]
    fn hiding_makes_the_police_give_up() {
        let mut g = on_foot();
        g.crime(0.4);
        // Nobody can reach the player: no patrols are allowed to appear.
        let gone = run(&mut g, 40.0, |g| g.police.wanted <= 0.0) || {
            g.ai.clear();
            g.peds.clear();
            g.police.next_car = 1000.0;
            run(&mut g, 40.0, |g| g.police.wanted <= 0.0)
        };
        assert!(gone);
    }

    #[test]
    fn wanted_level_is_capped() {
        let mut g = on_foot();
        for _ in 0..10 {
            g.crime(1.0);
        }
        assert_eq!(g.police.stars(), 3);
    }
}
