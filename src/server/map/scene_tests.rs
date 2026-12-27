//! Stage 3.7: the client's scene plan checked against the server's colliders on the stage's
//! 130 maps. The scene itself is drawn only by the window client.

use std::time::Instant;

use bevy::math::Vec3;

use doppely::map::physics::static_boxes;
use doppely::map::scene::{
    Batch, Look, Shape, area_of, batches, scene_plan, viewpoint_is_clear, viewpoints,
};
use doppely::map::world::WorldDescription;

use super::tests::{generate, test_settings};

/// Does the segment `a → b` pass through the box (slab method)?
fn crosses(a: Vec3, b: Vec3, min: Vec3, max: Vec3) -> bool {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for i in 0..3 {
        if d[i].abs() < 1e-6 {
            if a[i] < min[i] || a[i] > max[i] {
                return false;
            }
        } else {
            let (mut n, mut f) = ((min[i] - a[i]) / d[i], (max[i] - a[i]) / d[i]);
            if n > f {
                std::mem::swap(&mut n, &mut f);
            }
            t0 = t0.max(n);
            t1 = t1.min(f);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

fn close(a: Vec3, b: Vec3) -> bool {
    (a - b).abs().max_element() <= 0.001
}

/// Stage 3.9: the quads of one block, vertices `at..at + n` of a batch. Every triangle winds
/// counter-clockwise as seen along its normal (front faces survive back-face culling), the
/// vertex normals of a quad agree with it, and a cube's faces look away from its centre.
fn check_faces(batch: &Batch, at: usize, n: usize) -> Result<(), String> {
    let p = |i: u32| Vec3::from_array(batch.positions[i as usize]);
    let centre = (at..at + n).map(|i| p(i as u32)).sum::<Vec3>() / n as f32;
    for quad in at / 4..(at + n) / 4 {
        let normal = Vec3::from_array(batch.normals[quad * 4]);
        if (quad * 4..quad * 4 + 4).any(|v| Vec3::from_array(batch.normals[v]) != normal) {
            return Err(format!("quad {quad}: vertex normals differ"));
        }
        for tri in batch.indices[quad * 6..quad * 6 + 6].chunks(3) {
            let geometric = (p(tri[1]) - p(tri[0]))
                .cross(p(tri[2]) - p(tri[0]))
                .normalize();
            if geometric.dot(normal).is_nan() || geometric.dot(normal) <= 0.999 {
                return Err(format!("quad {quad}: winds {geometric}, normal {normal}"));
            }
        }
        let middle = (quad * 4..quad * 4 + 4).map(|v| p(v as u32)).sum::<Vec3>() / 4.0;
        if n > 4 && (middle - centre).dot(normal) <= 0.0 {
            return Err(format!("quad {quad}: normal {normal} looks into the block"));
        }
    }
    Ok(())
}

#[test]
fn scene_matches_the_colliders() {
    let settings = test_settings();
    let (mut worst_ms, mut blocks_max): (f64, usize) = (0.0, 0);
    let mut cleared = [0usize; 8];
    for seed in (0..128u64).chain([u64::MAX, 716578730570696810]) {
        let map = generate(&settings, seed).description(&settings);
        let world = WorldDescription::build(&map).unwrap();
        let started = Instant::now();
        let plan = scene_plan(&world);
        let views = viewpoints(&world);
        worst_ms = worst_ms.max(started.elapsed().as_secs_f64() * 1000.0);
        let boxes = static_boxes(&world);
        let marks = world.stations.iter().filter(|s| !s.kind.solid()).count();
        assert_eq!(
            plan.len(),
            boxes.len() + world.decor.len() + marks + world.spawns.len(),
            "seed {seed}"
        );
        blocks_max = blocks_max.max(plan.len());
        for (block, b) in plan.iter().zip(&boxes) {
            if block.shape == Shape::CeilingPlane {
                assert!(!block.solid && block.look == Look::Ceiling);
                assert!((block.min.y - 3.0).abs() < 0.001 && block.min.y == block.max.y);
                assert!(close(block.min.with_y(0.0), b.world_min().with_y(0.0)));
                assert!(close(block.max.with_y(0.0), b.world_max().with_y(0.0)));
            } else {
                assert!(
                    block.solid && block.shape == b.corner.map_or(Shape::Cube, Shape::Wedge),
                    "seed {seed}: {block:?}"
                );
                assert!(
                    close(block.min, b.world_min()) && close(block.max, b.world_max()),
                    "seed {seed}: {block:?} vs {b:?}"
                );
            }
        }
        let rest = &plan[boxes.len()..];
        assert!(rest.iter().all(|b| !b.solid));
        assert!(
            rest[world.decor.len() + marks..]
                .iter()
                .all(|b| b.shape == Shape::Marker)
        );
        assert_eq!(
            views,
            viewpoints(&world),
            "seed {seed}: viewpoints not repeatable"
        );
        assert_eq!(views.len(), 8);
        for (i, v) in views.iter().enumerate() {
            if v.inside {
                assert!(
                    viewpoint_is_clear(&world, v),
                    "seed {seed}: {v:?} in a wall or off the floor"
                );
                // Nothing solid between the eye and what the point looks at.
                let end = v.target - (v.target - v.eye).normalize() * 0.3;
                let blocker = plan
                    .iter()
                    .find(|b| b.solid && b.min.y >= 0.0 && crosses(v.eye, end, b.min, b.max));
                assert!(
                    blocker.is_none(),
                    "seed {seed}: {} blocked by {blocker:?}",
                    v.name
                );
                cleared[i] += 1;
            }
            assert!((v.target - v.eye).length() > 1.0, "seed {seed}: {v:?}");
        }
    }
    eprintln!(
        "SCENE maps=130 blocks_max={blocks_max} plan_ms_worst={worst_ms:.3} inside_views={cleared:?}"
    );
    // Every inspection point except the overview and the seam is a real inside view on every map.
    assert!(
        cleared[1..6].iter().chain(&cleared[7..]).all(|&n| n == 130),
        "{cleared:?}"
    );
}

/// Stage 3.8: the merged scene draws exactly the blocks of the plan, solid parts to 1 mm.
#[test]
fn batches_match_the_blocks() {
    let settings = test_settings();
    let (mut worst_ms, mut batches_max, mut blocks_max) = (0.0f64, 0usize, 0usize);
    for seed in (0..128u64).chain([u64::MAX, 716578730570696810]) {
        let map = generate(&settings, seed).description(&settings);
        let world = WorldDescription::build(&map).unwrap();
        let plan = scene_plan(&world);
        let started = Instant::now();
        let merged = batches(&plan);
        worst_ms = worst_ms.max(started.elapsed().as_secs_f64() * 1000.0);
        let drawn: Vec<_> = plan.iter().filter(|b| b.shape != Shape::Marker).collect();
        assert_eq!(merged.iter().map(|b| b.blocks).sum::<usize>(), drawn.len());
        batches_max = batches_max.max(merged.len());
        blocks_max = blocks_max.max(drawn.len());
        for batch in &merged {
            let mine = drawn
                .iter()
                .filter(|b| b.look == batch.look && area_of(b.center()) == batch.area);
            let mut at = 0;
            for block in mine {
                let n = match block.shape {
                    Shape::CeilingPlane => 4,
                    Shape::Wedge(_) => 20,
                    _ => 24,
                };
                let corners = &batch.positions[at..at + n];
                let min = corners
                    .iter()
                    .fold(Vec3::MAX, |m, c| m.min(Vec3::from_array(*c)));
                let max = corners
                    .iter()
                    .fold(Vec3::MIN, |m, c| m.max(Vec3::from_array(*c)));
                assert!(
                    close(min, block.min) && close(max, block.max),
                    "seed {seed}: {block:?} drawn as {min}..{max}"
                );
                check_faces(batch, at, n).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                at += n;
            }
            assert_eq!(at, batch.positions.len(), "seed {seed}: extra vertices");
            assert_eq!(batch.normals.len(), at);
            assert_eq!(batch.indices.len() / 6 * 4, at);
            assert!(batch.indices.iter().all(|&i| (i as usize) < at));
        }
        // Nothing transparent shares a mesh with something opaque.
        assert!(
            merged
                .iter()
                .all(|b| b.look.transparent() == (b.look == Look::Glass))
        );
    }
    eprintln!(
        "BATCHES maps=130 blocks_max={blocks_max} batches_max={batches_max} merge_ms_worst={worst_ms:.3}"
    );
}

/// Stage 3.9: the face check catches a reversed triangle and a flipped normal.
#[test]
fn face_check_catches_wrong_normals() {
    let settings = test_settings();
    let map = generate(&settings, 0).description(&settings);
    let world = WorldDescription::build(&map).unwrap();
    let merged = batches(&scene_plan(&world));
    let good = merged.iter().find(|b| b.positions.len() >= 24).unwrap();
    check_faces(good, 0, 24).unwrap();
    let mut reversed = good.clone();
    reversed.indices.swap(1, 2);
    assert!(check_faces(&reversed, 0, 24).unwrap_err().contains("winds"));
    let mut flipped = good.clone();
    for normal in &mut flipped.normals[..4] {
        *normal = (-Vec3::from_array(*normal)).to_array();
    }
    assert!(check_faces(&flipped, 0, 24).is_err());
    let mut inward = good.clone();
    for (position, normal) in inward.positions[..4].iter_mut().zip(&inward.normals[..4]) {
        let moved = Vec3::from_array(*position) - 10.0 * Vec3::from_array(*normal);
        *position = moved.to_array();
    }
    assert!(
        check_faces(&inward, 0, 24)
            .unwrap_err()
            .contains("into the block")
    );
}

#[test]
fn surfaces_are_distinguishable() {
    let looks = [
        Look::CorridorFloor,
        Look::MainFloor,
        Look::Ceiling,
        Look::Wall,
        Look::Partition,
        Look::Glass,
        Look::Frame,
        Look::ExitDoor,
        Look::SectionDoor,
        Look::ToiletDoor,
        Look::RoomDoor,
        Look::Spawn,
    ];
    let colors: Vec<_> = looks
        .iter()
        .chain(&(2..=13).map(Look::RoomFloor).collect::<Vec<_>>())
        .map(|l| {
            let c = l.color().to_srgba();
            [c.red, c.green, c.blue, c.alpha].map(|v| (v * 255.0).round() as u8)
        })
        .collect();
    for (i, a) in colors.iter().enumerate() {
        for b in &colors[i + 1..] {
            assert_ne!(a, b);
        }
    }
    assert!(Look::Glass.transparent() && !Look::Wall.transparent());
}
