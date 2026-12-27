//! The world as a player sees it, encoded for the network.
//!
//! [`View`] is plain data and the whole encoding of [`Features`]; [`Sight`] fills it from the
//! ECS. Directions are turned by yaw only: looking down must not change what "forward" means.

use std::cmp::Ordering;
use std::f32::consts::TAU;

use avian3d::prelude::*;
use bevy::ecs::system::SystemParam;
use doppely::character::{self, Pose};
use doppely::map::physics::GameLayer;

use doppely::work::Hands;

use super::demo::{self, Action, FEATURES, Features, MAX_OBJECTS, MEMORY, RAYS, VIEW_RADIUS, at};
use super::*;

/// Added to objects a player holds. Nobody can hold anything yet.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct Grabbed;

/// An object the player can see.
#[derive(Clone, Copy)]
pub struct Seen {
    pub kind: GameObject,
    /// From the eye, in world axes, metres.
    pub way: Vec3,
    pub held: bool,
}

/// What a player knows of themselves.
#[derive(Clone, Copy, Default)]
pub struct Own {
    pub doppelganger: bool,
    pub previous: Action,
    /// The steps before that, the newest first.
    pub memory: [Action; MEMORY],
    pub hands: Hands,
}

/// What one player perceives before the input of the tick moves anybody.
#[derive(Clone)]
pub struct View {
    pub own: Own,
    /// In world axes, metres a second.
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    /// Metres to the walls, in the order of [`at::RAYS`].
    pub rays: [f32; RAYS],
    /// In any order.
    pub objects: Vec<Seen>,
}

impl View {
    pub fn encode(&self) -> Features {
        let share = |value: f32, whole: f32| (value / whole).clamp(-1.0, 1.0);
        let mut features = [0.0; FEATURES];
        features[at::ROLE] = f32::from(self.own.doppelganger);
        let velocity = local(self.yaw, self.velocity);
        features[at::VELOCITY] = share(velocity.x, MAX_SPEED);
        features[at::VELOCITY + 1] = share(velocity.z, MAX_SPEED);
        features[at::PITCH] = share(self.pitch, MAX_PITCH);
        features[at::YAW] = self.yaw.sin();
        features[at::YAW + 1] = self.yaw.cos();
        for (feature, distance) in features[at::RAYS..].iter_mut().zip(self.rays) {
            *feature = share(distance, VIEW_RADIUS);
        }
        self.own.previous.encode(&mut features);
        demo::remember(&self.own.memory, &mut features);
        demo::holding(self.own.hands, &mut features);

        let mut objects: Vec<_> = self
            .objects
            .iter()
            .map(|object| (local(self.yaw, object.way), object))
            .collect();
        objects.sort_by(nearest);
        let (slots, _) = features[at::OBJECTS..].as_chunks_mut::<{ at::OBJECT }>();
        for (slot, (way, object)) in slots.iter_mut().zip(objects).take(MAX_OBJECTS) {
            slot[object.kind.index()] = 1.0;
            for (feature, metres) in slot[OBJECT_KIND_COUNT..].iter_mut().zip(way.to_array()) {
                *feature = share(metres, VIEW_RADIUS);
            }
            slot[OBJECT_KIND_COUNT + 3] = f32::from(object.held);
        }
        features
    }
}

/// Right, up and forward parts of a world vector for a body facing `yaw`.
fn local(yaw: f32, world: Vec3) -> Vec3 {
    let turned = Quat::from_rotation_y(-yaw) * world;
    Vec3::new(turned.x, turned.y, -turned.z)
}

/// Ties are broken by what is encoded, never by entity: equal worlds give equal features.
fn nearest((a, left): &(Vec3, &Seen), (b, right): &(Vec3, &Seen)) -> Ordering {
    a.length_squared()
        .total_cmp(&b.length_squared())
        .then_with(|| left.kind.index().cmp(&right.kind.index()))
        .then_with(|| a.x.total_cmp(&b.x))
        .then_with(|| a.y.total_cmp(&b.y))
        .then_with(|| a.z.total_cmp(&b.z))
        .then_with(|| left.held.cmp(&right.held))
}

type ObjectData = (Entity, &'static GameObject, &'static Position, Has<Grabbed>);

/// Everything in the world an observation depends on.
#[derive(SystemParam)]
pub struct Sight<'w, 's> {
    space: SpatialQuery<'w, 's>,
    objects: Query<'w, 's, ObjectData>,
}

impl Sight<'_, '_> {
    /// What `player`, whose body stands as `pose`, sees.
    pub fn view(&self, player: Entity, pose: &Pose, own: Own) -> View {
        let eye = character::eye(pose.position.0);
        let (yaw, pitch) = character::look_angles(pose.rotation.0);
        let objects = self
            .objects
            .iter()
            .filter(|&(entity, ..)| entity != player)
            .map(|(_, &kind, position, held)| {
                // Players are looked for at the eyes: they show over anything low, and two
                // players always see each other or neither does.
                let point = match kind {
                    GameObject::Player => character::eye(position.0),
                    _ => position.0,
                };
                let way = point - eye;
                Seen { kind, way, held }
            })
            .filter(|seen| self.sees(eye, seen.way))
            .collect();
        View {
            own,
            velocity: pose.velocity.0,
            yaw,
            pitch,
            rays: std::array::from_fn(|i| {
                let angle = yaw + i as f32 * TAU / RAYS as f32;
                let way = Quat::from_rotation_y(angle) * Vec3::NEG_Z;
                self.wall(eye, way, VIEW_RADIUS).unwrap_or(VIEW_RADIUS)
            }),
            objects,
        }
    }

    fn sees(&self, eye: Vec3, way: Vec3) -> bool {
        let distance = way.length();
        distance <= VIEW_RADIUS && self.wall(eye, way, distance).is_none()
    }

    /// Distance to the nearest map static along `way`. Without a direction there is none:
    /// players walk through each other and may share a point.
    fn wall(&self, from: Vec3, way: Vec3, limit: f32) -> Option<f32> {
        let way = Dir3::new(way).ok()?;
        let only_map = SpatialQueryFilter::from_mask(GameLayer::World);
        self.space
            .cast_ray(from, way, limit, true, &only_map)
            .map(|hit| hit.distance)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use doppely::character::{CENTER_HEIGHT, PITCH_LIMIT, look_rotation};
    use doppely::map::physics::{BoxKind, static_layers};
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

    /// A box of the map from corner to corner.
    fn wall(min: [f32; 3], max: [f32; 3]) -> impl Bundle {
        let (min, max) = (Vec3::from(min), Vec3::from(max));
        let (center, size) = ((min + max) / 2.0, max - min);
        (
            RigidBody::Static,
            Collider::cuboid(size.x, size.y, size.z),
            Position(center),
            Rotation::default(),
            Transform::from_translation(center),
            static_layers(BoxKind::Wall),
        )
    }

    /// Walls around the origin: 3 m ahead (-Z), 2 m to the left, 5 m behind, 4 m to the right.
    pub fn room(world: &mut World) {
        for (min, max) in [
            ([-2.1, 0.0, -3.1], [4.1, 3.0, -3.0]),
            ([-2.1, 0.0, -3.1], [-2.0, 3.0, 5.1]),
            ([-2.1, 0.0, 5.0], [4.1, 3.0, 5.1]),
            ([4.0, 0.0, -3.1], [4.1, 3.0, 5.1]),
        ] {
            world.spawn(wall(min, max));
        }
    }

    fn room_app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
            physics_plugins(),
        ));
        app.finish();
        app.cleanup();
        room(app.world_mut());
        for _ in 0..4 {
            app.update();
        }
        app
    }

    fn pose(x: f32, z: f32, yaw: f32, pitch: f32) -> Pose {
        Pose {
            position: Position(Vec3::new(x, CENTER_HEIGHT, z)),
            rotation: Rotation(look_rotation(yaw, pitch)),
            velocity: LinearVelocity::ZERO,
        }
    }

    fn player(app: &mut App, x: f32, z: f32) -> Entity {
        let position = pose(x, z, 0.0, 0.0).position;
        app.world_mut().spawn((GameObject::Player, position)).id()
    }

    fn view(app: &mut App, pose: Pose) -> View {
        let own = player(app, pose.position.x, pose.position.z);
        let view = app
            .world_mut()
            .run_system_once(move |sight: Sight| sight.view(own, &pose, Own::default()))
            .unwrap();
        app.world_mut().despawn(own);
        view
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
    }

    /// One object of the features: its kind's number and the rest of the slot in metres.
    fn slot(features: &Features, index: usize) -> (Option<usize>, [f32; 3], f32) {
        let slot = &features[at::OBJECTS + index * at::OBJECT..][..at::OBJECT];
        let way = std::array::from_fn(|i| slot[OBJECT_KIND_COUNT + i] * VIEW_RADIUS);
        let kinds = &slot[..OBJECT_KIND_COUNT];
        assert!(kinds.iter().sum::<f32>() <= 1.0);
        let kind = kinds.iter().position(|&k| k == 1.0);
        (kind, way, slot[at::OBJECT - 1])
    }

    const PLAYER: Option<usize> = Some(GameObject::Player as usize);

    #[test]
    fn rays_start_ahead_and_turn_left() {
        let mut app = room_app();
        // Not a part of the map: not a wall.
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::sphere(0.5),
            Position(Vec3::new(0.0, 1.6, -1.5)),
            Rotation::default(),
            Transform::from_xyz(0.0, 1.6, -1.5),
        ));
        app.update();
        let ahead = view(&mut app, pose(0.0, 0.0, 0.0, 0.0)).rays;
        let quarters = [ahead[0], ahead[4], ahead[8], ahead[12]];
        assert!(close(&quarters, &[3.0, 2.0, 5.0, 4.0]), "{ahead:?}");
        assert!(close(&[ahead[2]], &[2.0 * SQRT_2]), "{ahead:?}");
        // Facing left with the look at the floor: the rays stay level.
        let left = view(&mut app, pose(0.0, 0.0, FRAC_PI_2, -PITCH_LIMIT));
        let quarters = [left.rays[0], left.rays[4], left.rays[8], left.rays[12]];
        assert!(close(&quarters, &[2.0, 5.0, 4.0, 3.0]), "{:?}", left.rays);
        let features = left.encode();
        assert!(close(&features[at::RAYS..][..1], &[2.0 / VIEW_RADIUS]));
        // Outside, facing away from the room: nothing near.
        let out = view(&mut app, pose(0.0, -10.0, 0.0, 0.0)).encode();
        assert_eq!(out[at::RAYS], 1.0);
        assert!(close(&out[at::RAYS + 8..][..1], &[6.9 / VIEW_RADIUS]));
    }

    #[test]
    fn a_wall_hides_and_an_open_line_shows() {
        let mut app = room_app();
        let inside = player(&mut app, 1.0, -2.0);
        // Nearer than that, but behind the left wall.
        player(&mut app, -2.2, 0.0);
        // In the open, but just too far from one who stands at z = -10.
        player(&mut app, 0.0, -10.1 - VIEW_RADIUS);
        let seen = view(&mut app, pose(0.0, 0.0, 0.0, 0.0)).encode();
        let (kind, way, held) = slot(&seen, 0);
        assert_eq!((kind, held), (PLAYER, 0.0));
        assert!(close(&way, &[1.0, 0.0, 2.0]), "{way:?}");
        assert!(seen[at::OBJECTS + at::OBJECT..].iter().all(|&f| f == 0.0));
        let outside = view(&mut app, pose(0.0, -10.0, 0.0, 0.0)).encode();
        assert!(outside[at::OBJECTS..].iter().all(|&f| f == 0.0));
        let nearer = view(&mut app, pose(0.0, -10.2, 0.0, 0.0)).encode();
        assert_eq!(slot(&nearer, 0).0, PLAYER);

        // A held thing near the floor, seen at its own place, and somebody at the same point.
        app.world_mut().despawn(inside);
        let place = Position(Vec3::new(0.0, 0.1, -2.0));
        app.world_mut().spawn((GameObject::FuelCan, place, Grabbed));
        player(&mut app, 0.0, 0.0);
        let seen = view(&mut app, pose(0.0, 0.0, 0.0, 0.0)).encode();
        assert_eq!(slot(&seen, 0), (PLAYER, [0.0; 3], 0.0));
        let (kind, way, held) = slot(&seen, 1);
        assert_eq!((kind, held), (Some(GameObject::FuelCan.index()), 1.0));
        let below = 0.1 - character::EYE_HEIGHT;
        assert!(close(&way, &[0.0, below, 2.0]), "{way:?}");
    }

    /// Somebody who walks to -X, with a player there and a crate at -Z.
    fn looking(yaw: f32, pitch: f32) -> View {
        let seen = |kind, way| Seen {
            kind,
            way,
            held: false,
        };
        View {
            own: Own::default(),
            velocity: Vec3::new(-4.0, 0.0, 0.0),
            yaw,
            pitch,
            rays: [VIEW_RADIUS; RAYS],
            objects: vec![
                seen(GameObject::Player, Vec3::new(-8.0, 0.0, 0.0)),
                seen(GameObject::Crate, Vec3::new(0.0, 0.0, -4.0)),
            ],
        }
    }

    #[test]
    fn only_yaw_turns_directions() {
        let level = looking(FRAC_PI_2, 0.0).encode();
        assert!(close(
            &level[at::VELOCITY..at::RAYS],
            &[0.0, 4.0 / MAX_SPEED, 0.0, 1.0, 0.0]
        ));
        assert!(close(&slot(&level, 0).1, &[4.0, 0.0, 0.0]));
        assert!(close(&slot(&level, 1).1, &[0.0, 0.0, 8.0]));
        for pitch in [-PITCH_LIMIT, PITCH_LIMIT] {
            let mut tilted = looking(FRAC_PI_2, pitch).encode();
            assert!(close(&tilted[at::PITCH..][..1], &[pitch / MAX_PITCH]));
            tilted[at::PITCH] = 0.0;
            assert_eq!(tilted, level);
        }

        // The same through the rotation of a real body.
        let mut app = room_app();
        player(&mut app, -1.0, -1.0);
        let [level, down] = [0.0, -PITCH_LIMIT].map(|pitch| {
            let mut pose = pose(0.0, 0.0, FRAC_PI_4, pitch);
            pose.velocity.0 = Vec3::new(-3.0, 0.0, -3.0);
            let mut features = view(&mut app, pose).encode();
            features[at::PITCH] = 0.0;
            features
        });
        assert!(close(&level, &down));
        let forward = 3.0 * SQRT_2 / MAX_SPEED;
        assert!(close(&level[at::VELOCITY..][..2], &[0.0, forward]));
        assert!(close(&slot(&level, 0).1, &[0.0, 0.0, SQRT_2]));
    }

    #[test]
    fn slots_go_by_distance_and_do_not_depend_on_the_order_given() {
        let mut view = looking(0.3, 0.0);
        // Four at every distance, in pairs of the same place.
        view.objects = (0..MAX_OBJECTS + 4)
            .map(|i| Seen {
                kind: [GameObject::Crate, GameObject::Player][i % 2],
                way: Vec3::X * [1.0, -1.0][i / 2 % 2] * (1 + i / 4) as f32,
                held: i % 3 == 0,
            })
            .collect();
        let features = view.encode();
        for i in 0..MAX_OBJECTS {
            let (kind, way, _) = slot(&features, i);
            let distance = Vec3::from(way).length();
            assert!((distance - (1 + i / 4) as f32).abs() < 1e-3, "{i}");
            assert_eq!(kind == PLAYER, i % 4 < 2, "{i}");
        }
        view.objects.reverse();
        assert_eq!(view.encode(), features);
        view.objects.rotate_left(7);
        assert_eq!(view.encode(), features);
    }

    #[test]
    fn everything_is_within_one_and_the_role_is_zero() {
        let mut far = looking(3.0, 10.0);
        far.velocity = Vec3::new(1e3, 1e3, -1e3);
        far.rays = [1e3; RAYS];
        far.objects[0].way = Vec3::splat(1e3);
        far.own.previous = Action {
            walk: 8,
            run: true,
            turn: Vec2::new(-9.0, 9.0),
        };
        let mut app = room_app();
        player(&mut app, 1.0, 1.0);
        let near = view(&mut app, pose(0.0, 0.0, -2.0, 1.0));
        for features in [far.encode(), near.encode()] {
            assert!(features.iter().all(|f| (-1.0..=1.0).contains(f)));
            assert_eq!(features[at::ROLE], 0.0);
        }
        let mut previous = [0.0; FEATURES];
        far.own.previous.encode(&mut previous);
        let group = at::PREVIOUS..at::OBJECTS;
        assert_eq!(far.encode()[group.clone()], previous[group]);
        far.own.doppelganger = true;
        assert_eq!(far.encode()[at::ROLE], 1.0);
    }
}
