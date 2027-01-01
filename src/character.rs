//! Stage 4: the employee's body and its movement, shared by the server and the client.
//!
//! The server runs [`step`] for every character; a client runs the very same code to predict
//! its own one. Walking is a kinematic capsule swept against the map statics of
//! [`crate::map::physics`] with Avian's move-and-slide, and against other characters.
//! No jumping, crouching or falling: the
//! height of the body never changes.
//!
//! Sizes and speeds are temporary (proposal D18), not part of the design document.

use std::time::Duration;

use avian3d::prelude::*;
use bevy::ecs::query::QueryFilter;
use bevy::prelude::*;
use leafwing_input_manager::prelude::ActionState;
use lightyear::prelude::{Interpolated, Predicted};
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

/// Where the body is after `dt` at `velocity`, sliding along the map statics it meets.
/// The real tick additionally checks the other characters (see [`walk`]).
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

/// Centre-to-centre distance of two characters' horizontal walking capsules, plus skin.
/// Rotation and head pitch do not change this torso hitbox.
const BODY_DISTANCE: f32 = 2.0 * RADIUS + 0.002;
const CONTACT_EPS: f32 = 0.0001;

/// Real bodies (never the confirmed network copies of a visible character). On the server
/// all have a RigidBody; on clients only the owned prediction does, the rest are interpolated.
type Peer = (
    With<Character>,
    Or<(With<RigidBody>, With<Predicted>, With<Interpolated>)>,
);

#[derive(Clone, Copy, Debug)]
struct BodyContact {
    time: f32,
    normal: Vec3,
}

/// Continuous circle sweep in the horizontal plane. If two poses already overlap (for
/// example following a correction), leave them free to separate without pushing either.
fn body_contact(at: Vec3, delta: Vec3, other: Vec3) -> Option<BodyContact> {
    let relative = (at - other).with_y(0.0);
    let delta = delta.with_y(0.0);
    let a = delta.length_squared();
    let b = relative.dot(delta);
    if a < 1e-12 || b >= -1e-9 || !relative.is_finite() {
        return None;
    }
    let c = relative.length_squared() - BODY_DISTANCE * BODY_DISTANCE;
    let time = if c <= 0.0 {
        0.0
    } else {
        let disc = b * b - a * c;
        if disc <= 0.0 {
            return None;
        }
        // Equivalent to (-b - sqrt(disc)) / a, without cancellation near contact.
        c / (-b + disc.sqrt())
    };
    if time > 1.0 {
        return None;
    }
    let normal = (relative + delta * time).normalize_or_zero();
    (normal != Vec3::ZERO).then_some(BodyContact { time, normal })
}

fn first_body_contact(
    at: Vec3,
    delta: Vec3,
    own: Entity,
    others: &[(Entity, Vec3)],
) -> Option<BodyContact> {
    others
        .iter()
        .filter(|(who, _)| *who != own)
        .filter_map(|(_, other)| body_contact(at, delta, *other))
        .min_by(|a, b| a.time.total_cmp(&b.time))
}

/// Preserve static map sliding, adding a swept hit and tangent slide along other characters.
/// Only near a contact do we need additional map sweeps. Bound the work even in a crowd.
fn slide_bodies(
    from: Vec3,
    displacement: Vec3,
    own: Entity,
    others: &[(Entity, Vec3)],
    mut map_slide: impl FnMut(Vec3, Vec3) -> Vec3,
) -> Vec3 {
    let mut at = from;
    let mut wanted = displacement;
    for _ in 0..3 {
        let end = map_slide(at, wanted);
        let path = end - at;
        let Some(hit) = first_body_contact(at, path, own, others) else {
            return end;
        };
        // Re-sweep the contact segment against the map: a chord of a wall slide is not
        // necessarily an unobstructed path. Don't move onto a different body in doing so.
        let safe_time = (hit.time - CONTACT_EPS / path.length()).max(0.0);
        if safe_time > 0.0 {
            let contact = map_slide(at, path * safe_time);
            if first_body_contact(at, contact - at, own, others).is_none() {
                at = contact;
            }
        }
        let rest = path * (1.0 - hit.time);
        wanted = rest - hit.normal * rest.dot(hit.normal).min(0.0);
        if wanted.length_squared() < 1e-10 {
            break;
        }
    }
    at
}

/// What [`walk`] moves. The body itself remains disabled in the physics solver; peer
/// collisions are computed here without moving someone twice or changing the wire state.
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
    mut bodies: ParamSet<(
        Query<(Entity, &Position), Peer>,
        Query<Body, (With<Character>, Without<Collider>, F)>,
    )>,
    world: MoveAndSlide,
    time: Res<Time>,
    mut shape: Local<Option<Collider>>,
    mut peers: Local<Vec<(Entity, Vec3)>>,
) {
    let shape = shape.get_or_insert_with(capsule);
    peers.clear();
    peers.extend(bodies.p0().iter().map(|(who, at)| (who, at.0)));
    // Stable server order, with every completed move visible to the next body in this tick.
    // Thus two characters meeting head-on cannot move into the same free space. On a
    // client, only the own predicted body moves against the interpolated peer positions.
    peers.sort_unstable_by_key(|(who, _)| who.to_bits());
    let mut moving = bodies.p1();
    for index in 0..peers.len() {
        let (who, _) = peers[index];
        let Ok((input, hands, stance, mut position, mut rotation, mut velocity)) =
            moving.get_mut(who)
        else {
            continue;
        };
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
        let from = position.0;
        let dt = time.delta();
        let displacement = intent.velocity() * dt.as_secs_f32();
        let to = slide_bodies(from, displacement, who, &peers, |at, displacement| {
            slide(&world, shape, at, displacement / dt.as_secs_f32(), dt)
        });
        position.set_if_neq(Position(to));
        rotation.set_if_neq(Rotation(intent.rotation()));
        velocity.set_if_neq(LinearVelocity((to - from) / dt.as_secs_f32()));
        peers[index].1 = to;
    }
}

/// What makes an entity a body of the physics world. [`walk`] alone moves it, so it is left out
/// of the solver: the solver would apply the velocity a second time and touch the pose every
/// tick, which would be sent to everybody even while the character stands still.
pub fn body() -> impl Bundle {
    (RigidBody::Kinematic, RigidBodyDisabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(at: Vec3, delta: Vec3) -> Vec3 {
        at + delta
    }

    #[test]
    fn head_on_is_stopped_and_contact_is_swept_even_for_long_steps() {
        let own = Entity::from_bits(1);
        let peer = Entity::from_bits(2);
        let others = [(own, Vec3::ZERO), (peer, Vec3::X)];
        let end = slide_bodies(Vec3::ZERO, Vec3::X * 4.0, own, &others, flat);
        assert!(end.x > 0.25 && end.x < 0.31, "{end}");
        assert!(end.distance(Vec3::X) >= BODY_DISTANCE - 1e-5);
        // No self collision, and no pushing of a stationary body.
        assert_eq!(
            slide_bodies(Vec3::ZERO, Vec3::ZERO, own, &others, flat),
            Vec3::ZERO
        );
        assert_eq!(
            slide_bodies(Vec3::ZERO, Vec3::NEG_X, own, &others, flat),
            Vec3::NEG_X
        );
    }

    #[test]
    fn body_surface_slides_and_existing_overlap_can_be_left() {
        let own = Entity::from_bits(1);
        let peer = Entity::from_bits(2);
        let other = [(peer, Vec3::X * BODY_DISTANCE)];
        let end = slide_bodies(Vec3::ZERO, Vec3::new(0.08, 0.0, 0.08), own, &other, flat);
        assert!(end.x.abs() < 1e-4 && end.z > 0.079, "{end}");
        assert!(end.distance(other[0].1) >= BODY_DISTANCE - 1e-5);
        let overlap = [(peer, Vec3::X * 0.5)];
        let away = slide_bodies(Vec3::ZERO, Vec3::NEG_X * 0.2, own, &overlap, flat);
        assert_eq!(away, Vec3::NEG_X * 0.2);
        let inward = slide_bodies(Vec3::ZERO, Vec3::X * 0.2, own, &overlap, flat);
        assert_eq!(inward, Vec3::ZERO);
        // Exact overlap has no preferred direction and can be left in any direction.
        let same = [(peer, Vec3::ZERO)];
        assert_eq!(slide_bodies(Vec3::ZERO, Vec3::Z, own, &same, flat), Vec3::Z);
    }

    #[test]
    fn a_body_cannot_be_entered_by_two_characters_in_the_same_tick() {
        let a = Entity::from_bits(1);
        let b = Entity::from_bits(2);
        let mut others = [(a, Vec3::ZERO), (b, Vec3::X * 0.8)];
        let left = slide_bodies(others[0].1, Vec3::X * 0.1, a, &others, flat);
        others[0].1 = left;
        let right = slide_bodies(others[1].1, Vec3::NEG_X * 0.1, b, &others, flat);
        assert!(left.distance(right) >= BODY_DISTANCE - 1e-5);
    }
}
