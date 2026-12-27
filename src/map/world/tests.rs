use std::collections::HashSet;

use super::super::tests::sample;
use super::audit::{check_against_passages, check_stations, check_world, covering};
use super::*;
use crate::map::{GridSegment, MockDoor, wire};

const GOLDEN_COUNTS: [usize; 7] = [10, 41, 5, 2, 16, 9, 18];
const GOLDEN_WORLD_DIGEST: &str =
    "979762601d3396e1f5819d63fdacb9dbd480085b87ec58c0ee68165e920e549c";

fn c(x: usize, y: usize) -> Cell {
    Cell::new(x, y).unwrap()
}

fn built(map: &MapDescription) -> WorldDescription {
    map.validate().expect("test map is valid");
    WorldDescription::build(map).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn sample_world_is_complete_and_golden() {
    let map = sample();
    let world = built(&map);
    check_world(&map, &world);
    check_against_passages(&map, &world);
    check_stations(&map, &world);
    assert_eq!(world.counts(), GOLDEN_COUNTS);
    assert_eq!(wire::hex(&world.digest()), GOLDEN_WORLD_DIGEST);
}

#[test]
fn walls_follow_spaces_not_ids() {
    let world = built(&sample());
    // Inside the 3-wide link corridor: no wall between its cells.
    assert!(covering(&world, Axis::Y, 29, 20).is_empty());
    assert!(covering(&world, Axis::X, 20, 28).is_empty());
    // The partition inside room 5 stands although both sides are room 5.
    let partition = covering(&world, Axis::X, 12, 26);
    assert_eq!(partition.len(), 1);
    assert_eq!(partition[0].kind, PieceKind::Partition);
    assert_eq!(partition[0].owners, [Owner::Room(5), Owner::Room(5)]);
    // Corridor beside the lab: the lab wall is owned by the lab inside, corridor outside.
    let lab_wall = covering(&world, Axis::Y, 24, 37);
    assert_eq!(lab_wall[0].owners, [Owner::Void, Owner::Room(3)]);
    let main = covering(&world, Axis::X, 40, 12);
    assert_eq!(main[0].owners, [Owner::Void, Owner::MainCorridor]);
    assert_eq!(main[0].surface(1), Surface::Wall(Owner::MainCorridor));
    // A merged wall crosses chunk seams (line 16 and 32 are seams of x/y) in one piece.
    assert!(world.pieces.iter().any(|p| p.axis == Axis::Y
        && p.from < 16_000
        && p.to > 16_000
        && p.kind == PieceKind::Wall));
}

#[test]
fn doors_have_frames_and_the_exit_is_closed() {
    let world = built(&sample());
    let exit = world
        .doors
        .iter()
        .find(|d| d.kind == DoorKind::MainExit)
        .unwrap();
    assert_eq!((exit.width, exit.height), (1200, 2200));
    let fill: Vec<_> = world
        .pieces
        .iter()
        .filter(|p| p.kind == PieceKind::ExitDoor)
        .collect();
    assert_eq!(fill.len(), 1);
    assert_eq!((fill[0].bottom, fill[0].top), (0, DOOR_HEIGHT_MM));
    assert_eq!(fill[0].to - fill[0].from, 1200);
    assert_eq!(fill[0].surface(0), Surface::ExitDoor);
    // Lab entrance from the main corridor: three cells, 2.2 × 2.2 m.
    let lab = world
        .doors
        .iter()
        .find(|d| d.room == 3 && d.side == Side::MinX)
        .unwrap();
    assert_eq!((lab.width, lab.height), (2200, 2200));
    assert_eq!((lab.x, lab.y), (24_000, 42_500));
}

#[test]
fn spawn_points_face_each_other() {
    let map = sample();
    let world = built(&map);
    let lab: Vec<_> = world.spawns.iter().filter(|s| s.room == 3).collect();
    // The lab is 15 × 15 at (24, 36): rows along the main corridor's axis (X), 1 m either side
    // of the centre (31.5, 43.5), 1.5 m apart — exactly as planned.
    let ideal: Vec<_> = ideal_spawns(&map)
        .unwrap()
        .into_iter()
        .filter(|s| s.room == 3)
        .collect();
    let mut lab_sorted = lab.iter().map(|s| **s).collect::<Vec<_>>();
    let mut ideal_sorted = ideal.clone();
    lab_sorted.sort_by_key(|s| (s.x, s.y));
    ideal_sorted.sort_by_key(|s| (s.x, s.y));
    assert_eq!(lab_sorted, ideal_sorted);
    assert!(
        lab.iter()
            .all(|s| (s.y == 42_500 && s.facing == 2) || (s.y == 44_500 && s.facing == 6))
    );
    let xs: HashSet<u32> = lab.iter().map(|s| s.x).collect();
    assert_eq!(xs, HashSet::from([29_250, 30_750, 32_250, 33_750]));
    assert!((lab[0].direction().length() - 1.0).abs() < 1e-6);
}

#[test]
fn spawn_rules_reject_bad_places() {
    let map = sample();
    let world = built(&map);
    let zones = assembly_zones(&map).unwrap();
    let (_, lab) = zones.iter().find(|(room, _)| *room == 3).unwrap();
    let probe = ZoneProbe::new(*lab, &world);
    assert_eq!(probe.reject(31_500, 43_500), None);
    assert_eq!(
        probe.reject(24_100, 43_500),
        Some("capsule leaves the zone")
    );
    // Next to the lab's west doorway (x = 24 m, y 41.4–43.6 m).
    assert_eq!(probe.reject(25_000, 42_500), Some("too close to a doorway"));
    // Room 5's hall above the partition at y = 12 m (wall face at 12.05 m).
    let (_, hall) = zones.iter().find(|(room, _)| *room == 5).unwrap();
    let probe = ZoneProbe::new(*hall, &world);
    assert_eq!(
        probe.reject(25_000, 12_300),
        Some("capsule leaves the zone")
    );
    assert_eq!(
        probe.reject(25_000, 12_390),
        Some("capsule touches a wall or panel")
    );
    assert_eq!(probe.reject(25_000, 12_420), None);
}

#[test]
fn world_ignores_list_order() {
    let mut map = sample();
    let world = built(&map);
    map.rooms.reverse();
    map.doors.reverse();
    map.zones.rotate_left(1);
    map.mock_doors.reverse();
    assert_eq!(built(&map).digest(), world.digest());
    let mut canonical = sample();
    wire::canonical_order(&mut canonical);
    assert_eq!(built(&canonical), world);
}

#[test]
fn world_point_matches_cell_coordinates() {
    for v in [0usize, 15, 16, 31, 32, 47, 48, 63] {
        for w in [0usize, 16, 33, 63] {
            let cell = c(v, w);
            let (x, y) = (v as i64 * 1000 + 500, w as i64 * 1000 + 500);
            assert_eq!(world_point(x, 0, y), cell.world_center());
            assert_eq!(
                world_point(x + 500, 0, y),
                cell.world_edge_center(Side::MaxX)
            );
            assert_eq!(
                world_point(x, 0, y - 500),
                cell.world_edge_center(Side::MinY)
            );
            assert_eq!(Cell::from_world(world_point(x, 0, y)), Some(cell));
        }
    }
    assert_eq!(world_point(0, 3000, 64_000), Vec3::new(-32.0, 3.0, 32.0));
}

#[test]
fn broken_maps_are_refused() {
    // A toilet door on a doorway has no wall behind it.
    let mut map = sample();
    map.mock_doors.push(MockDoor {
        kind: MockDoorKind::ToiletDoor,
        segment: GridSegment::edge(c(29, 14), Side::MaxY),
    });
    assert_eq!(WorldDescription::build(&map), Err(WorldError::MockDoor(2)));
    // A section door with no hall on either side.
    let mut map = sample();
    map.mock_doors[0].segment = GridSegment::edge(c(5, 41), Side::MinY);
    assert_eq!(WorldDescription::build(&map), Err(WorldError::MockDoor(0)));
    // A door whose room is missing.
    let mut map = sample();
    map.doors[0].room = 9;
    assert_eq!(WorldDescription::build(&map), Err(WorldError::Door(0)));
    // An assembly zone outside every room.
    let mut map = sample();
    map.zones[2].rect.x = 0;
    assert!(matches!(
        WorldDescription::build(&map),
        Err(WorldError::Zone(_))
    ));
}
