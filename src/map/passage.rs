//! Passage checks over a finished map (stage 3.3), run by [`MapDescription::validate`].
//!
//! - **Edge graph.** Neighbouring open cells are joined only inside one space (corridor to
//!   corridor, or two cells of one room with no barrier between them) or through a door
//!   opening (door cell to its approach). A corridor touching a room wall gives no passage.
//! - **Corridor width.** Every ordinary corridor cell lies in some 3 × 3 block of corridor.
//! - **Cut corners** (stage 6B, [`super::chamfer`]) close three cells of a turn to the capsule.
//! - **Capsule probe.** The floor is rasterised at 10 cm; walls 0.1 m thick stand on every
//!   closed edge, door openings leave a centred gap; free space shrinks by the probe radius and
//!   is flood-filled from an assembly zone. Geometry only, no physics (that is stage 3.6).

use std::collections::{HashMap, HashSet, VecDeque};

use super::chamfer::{CHAMFER_MM, Chamfer, chamfers};
use super::{
    Cell, CellRect, DoorKind, MAP_CELL_COUNT, MAP_SIZE, MM_PER_CELL, MapDescription, MapError,
    Side, ZoneKind, code,
};

/// Temporary probe size from the stage 3 plan (item 3.5), not the stage 4 character.
pub const CAPSULE_RADIUS_MM: u32 = 350;
pub const WALL_THICKNESS_MM: u32 = 100;
/// Raster step of the capsule probe.
pub const RASTER_MM: u32 = 100;
/// Solid wall kept at each end of a door opening: a 2-cell door has a 1.2 m opening.
pub const DOOR_JAMB_MM: u32 = 400;
/// Width of ordinary corridors in cells.
pub const ORDINARY_CORRIDOR_WIDTH: u8 = 3;

/// Opening of a door `width` cells wide, centred on its span.
pub fn door_opening_mm(width: u8) -> u32 {
    (width as u32 * MM_PER_CELL).saturating_sub(2 * DOOR_JAMB_MM)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Space {
    Closed,
    Corridor,
    Room(u8),
}

/// Edge of `cell` on `side`, named by the cell on its −X/−Y side and `MaxX`/`MaxY`.
fn edge_key(cell: Cell, side: Side) -> Option<(Cell, Side)> {
    match side {
        Side::MaxX | Side::MaxY => Some((cell, side)),
        Side::MinX => Some((cell.neighbor(side)?, Side::MaxX)),
        Side::MinY => Some((cell.neighbor(side)?, Side::MaxY)),
    }
}

/// Which neighbouring cells a crew member can walk between.
#[derive(Clone)]
pub struct PassageGraph {
    space: Vec<Space>,
    /// Cells behind a cut corner: floor, but nobody stands in their middle.
    cut: Vec<bool>,
    barriers: HashSet<(Cell, Side)>,
    openings: HashSet<(Cell, Side)>,
}

impl PassageGraph {
    /// Builds the graph of a map whose grid, rooms and doors already agree.
    pub fn new(map: &MapDescription) -> Self {
        let mut space = vec![Space::Closed; MAP_CELL_COUNT];
        for cell in Cell::all() {
            space[cell.generator_index()] = match map.cell(cell) {
                code::CORRIDOR => Space::Corridor,
                code::DOOR => map
                    .rooms
                    .iter()
                    .find(|room| room.rect.contains(cell))
                    .map_or(Space::Closed, |room| Space::Room(room.id)),
                id @ code::ROOM_FIRST..=code::ROOM_LAST => Space::Room(id),
                _ => Space::Closed,
            };
        }
        let barriers = map
            .barriers
            .iter()
            .flat_map(|barrier| barrier.segment.edges().flatten())
            .collect();
        let mut openings = HashSet::new();
        for door in map
            .doors
            .iter()
            .filter(|door| door.kind == DoorKind::Regular)
        {
            let Some(room) = map.room(door.room) else {
                continue;
            };
            for cell in door.inside_cells(room.rect).unwrap_or_default() {
                openings.extend(edge_key(cell, door.side));
            }
        }
        let mut cut = vec![false; MAP_CELL_COUNT];
        for cell in chamfers(map).iter().flat_map(Chamfer::cells) {
            cut[cell.generator_index()] = true;
        }
        Self {
            space,
            cut,
            barriers,
            openings,
        }
    }

    fn space(&self, cell: Cell) -> Space {
        self.space[cell.generator_index()]
    }

    /// Whether the cell is floor someone could stand on (not void).
    pub fn is_floor(&self, cell: Cell) -> bool {
        self.space(cell) != Space::Closed
    }

    /// Whether one can stand in the middle of the cell.
    pub fn standable(&self, cell: Cell) -> bool {
        self.is_floor(cell) && !self.cut[cell.generator_index()]
    }

    /// Whether nothing on the grid line separates `cell` from its neighbour on `side`.
    pub fn open(&self, cell: Cell, side: Side) -> bool {
        let (Some(next), Some(key)) = (cell.neighbor(side), edge_key(cell, side)) else {
            return false;
        };
        match (self.space(cell), self.space(next)) {
            (Space::Closed, _) | (_, Space::Closed) => false,
            (Space::Corridor, Space::Corridor) => true,
            (Space::Room(a), Space::Room(b)) if a == b => !self.barriers.contains(&key),
            _ => self.openings.contains(&key),
        }
    }

    /// Cells reachable from `starts`, by generator index. Closed start cells are skipped.
    pub fn flood(&self, starts: impl IntoIterator<Item = Cell>) -> Vec<bool> {
        let mut reached = vec![false; MAP_CELL_COUNT];
        let mut queue = VecDeque::new();
        for cell in starts {
            if self.standable(cell)
                && !std::mem::replace(&mut reached[cell.generator_index()], true)
            {
                queue.push_back(cell);
            }
        }
        while let Some(cell) = queue.pop_front() {
            for side in Side::ALL {
                if !self.open(cell, side) {
                    continue;
                }
                let next = cell.neighbor(side).expect("open edges stay on the map");
                if self.standable(next)
                    && !std::mem::replace(&mut reached[next.generator_index()], true)
                {
                    queue.push_back(next);
                }
            }
        }
        reached
    }

    /// Shortest walk between two cells, both included; `None` if there is none.
    pub fn route(&self, from: Cell, to: Cell) -> Option<Vec<Cell>> {
        let mut came: Vec<Option<Cell>> = vec![None; MAP_CELL_COUNT];
        let mut queue = VecDeque::from([from]);
        came[from.generator_index()] = Some(from);
        while let Some(cell) = queue.pop_front() {
            if cell == to {
                let mut route = vec![to];
                while let Some(&last) = route.last()
                    && last != from
                {
                    route.push(came[last.generator_index()]?);
                }
                route.reverse();
                return Some(route);
            }
            for side in Side::ALL.into_iter().filter(|&side| self.open(cell, side)) {
                let next = cell.neighbor(side)?;
                if self.standable(next) && came[next.generator_index()].is_none() {
                    came[next.generator_index()] = Some(cell);
                    queue.push_back(next);
                }
            }
        }
        None
    }
}

/// Room cells split into the one part the doors open into and the closed rest.
struct Expected {
    open: Vec<bool>,
    closed: Vec<bool>,
}

fn expected_cells(map: &MapDescription, graph: &PassageGraph) -> Result<Expected, MapError> {
    let mut open = vec![false; MAP_CELL_COUNT];
    let mut closed = vec![false; MAP_CELL_COUNT];
    for cell in Cell::all() {
        if map.cell(cell) == code::CORRIDOR && graph.standable(cell) {
            open[cell.generator_index()] = true;
        }
    }
    for room in &map.rooms {
        let door_cells: Vec<Cell> = map
            .doors
            .iter()
            .filter(|door| door.room == room.id && door.kind == DoorKind::Regular)
            .flat_map(|door| door.inside_cells(room.rect).unwrap_or_default())
            .collect();
        let mut seen = vec![false; MAP_CELL_COUNT];
        let mut open_part: Option<Cell> = None;
        for start in room.rect.cells() {
            if seen[start.generator_index()] {
                continue;
            }
            // One part of the room: flood without leaving it (doors lead out, so stay inside).
            let mut part = vec![start];
            seen[start.generator_index()] = true;
            let mut next = 0;
            while let Some(&cell) = part.get(next) {
                next += 1;
                for side in Side::ALL {
                    let Some(other) = cell.neighbor(side) else {
                        continue;
                    };
                    if room.rect.contains(other)
                        && graph.open(cell, side)
                        && !std::mem::replace(&mut seen[other.generator_index()], true)
                    {
                        part.push(other);
                    }
                }
            }
            let has_door = part.iter().any(|cell| door_cells.contains(cell));
            if has_door {
                if open_part.is_some() {
                    return Err(MapError::ExtraReachable(start));
                }
                open_part = Some(start);
            }
            let target = if has_door { &mut open } else { &mut closed };
            for cell in part {
                target[cell.generator_index()] = true;
            }
        }
        if open_part.is_none() {
            return Err(MapError::RoomUnreachable(room.id));
        }
    }
    Ok(Expected { open, closed })
}

fn assembly_cells(map: &MapDescription) -> impl Iterator<Item = Cell> + '_ {
    map.zones
        .iter()
        .filter(|zone| zone.kind == ZoneKind::Assembly)
        .flat_map(|zone| zone.rect.cells())
}

/// From every assembly zone: all open room parts, the exit's inside and every door approach
/// are reachable; closed parts and anything outside are not; no barrier is crossed.
pub fn check_reachability(map: &MapDescription) -> Result<(), MapError> {
    let graph = PassageGraph::new(map);
    let expected = expected_cells(map, &graph)?;
    let mut zones = map
        .zones
        .iter()
        .filter(|zone| zone.kind == ZoneKind::Assembly);
    let first = zones
        .next()
        .map(|zone| zone.rect.cells().collect::<Vec<_>>());
    let reached = graph.flood(first.unwrap_or_default());
    // The graph is undirected: a second zone wholly inside the reached part reaches the same.
    for cell in assembly_cells(map) {
        if !reached[cell.generator_index()] {
            return Err(MapError::UnreachableCell(cell));
        }
    }
    for cell in Cell::all() {
        let index = cell.generator_index();
        if expected.open[index] && !reached[index] {
            return Err(MapError::UnreachableCell(cell));
        }
        if reached[index] && !expected.open[index] {
            return Err(MapError::ExtraReachable(cell));
        }
    }
    for barrier in &map.barriers {
        for (cell, side) in barrier.segment.edges().flatten() {
            let other = cell.neighbor(side).expect("barriers lie inside rooms");
            if reached[cell.generator_index()] && reached[other.generator_index()] {
                return Err(MapError::BarrierLeak { cell, side });
            }
        }
    }
    Ok(())
}

/// Every ordinary corridor cell (all but the storage vestibule) lies in some 3 × 3 block
/// made only of corridor.
pub fn check_corridor_width(map: &MapDescription) -> Result<(), MapError> {
    let vestibule: Vec<CellRect> = map
        .zones
        .iter()
        .filter(|zone| zone.kind == ZoneKind::Vestibule)
        .map(|zone| zone.rect)
        .collect();
    let corridor = |x: i32, y: i32| {
        Cell::new_signed(x, y).is_some_and(|cell| map.cell(cell) == code::CORRIDOR)
    };
    let span = ORDINARY_CORRIDOR_WIDTH as i32;
    for cell in Cell::all() {
        if map.cell(cell) != code::CORRIDOR || vestibule.iter().any(|rect| rect.contains(cell)) {
            continue;
        }
        let (x, y) = (cell.x as i32, cell.y as i32);
        let in_block = (x - span + 1..=x).any(|bx| {
            (y - span + 1..=y)
                .any(|by| (bx..bx + span).all(|cx| (by..by + span).all(|cy| corridor(cx, cy))))
        });
        if !in_block {
            return Err(MapError::CorridorTooNarrow(cell));
        }
    }
    Ok(())
}

/// Axis-aligned wall piece in millimetres from the map's (0, 0) corner.
#[derive(Clone, Copy, Debug)]
struct Wall {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

/// The full edge of `cell` on `side`, in millimetres.
fn edge_wall(cell: Cell, side: Side) -> Wall {
    let mm = MM_PER_CELL as i64;
    let (x, y) = (cell.x as i64 * mm, cell.y as i64 * mm);
    match side {
        Side::MinX => Wall {
            x0: x,
            y0: y,
            x1: x,
            y1: y + mm,
        },
        Side::MaxX => Wall {
            x0: x + mm,
            y0: y,
            x1: x + mm,
            y1: y + mm,
        },
        Side::MinY => Wall {
            x0: x,
            y0: y,
            x1: x + mm,
            y1: y,
        },
        Side::MaxY => Wall {
            x0: x,
            y0: y + mm,
            x1: x + mm,
            y1: y + mm,
        },
    }
}

/// A point in millimetres from the map's (0, 0) corner.
type Point = (i64, i64);

const RASTER: usize = MAP_SIZE * MM_PER_CELL as usize / RASTER_MM as usize;

/// Raster pixel holding a point given in millimetres.
fn pixel(x: i64, y: i64) -> Option<usize> {
    let (px, py) = (
        x.div_euclid(RASTER_MM as i64),
        y.div_euclid(RASTER_MM as i64),
    );
    let range = 0..RASTER as i64;
    (range.contains(&px) && range.contains(&py)).then(|| px as usize * RASTER + py as usize)
}

fn cell_pixel(cell: Cell) -> usize {
    let half = MM_PER_CELL as i64 / 2;
    let mm = MM_PER_CELL as i64;
    pixel(cell.x as i64 * mm + half, cell.y as i64 * mm + half).expect("cells are on the map")
}

/// Marks every pixel whose centre the probe cannot occupy next to `wall`.
fn stamp(blocked: &mut [bool], wall: Wall) {
    let reach = (CAPSULE_RADIUS_MM + WALL_THICKNESS_MM / 2) as i64;
    let step = RASTER_MM as i64;
    let (min_x, max_x) = (wall.x0.min(wall.x1), wall.x0.max(wall.x1));
    let (min_y, max_y) = (wall.y0.min(wall.y1), wall.y0.max(wall.y1));
    let first = |low: i64| ((low - reach - step / 2).div_euclid(step)).max(0);
    let last = |high: i64| ((high + reach - step / 2).div_euclid(step) + 1).min(RASTER as i64);
    for px in first(min_x)..last(max_x) {
        let cx = px * step + step / 2;
        let dx = (min_x - cx).max(cx - max_x).max(0);
        for py in first(min_y)..last(max_y) {
            let cy = py * step + step / 2;
            let dy = (min_y - cy).max(cy - max_y).max(0);
            if dx * dx + dy * dy < reach * reach {
                blocked[px as usize * RASTER + py as usize] = true;
            }
        }
    }
}

/// The same for a cut corner.
fn stamp_chamfer(blocked: &mut [bool], chamfer: &Chamfer) {
    let step = RASTER_MM as i64;
    let reach = CHAMFER_MM + CAPSULE_RADIUS_MM as i64;
    let range = |corner: u32| {
        let corner = corner as i64;
        ((corner - reach) / step).max(0)..((corner + reach) / step + 1).min(RASTER as i64)
    };
    for px in range(chamfer.x) {
        for py in range(chamfer.y) {
            let (x, y) = (px * step + step / 2, py * step + step / 2);
            if chamfer.touches(x, y, CAPSULE_RADIUS_MM as i64) {
                blocked[px as usize * RASTER + py as usize] = true;
            }
        }
    }
}

/// The probe reaches from the first assembly zone every expected cell and both sides of
/// every door opening, and no closed cell.
pub fn check_capsule(map: &MapDescription) -> Result<(), MapError> {
    let graph = PassageGraph::new(map);
    let expected = expected_cells(map, &graph)?;
    let mut blocked = vec![false; RASTER * RASTER];
    for cell in Cell::all().filter(|&cell| graph.is_floor(cell)) {
        for side in Side::ALL {
            if graph.open(cell, side) {
                continue;
            }
            let shared = cell.neighbor(side).is_some_and(|next| {
                graph.is_floor(next) && matches!(side, Side::MinX | Side::MinY)
            });
            if !shared {
                stamp(&mut blocked, edge_wall(cell, side));
            }
        }
    }
    for chamfer in chamfers(map) {
        stamp_chamfer(&mut blocked, &chamfer);
    }
    let mut door_points: HashMap<usize, [Point; 2]> = HashMap::new();
    for (index, door) in map.doors.iter().enumerate() {
        if door.kind != DoorKind::Regular {
            continue;
        }
        let Some(room) = map.room(door.room) else {
            continue;
        };
        let cells = door.inside_cells(room.rect).unwrap_or_default();
        let (Some(&first), Some(&last)) = (cells.first(), cells.last()) else {
            continue;
        };
        let (a, b) = (edge_wall(first, door.side), edge_wall(last, door.side));
        let span = Wall {
            x0: a.x0.min(b.x0),
            y0: a.y0.min(b.y0),
            x1: a.x1.max(b.x1),
            y1: a.y1.max(b.y1),
        };
        let jamb =
            (door.width as i64 * MM_PER_CELL as i64 - door_opening_mm(door.width) as i64) / 2;
        let along_x = span.y0 == span.y1;
        if along_x {
            stamp(
                &mut blocked,
                Wall {
                    x1: span.x0 + jamb,
                    ..span
                },
            );
            stamp(
                &mut blocked,
                Wall {
                    x0: span.x1 - jamb,
                    ..span
                },
            );
        } else {
            stamp(
                &mut blocked,
                Wall {
                    y1: span.y0 + jamb,
                    ..span
                },
            );
            stamp(
                &mut blocked,
                Wall {
                    y0: span.y1 - jamb,
                    ..span
                },
            );
        }
        let centre = ((span.x0 + span.x1) / 2, (span.y0 + span.y1) / 2);
        let (nx, ny) = door.side.step();
        let depth = MM_PER_CELL as i64 * 45 / 100;
        let (nx, ny) = (nx as i64 * depth, ny as i64 * depth);
        door_points.insert(
            index,
            [
                (centre.0 - nx, centre.1 - ny),
                (centre.0 + nx, centre.1 + ny),
            ],
        );
    }

    let mut reached = vec![false; RASTER * RASTER];
    let mut queue = VecDeque::new();
    let first_zone = map
        .zones
        .iter()
        .find(|zone| zone.kind == ZoneKind::Assembly);
    for cell in first_zone.into_iter().flat_map(|zone| zone.rect.cells()) {
        let start = cell_pixel(cell);
        if !blocked[start] && !std::mem::replace(&mut reached[start], true) {
            queue.push_back(start);
        }
    }
    while let Some(at) = queue.pop_front() {
        let (px, py) = (at / RASTER, at % RASTER);
        let mut visit = |next: usize| {
            if !blocked[next] && !reached[next] {
                reached[next] = true;
                queue.push_back(next);
            }
        };
        if px > 0 {
            visit(at - RASTER);
        }
        if px + 1 < RASTER {
            visit(at + RASTER);
        }
        if py > 0 {
            visit(at - 1);
        }
        if py + 1 < RASTER {
            visit(at + 1);
        }
    }

    for (index, door) in map.doors.iter().enumerate() {
        let Some(&[inside, outside]) = door_points.get(&index) else {
            continue;
        };
        let through = [inside, outside]
            .into_iter()
            .all(|(x, y)| pixel(x, y).is_some_and(|p| reached[p]));
        if !through {
            return Err(MapError::DoorTooNarrow {
                room: door.room,
                side: door.side,
            });
        }
    }
    for cell in Cell::all() {
        let index = cell.generator_index();
        if expected.open[index] && !reached[cell_pixel(cell)] {
            return Err(MapError::CapsuleBlocked(cell));
        }
        if expected.closed[index] && reached[cell_pixel(cell)] {
            return Err(MapError::ExtraReachable(cell));
        }
    }
    Ok(())
}
