//! Stage 10: where a body hit by the serum lies down. The model has two falls, on its back and on
//! its face, of a known size; walls, cut corners and furniture are the boxes of the colliders.
//! Every window looks for itself: the place and the map are the same for all of them.

use crate::map::physics::{BoxKind, StaticBox, static_boxes};
use crate::map::world::WorldDescription;

use bevy::prelude::*;

/// Seconds of both clips.
pub const FALL: f32 = 1.2;
/// The body turns while it staggers and moves aside until it lies, seconds from and to.
const TURNING: (f32, f32) = (0.0, 0.55);
const SLIDING: (f32, f32) = (0.1, 0.95);
/// How far aside it may go, metres; not far enough to look like a walk.
const ASIDE: [f32; 6] = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
/// A point of the body inside an obstacle is worse than any turn and any way aside.
const BLOCKED: f32 = 10.0;
/// Nothing lower than this over the floor is in the way of a body that falls.
const TALL: f32 = 1.5;
/// Between the points looked at, and how much bigger the obstacles are taken: a thin wall cannot
/// slip through between two of them.
const STEP: f32 = 0.15;
const GAP: f32 = 0.08;

/// How somebody falls.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fall {
    /// On the face, not on the back.
    pub front: bool,
    /// To the left of where the body looked.
    turn: f32,
    /// In the world.
    aside: Vec3,
}

impl Fall {
    /// What the body lies on, seen from its feet with the face to +Z: the smallest and the greatest
    /// x and z of the last frame, measured on the clips.
    fn size(front: bool) -> (Vec2, Vec2) {
        if front {
            (Vec2::new(-0.77, -0.41), Vec2::new(0.45, 1.45))
        } else {
            (Vec2::new(-0.62, -1.68), Vec2::new(0.78, 0.13))
        }
    }

    /// The least change that leaves the whole body free, or as much of it as possible.
    pub fn choose(world: &WorldDescription, at: Vec3, yaw: f32) -> Self {
        let near = Obstacles::near(world, at);
        let mut best = (f32::MAX, Self::default());
        for turn in (-7..=8).map(|n| n as f32 * std::f32::consts::PI / 8.0) {
            for front in [false, true] {
                for (far, way) in ASIDE
                    .into_iter()
                    .flat_map(|far| (0..8).map(move |n| (far, n)))
                {
                    // At equal cost on the back.
                    let cost = turn.abs() + 1.5 * far + if front { 0.05 } else { 0.0 };
                    let way = Quat::from_rotation_y(way as f32 * std::f32::consts::FRAC_PI_4);
                    let aside = way * Vec3::X * far;
                    let fall = Self { front, turn, aside };
                    if cost >= best.0 || !near.free(at, aside) {
                        continue;
                    }
                    let in_the_way = fall.points(at, yaw).filter(|&p| near.hit(p));
                    let room = ((best.0 - cost) / BLOCKED).ceil().min(1e6) as usize;
                    let cost = cost + BLOCKED * in_the_way.take(room).count() as f32;
                    if cost < best.0 {
                        best = (cost, fall);
                    }
                }
            }
        }
        // A rare cramped corner: the ordinary coarse search missed a collision-free pose.
        // Try a finer lattice only in that case, with a small additional stagger if unavoidable.
        if best.0 >= BLOCKED {
            let mut candidates = Vec::new();
            for turn in (-15..=16).map(|n| n as f32 * std::f32::consts::PI / 16.0) {
                for front in [false, true] {
                    for radius in 0..=13 {
                        let far = radius as f32 * 0.1;
                        for n in 0..16 {
                            let aside =
                                Quat::from_rotation_y(n as f32 * std::f32::consts::TAU / 16.0)
                                    * Vec3::X
                                    * far;
                            let cost = turn.abs() + 1.5 * far + if front { 0.05 } else { 0.0 };
                            candidates.push((cost, Self { front, turn, aside }));
                        }
                    }
                }
            }
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, fall) in candidates {
                if near.free(at, fall.aside) && fall.points(at, yaw).all(|p| !near.hit(p)) {
                    return fall;
                }
            }
        }
        best.1
    }

    /// Whether the whole body lies free there.
    pub fn fits(self, world: &WorldDescription, at: Vec3, yaw: f32) -> bool {
        let near = Obstacles::near(world, at);
        near.free(at, self.aside) && self.points(at, yaw).all(|p| !near.hit(p))
    }

    /// All over the floor the body will lie on.
    fn points(self, at: Vec3, yaw: f32) -> impl Iterator<Item = Vec3> {
        let (min, max) = Self::size(self.front);
        // The model looks along +Z, a body along -Z.
        let turn = Quat::from_rotation_y(yaw + self.turn + std::f32::consts::PI);
        let count = ((max - min) / STEP).ceil();
        let place = move |i: u32, count: f32, min: f32, max: f32| min.lerp(max, i as f32 / count);
        (0..=count.x as u32).flat_map(move |x| {
            (0..=count.y as u32).map(move |z| {
                let local = Vec3::new(
                    place(x, count.x, min.x, max.x),
                    0.0,
                    place(z, count.y, min.y, max.y),
                );
                at + self.aside + turn * local
            })
        })
    }

    /// How much it has turned and moved after `age` seconds.
    pub fn at(self, age: f32) -> (f32, Vec3) {
        let part = |(from, to): (f32, f32)| {
            let part = ((age - from) / (to - from)).clamp(0.0, 1.0);
            part * part * (3.0 - 2.0 * part)
        };
        (self.turn * part(TURNING), self.aside * part(SLIDING))
    }

    /// For the stand-in without clips: where its head goes, from its back.
    pub fn way(self) -> f32 {
        self.turn
            + if self.front {
                std::f32::consts::PI
            } else {
                0.0
            }
    }
}

struct Obstacles(Vec<StaticBox>);

impl Obstacles {
    fn near(world: &WorldDescription, at: Vec3) -> Self {
        let mut boxes = static_boxes(world);
        boxes.retain(|b| {
            let (min, max) = (b.world_min(), b.world_max());
            let level = matches!(b.kind, BoxKind::Floor | BoxKind::Ceiling);
            let away = at.clamp(min, max).with_y(at.y).distance(at);
            !level && min.y < TALL && away < 3.5
        });
        Self(boxes)
    }

    fn hit(&self, p: Vec3) -> bool {
        self.0.iter().any(|b| {
            let (min, max) = (b.world_min() - GAP, b.world_max() + GAP);
            if p.x < min.x || p.x > max.x || p.z < min.z || p.z > max.z {
                return false;
            }
            let Some([x, z]) = b.corner else {
                return true;
            };
            // Behind the slanted wall: the parts of the way from the outer corner add up to one.
            let way = (p - b.center()) / b.size() * Vec3::new(x as f32, 0.0, z as f32);
            way.x + way.z < GAP
        })
    }

    /// Nothing stands between two places for the feet.
    fn free(&self, at: Vec3, aside: Vec3) -> bool {
        let steps = (aside.length() / STEP).ceil() as u32;
        (1..=steps).all(|i| !self.hit(at + aside * i as f32 / steps as f32))
    }
}
