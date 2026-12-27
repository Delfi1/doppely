//! Stage 8: how a character nobody plays moves, so that it does not look like a machine.
//!
//! [`Manner`] turns any wish into one a body can follow: turns speed up and slow down, walking
//! gathers and loses speed. [`Steer`] cuts a route of cells into a direction and a point ahead.
//! [`Habits`] are simple rules of a person on the way: where they look, when they run or stop.
//! Scripted clients live by them (their matches teach the network), and so does the
//! doppelganger of the server whenever the network is not to be trusted.

use bevy::prelude::*;

use crate::character::{self, Intent, RUN_SPEED, WALK_SPEED};
use crate::map::Cell;
use crate::nature::Temper;

/// Fastest turn and how fast it is reached, radians a second.
pub const TURN_SPEED: f32 = 4.5;
pub const TURN_ACCEL: f32 = 22.0;
/// Metres a second squared.
pub const WALK_ACCEL: f32 = 14.0;
/// Turns are planned to end with a part of the acceleration, so they do not overshoot.
const EASE: f32 = 0.6;
/// The point somebody walking looks at is this far along the way.
pub const AHEAD: f32 = 2.0;
/// Corners are cut by this much, well within what a body and the walls leave.
const CUT: f32 = 0.6;
/// Cosine of the turn from which one slows down.
const STRAIGHT: f32 = 0.85;
/// The end of a route counts as reached this near.
const THERE: f32 = 0.08;

/// Yaw and pitch at a point from the eyes of a body at `at`.
pub fn aim(at: Vec3, target: Vec3) -> Vec2 {
    let way = target - character::eye(at);
    Vec2::new(
        f32::atan2(-way.x, -way.z),
        f32::atan2(way.y, way.with_y(0.0).length()),
    )
}

/// `[-π, π)`.
pub fn wrap(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// Walks with this velocity in the world while looking at `look`.
pub fn moving(velocity: Vec3, look: Vec2) -> Intent {
    let speed = velocity.with_y(0.0).length();
    // A hair above walking is rounding, not running.
    let run = speed > WALK_SPEED * 1.001;
    let way = Quat::from_rotation_y(-look.x) * velocity;
    let walk = Vec2::new(way.x, -way.z) / if run { RUN_SPEED } else { WALK_SPEED };
    Intent::new(walk, look.x, look.y, run)
}

/// The state of a body that moves by [`Manner::ease`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Manner {
    look: Vec2,
    turning: Vec2,
    velocity: Vec3,
}

impl Manner {
    /// Of a body that stands and looks there.
    pub fn new(yaw: f32, pitch: f32) -> Self {
        Self {
            look: Vec2::new(yaw, pitch),
            ..default()
        }
    }

    pub fn look(&self) -> Vec2 {
        self.look
    }

    /// The next tick of somebody who wants `wish`. Keys go through as they are.
    pub fn ease(&mut self, wish: &Intent, dt: f32) -> Intent {
        let miss = Vec2::new(wrap(wish.yaw - self.look.x), wish.pitch - self.look.y);
        for i in 0..2 {
            let (miss, speed) = (miss[i], &mut self.turning[i]);
            let most = (2.0 * EASE * TURN_ACCEL * miss.abs())
                .sqrt()
                .min(miss.abs() / dt)
                .min(TURN_SPEED);
            let change = TURN_ACCEL * dt;
            *speed += (most.copysign(miss) - *speed).clamp(-change, change);
            self.look[i] += *speed * dt;
        }
        self.look.x = wrap(self.look.x);
        self.look.y = (self.look.y).clamp(-character::PITCH_LIMIT, character::PITCH_LIMIT);
        let change = wish.velocity() - self.velocity;
        self.velocity += change.clamp_length_max(WALK_ACCEL * dt);
        moving(self.velocity, self.look).with_acts(wish.acts)
    }
}

/// Where a route leads from here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steer {
    /// Direction to walk in, level, of length 1.
    pub way: Vec3,
    /// The place [`AHEAD`] metres further, or the end.
    pub ahead: Vec3,
    /// Metres to the end.
    pub left: f32,
    /// The way turns before `ahead`: nobody runs around a corner.
    pub bends: bool,
}

impl Steer {
    /// Drops the cells that are behind; the next one is the last of `route`. `None` — there.
    pub fn along(route: &mut Vec<Cell>, at: Vec3) -> Option<Self> {
        let at = at.with_y(0.0);
        let far = |cell: &Cell| cell.world_center().distance(at);
        while route.len() > 1 && (far(&route[route.len() - 1]) < CUT || passed(route, at)) {
            route.pop();
        }
        if route.len() == 1 && far(&route[0]) < THERE {
            route.pop();
        }
        let near = point(route, at, CUT)?;
        let left = far(route.last()?) + (route.len() - 1) as f32;
        let ahead = point(route, at, AHEAD)?;
        let way = (near - at).normalize_or_zero();
        let then = (ahead - near).normalize_or_zero();
        Some(Self {
            way,
            ahead,
            left,
            bends: then != Vec3::ZERO && way.dot(then) < STRAIGHT,
        })
    }

    /// Velocity of somebody who wants to go at `speed` and to stop at the end.
    pub fn velocity(&self, speed: f32) -> Vec3 {
        let speed = if self.bends {
            speed.min(WALK_SPEED)
        } else {
            speed
        };
        let brake = (2.0 * EASE * WALK_ACCEL * self.left).sqrt();
        // The last steps are as long as what is left.
        self.way * speed.min(brake).min(self.left * 10.0)
    }
}

/// Already on the way from the next cell to the one after it. Being nearer to that one is not
/// enough: it may be behind the wall the route goes around.
fn passed(route: &[Cell], at: Vec3) -> bool {
    let [.., after, next] = route else {
        return false;
    };
    let (after, next) = (after.world_center(), next.world_center());
    let (along, by) = ((after - next).normalize_or_zero(), at - next);
    let on = by.dot(along);
    on > 0.0 && (by - along * on).length() < 0.4
}

/// The point `far` metres along the route.
fn point(route: &[Cell], from: Vec3, far: f32) -> Option<Vec3> {
    let (mut from, mut far) = (from, far);
    for cell in route.iter().rev() {
        let next = cell.world_center();
        let step = from.distance(next);
        if step >= far {
            return Some(from.lerp(next, far / step));
        }
        far -= step;
        from = next;
    }
    route.first().map(|cell| cell.world_center())
}

/// Small random numbers without a dependency (SplitMix64); not for anything secret.
#[derive(Clone, Copy, Debug, Default)]
pub struct Chance(u64);

impl Chance {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Any number.
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Evenly between the two.
    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * (self.draw() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn pick(&mut self, count: usize) -> usize {
        (self.draw() % count.max(1) as u64) as usize
    }
}

/// Others nearer than this are looked at.
const NOTICED: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default)]
enum Glance {
    /// The way ahead.
    #[default]
    Way,
    /// Aside of it by this much.
    Aside(Vec2),
    /// At whoever is nearest to this place.
    Person(Vec3),
}

/// What somebody on the way does besides walking.
#[derive(Clone, Copy, Debug)]
pub struct Habits {
    chance: Chance,
    /// Runs when at least this far from the end, metres.
    hurry: f32,
    /// Stops this many times as often as others.
    restless: f32,
    running: bool,
    /// Had a way to go when last asked.
    walking: bool,
    glance: Glance,
    /// Seconds until the look changes, and until the next stop.
    look_for: f32,
    walk_for: f32,
    /// Seconds still to stand.
    rest: f32,
}

impl Habits {
    pub fn new(seed: u64) -> Self {
        let mut chance = Chance::new(seed);
        Self {
            hurry: chance.between(7.0, 22.0),
            restless: 1.0,
            look_for: chance.between(1.0, 4.0),
            walk_for: chance.between(10.0, 30.0),
            chance,
            running: false,
            walking: false,
            glance: Glance::Way,
            rest: 0.0,
        }
    }

    /// Of somebody with this temper.
    pub fn of(temper: &Temper, seed: u64) -> Self {
        let mut habits = Self::new(seed);
        habits.hurry = temper.hurry * habits.chance.between(0.8, 1.2);
        habits.restless = temper.restless;
        habits.walk_for /= temper.restless;
        habits
    }

    /// Runs at this distance from the end of the way.
    pub fn runs(&self, left: f32) -> bool {
        left > self.hurry
    }

    /// Looks at somebody now, not at the way.
    pub fn attends(&self) -> bool {
        matches!(self.glance, Glance::Person(_))
    }

    /// Wish of somebody at `at` on the way `steer`, or standing without one, who sees `others`
    /// (their eyes). `look` is where they look now.
    pub fn wish(
        &mut self,
        at: Vec3,
        look: Vec2,
        steer: Option<Steer>,
        others: &[Vec3],
        may_run: bool,
        dt: f32,
    ) -> Intent {
        if self.walking != steer.is_some() {
            // Aside of the way is another thing than aside of nothing.
            self.walking = !self.walking;
            self.glance = Glance::Way;
            self.look_for = self.chance.between(0.4, 2.0);
        }
        self.look_for -= dt;
        if self.look_for <= 0.0 {
            self.change(at, steer.is_some(), others);
        }
        let ahead = match steer {
            Some(steer) => {
                let way = aim(at, steer.ahead.with_y(character::EYE_HEIGHT));
                // The floor a few metres ahead, not the horizon.
                Vec2::new(way.x, -0.06)
            }
            None => look.with_y(-0.03),
        };
        let wanted = match self.glance {
            Glance::Way => ahead,
            // Standing, `ahead` is the look itself: turning aside of it would never end.
            Glance::Aside(by) if steer.is_some() => ahead + by,
            Glance::Aside(to) => to,
            Glance::Person(last) => {
                let nearest = (others.iter())
                    .min_by(|a, b| a.distance(last).total_cmp(&b.distance(last)))
                    .filter(|now| now.distance(last) < 2.0);
                match nearest {
                    Some(&now) => {
                        self.glance = Glance::Person(now);
                        aim(at, now)
                    }
                    None => {
                        self.look_for = 0.0;
                        ahead
                    }
                }
            }
        };
        let Some(steer) = steer else {
            return moving(Vec3::ZERO, wanted);
        };
        self.rest -= dt;
        if self.rest > 0.0 {
            return moving(Vec3::ZERO, wanted);
        }
        self.walk_for -= dt;
        // Nobody stops in front of the goal.
        if self.walk_for <= 0.0 && steer.left > 4.0 {
            self.walk_for = self.chance.between(12.0, 40.0) / self.restless;
            self.rest = self.chance.between(0.4, 1.8);
        }
        self.running = may_run && steer.left > if self.running { 3.0 } else { self.hurry };
        let speed = if self.running { RUN_SPEED } else { WALK_SPEED };
        moving(steer.velocity(speed), wanted)
    }

    fn change(&mut self, at: Vec3, walks: bool, others: &[Vec3]) {
        let near: Vec<Vec3> = (others.iter().copied())
            .filter(|other| (0.5..NOTICED).contains(&other.distance(at)))
            .collect();
        let away = !matches!(self.glance, Glance::Way);
        if walks && away {
            // Back to the way after every glance.
            self.glance = Glance::Way;
            self.look_for = self.chance.between(1.5, 5.0);
        } else if !near.is_empty() && self.chance.pick(3) > 0 {
            self.glance = Glance::Person(near[self.chance.pick(near.len())]);
            self.look_for = self.chance.between(0.6, if walks { 1.4 } else { 3.0 });
        } else if walks {
            let by = self.chance.between(0.25, 0.7);
            let by = if self.chance.pick(2) == 0 { by } else { -by };
            self.glance = Glance::Aside(Vec2::new(by, self.chance.between(-0.15, 0.1)));
            self.look_for = self.chance.between(0.4, 1.0);
        } else {
            let to = Vec2::new(
                self.chance.between(-3.1, 3.1),
                self.chance.between(-0.25, 0.1),
            );
            self.glance = Glance::Aside(to);
            self.look_for = self.chance.between(1.0, 3.5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// Whatever is wished, the turn has a limit, a limited change and no swinging at the end.
    #[test]
    fn turns_are_smooth_and_arrive() {
        for (yaw, pitch) in [(0.05, 0.0), (1.0, -0.4), (-3.0, 0.8), (3.1, 1.2)] {
            let mut manner = Manner::new(0.0, 0.0);
            let wish = Intent::new(Vec2::ZERO, yaw, pitch, false);
            let (mut before, mut speed) = (Vec2::ZERO, Vec2::ZERO);
            let mut farthest = 0.0f32;
            for _ in 0..90 {
                let next = manner.ease(&wish, DT);
                let look = Vec2::new(next.yaw, next.pitch);
                let now = Vec2::new(wrap(look.x - before.x), look.y - before.y) / DT;
                assert!(now.abs().max_element() < TURN_SPEED * 1.01);
                assert!((now - speed).abs().max_element() < TURN_ACCEL * DT * 1.05);
                farthest = farthest.max(wrap(look.x) * yaw.signum());
                (before, speed) = (look, now);
            }
            assert!((before - Vec2::new(yaw, pitch)).length() < 0.01, "{before}");
            assert!(farthest < yaw.abs() + 0.05, "{farthest} of {yaw}");
        }
    }

    #[test]
    fn turns_go_the_short_way_and_keys_go_through() {
        let mut manner = Manner::new(3.0, 0.0);
        let keys = crate::work::Acts::INTERACT;
        let wish = Intent::new(Vec2::ZERO, -3.0, 0.0, false).with_acts(keys);
        let mut passed_zero = false;
        for _ in 0..60 {
            let next = manner.ease(&wish, DT);
            passed_zero |= next.yaw.abs() < 1.0;
            assert_eq!(next.acts, keys);
        }
        assert!(!passed_zero && wrap(manner.look().x + 3.0).abs() < 0.01);
    }

    #[test]
    fn walking_gathers_speed_and_keeps_its_direction_while_the_head_turns() {
        let mut manner = Manner::new(0.0, 0.0);
        let mut last = Vec3::ZERO;
        for tick in 0..120 {
            let look = Vec2::new((tick as f32 * 0.1).sin(), 0.0);
            let next = manner.ease(&moving(Vec3::X * RUN_SPEED, look), DT);
            let velocity = next.velocity();
            assert!((velocity - last).length() < WALK_ACCEL * DT * 1.05);
            assert!(velocity.z.abs() < 0.01, "{velocity}");
            last = velocity;
        }
        assert!((last.x - RUN_SPEED).abs() < 0.01 && !last.is_nan());
    }

    /// Around a corner to the last cell, never far from the cells, and it stops there.
    #[test]
    fn a_route_is_walked_to_its_end() {
        let mut cells: Vec<Cell> = (0..8).map(|i| Cell::new(10 + i, 20).unwrap()).collect();
        cells.extend((1..8).map(|i| Cell::new(17, 20 + i).unwrap()));
        let end = cells.last().unwrap().world_center();
        for seed in 0..20 {
            let mut route: Vec<Cell> = cells.iter().rev().copied().collect();
            let mut at = cells[0].world_center() + Vec3::Y * character::CENTER_HEIGHT;
            let mut manner = Manner::new(1.0, 0.0);
            let mut habits = Habits::new(seed);
            let mut arrived = None;
            for tick in 0..1200 {
                let steer = Steer::along(&mut route, at);
                if steer.is_none() {
                    arrived.get_or_insert(tick);
                }
                let wish = habits.wish(at, manner.look(), steer, &[], true, DT);
                at += manner.ease(&wish, DT).velocity() * DT;
                let off = (cells.iter())
                    .map(|c| c.world_center().distance(at.with_y(0.0)))
                    .fold(f32::INFINITY, f32::min);
                assert!(off < 0.75, "seed {seed}: {off} m off the way");
            }
            assert!(arrived.is_some(), "seed {seed}: still {route:?} from {at}");
            assert!(at.with_y(0.0).distance(end) < 0.2, "seed {seed}: {at}");
        }
    }

    /// Around the end of a thin wall and back along its other side.
    #[test]
    fn a_wall_is_walked_around() {
        let cell = |x, y| Cell::new(x, y).unwrap();
        let cells = [(10, 20), (11, 20), (12, 20), (12, 21), (11, 21), (10, 21)];
        let cells = cells.map(|(x, y)| cell(x, y));
        let centers = cells.map(|c| c.world_center());
        // Between the two rows, up to the cells it goes around by.
        let wall = (centers[0].z + centers[5].z) / 2.0;
        let end = (centers[1].x + centers[2].x) / 2.0;
        let mut worst = 0;
        for seed in 0..20 {
            let mut route: Vec<Cell> = cells.iter().rev().copied().collect();
            let mut at = centers[0] + Vec3::Y * character::CENTER_HEIGHT;
            let mut manner = Manner::new(1.0, 0.0);
            let mut habits = Habits::new(seed);
            let mut ticks = 0;
            while !route.is_empty() {
                let steer = Steer::along(&mut route, at);
                let wish = habits.wish(at, manner.look(), steer, &[], true, DT);
                let to = at + manner.ease(&wish, DT).velocity() * DT;
                // Like the walls of the game: along them, never through.
                let through = (to.x < end) && (to.z - wall).abs() < 0.4;
                at = if through { to.with_z(at.z) } else { to };
                ticks += 1;
                assert!(ticks < 900, "seed {seed}: still at {at}, {route:?}");
            }
            worst = worst.max(ticks);
        }
        assert!(worst > 60);
    }

    #[test]
    fn chances_repeat_and_stay_between() {
        let mut one = Chance::new(5);
        let mut two = Chance::new(5);
        for _ in 0..1000 {
            let value = one.between(-2.0, 3.0);
            assert_eq!(value, two.between(-2.0, 3.0));
            assert!((-2.0..=3.0).contains(&value));
        }
    }
}
