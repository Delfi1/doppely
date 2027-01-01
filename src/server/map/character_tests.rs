//! Stage 4: walking on real generated maps with the code the server and the clients share.

use std::time::Duration;

use avian3d::prelude::*;
use bevy::ecs::system::RunSystemOnce;
use doppely::character::{self, CENTER_HEIGHT, Intent, Place, Pose, RADIUS, walk_to};
use doppely::map::passage::PassageGraph;
use doppely::map::stations::Grid;
use doppely::map::world::world_point;
use rand::{Rng, SeedableRng, rngs::StdRng};

use super::physics_tests::{Scene, physics_app};
use super::*;

const DT: Duration = Duration::from_micros(16_667);
/// How far a body may sink into a wall before it counts as a failure.
const SLACK: f32 = 0.002;
const SEEDS: u64 = 6;

/// Cells a player can get to from the spawn points.
fn reachable(scene: &Scene, graph: &PassageGraph) -> Vec<bool> {
    let mut reached = graph.flood(
        scene
            .world
            .spawns
            .iter()
            .map(|s| Cell::from_world(Pose::spawn(s).position.0).unwrap()),
    );
    // One may stand in the open part of a cut corner's cells; its solid part is a collider.
    for cell in scene.world.chamfers.iter().flat_map(|c| c.cells()) {
        reached[cell.generator_index()] = true;
    }
    reached
}

/// Random walk at `speed`; an error as soon as the body is inside something or beyond a wall.
fn wander(app: &mut App, scene: &Scene, speed: f32, ticks: usize, seed: u64) -> Result<(), String> {
    let reached = reachable(scene, &PassageGraph::new(&scene.map));
    let starts: Vec<Vec3> = scene
        .world
        .spawns
        .iter()
        .map(|s| Pose::spawn(s).position.0)
        .collect();
    app.world_mut()
        .run_system_once(move |world: MoveAndSlide| {
            let mut rng = StdRng::seed_from_u64(seed);
            let body = character::capsule();
            let core = Collider::capsule(RADIUS - SLACK, 1.0);
            let only_map = SpatialQueryFilter::default();
            for &start in &starts {
                let mut at = start;
                let mut heading = 0.0f32;
                for tick in 0..ticks {
                    if tick % 20 == 0 {
                        heading = rng.random_range(0.0..std::f32::consts::TAU);
                    }
                    let velocity = Vec3::new(heading.cos(), 0.0, heading.sin()) * speed;
                    let next = character::slide(&world, &body, at, velocity, DT);
                    let hits = world.spatial_query.shape_intersections(
                        &core,
                        next,
                        Quat::IDENTITY,
                        &only_map,
                    );
                    if !hits.is_empty() {
                        return Err(format!("inside a wall at {next}, from {at}, {velocity}"));
                    }
                    let cell = Cell::from_world(next).ok_or(format!("off the map at {next}"))?;
                    if !reached[cell.generator_index()] {
                        return Err(format!("behind a wall at {next}, from {at}, {velocity}"));
                    }
                    if (next - at).length() > speed * DT.as_secs_f32() + 0.05 {
                        return Err(format!("jumped from {at} to {next} at {speed} m/s"));
                    }
                    if next.y != CENTER_HEIGHT {
                        return Err(format!("left the floor at {next}"));
                    }
                    at = next;
                }
            }
            Ok(())
        })
        .unwrap()
}

#[test]
fn walls_stop_every_speed_and_angle() {
    for seed in 0..SEEDS {
        let scene = Scene::new(seed);
        let mut app = physics_app(&scene.boxes);
        // Walking, running, the limit of the checks, and speeds nobody can reach.
        for speed in [4.0, 6.0, doppely::MAX_SPEED, 60.0, 600.0] {
            wander(&mut app, &scene, speed, 300, seed)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        }
    }
}

/// The check above has to notice a hole: without walls the walk ends where nobody may be.
#[test]
fn a_missing_wall_is_noticed() {
    let scene = Scene::new(0);
    let floor: Vec<_> = scene
        .boxes
        .iter()
        .filter(|b| b.kind == doppely::map::physics::BoxKind::Floor)
        .copied()
        .collect();
    let mut app = physics_app(&floor);
    assert!(wander(&mut app, &scene, 6.0, 300, 0).is_err());
}

#[test]
fn walls_are_slid_along() {
    use doppely::map::physics::{BoxKind, StaticBox};
    // One long wall across the way: its face is 2 m in front (-Z) of the start.
    let wall = StaticBox {
        kind: BoxKind::Wall,
        source: 0,
        min: [10_000, 0, 29_900],
        max: [54_000, 3_000, 30_000],
        corner: None,
    };
    let mut app = physics_app(&[wall]);
    let start = Vec3::new(0.0, CENTER_HEIGHT, 0.0);
    for degrees in [10.0f32, 45.0, 80.0, -45.0] {
        let intent = Intent::new(Vec2::Y, degrees.to_radians(), 0.0, false);
        let end = app
            .world_mut()
            .run_system_once(move |world: MoveAndSlide| {
                let shape = character::capsule();
                (0..120).fold(start, |at, _| {
                    character::step(&world, &shape, &intent, at, DT).position.0
                })
            })
            .unwrap();
        let seconds = 120.0 * DT.as_secs_f32();
        let expected = intent.velocity() * seconds;
        // The way along the wall is complete, the way into it ends at the wall.
        assert!(
            (end.x - expected.x).abs() < 0.05,
            "{degrees}: {end} vs {expected}"
        );
        let stop = (-2.0 + RADIUS).max(expected.z);
        assert!((end.z - stop).abs() < 0.03, "{degrees}: {end}, stop {stop}");
    }
}

/// Follows cell centres; returns the rooms, doors and corridors passed on the way.
fn follow(app: &mut App, scene: &Scene, route: Vec<Cell>, run: bool) -> Result<Vec<Place>, String> {
    let map = scene.map.clone();
    app.world_mut()
        .run_system_once(move |world: MoveAndSlide| {
            let shape = character::capsule();
            let mut at = route[0].world_center() + Vec3::Y * CENTER_HEIGHT;
            let mut places = vec![Place::of(&map, at)];
            for cell in &route {
                let goal = cell.world_center();
                let mut left = 60;
                while Vec2::new(goal.x - at.x, goal.z - at.z).length() > 0.05 {
                    let intent = walk_to(at, goal, run, DT.as_secs_f32());
                    at = character::step(&world, &shape, &intent, at, DT).position.0;
                    let place = Place::of(&map, at);
                    if places.last() != Some(&place) {
                        places.push(place);
                    }
                    left -= 1;
                    if left == 0 {
                        return Err(format!("stuck at {at} on the way to {cell:?}"));
                    }
                }
            }
            Ok(places)
        })
        .unwrap()
}

#[test]
fn every_room_can_be_walked_to() {
    for seed in 0..SEEDS {
        let scene = Scene::new(seed);
        let grid = Grid::of(&scene.map, &scene.world);
        let mut app = physics_app(&scene.boxes);
        let start = Cell::from_world(Pose::spawn(&scene.world.spawns[0]).position.0).unwrap();
        let home = Place::of(&scene.map, start.world_center());
        assert!(matches!(home, Place::Room(_)), "{home}");
        let reached = grid.flood([start]);
        for room in &scene.map.rooms {
            if home == Place::Room(room.id) {
                continue;
            }
            let goal = room
                .rect
                .cells()
                .filter(|&c| {
                    reached[c.generator_index()]
                        && Place::of(&scene.map, c.world_center()) == Place::Room(room.id)
                })
                .last()
                .unwrap_or_else(|| panic!("seed {seed}: room {} has no open cell", room.id));
            let route = grid.route(start, |cell| cell == goal).unwrap();
            let places = follow(&mut app, &scene, route, true)
                .unwrap_or_else(|e| panic!("seed {seed}, room {}: {e}", room.id));
            assert_eq!(places.first(), Some(&home));
            assert_eq!(places.last(), Some(&Place::Room(room.id)), "{places:?}");
            assert!(places.contains(&Place::Corridor), "{places:?}");
            assert!(places.contains(&Place::Door(room.id)), "{places:?}");
            assert!(!places.contains(&Place::Outside), "{places:?}");
        }
    }
}

/// Stage 6B: whoever runs straight into a cut corner slides along it into the other arm.
#[test]
fn cut_corners_lead_around_the_turn() {
    let mut corners = 0;
    for seed in 0..SEEDS {
        let scene = Scene::new(seed);
        let mut app = physics_app(&scene.boxes);
        for chamfer in scene.world.chamfers.clone() {
            let [x, z] = chamfer.inward.map(f32::from);
            let corner = world_point(chamfer.x as i64, 0, chamfer.y as i64);
            let at = corner + Vec3::new(x * 2.9, CENTER_HEIGHT, z * 0.7);
            let end = app
                .world_mut()
                .run_system_once(move |world: MoveAndSlide| {
                    let body = character::capsule();
                    (0..60).fold(at, |at, _| {
                        character::slide(&world, &body, at, Vec3::X * -x * 4.0, DT)
                    })
                })
                .unwrap();
            let (left, gone) = ((end.x - corner.x) * x, (end.z - corner.z) * z);
            assert!(
                left < 0.5 && gone > 2.0,
                "seed {seed} {chamfer:?}: stopped {left} and {gone} m from the walls"
            );
            corners += 1;
        }
    }
    assert!(corners >= SEEDS as usize, "{corners}");
}

#[test]
fn same_input_gives_the_same_path() {
    let scene = Scene::new(1);
    let mut reversed = scene.boxes.clone();
    reversed.reverse();
    let start = Pose::spawn(&scene.world.spawns[0]).position.0;
    // Another order of colliders, as a client may have: the path must not depend on it.
    let [a, b] = [&scene.boxes, &reversed].map(|boxes| {
        physics_app(boxes)
            .world_mut()
            .run_system_once(move |world: MoveAndSlide| {
                let shape = character::capsule();
                let mut rng = StdRng::seed_from_u64(7);
                let mut intent = Intent::default();
                let mut at = start;
                (0..3000)
                    .map(|tick| {
                        if tick % 25 == 0 {
                            intent = Intent::new(
                                Vec2::new(rng.random_range(-1.0..1.0), 1.0),
                                rng.random_range(-3.0..3.0),
                                0.0,
                                rng.random(),
                            );
                        }
                        at = character::step(&world, &shape, &intent, at, DT).position.0;
                        at
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap()
    });
    let worst = a
        .iter()
        .zip(&b)
        .map(|(a, b)| a.distance(*b))
        .fold(0.0, f32::max);
    assert!(worst < 0.001, "paths differ by {worst} m");
}

#[test]
fn intent_is_always_safe() {
    let bad = Intent::new(
        Vec2::new(f32::NAN, 1e10),
        f32::INFINITY,
        f32::NEG_INFINITY,
        true,
    );
    assert_eq!(bad, Intent::new(Vec2::Y, 0.0, 0.0, true));
    assert!(bad.velocity().length() <= doppely::MAX_SPEED);
    let up = Intent::new(Vec2::ZERO, 0.0, 10.0, false);
    assert_eq!(up.pitch, character::PITCH_LIMIT);
    let turn = Intent::new(Vec2::ZERO, 1.0 + 20.0 * std::f32::consts::TAU, 0.5, false);
    assert!((turn.yaw - 1.0).abs() < 1e-4);
    let (yaw, pitch) = character::look_angles(turn.rotation());
    assert!((yaw - turn.yaw).abs() < 1e-4 && (pitch - 0.5).abs() < 1e-4);
    // Through the network action state and back.
    let mut input = leafwing_input_manager::prelude::ActionState::default();
    turn.write(&mut input);
    assert_eq!(Intent::read(&input), turn);
}

#[test]
fn spawned_bodies_face_their_way_and_fit() {
    let scene = Scene::new(0);
    for point in &scene.world.spawns {
        let pose = Pose::spawn(point);
        let forward = pose.rotation.0 * Vec3::NEG_Z;
        assert!((forward - point.direction()).length() < 1e-4, "{point:?}");
        assert_eq!(
            Place::of(&scene.map, pose.position.0),
            Place::Room(point.room)
        );
        assert_eq!(pose.position.0.y, CENTER_HEIGHT);
    }
}

/// The real tick with the real plugins: input moves the body through the physics schedule
/// exactly as `step` does, and a standing body is not touched (nothing to send).
#[test]
fn the_tick_moves_bodies_once_and_leaves_standing_ones_alone() {
    let scene = Scene::new(0);
    let mut app = physics_app(&scene.boxes);
    app.add_systems(FixedUpdate, character::walk::<()>);
    let pose = Pose::spawn(&scene.world.spawns[0]);
    let mut input = leafwing_input_manager::prelude::ActionState::default();
    let (yaw, _) = character::look_angles(pose.rotation.0);
    let intent = Intent::new(Vec2::Y, yaw, 0.0, false);
    intent.write(&mut input);
    let body = app
        .world_mut()
        .spawn((
            character::Character,
            character::body(),
            input,
            pose.position,
            pose.rotation,
            pose.velocity,
        ))
        .id();
    let mut expected = pose.position.0;
    for _ in 0..30 {
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedPostUpdate);
        expected = app
            .world_mut()
            .run_system_once(move |world: MoveAndSlide, time: Res<Time>| {
                character::step(
                    &world,
                    &character::capsule(),
                    &intent,
                    expected,
                    time.delta(),
                )
            })
            .unwrap()
            .position
            .0;
    }
    let at = app.world().get::<Position>(body).unwrap().0;
    assert!(at.distance(pose.position.0) > 0.1, "{at}");
    assert!(at.distance(expected) < 1e-4, "{at} vs {expected}");

    let mut input = leafwing_input_manager::prelude::ActionState::default();
    Intent::new(Vec2::ZERO, yaw, 0.0, false).write(&mut input);
    app.world_mut().entity_mut(body).insert(input);
    for _ in 0..3 {
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedPostUpdate);
    }
    let changes = |app: &App| {
        let body = app.world().entity(body);
        (
            body.get_change_ticks::<Position>().unwrap().changed,
            body.get_change_ticks::<Rotation>().unwrap().changed,
            body.get_change_ticks::<LinearVelocity>().unwrap().changed,
        )
    };
    let before = changes(&app);
    for _ in 0..10 {
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedPostUpdate);
    }
    assert_eq!(before, changes(&app));
}

/// Full shared tick instead of a visual collider: one running employee cannot move through
/// another stationary one. The stopped employee stays still and can slide sideways.
#[test]
fn the_tick_blocks_other_employees_without_pushing_them() {
    let mut app = physics_app(&[]);
    app.add_systems(FixedUpdate, character::walk::<()>);
    let at = Vec3::new(0.0, CENTER_HEIGHT, 0.0);
    let waiting = at + Vec3::X * 1.5;
    let towards = Intent::new(Vec2::Y, -std::f32::consts::FRAC_PI_2, 0.0, true);
    let moving = |app: &mut App, at: Vec3, intent: Intent| {
        let mut input = leafwing_input_manager::prelude::ActionState::default();
        intent.write(&mut input);
        app.world_mut()
            .spawn((
                character::Character,
                character::body(),
                input,
                Position(at),
                Rotation(intent.rotation()),
                LinearVelocity::ZERO,
            ))
            .id()
    };
    let a = moving(&mut app, at, towards);
    let b = moving(&mut app, waiting, Intent::default());
    let position = |app: &App, who| app.world().get::<Position>(who).unwrap().0;
    for _ in 0..40 {
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedPostUpdate);
        assert!(position(&app, a).distance(position(&app, b)) >= 2.0 * RADIUS - 1e-4);
        assert_eq!(position(&app, b), waiting);
    }
    let stopped = position(&app, a);
    assert!((0.7..0.81).contains(&stopped.x), "{stopped}");
    let mut input = leafwing_input_manager::prelude::ActionState::default();
    // Forward is still +X: add a side component while pushing against the torso.
    Intent::new(
        Vec2::new(1.0, 1.0),
        -std::f32::consts::FRAC_PI_2,
        0.0,
        false,
    )
    .write(&mut input);
    app.world_mut().entity_mut(a).insert(input);
    for _ in 0..15 {
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedPostUpdate);
        assert!(position(&app, a).distance(position(&app, b)) >= 2.0 * RADIUS - 1e-4);
    }
    assert!(position(&app, a).z.abs() > 0.2);
    assert_eq!(position(&app, b), waiting);
}

/// Prediction uses remote interpolated bodies, not stale confirmed copies (including one's
/// own confirmed pose, which would otherwise block the local player immediately).
#[test]
fn prediction_uses_only_visible_bodies() {
    use lightyear::prelude::{Interpolated, Predicted};
    let mut app = physics_app(&[]);
    app.add_systems(FixedUpdate, character::walk::<With<Predicted>>);
    let at = Vec3::new(0.0, CENTER_HEIGHT, 0.0);
    let mut input = leafwing_input_manager::prelude::ActionState::default();
    let intent = Intent::new(Vec2::Y, -std::f32::consts::FRAC_PI_2, 0.0, true);
    intent.write(&mut input);
    let own = app
        .world_mut()
        .spawn((
            character::Character,
            Predicted,
            character::body(),
            input,
            Position(at),
            Rotation(intent.rotation()),
            LinearVelocity::ZERO,
        ))
        .id();
    let peer = at + Vec3::X * 1.5;
    app.world_mut()
        .spawn((character::Character, Interpolated, Position(peer)));
    app.world_mut()
        .spawn((character::Character, Position(at + Vec3::X * 0.1)));
    for _ in 0..40 {
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedPostUpdate);
    }
    let stopped = app.world().get::<Position>(own).unwrap().0;
    assert!((0.7..0.81).contains(&stopped.x), "{stopped}");
    assert!(stopped.distance(peer) >= 2.0 * RADIUS - 1e-4);
}
