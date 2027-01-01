//! Checks of a built world against its map (stage 3.5), shared by the library tests and the
//! server's tests over generated maps. They panic on the first failure, like assertions.

use std::collections::{HashMap, HashSet, VecDeque};

use super::*;
use crate::map::stations::{Grid, reaches};

fn c(x: usize, y: usize) -> Cell {
    Cell::new(x, y).unwrap()
}

/// Whether every spawn point is exactly where the plan puts it (no fallback was needed).
pub fn planned_spawns(map: &MapDescription, world: &WorldDescription) -> bool {
    let mut ideal = ideal_spawns(map).unwrap();
    let mut got = world.spawns.clone();
    ideal.sort_by_key(|s| (s.room, s.x, s.y));
    got.sort_by_key(|s| (s.room, s.x, s.y));
    ideal == got
}

/// Wall-type pieces (not door parts) whose run covers the whole edge.
pub fn covering(world: &WorldDescription, axis: Axis, line: u8, at: u8) -> Vec<Piece> {
    let (from, to) = (at as i32 * 1000, (at as i32 + 1) * 1000);
    world
        .pieces
        .iter()
        .filter(|p| {
            p.axis == axis
                && p.line == line
                && p.from <= from
                && p.to >= to
                && matches!(
                    p.kind,
                    PieceKind::Wall | PieceKind::Partition | PieceKind::Glass
                )
        })
        .copied()
        .collect()
}

/// Checks shared by the sample and every generated map.
pub fn check_world(map: &MapDescription, world: &WorldDescription) {
    let graph = PassageGraph::new(map);

    // Floors: every floor cell exactly once, nothing else; ceilings mirror floors.
    let mut covered = vec![0u8; crate::map::MAP_CELL_COUNT];
    let floors: Vec<_> = world
        .slabs
        .iter()
        .filter(|s| s.level == Level::Floor)
        .collect();
    let ceilings: Vec<_> = world
        .slabs
        .iter()
        .filter(|s| s.level == Level::Ceiling)
        .collect();
    assert_eq!(floors.len(), ceilings.len());
    for slab in &floors {
        assert!(slab.x0 < slab.x1 && slab.y0 < slab.y1);
        for x in slab.x0 / 1000..slab.x1 / 1000 {
            for y in slab.y0 / 1000..slab.y1 / 1000 {
                covered[c(x as usize, y as usize).generator_index()] += 1;
            }
        }
        assert!(ceilings.iter().any(|t| (t.owner, t.x0, t.y0, t.x1, t.y1)
            == (slab.owner, slab.x0, slab.y0, slab.x1, slab.y1)
            && t.height() == CEILING_MM));
    }
    for cell in Cell::all() {
        let want = u8::from(graph.is_floor(cell));
        assert_eq!(covered[cell.generator_index()], want, "floor at {cell:?}");
    }

    // Edges: a closed edge next to floor has exactly one wall; open edges and doors none.
    let door_edges: HashSet<(Axis, u8, u8)> = map
        .doors
        .iter()
        .filter(|d| d.kind != DoorKind::Decorative)
        .flat_map(|d| {
            let room = map.room(d.room).unwrap();
            d.inside_cells(room.rect)
                .unwrap()
                .into_iter()
                .map(move |cell| edge_place(cell, d.side))
        })
        .collect();
    for axis in [Axis::X, Axis::Y] {
        for line in 0..=64u8 {
            for at in 0..64u8 {
                let pair = sides(axis, line, at);
                let floor = pair.iter().any(|c| c.is_some_and(|c| graph.is_floor(c)));
                let side = if axis == Axis::X {
                    Side::MaxY
                } else {
                    Side::MaxX
                };
                let open = pair[0].is_some_and(|c| graph.open(c, side));
                let door = door_edges.contains(&(axis, line, at));
                let walls = covering(world, axis, line, at).len();
                let expected = usize::from(floor && !open && !door);
                assert_eq!(walls, expected, "{axis:?} line {line} at {at}");
            }
        }
    }

    // Doors: anchors, jambs, lintel; the exit is closed.
    let doors: Vec<_> = map
        .doors
        .iter()
        .filter(|d| d.kind != DoorKind::Decorative)
        .collect();
    assert_eq!(world.doors.len(), doors.len());
    for anchor in &world.doors {
        let expected = super::super::passage::door_opening_mm(
            doors
                .iter()
                .find(|d| d.room == anchor.room && d.side == anchor.side)
                .unwrap()
                .width,
        );
        assert_eq!(anchor.width, expected);
        assert!([1200, 2200, 3200].contains(&anchor.width), "{anchor:?}");
        assert_eq!(anchor.height, DOOR_HEIGHT_MM);
    }
    let count = |kind| world.pieces.iter().filter(|p| p.kind == kind).count();
    assert_eq!(count(PieceKind::Jamb), 2 * doors.len());
    assert_eq!(count(PieceKind::Lintel), doors.len());
    let exits = doors
        .iter()
        .filter(|d| d.kind == DoorKind::MainExit)
        .count();
    assert_eq!(count(PieceKind::ExitDoor), exits);
    for p in world.pieces.iter().filter(|p| p.kind == PieceKind::Jamb) {
        // A jamb at a corner also closes the corner (half a wall thickness more).
        let len = p.to - p.from;
        assert!(
            len == DOOR_JAMB_MM as i32 || len == DOOR_JAMB_MM as i32 + 50,
            "{p:?}"
        );
    }
    for p in world.pieces.iter().filter(|p| p.kind == PieceKind::Lintel) {
        assert_eq!((p.bottom, p.top), (DOOR_HEIGHT_MM, CEILING_MM));
    }
    assert!(world.pieces.iter().all(Piece::solid));

    // Decor: never solid, thin, and a wall stands right behind it.
    assert_eq!(
        world.decor.len(),
        map.mock_doors.len()
            + map
                .doors
                .iter()
                .filter(|d| d.kind == DoorKind::Decorative)
                .count()
    );
    for d in &world.decor {
        assert!(!d.solid());
        let f = d.footprint();
        assert!(f.x1 - f.x0 <= DECOR_DEPTH_MM as i64 || f.y1 - f.y0 <= DECOR_DEPTH_MM as i64);
        let at = ((d.from + d.to) / 2 / 1000) as u8;
        assert_eq!(covering(world, d.axis, d.line, at).len(), 1, "{d:?}");
    }

    // Corners: where walls along X and Y meet, the 100 × 100 mm square around the grid
    // point is solid.
    let solid: Vec<Rect> = world
        .pieces
        .iter()
        .filter(|p| p.top == CEILING_MM && p.bottom == 0)
        .map(Piece::footprint)
        .collect();
    let inside = |x: i64, y: i64| solid.iter().any(|r| r.distance_sq(x, y) == 0);
    let mut vertices: HashMap<(i64, i64), [bool; 2]> = HashMap::new();
    for p in world.pieces.iter().filter(|p| p.full_height()) {
        let line = p.line as i64 * 1000;
        for end in [p.from as i64, p.to as i64] {
            let end = (end + 500).div_euclid(1000) * 1000;
            let key = if p.axis == Axis::X {
                (end, line)
            } else {
                (line, end)
            };
            vertices.entry(key).or_default()[axis_code(p.axis) as usize] = true;
        }
    }
    for ((x, y), axes) in vertices {
        if axes == [true, true] {
            for (dx, dy) in [(-25, -25), (25, -25), (-25, 25), (25, 25)] {
                assert!(inside(x + dx, y + dy), "corner gap at ({x}, {y})");
            }
        }
    }

    // Cut corners: solid pieces stand along both outer walls, their cells are corridor.
    for chamfer in &world.chamfers {
        for cell in chamfer.cells() {
            assert_eq!(map.cell(cell), code::CORRIDOR, "{chamfer:?}");
            assert!(!graph.standable(cell));
        }
        for k in [500, 1500, 2500] {
            let along = |corner: u32, i: usize| corner as i64 + chamfer.inward[i] as i64 * k;
            let (x, y) = (chamfer.x as i64, chamfer.y as i64);
            assert!(inside(along(chamfer.x, 0), y) && inside(x, along(chamfer.y, 1)));
        }
    }

    // Spawns: one per private door in barracks, eight in other assembly zones.
    let zones = assembly_zones(map).unwrap();
    assert_eq!(
        world.spawns.len(),
        zones
            .iter()
            .map(|(room, _)| spawn_count(map, *room))
            .sum::<usize>()
    );
    for (room, area) in zones {
        let probe = ZoneProbe::new(area, world);
        let points: Vec<_> = world.spawns.iter().filter(|s| s.room == room).collect();
        assert_eq!(points.len(), spawn_count(map, room));
        if spawn_count(map, room) == BARRACKS_SPAWNS {
            let ideal = private_spawns(map, room).unwrap();
            assert!(
                ideal.iter().all(|p| points.contains(&p)),
                "private door spawns displaced"
            );
        }
        for (i, s) in points.iter().enumerate() {
            assert_eq!(probe.reject(s.x as i64, s.y as i64), None, "{s:?}");
            assert!(points[..i].iter().all(|o| {
                let (dx, dy) = (o.x as i64 - s.x as i64, o.y as i64 - s.y as i64);
                dx * dx + dy * dy >= (SPAWN_SPACING_MM as i64).pow(2)
            }));
            assert!(s.facing < 8 && s.facing % 2 == 0);
        }
    }
}

/// Cells whose centre a capsule reaches from the first assembly zone, through the world's
/// solid pieces (optionally also decor) on a 100 mm raster of the whole map.
pub fn world_reach(map: &MapDescription, world: &WorldDescription, decor: bool) -> Vec<bool> {
    let reached = raster(
        map,
        world,
        walls(world).chain(world.decor.iter().filter(|_| decor).map(Decor::footprint)),
    );
    let pixel = |cell: Cell| (cell.x as usize * 10 + 5) * N + cell.y as usize * 10 + 5;
    Cell::all().map(|cell| reached[pixel(cell)]).collect()
}

fn walls(world: &WorldDescription) -> impl Iterator<Item = Rect> {
    world
        .pieces
        .iter()
        .filter(|p| p.bottom < PROBE_HEIGHT_MM)
        .map(Piece::footprint)
}

const STEP: i64 = 100;
const N: usize = 640;

/// Where a capsule gets from the first assembly zone around `rects`, `x * N + y`.
fn raster(
    map: &MapDescription,
    world: &WorldDescription,
    rects: impl Iterator<Item = Rect>,
) -> Vec<bool> {
    let radius = CAPSULE_RADIUS_MM as i64;
    let mut blocked = vec![false; N * N];
    for r in rects {
        let lo = |v: i64| ((v - radius) / STEP - 1).clamp(0, N as i64) as usize;
        let hi = |v: i64| ((v + radius) / STEP + 2).clamp(0, N as i64) as usize;
        for i in lo(r.x0)..hi(r.x1) {
            for j in lo(r.y0)..hi(r.y1) {
                let (x, y) = (i as i64 * STEP + STEP / 2, j as i64 * STEP + STEP / 2);
                if r.distance_sq(x, y) < radius * radius {
                    blocked[i * N + j] = true;
                }
            }
        }
    }
    if !world.chamfers.is_empty() {
        for i in 0..N {
            for j in 0..N {
                let (x, y) = (i as i64 * STEP + STEP / 2, j as i64 * STEP + STEP / 2);
                blocked[i * N + j] |= world.chamfers.iter().any(|c| c.touches(x, y, radius));
            }
        }
    }
    // Outside the floor nobody stands: block the void too.
    let graph = PassageGraph::new(map);
    for cell in Cell::all().filter(|&cell| !graph.is_floor(cell)) {
        for i in 0..10 {
            for j in 0..10 {
                blocked[(cell.x as usize * 10 + i) * N + cell.y as usize * 10 + j] = true;
            }
        }
    }
    let pixel = |cell: Cell| (cell.x as usize * 10 + 5) * N + cell.y as usize * 10 + 5;
    let mut reached = vec![false; N * N];
    let mut queue = VecDeque::new();
    let first = map
        .zones
        .iter()
        .find(|z| z.kind == ZoneKind::Assembly)
        .unwrap();
    for cell in first.rect.cells() {
        let at = pixel(cell);
        if !blocked[at] && !std::mem::replace(&mut reached[at], true) {
            queue.push_back(at);
        }
    }
    while let Some(at) = queue.pop_front() {
        let (i, j) = (at / N, at % N);
        let next = [
            (i > 0).then(|| at - N),
            (i + 1 < N).then_some(at + N),
            (j > 0).then(|| at - 1),
            (j + 1 < N).then_some(at + 1),
        ];
        for n in next.into_iter().flatten() {
            if !blocked[n] && !reached[n] {
                reached[n] = true;
                queue.push_back(n);
            }
        }
    }
    reached
}

/// Stage 5: the furniture stands in its rooms against a wall, clear of everything else, and a
/// capsule still gets to every doorway, spawn point and workplace. The walks the bots of the
/// network test take ([`Grid`]) exist too.
pub fn check_stations(map: &MapDescription, world: &WorldDescription) {
    let solid = |s: &&Station| s.kind.solid();
    let floor = |owner| {
        let rects = world.slabs.iter().filter(move |s| s.owner == owner);
        rects.map(|s| Rect::new(s.x0 as i64, s.y0 as i64, s.x1 as i64, s.y1 as i64))
    };
    for (i, s) in world.stations.iter().enumerate() {
        let body = s.footprint();
        let inside: i64 = floor(Owner::Room(s.room))
            .map(|r| {
                let overlap = |a0: i64, a1: i64, b0: i64, b1: i64| (a1.min(b1) - a0.max(b0)).max(0);
                overlap(r.x0, r.x1, body.x0, body.x1) * overlap(r.y0, r.y1, body.y0, body.y1)
            })
            .sum::<i64>()
            / 2;
        assert_eq!(
            inside,
            (body.x1 - body.x0) * (body.y1 - body.y0),
            "{s:?} off its floor"
        );
        assert!(
            walls(world).all(|w| w.gap_sq(&body) > 0 || touches(&w, &body)),
            "{s:?} in a wall"
        );
        assert!(
            walls(world).any(|w| w.gap_sq(&body) == 0),
            "{s:?} away from walls"
        );
        assert!(
            world.stations[..i]
                .iter()
                .all(|o| o.footprint().gap_sq(&body) > 0),
            "{s:?} overlaps"
        );
        assert!(
            world.decor.iter().all(|d| d.footprint().gap_sq(&body) > 0),
            "{s:?} on a door"
        );
        for d in &world.doors {
            let clear = d.opening().gap_sq(&body);
            assert!(
                clear
                    >= if s.kind.solid() {
                        1200i64.pow(2)
                    } else {
                        600i64.pow(2)
                    },
                "{s:?}"
            );
        }
    }
    for (i, s) in world.furniture.iter().enumerate() {
        let body = s.footprint();
        let clear = |r: Rect, gap: i64| r.gap_sq(&body) >= gap * gap;
        assert!(s.kind.solid() && s.spots().is_empty());
        assert!(
            walls(world).all(|w| w.gap_sq(&body) > 0 || touches(&w, &body)),
            "{s:?} in a wall"
        );
        assert!(
            world.stations.iter().all(|o| clear(o.footprint(), 1))
                && (world.furniture[..i].iter()).all(|o| clear(o.footprint(), 100)),
            "{s:?} overlaps"
        );
        assert!(
            world.doors.iter().all(|d| clear(d.opening(), 1200))
                && world.decor.iter().all(|d| clear(d.footprint(), 1)),
            "{s:?} before a door"
        );
    }
    let furniture = world.standing().filter(solid).map(Station::footprint);
    let reached = raster(map, world, walls(world).chain(furniture));
    let at = |x: i64, y: i64| reached[(x / STEP) as usize * N + (y / STEP) as usize];
    for p in &world.spawns {
        assert!(at(p.x as i64, p.y as i64), "{p:?} walled in");
    }
    for d in world.doors.iter().filter(|d| d.kind == DoorKind::Regular) {
        assert!(at(d.x as i64, d.y as i64), "{d:?} blocked");
    }
    let grid = Grid::of(map, world);
    let start = Cell::new(
        world.spawns[0].x as usize / 1000,
        world.spawns[0].y as usize / 1000,
    )
    .unwrap();
    let walked = grid.flood([start]);
    for s in &world.stations {
        for spot in s.spots() {
            assert!(
                Cell::all().any(|c| {
                    let eye = c.world_center().with_y(crate::character::EYE_HEIGHT);
                    walked[c.generator_index()] && reaches(c, spot) && world.clear(eye, spot)
                }),
                "{s:?} out of reach"
            );
        }
    }
    for cell in Cell::all().filter(|c| walked[c.generator_index()]) {
        let middle = |v: u8| v as i64 * 1000 + 500;
        assert!(at(middle(cell.x), middle(cell.y)), "{cell:?} only on paper");
    }
}

/// Rectangles that share an edge but no area.
fn touches(a: &Rect, b: &Rect) -> bool {
    a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0
}

/// The world's walls let a capsule reach exactly what the passage graph says, with and
/// without the mock door panels as obstacles.
pub fn check_against_passages(map: &MapDescription, world: &WorldDescription) {
    let graph = PassageGraph::new(map);
    let first = map
        .zones
        .iter()
        .find(|z| z.kind == ZoneKind::Assembly)
        .unwrap();
    let expected = graph.flood(first.rect.cells());
    for decor in [false, true] {
        let reach = world_reach(map, world, decor);
        for cell in Cell::all() {
            let i = cell.generator_index();
            assert_eq!(reach[i], expected[i], "decor={decor} cell {cell:?}");
        }
    }
}
