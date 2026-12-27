//! Stage 3.6: the map's static colliders checked with real Avian queries.
//!
//! Each check returns `Err` with the first problem instead of panicking, so the negative
//! cases can prove that a missing wall, a blocked doorway or a panel with a collider is
//! actually caught.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use avian3d::prelude::*;
use bevy::ecs::system::RunSystemOnce;
use doppely::map::passage::PassageGraph;
use doppely::map::physics::{BoxKind, StaticBox, collider_components, static_boxes};
use doppely::map::world::{
    CEILING_MM, DOOR_HEIGHT_MM, DoorAnchor, SpawnPoint, WorldDescription, world_point,
};

use super::tests::{check_design, generate, lifecycle_app, run_until_ready, test_settings};
use super::*;

/// The test capsule of stages 3.3–3.6: radius 0.35 m, total height 1.8 m, 5 cm above the floor.
const RADIUS: f32 = 0.35;
const SEGMENT: f32 = 1.8 - 2.0 * RADIUS;
const CENTRE: f32 = 0.05 + 0.9;
/// Distance from a cell centre to the face of a 100 mm wall on the cell's edge.
const TO_FACE: f32 = 0.45;
const MM: f32 = 0.002;
const SIDES: [Side; 4] = [Side::MinX, Side::MaxX, Side::MinY, Side::MaxY];

fn capsule() -> Collider {
    Collider::capsule(RADIUS, SEGMENT)
}

/// A physics-only app with the given boxes as map colliders of generation 1.
pub(super) fn physics_app(boxes: &[StaticBox]) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
    ))
    .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        Duration::from_millis(16),
    ))
    .add_plugins(doppely::physics_plugins());
    app.finish();
    app.cleanup();
    for (index, b) in boxes.iter().enumerate() {
        app.world_mut().spawn((
            collider_components(b),
            MapCollider {
                generation: 1,
                index: index as u32,
            },
        ));
    }
    settle(&mut app);
    app
}

fn settle(app: &mut App) {
    for _ in 0..4 {
        app.update();
    }
}

/// Everything a check needs, collected once per map.
pub(super) struct Scene {
    pub(super) map: contract::MapDescription,
    pub(super) world: WorldDescription,
    pub(super) boxes: Vec<StaticBox>,
}

impl Scene {
    pub(super) fn new(seed: u64) -> Self {
        let settings = test_settings();
        let map = generate(&settings, seed).description(&settings);
        let world = WorldDescription::build(&map).unwrap();
        let boxes = static_boxes(&world);
        Self { map, world, boxes }
    }
}

fn ray(app: &mut App, origin: Vec3, dir: Vec3, max: f32) -> Option<f32> {
    app.world_mut()
        .run_system_once(move |q: SpatialQuery| {
            q.cast_ray(origin, Dir3::new(dir).unwrap(), max, true, &walls_only())
                .map(|hit| hit.distance)
        })
        .unwrap()
}

/// Distance the capsule centred at `from` travels along `dir` before touching something.
fn sweep(app: &mut App, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
    app.world_mut()
        .run_system_once(move |q: SpatialQuery| {
            q.cast_shape(
                &capsule(),
                from,
                Quat::IDENTITY,
                Dir3::new(dir).unwrap(),
                &ShapeCastConfig::from_max_distance(max),
                &walls_only(),
            )
            .map(|hit| hit.distance)
        })
        .unwrap()
}

/// These checks compare with the passage graph, which knows no furniture: that one is checked by
/// `audit::check_stations` and by the walks of `character_tests`.
fn walls_only() -> SpatialQueryFilter {
    SpatialQueryFilter::from_mask(doppely::map::physics::GameLayer::World)
}

fn overlaps(app: &mut App, at: Vec3) -> usize {
    app.world_mut()
        .run_system_once(move |q: SpatialQuery| {
            q.shape_intersections(&capsule(), at, Quat::IDENTITY, &walls_only())
                .len()
        })
        .unwrap()
}

fn centre(cell: Cell, height: f32) -> Vec3 {
    cell.world_center() + Vec3::Y * height
}

/// Unit vector of a side in world space: map x → X, map y → Z.
fn direction(side: Side) -> Vec3 {
    match side {
        Side::MinX => Vec3::NEG_X,
        Side::MaxX => Vec3::X,
        Side::MinY => Vec3::NEG_Z,
        Side::MaxY => Vec3::Z,
    }
}

/// Check 1: Every collider registered with its exact box, one per solid element, none for decor.
fn check_registered(app: &mut App, scene: &Scene) -> Result<(), String> {
    let world = app.world_mut();
    let found: Vec<(MapCollider, ColliderAabb)> = world
        .query::<(&MapCollider, &ColliderAabb)>()
        .iter(world)
        .map(|(c, a)| (*c, *a))
        .collect();
    let solids = scene.world.slabs.len()
        + scene.world.pieces.len()
        + scene.world.chamfers.len()
        + scene.world.standing().filter(|s| s.kind.solid()).count();
    if scene.boxes.len() != solids || found.len() != solids {
        return Err(format!(
            "{} boxes, {} colliders, {solids} solid elements",
            scene.boxes.len(),
            found.len()
        ));
    }
    for (c, aabb) in found {
        let b = &scene.boxes[c.index as usize];
        if !collider_registered(b, &aabb) {
            return Err(format!("collider {b:?} has AABB {aabb:?}"));
        }
    }
    Ok(())
}

/// Cut corners: the capsule stops at the slanted face straight on and passes along it from one
/// arm of the turn to the other.
fn check_chamfers(app: &mut App, scene: &Scene) -> Result<(), String> {
    for c in &scene.world.chamfers {
        let at = |a: i64, b: i64| {
            let along = |corner: u32, i: usize, v: i64| corner as i64 + c.inward[i] as i64 * v;
            world_point(along(c.x, 0, a), 0, along(c.y, 1, b)) + Vec3::Y * CENTRE
        };
        let inward = (at(1000, 1000) - at(0, 0)).normalize();
        // From the middle of the turn to the face: (1600 · 2 − 2100) / √2 mm.
        let hit = sweep(app, at(1600, 1600), -inward, 2.0);
        let want = 1.1 / std::f32::consts::SQRT_2 - RADIUS;
        if hit.is_none_or(|h| (h - want).abs() > 0.01) {
            return Err(format!("{c:?}: capsule stops at {hit:?}, not {want}"));
        }
        // 5 cm off the face, from one arm to the other.
        let beside = (2100.0 + (RADIUS + 0.05) * 1000.0 * std::f32::consts::SQRT_2) as i64;
        let (from, to) = (at(beside - 450, 450), at(450, beside - 450));
        let way = to - from;
        if let Some(d) = sweep(app, from, way.normalize(), way.length()) {
            return Err(format!("{c:?}: nothing to slide along, stopped after {d}"));
        }
    }
    Ok(())
}

/// Check 2: Floor under and ceiling over every walkable cell, nothing under the void.
fn check_floor(app: &mut App, scene: &Scene) -> Result<(), String> {
    let graph = PassageGraph::new(&scene.map);
    let ceiling = CEILING_MM as f32 / 1000.0;
    for cell in Cell::all() {
        if graph.is_floor(cell) && !graph.standable(cell) {
            // Inside a cut corner.
            continue;
        }
        let down = ray(app, centre(cell, 1.0), Vec3::NEG_Y, 2.0);
        if graph.is_floor(cell) {
            if down.is_none_or(|d| (d - 1.0).abs() > MM) {
                return Err(format!("floor at {cell:?}: {down:?}"));
            }
            let up = ray(app, centre(cell, 1.0), Vec3::Y, 3.0);
            if up.is_none_or(|d| (d - (ceiling - 1.0)).abs() > MM) {
                return Err(format!("ceiling at {cell:?}: {up:?}"));
            }
        } else if down.is_some() {
            return Err(format!("floor under the void at {cell:?}"));
        }
    }
    Ok(())
}

/// Door edges as `(cell on the −X/−Y side, MaxX/MaxY)`, from the world's door anchors.
fn door_edges(world: &WorldDescription) -> Vec<(Cell, Side)> {
    world.doors.iter().flat_map(edges_of_door).collect()
}

fn edges_of_door(d: &DoorAnchor) -> Vec<(Cell, Side)> {
    let mut out = Vec::new();
    {
        let cells = (d.width as i64 + 800) / 1000;
        let along = if matches!(d.side, Side::MinX | Side::MaxX) {
            d.y
        } else {
            d.x
        } as i64;
        let line = if matches!(d.side, Side::MinX | Side::MaxX) {
            d.x
        } else {
            d.y
        } as usize
            / 1000;
        let first = (along - cells * 500) / 1000;
        for at in first..first + cells {
            let at = at as usize;
            let (cell, side) = if matches!(d.side, Side::MinX | Side::MaxX) {
                (Cell::new(line - 1, at), Side::MaxX)
            } else {
                (Cell::new(at, line - 1), Side::MaxY)
            };
            out.push((cell.unwrap(), side));
        }
    }
    out
}

/// Check 3: Across every edge next to the floor, outside doorways: the capsule stops at a closed
/// edge exactly at the wall's face and goes through an open one — the passage graph's rule.
fn check_edges(app: &mut App, scene: &Scene) -> Result<(), String> {
    let graph = PassageGraph::new(&scene.map);
    let doors = door_edges(&scene.world);
    for cell in Cell::all() {
        for side in [Side::MinX, Side::MaxX, Side::MinY, Side::MaxY] {
            if !graph.standable(cell) {
                continue;
            }
            let key = match side {
                Side::MinX | Side::MinY => cell.neighbor(side).map(|n| (n, side.opposite())),
                _ => Some((cell, side)),
            };
            if key.is_some_and(|k| doors.contains(&k)) {
                continue;
            }
            let open = graph.open(cell, side);
            if open && cell.neighbor(side).is_some_and(|n| !graph.standable(n)) {
                // Into a cut corner: `check_chamfers`.
                continue;
            }
            let hit = sweep(app, centre(cell, CENTRE), direction(side), 1.0);
            match (open, hit) {
                (true, None) => {}
                (false, Some(d)) if (d - (TO_FACE - RADIUS)).abs() <= 0.01 => {}
                _ => {
                    return Err(format!(
                        "edge {cell:?} {side:?}: open={open}, capsule stops at {hit:?}"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn door_frame(d: &DoorAnchor) -> (Vec3, Vec3, Vec3) {
    let normal = direction(match d.side {
        Side::MinX | Side::MaxX => Side::MaxX,
        _ => Side::MaxY,
    });
    let lateral = Vec3::new(normal.z, 0.0, normal.x);
    (world_point(d.x as i64, 0, d.y as i64), normal, lateral)
}

/// Check 4: Doorways, from the centre of the cell before the door line to the one after it (some
/// doors face each other across a single cell): the capsule and a ray at 1 m pass through the middle, a ray at 2.5 m hits
/// the lintel, the capsule pushed past the opening's edge hits a jamb; the exit is closed.
fn check_doors(app: &mut App, scene: &Scene) -> Result<(), String> {
    for d in &scene.world.doors {
        let (c, n, lateral) = door_frame(d);
        let start = c - n * 0.5;
        let pass = sweep(app, start + Vec3::Y * CENTRE, n, 1.0);
        let low = ray(app, start + Vec3::Y, n, 1.0);
        let high = ray(app, start + Vec3::Y * 2.5, n, 1.0);
        if high.is_none_or(|h| (h - TO_FACE).abs() > MM) {
            return Err(format!("no lintel over {d:?}: {high:?}"));
        }
        if d.height != DOOR_HEIGHT_MM {
            return Err(format!("door height {d:?}"));
        }
        if d.kind == DoorKind::MainExit {
            if pass.is_none_or(|p| (p - (TO_FACE - RADIUS)).abs() > 0.01) || low.is_none() {
                return Err(format!("exit {d:?} is open: {pass:?} {low:?}"));
            }
            continue;
        }
        if pass.is_some() || low.is_some() {
            return Err(format!("doorway {d:?} blocked: {pass:?} {low:?}"));
        }
        let edge = d.width as f32 / 2000.0 - RADIUS + 0.01;
        for shift in [edge, -edge] {
            if sweep(app, start + Vec3::Y * CENTRE + lateral * shift, n, 1.0).is_none() {
                return Err(format!("no jamb beside {d:?} at {shift}"));
            }
        }
    }
    Ok(())
}

/// Check 5: Decorative doors have no collider: a ray from the room meets the wall's face behind
/// the panel, not the panel 20 mm in front of it.
fn check_decor(app: &mut App, scene: &Scene) -> Result<(), String> {
    for d in &scene.world.decor {
        let mid = ((d.from + d.to) / 2) as i64;
        let line = d.line as i64 * 1000;
        let (x, y) = match d.axis {
            contract::Axis::X => (mid, line),
            contract::Axis::Y => (line, mid),
        };
        let face = direction(d.face);
        let origin = world_point(x, 1000, y) + face * 0.5;
        let hit = ray(app, origin, -face, 1.0);
        if hit.is_none_or(|h| (h - TO_FACE).abs() > MM) {
            return Err(format!("panel {d:?}: ray stops at {hit:?}"));
        }
    }
    Ok(())
}

/// Check 6: Spawn points: the capsule stands free, on the floor.
fn check_spawns(app: &mut App, scene: &Scene) -> Result<(), String> {
    for s in &scene.world.spawns {
        let at = world_point(s.x as i64, 0, s.y as i64);
        let n = overlaps(app, at + Vec3::Y * CENTRE);
        let down = ray(app, at + Vec3::Y * CENTRE, Vec3::NEG_Y, 2.0);
        if n != 0 || down.is_none_or(|d| (d - CENTRE).abs() > MM) {
            return Err(format!("spawn {s:?}: {n} overlaps, floor at {down:?}"));
        }
    }
    Ok(())
}

fn spawn_cell(s: &SpawnPoint) -> Cell {
    Cell::new(s.x as usize / 1000, s.y as usize / 1000).unwrap()
}

/// Check 7 (stage 3.9): routes. From the first spawn point the capsule walks the passage graph
/// cell by cell (breadth first, every step swept; a doorway is crossed along the middle of its
/// opening, where the capsule must pass) and reaches every other spawn point; from
/// every spawn point it cannot leave the base in a straight line in any of the four directions.
fn check_routes(app: &mut App, scene: &Scene) -> Result<(), String> {
    let graph = PassageGraph::new(&scene.map);
    // Door edges whose opening the capsule crosses along its middle; the exit stays closed.
    let mut doors = HashSet::new();
    let mut closed = HashSet::new();
    for d in &scene.world.doors {
        let (c, n, _) = door_frame(d);
        let clear = d.kind != DoorKind::MainExit
            && sweep(app, c - n * 0.5 + Vec3::Y * CENTRE, n, 1.0).is_none();
        let edges = edges_of_door(d);
        if clear {
            doors.extend(edges)
        } else {
            closed.extend(edges)
        }
    }
    let start = spawn_cell(&scene.world.spawns[0]);
    let mut seen = vec![false; contract::MAP_CELL_COUNT];
    seen[start.generator_index()] = true;
    let mut queue = VecDeque::from([start]);
    while let Some(cell) = queue.pop_front() {
        for side in SIDES {
            let Some(next) = cell.neighbor(side) else {
                continue;
            };
            if seen[next.generator_index()] || !graph.open(cell, side) || !graph.standable(next) {
                continue;
            }
            let key = match side {
                Side::MinX | Side::MinY => (next, side.opposite()),
                _ => (cell, side),
            };
            if closed.contains(&key) {
                continue;
            }
            if !doors.contains(&key)
                && let Some(d) = sweep(app, centre(cell, CENTRE), direction(side), 1.0)
            {
                return Err(format!("route {cell:?} -> {next:?} blocked after {d:.3} m"));
            }
            seen[next.generator_index()] = true;
            queue.push_back(next);
        }
    }
    for s in &scene.world.spawns {
        if !seen[spawn_cell(s).generator_index()] {
            return Err(format!("route to spawn {s:?}: unreachable"));
        }
        let at = world_point(s.x as i64, 0, s.y as i64) + Vec3::Y * CENTRE;
        for side in SIDES {
            if sweep(app, at, direction(side), 80.0).is_none() {
                return Err(format!(
                    "from spawn {s:?} the capsule leaves the base {side:?}"
                ));
            }
        }
    }
    Ok(())
}

fn check_all(app: &mut App, scene: &Scene, full: bool) -> Result<(), String> {
    check_registered(app, scene)?;
    check_floor(app, scene)?;
    if full {
        check_edges(app, scene)?;
        check_decor(app, scene)?;
        check_chamfers(app, scene)?;
        check_routes(app, scene)?;
    }
    check_doors(app, scene)?;
    check_spawns(app, scene)
}

/// Full checks on 16 maps (rooms in every rotation the generator picks), the cheaper ones
/// on all 130 of the stage's seeds.
#[test]
fn colliders_match_the_world() {
    let (mut spawn_ms, mut check_ms, mut step_ms, mut maps) = (0.0, 0.0, 0.0, 0.0);
    let mut boxes_ms: f64 = 0.0;
    let mut empty = physics_app(&[]);
    let started = Instant::now();
    for _ in 0..20 {
        empty.update();
    }
    let empty_step = started.elapsed().as_secs_f64() * 1000.0 / 20.0;
    let mut colliders_max = 0;
    for seed in (0..128u64).chain([u64::MAX, 716578730570696810]) {
        let scene = Scene::new(seed);
        let started = Instant::now();
        assert_eq!(static_boxes(&scene.world), scene.boxes);
        boxes_ms = boxes_ms.max(started.elapsed().as_secs_f64() * 1000.0);
        let started = Instant::now();
        let mut app = physics_app(&scene.boxes);
        spawn_ms += started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        for _ in 0..20 {
            app.update();
        }
        step_ms += started.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let started = Instant::now();
        check_all(&mut app, &scene, seed < 16).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        check_ms += started.elapsed().as_secs_f64() * 1000.0;
        colliders_max = colliders_max.max(scene.boxes.len());
        maps += 1.0;
    }
    eprintln!(
        "PHYSICS maps={maps} colliders_max={colliders_max} boxes_ms_worst={boxes_ms:.3} spawn_and_settle_ms_mean={:.2} step_ms_mean={:.3} empty_step_ms={:.3} checks_ms_mean={:.0}",
        spawn_ms / maps,
        step_ms / maps,
        empty_step,
        check_ms / maps
    );
}

/// The checks catch real faults.
#[test]
fn checks_catch_broken_colliders() {
    let scene = Scene::new(0);
    let mut app = physics_app(&scene.boxes);
    check_all(&mut app, &scene, true).unwrap();

    // A missing wall: the capsule passes a closed edge.
    let mut broken = scene.boxes.clone();
    let wall = broken
        .iter()
        .position(|b| b.kind == BoxKind::Wall && b.max[0] - b.min[0] > 2000)
        .unwrap();
    broken.remove(wall);
    let mut app = physics_app(&broken);
    let err = check_edges(&mut app, &scene).unwrap_err();
    assert!(err.contains("open=false"), "{err}");
    assert!(check_registered(&mut app, &scene).is_err());

    // A box in a doorway.
    let door = scene
        .world
        .doors
        .iter()
        .find(|d| d.kind == DoorKind::Regular)
        .unwrap();
    let mut blocked = scene.boxes.clone();
    let (x, y) = (d_i(door.x), d_i(door.y));
    blocked.push(StaticBox {
        kind: BoxKind::Wall,
        source: 0,
        min: [x - 100, 0, y - 100],
        max: [x + 100, 2200, y + 100],
        corner: None,
    });
    let mut app = physics_app(&blocked);
    assert!(
        check_doors(&mut app, &scene)
            .unwrap_err()
            .contains("blocked")
    );

    // A collider for a decorative door.
    let panel = scene.world.decor[0].footprint();
    let mut with_panel = scene.boxes.clone();
    with_panel.push(StaticBox {
        kind: BoxKind::Wall,
        source: 0,
        min: [panel.x0, 0, panel.y0],
        max: [panel.x1, 2100, panel.y1],
        corner: None,
    });
    let mut app = physics_app(&with_panel);
    assert!(check_decor(&mut app, &scene).unwrap_err().contains("panel"));

    // A collider spawned without `Transform` collapses and is not counted as registered.
    let b = scene.boxes[0];
    let mut app = physics_app(&[]);
    let bare = app
        .world_mut()
        .spawn((
            RigidBody::Static,
            b.collider(),
            Position(b.center()),
            Rotation::default(),
        ))
        .id();
    settle(&mut app);
    let aabb = *app.world().get::<ColliderAabb>(bare).unwrap();
    assert!(!collider_registered(&b, &aabb), "{aabb:?}");

    // Stage 3.9: a one-cell gap in a floor at a chunk seam (map x = 16, 32 or 48 m).
    let mut gap = scene.boxes.clone();
    let (floor, seam) = gap
        .iter()
        .enumerate()
        .find_map(|(i, b)| {
            [16_000, 32_000, 48_000]
                .into_iter()
                .find(|&seam| b.kind == BoxKind::Floor && b.min[0] < seam && b.max[0] > seam + 1000)
                .map(|seam| (i, seam))
        })
        .expect("a floor across a seam");
    let mut right = gap[floor];
    gap[floor].max[0] = seam;
    right.min[0] = seam + 1000;
    gap.push(right);
    let mut app = physics_app(&gap);
    let err = check_floor(&mut app, &scene).unwrap_err();
    assert!(err.starts_with("floor at"), "{err}");

    // Stage 3.9: a box across a corridor breaks a route; without walls the capsule leaves.
    let mut app = physics_app(&scene.boxes);
    check_routes(&mut app, &scene).unwrap();
    let graph = PassageGraph::new(&scene.map);
    let corridor = Cell::all()
        .find(|&c| {
            graph.is_floor(c)
                && scene.map.grid[c.generator_index()] == contract::code::CORRIDOR
                && SIDES.iter().all(|&side| graph.open(c, side))
        })
        .expect("an open corridor cell");
    let (cx, cy) = corridor.xy();
    let (x, z) = (cx as i64 * 1000 + 500, cy as i64 * 1000 + 500);
    let mut blocked = scene.boxes.clone();
    blocked.push(StaticBox {
        kind: BoxKind::Wall,
        source: 0,
        min: [x - 450, 0, z - 450],
        max: [x + 450, 2200, z + 450],
        corner: None,
    });
    let mut app = physics_app(&blocked);
    let err = check_routes(&mut app, &scene).unwrap_err();
    assert!(err.contains("blocked"), "{err}");
    let walls: Vec<_> = scene
        .boxes
        .iter()
        .copied()
        .filter(|b| b.kind != BoxKind::Wall)
        .collect();
    let mut app = physics_app(&walls);
    let err = check_routes(&mut app, &scene).unwrap_err();
    assert!(err.contains("leaves the base"), "{err}");
}

fn d_i(v: u32) -> i64 {
    v as i64
}

/// Ten maps in a row in one app: colliders of the old generation go, the new ones come, and
/// nothing accumulates.
#[test]
fn colliders_follow_generations() {
    let mut app = lifecycle_app(test_settings());
    let mut entities = Vec::new();
    for round in 1..=10u32 {
        let generation = run_until_ready(&mut app);
        assert_eq!(generation, round);
        let expected = app
            .world()
            .resource::<MatchMap>()
            .published()
            .unwrap()
            .physics
            .len();
        let world = app.world_mut();
        let colliders: Vec<u32> = world
            .query::<&MapCollider>()
            .iter(world)
            .map(|c| c.generation)
            .collect();
        assert_eq!(colliders.len(), expected);
        assert!(colliders.iter().all(|&g| g == generation));
        let floor = ray(&mut app, Vec3::new(0.0, 1.0, 0.0), Vec3::NEG_Y, 2.0);
        assert!(floor.is_some(), "lab floor under the map centre");
        dispose_match_map(app.world_mut());
        app.update();
        let world = app.world_mut();
        assert_eq!(world.query::<&MapCollider>().iter(world).count(), 0);
        assert_eq!(
            ray(&mut app, Vec3::new(0.0, 1.0, 0.0), Vec3::NEG_Y, 2.0),
            None
        );
        let world = app.world_mut();
        entities.push(world.query::<Entity>().iter(world).count());
    }
    assert!(
        entities.windows(2).all(|w| w[1] == w[0]),
        "entities after each disposal: {entities:?}"
    );
}

/// The real server plugin set, with Lightyear's Avian integration: colliders are registered
/// before `Ready`, queries see them, and they carry nothing for replication.
#[test]
fn server_plugins_register_colliders() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
        bevy::state::app::StatesPlugin,
        lightyear::prelude::server::ServerPlugins::default(),
    ))
    .insert_resource(test_settings())
    .add_plugins(MapPlugin)
    .add_plugins(doppely::SharedPlugin);
    app.finish();
    app.cleanup();
    run_until_ready(&mut app);
    let world = app.world_mut();
    let colliders: Vec<Entity> = world
        .query_filtered::<Entity, With<MapCollider>>()
        .iter(world)
        .collect();
    assert!(colliders.len() > 100);
    for &e in &colliders {
        let entity = app.world().entity(e);
        assert!(
            !entity.contains::<Replicate>(),
            "static collider replicated"
        );
        assert!(entity.contains::<ColliderAabb>());
    }
    // The lab is in the middle of every map.
    assert!(ray(&mut app, Vec3::new(0.0, 1.0, 0.0), Vec3::NEG_Y, 2.0).is_some());
}

/// Dumps colliders and capsule results of two maps as `PHYSICSJSON` lines for the report's
/// pictures: `cargo test --bin server --features server physics_dump -- --ignored --nocapture`.
#[test]
#[ignore]
fn physics_dump() {
    for seed in [0u64, 1] {
        let scene = Scene::new(seed);
        let mut app = physics_app(&scene.boxes);
        let graph = PassageGraph::new(&scene.map);
        let mut sweeps = Vec::new();
        for cell in Cell::all().filter(|&c| graph.is_floor(c)) {
            for side in [Side::MinX, Side::MaxX, Side::MinY, Side::MaxY] {
                let hit = sweep(&mut app, centre(cell, CENTRE), direction(side), 1.0);
                sweeps.push(serde_json::json!([
                    cell.x,
                    cell.y,
                    format!("{side:?}"),
                    hit.is_none()
                ]));
            }
        }
        let doors: Vec<_> = scene
            .world
            .doors
            .iter()
            .map(|d| {
                let (c, n, _) = door_frame(d);
                let pass = sweep(&mut app, c - n * 0.5 + Vec3::Y * CENTRE, n, 1.0).is_none();
                serde_json::json!([d.x, d.y, format!("{:?}", d.side), d.width, pass])
            })
            .collect();
        let json = serde_json::json!({
            "seed": seed,
            "digest": wire::hex(&doppely::map::physics::digest(&scene.boxes)),
            "boxes": scene.boxes.iter()
                .map(|b| (format!("{:?}", b.kind), [b.min[0], b.min[2], b.max[0], b.max[2]]))
                .collect::<Vec<_>>(),
            "decor": scene.world.decor.iter().map(|d| {
                let r = d.footprint();
                [r.x0, r.y0, r.x1, r.y1]
            }).collect::<Vec<_>>(),
            "spawns": scene.world.spawns.iter().map(|s| [s.x, s.y]).collect::<Vec<_>>(),
            "sweeps": sweeps,
            "doors": doors,
        });
        println!("PHYSICSJSON {json}");
    }
}

/// Stage 3.9: the extended series before delivery (`local.py extended`): the checks of the quick
/// tests — generation, validation, capsule, design rules, world, colliders and every physics
/// check including routes — on `DOPPELY_SEEDS` maps (default 1000) spread over the whole u64
/// range, plus 0, u64::MAX and the seed of the manual run. Failures are collected with seed and
/// reason (also into logs/), not stopped at the first one.
#[test]
#[ignore = "extended series: local.py extended"]
fn extended_series() {
    let count: u64 = std::env::var("DOPPELY_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let settings = test_settings();
    let (mut layouts, mut routes) = (HashSet::new(), HashSet::new());
    let mut failures = Vec::new();
    let started = Instant::now();
    let seeds: Vec<u64> = (0..count)
        .map(spread_seed)
        .chain([0, u64::MAX, 716578730570696810])
        .collect();
    for &seed in &seeds {
        let one = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            extended_one(&settings, seed)
        }));
        match one {
            Ok(Ok((layout, route))) => {
                layouts.insert(layout);
                routes.insert(route);
            }
            Ok(Err(e)) => failures.push(format!("seed {seed}: {e}")),
            Err(panic) => {
                let text = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                failures.push(format!("seed {seed}: panic: {text}"));
            }
        }
    }
    let n = seeds.len();
    eprintln!(
        "EXTENDED maps={n} ok={} failed={} layouts={} routes={} elapsed_s={:.0}",
        n - failures.len(),
        failures.len(),
        layouts.len(),
        routes.len(),
        started.elapsed().as_secs_f64()
    );
    if !failures.is_empty() {
        let path = format!("../logs/extended-failures-{count}.txt");
        let _ = std::fs::write(&path, failures.join("\n"));
        panic!(
            "{} of {n} maps failed (see {path}):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
    // Diversity: different seeds give different maps and corridor routes.
    assert!(
        layouts.len() * 10 >= n * 9,
        "only {} layouts",
        layouts.len()
    );
    assert!(routes.len() * 2 >= n, "only {} routes", routes.len());
}

/// Seeds spread over the whole u64 range (splitmix64).
fn spread_seed(i: u64) -> u64 {
    let mut z = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn extended_one(settings: &MapSettings, seed: u64) -> Result<(u64, u64), String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let generated = MapGenerator::generate(settings, seed)?;
    let map = generated.description(settings);
    map.validate().map_err(|e| format!("{e:?}"))?;
    doppely::map::passage::check_capsule(&map).map_err(|e| format!("capsule: {e:?}"))?;
    check_design(&generated, &map);
    let world = WorldDescription::build(&map).map_err(|e| format!("world: {e:?}"))?;
    let boxes = static_boxes(&world);
    let scene = Scene { map, world, boxes };
    let mut app = physics_app(&scene.boxes);
    check_all(&mut app, &scene, true)?;
    let hash = |value: &dyn Fn(&mut DefaultHasher)| {
        let mut h = DefaultHasher::new();
        value(&mut h);
        h.finish()
    };
    let layout = hash(&|h| scene.map.grid.hash(h));
    let route = hash(&|h| format!("{:?}", generated.zones).hash(h));
    Ok((layout, route))
}
