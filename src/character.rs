//! Stage 4: the employee's body and its movement, shared by the server and the client.
//!
//! The server runs [`step`] for every character; a client runs the very same code to predict
//! its own one. Walking is a kinematic capsule swept against the map statics of
//! [`crate::map::physics`] with Avian's move-and-slide. No jumping, crouching or falling: the
//! height of the body never changes.
//!
//! Sizes and speeds are temporary (proposal D18), not part of the design document.

use std::time::Duration;

use avian3d::prelude::*;
use bevy::ecs::query::QueryFilter;
use bevy::prelude::*;
use leafwing_input_manager::prelude::ActionState;
use serde::{Deserialize, Serialize};

use crate::day::Stance;
use crate::map::physics::GameLayer;
use crate::map::world::{SpawnPoint, world_point};
use crate::map::{Cell, CellKind, MapDescription};
use crate::work::{Acts, Hands};
use crate::{ACT_KEYS, PlayerAction};

pub const RADIUS: f32 = 0.35;
pub const HEIGHT: f32 = 1.8;
pub const EYE_HEIGHT: f32 = 1.6;
pub const WALK_SPEED: f32 = 4.0;
pub const RUN_SPEED: f32 = 6.0;
/// The look stops just short of straight up and down.
pub const PITCH_LIMIT: f32 = 89.0 * std::f32::consts::PI / 180.0;
/// Gap between the soles and the floor. Wider than twice the skin of move-and-slide, so the
/// floor is never a contact.
pub const FLOOR_GAP: f32 = 0.03;
/// Height of the capsule's centre above the floor: the `y` of a character's [`Position`].
pub const CENTER_HEIGHT: f32 = HEIGHT / 2.0 + FLOOR_GAP;

/// Ticks between two position lines of `--report` (server) and of the headless client.
pub const REPORT_TICKS: u32 = 6;

/// Marks a character's body. Deliberately carries no player number: next to the public lobby
/// list it would tell every client who has no body, i.e. who the observer is (D05).
#[derive(
    Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect,
)]
pub struct Character;

/// One tick of a player's intent, already checked: safe to simulate whatever was received.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Intent {
    /// x — right, y — forward; never longer than 1.
    pub walk: Vec2,
    /// Absolute look in radians, not a change since the last tick: a lost packet loses nothing.
    pub yaw: f32,
    pub pitch: f32,
    pub run: bool,
    pub acts: Acts,
}

impl Intent {
    pub fn new(walk: Vec2, yaw: f32, pitch: f32, run: bool) -> Self {
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        Self {
            walk: Vec2::new(finite(walk.x), finite(walk.y)).clamp_length_max(1.0),
            yaw: wrap_angle(finite(yaw)),
            pitch: finite(pitch).clamp(-PITCH_LIMIT, PITCH_LIMIT),
            run,
            acts: Acts::default(),
        }
    }

    pub fn with_acts(self, acts: Acts) -> Self {
        Self { acts, ..self }
    }

    pub fn read(input: &ActionState<PlayerAction>) -> Self {
        let look = input.axis_pair(&PlayerAction::Rotation);
        let acts = ACT_KEYS.iter().fold(Acts::default(), |acts, (key, act)| {
            acts.with(*act, input.pressed(key))
        });
        Self::new(
            input.axis_pair(&PlayerAction::Move),
            look.x,
            look.y,
            input.pressed(&PlayerAction::Shift),
        )
        .with_acts(acts)
    }

    pub fn write(&self, input: &mut ActionState<PlayerAction>) {
        input.set_axis_pair(&PlayerAction::Move, self.walk);
        input.set_axis_pair(&PlayerAction::Rotation, Vec2::new(self.yaw, self.pitch));
        let acts = ACT_KEYS.iter().map(|(key, act)| (key, self.acts.has(*act)));
        for (key, down) in acts.chain([(&PlayerAction::Shift, self.run)]) {
            if down {
                input.press(key);
            } else {
                input.release(key);
            }
        }
    }

    pub fn rotation(&self) -> Quat {
        look_rotation(self.yaw, self.pitch)
    }

    /// Wanted horizontal velocity in world space.
    pub fn velocity(&self) -> Vec3 {
        let speed = if self.run { RUN_SPEED } else { WALK_SPEED };
        Quat::from_rotation_y(self.yaw) * Vec3::new(self.walk.x, 0.0, -self.walk.y) * speed
    }
}

/// `[-π, π)`.
fn wrap_angle(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// Yaw 0 looks along -Z, positive yaw turns left, positive pitch looks up.
pub fn look_rotation(yaw: f32, pitch: f32) -> Quat {
    Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0)
}

/// Yaw and pitch of a [`look_rotation`].
pub fn look_angles(rotation: Quat) -> (f32, f32) {
    let (yaw, pitch, _) = rotation.to_euler(EulerRot::YXZ);
    (yaw, pitch)
}

/// The walking shape. Always upright: the look does not tilt the body.
pub fn capsule() -> Collider {
    Collider::capsule(RADIUS, HEIGHT - 2.0 * RADIUS)
}

/// Eye point of a body whose [`Position`] is `position`.
pub fn eye(position: Vec3) -> Vec3 {
    position + Vec3::Y * (EYE_HEIGHT - CENTER_HEIGHT)
}

/// Where the body is after `dt` at `velocity`, sliding along the map statics it meets. Only
/// the map blocks: characters walk through each other.
pub fn slide(
    world: &MoveAndSlide,
    shape: &Collider,
    from: Vec3,
    velocity: Vec3,
    dt: Duration,
) -> Vec3 {
    let to = world
        .move_and_slide(
            shape,
            from,
            Quat::IDENTITY,
            Vec3::new(velocity.x, 0.0, velocity.z),
            dt,
            &MoveAndSlideConfig::default(),
            &SpatialQueryFilter::from_mask([GameLayer::World, GameLayer::Furniture]),
            |_| MoveAndSlideHitResponse::Accept,
        )
        .position;
    Vec3::new(to.x, from.y, to.z)
}

/// Looking from `from` at the floor point `to` and walking there; for scripted players.
/// Slows down for the last tick so it stops on the point instead of circling it.
pub fn walk_to(from: Vec3, to: Vec3, run: bool, dt: f32) -> Intent {
    let way = Vec2::new(to.x - from.x, to.z - from.z);
    if way.length() < 1e-3 {
        return Intent::default();
    }
    let speed = if run { RUN_SPEED } else { WALK_SPEED };
    let walk = (way.length() / (speed * dt)).min(1.0);
    Intent::new(Vec2::new(0.0, walk), f32::atan2(-way.x, -way.y), 0.0, run)
}

/// What a body stands in. Known to the server only (D05: no hints about other players).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Component)]
pub enum Place {
    #[default]
    Outside,
    Corridor,
    Room(u8),
    /// The doorway of this room.
    Door(u8),
}

impl Place {
    pub fn of(map: &MapDescription, position: Vec3) -> Self {
        let Some(cell) = Cell::from_world(position) else {
            return Self::Outside;
        };
        match CellKind::from_code(map.cell(cell)) {
            Some(CellKind::Corridor) => Self::Corridor,
            Some(CellKind::Room(id)) => Self::Room(id),
            Some(CellKind::Door) => map
                .rooms
                .iter()
                .find(|room| room.rect.contains(cell))
                .map_or(Self::Outside, |room| Self::Door(room.id)),
            _ => Self::Outside,
        }
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outside => write!(f, "outside"),
            Self::Corridor => write!(f, "corridor"),
            Self::Room(id) => write!(f, "room {id}"),
            Self::Door(id) => write!(f, "door {id}"),
        }
    }
}

/// State of a body after a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: Position,
    pub rotation: Rotation,
    pub velocity: LinearVelocity,
}

impl Pose {
    /// A standing body at a spawn point of the map.
    pub fn spawn(point: &SpawnPoint) -> Self {
        let facing = point.direction();
        let floor = world_point(point.x as i64, 0, point.y as i64);
        Self {
            position: Position(floor + Vec3::Y * CENTER_HEIGHT),
            rotation: Rotation(look_rotation(f32::atan2(-facing.x, -facing.z), 0.0)),
            velocity: LinearVelocity::ZERO,
        }
    }
}

/// One tick of input applied to a body at `from`: the only place characters move.
pub fn step(
    world: &MoveAndSlide,
    shape: &Collider,
    intent: &Intent,
    from: Vec3,
    dt: Duration,
) -> Pose {
    let to = slide(world, shape, from, intent.velocity(), dt);
    Pose {
        position: Position(to),
        rotation: Rotation(intent.rotation()),
        velocity: LinearVelocity((to - from) / dt.as_secs_f32()),
    }
}

/// What [`walk`] moves. A body has no collider of its own yet (characters do not block each
/// other), which also keeps it apart from what move-and-slide reads.
type Body = (
    &'static ActionState<PlayerAction>,
    Option<&'static Hands>,
    Option<&'static Stance>,
    &'static mut Position,
    &'static mut Rotation,
    &'static mut LinearVelocity,
);

/// Applies this tick's input to the bodies chosen by `F`: all of them on the server, the own
/// one on a client (also when the client repeats ticks after a correction).
pub fn walk<F: QueryFilter + 'static>(
    mut bodies: Query<Body, (With<Character>, Without<Collider>, F)>,
    world: MoveAndSlide,
    time: Res<Time>,
    mut shape: Local<Option<Collider>>,
) {
    let shape = shape.get_or_insert_with(capsule);
    for (input, hands, stance, mut position, mut rotation, mut velocity) in &mut bodies {
        let mut intent = Intent::read(input);
        let stance = stance.copied().unwrap_or_default();
        if stance.down {
            // Lies as it fell, whatever its player presses.
            velocity.set_if_neq(LinearVelocity::ZERO);
            continue;
        }
        intent.run &= !stance.screen && hands.is_none_or(|hands| hands.may_run());
        if stance.still {
            intent.walk = Vec2::ZERO;
        }
        let pose = step(&world, shape, &intent, position.0, time.delta());
        position.set_if_neq(pose.position);
        rotation.set_if_neq(pose.rotation);
        velocity.set_if_neq(pose.velocity);
    }
}

/// What makes an entity a body of the physics world. [`walk`] alone moves it, so it is left out
/// of the solver: the solver would apply the velocity a second time and touch the pose every
/// tick, which would be sent to everybody even while the character stands still.
pub fn body() -> impl Bundle {
    (RigidBody::Kinematic, RigidBodyDisabled)
}
