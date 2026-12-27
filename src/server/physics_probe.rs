//! Stage 3.1: spatial queries in the project's current Avian configuration.
//!
//! Same plugin set as `SharedPlugin` (transform sync, interpolation, islands and sleeping
//! disabled), static walls with `Position`/`Rotation` only and no `Transform`, as the
//! server will have them. Map colliders (3.6) are tested in `map::tests`, the full server
//! plugin set with Lightyear in `physics_tests`.

use std::time::Duration;

use avian3d::prelude::*;
use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;

/// Ordinary player-sized probe for the test: capsule radius 0.3 m, total height 1.8 m.
/// The real size is agreed in 3.6.
const PROBE_RADIUS: f32 = 0.3;
const PROBE_HALF_SEGMENT: f32 = 0.6;
const WALL_HEIGHT: f32 = 3.0;
const WALL_THICKNESS: f32 = 0.2;

fn physics_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            16,
        )))
        .add_plugins(doppely::physics_plugins());
    app
}

/// A wall along X at `z`, from `x0` to `x1`, standing on the floor.
///
/// `Position` is authoritative (transform sync is off). The `Transform` is still required:
/// Avian 0.8 takes a new collider's scale from `GlobalTransform` and falls back to
/// `Vec3::ZERO` without one, which shrinks the collider to a point (see
/// `collider_without_transform_collapses_to_a_point`).
fn spawn_wall(app: &mut App, x0: f32, x1: f32, z: f32) -> Entity {
    let center = Vec3::new((x0 + x1) / 2.0, WALL_HEIGHT / 2.0, z);
    app.world_mut()
        .spawn((
            RigidBody::Static,
            Collider::cuboid(x1 - x0, WALL_HEIGHT, WALL_THICKNESS),
            Position(center),
            Rotation::default(),
            Transform::from_translation(center),
        ))
        .id()
}

/// Walls at z = 0 with doorways of 0.5 m (x 9.75..10.25), 1 m (x −0.5..0.5) and
/// 3 m (x −11.5..−8.5); solid elsewhere between x = −20 and 20.
fn doorway_world() -> App {
    let mut app = physics_app();
    spawn_wall(&mut app, -20.0, -11.5, 0.0);
    spawn_wall(&mut app, -8.5, -0.5, 0.0);
    spawn_wall(&mut app, 0.5, 9.75, 0.0);
    spawn_wall(&mut app, 10.25, 20.0, 0.0);
    // `App::run` does this; plain `update()` in tests does not. Avian registers its
    // diagnostics resources in `Plugin::finish`.
    app.finish();
    app.cleanup();
    for _ in 0..4 {
        app.update();
    }
    app
}

fn ray_hit(app: &mut App, origin: Vec3) -> Option<f32> {
    app.world_mut()
        .run_system_once(move |query: SpatialQuery| {
            query
                .cast_ray(origin, Dir3::Z, 10.0, true, &SpatialQueryFilter::default())
                .map(|hit| hit.distance)
        })
        .unwrap()
}

fn capsule_passes(app: &mut App, x: f32) -> bool {
    app.world_mut()
        .run_system_once(move |query: SpatialQuery| {
            let capsule = Collider::capsule(PROBE_RADIUS, PROBE_HALF_SEGMENT * 2.0);
            let origin = Vec3::new(x, PROBE_RADIUS + PROBE_HALF_SEGMENT + 0.05, -5.0);
            query
                .cast_shape(
                    &capsule,
                    origin,
                    Quat::IDENTITY,
                    Dir3::Z,
                    &ShapeCastConfig::from_max_distance(10.0),
                    &SpatialQueryFilter::default(),
                )
                .is_none()
        })
        .unwrap()
}

#[test]
fn ray_hits_wall_and_misses_doorway_and_void() {
    let mut app = doorway_world();
    let wall = ray_hit(&mut app, Vec3::new(-5.0, 1.0, -5.0)).expect("ray must hit the wall");
    let expected = 5.0 - WALL_THICKNESS / 2.0;
    assert!(
        (wall - expected).abs() < 1e-3,
        "distance {wall}, expected {expected}"
    );
    assert_eq!(
        ray_hit(&mut app, Vec3::new(0.0, 1.0, -5.0)),
        None,
        "1 m doorway"
    );
    assert_eq!(
        ray_hit(&mut app, Vec3::new(-10.0, 1.0, -5.0)),
        None,
        "3 m doorway"
    );
    assert_eq!(ray_hit(&mut app, Vec3::new(40.0, 1.0, -5.0)), None, "void");
    assert_eq!(
        ray_hit(&mut app, Vec3::new(-5.0, 3.5, -5.0)),
        None,
        "above the wall"
    );
}

#[test]
fn capsule_fits_one_and_three_metre_doorways_but_not_half_metre() {
    let mut app = doorway_world();
    assert!(capsule_passes(&mut app, 0.0), "1 m doorway");
    assert!(capsule_passes(&mut app, -10.0), "3 m doorway");
    assert!(
        !capsule_passes(&mut app, 10.0),
        "0.5 m doorway is narrower than 0.6 m"
    );
    assert!(!capsule_passes(&mut app, -5.0), "solid wall");
    assert!(capsule_passes(&mut app, 40.0), "void");
}

/// Pitfall found in 3.1: a collider spawned with only `Position`/`Rotation` gets zero scale.
/// If an Avian update changes this, the test fails and the note in `spawn_wall` can go.
#[test]
fn collider_without_transform_collapses_to_a_point() {
    let mut app = physics_app();
    let bare = app
        .world_mut()
        .spawn((
            RigidBody::Static,
            Collider::cuboid(4.0, WALL_HEIGHT, WALL_THICKNESS),
            Position(Vec3::new(30.0, 1.5, 0.0)),
            Rotation::default(),
        ))
        .id();
    let wall = spawn_wall(&mut app, -2.0, 2.0, 0.0);
    app.finish();
    app.cleanup();
    app.update();
    let world = app.world();
    assert_eq!(world.get::<Collider>(bare).unwrap().scale(), Vec3::ZERO);
    assert_eq!(world.get::<Collider>(wall).unwrap().scale(), Vec3::ONE);
    let aabb = world.get::<ColliderAabb>(wall).unwrap();
    assert!(aabb.max.x - aabb.min.x >= 4.0, "real wall AABB: {aabb:?}");
}
