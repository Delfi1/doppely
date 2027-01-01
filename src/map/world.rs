//! World description (stage 3.5): every surface of the base built from a finished map by one
//! pure function, identical to the byte on the server and on every client.
//!
//! - Integer millimetres in the map frame: the grid's (0, 0) corner is 0 mm, map `x` → world
//!   `X`, map `y` → world `Z`, heights from the floor. [`world_point`] is the one conversion to
//!   world space.
//! - Floors and ceilings are rectangles of one space each. Walls stand on grid lines, 0.1 m
//!   thick and centred on the line, as in [`super::passage`]. Each grid edge is looked at once,
//!   named by its −X/−Y cell, and gets a wall when someone could stand on at least one side and
//!   [`PassageGraph::open`] says it cannot be crossed.
//! - Door openings, the exit and barriers are laid out first; then neighbouring edges of the
//!   same kind and the same owners on both sides merge. An opening, a jamb or a change of
//!   owner always ends a run, so merging never closes a passage.
//! - Corners: walls along X stretch half a thickness past every end that no collinear piece
//!   continues, so perpendicular walls meet without a notch.
//! - Mock doors are decor: a thin panel on one face of a wall, never an obstacle.
//! - Workplaces (stage 5) are laid out last, around everything else: [`super::stations`].
//! - Spawn points: one at each private barracks door, eight in other assembly zones.
//!
//! Nothing here is sent over the network; [`WorldDescription::digest`] is for comparison only.

use std::collections::{HashMap, VecDeque};

use bevy::math::Vec3;
use sha2::{Digest, Sha256};

use super::chamfer::{Chamfer, chamfers};
use super::passage::{CAPSULE_RADIUS_MM, DOOR_JAMB_MM, PassageGraph, WALL_THICKNESS_MM};
use super::stations::Station;
use super::{
    Axis, BarrierKind, Cell, CellRect, DoorKind, MAP_SIZE, MM_PER_CELL, MapDescription,
    MockDoorKind, Side, ZoneKind, code,
};

pub const WORLD_SCHEMA_VERSION: u16 = 4;
/// Ceiling and wall height (temporary size from the stage 3 plan).
pub const CEILING_MM: u32 = 3000;
/// Height of every door opening; the lintel fills the rest up to the ceiling.
pub const DOOR_HEIGHT_MM: u32 = 2200;
pub const DECOR_WIDTH_MM: u32 = 900;
pub const DECOR_HEIGHT_MM: u32 = 2100;
/// How far a mock door panel stands out of its wall face.
pub const DECOR_DEPTH_MM: u32 = 20;
/// Full height of the temporary probe capsule (not the stage 4 character).
pub const PROBE_HEIGHT_MM: u32 = 1800;
pub const SPAWNS_PER_ZONE: usize = 8;
pub const BARRACKS_SPAWNS: usize = 10;
/// Centre of a standing employee, measured inward from their private door's wall.
pub const PRIVATE_SPAWN_OFFSET_MM: i64 = 1500;
/// Spawn capsules keep this far apart (centre to centre).
pub const SPAWN_SPACING_MM: u32 = 800;
/// Spawn points keep this far from any door opening.
pub const SPAWN_DOOR_CLEARANCE_MM: u32 = 1500;
pub const MAX_WORLD_PIECES: usize = 4096;

const HALF_WALL: i64 = WALL_THICKNESS_MM as i64 / 2;
const CELL: i64 = MM_PER_CELL as i64;
const _: () = assert!(
    CEILING_MM >= PROBE_HEIGHT_MM + 1200,
    "probe needs head room"
);
const _: () = assert!(DOOR_HEIGHT_MM < CEILING_MM && DECOR_HEIGHT_MM < CEILING_MM);

/// World position of a point given in map millimetres (`y` is the map's second axis).
pub fn world_point(x_mm: i64, height_mm: i64, y_mm: i64) -> Vec3 {
    let half = (MAP_SIZE as i64 * CELL) as f32 / 2.0;
    Vec3::new(
        x_mm as f32 / 1000.0 - half / 1000.0,
        height_mm as f32 / 1000.0,
        y_mm as f32 / 1000.0 - half / 1000.0,
    )
}

/// Which space a face, floor or ceiling belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Owner {
    Void,
    Corridor,
    MainCorridor,
    Vestibule,
    Room(u8),
}

impl Owner {
    fn code(self) -> u8 {
        match self {
            Owner::Void => 0,
            Owner::Corridor => 1,
            Owner::MainCorridor => 2,
            Owner::Vestibule => 3,
            Owner::Room(id) => 16 + id,
        }
    }
}

/// Key for the look of one face: what it is and whose space it faces. Stage 3.7 and stage 12
/// pick meshes and materials by this key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Surface {
    Floor(Owner),
    Ceiling(Owner),
    Wall(Owner),
    DoorFrame(Owner),
    Partition,
    Glass,
    ExitDoor,
    SectionDoor,
    ToiletDoor,
    RoomDoor,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Level {
    Floor,
    Ceiling,
}

/// A floor or ceiling rectangle of one space, `x0..x1` × `y0..y1` millimetres.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Slab {
    pub level: Level,
    pub owner: Owner,
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Slab {
    pub fn height(&self) -> u32 {
        match self.level {
            Level::Floor => 0,
            Level::Ceiling => CEILING_MM,
        }
    }

    pub fn surface(&self) -> Surface {
        match self.level {
            Level::Floor => Surface::Floor(self.owner),
            Level::Ceiling => Surface::Ceiling(self.owner),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum PieceKind {
    /// Ordinary wall, floor to ceiling.
    Wall,
    /// Wall of a closed barracks section.
    Partition,
    /// Armored glass in front of the containment cell.
    Glass,
    /// Solid wall beside a door opening, floor to ceiling.
    Jamb,
    /// Wall above a door opening.
    Lintel,
    /// The closed outer door filling the main exit's opening.
    ExitDoor,
}

/// One solid box on a grid line: `from..to` millimetres along `axis`, centred on grid line
/// `line` (map `y = line` for `Axis::X`, `x = line` for `Axis::Y`), `bottom..top` high.
/// `owners[0]` is the space on the −X/−Y side, `owners[1]` on the +X/+Y side.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Piece {
    pub kind: PieceKind,
    pub axis: Axis,
    pub line: u8,
    pub from: i32,
    pub to: i32,
    pub bottom: u32,
    pub top: u32,
    pub owners: [Owner; 2],
}

impl Piece {
    /// Every piece is an obstacle; decor never is.
    pub fn solid(&self) -> bool {
        true
    }

    /// Look of face 0 (−X/−Y side) or 1 (+X/+Y side).
    pub fn surface(&self, face: usize) -> Surface {
        let owner = self.owners[face];
        match self.kind {
            PieceKind::Wall => Surface::Wall(owner),
            PieceKind::Jamb | PieceKind::Lintel => Surface::DoorFrame(owner),
            PieceKind::Partition => Surface::Partition,
            PieceKind::Glass => Surface::Glass,
            PieceKind::ExitDoor => Surface::ExitDoor,
        }
    }

    /// Footprint on the floor plane: `(x0, y0, x1, y1)` in millimetres.
    pub fn footprint(&self) -> Rect {
        let line = self.line as i64 * CELL;
        let (from, to) = (self.from as i64, self.to as i64);
        match self.axis {
            Axis::X => Rect::new(from, line - HALF_WALL, to, line + HALF_WALL),
            Axis::Y => Rect::new(line - HALF_WALL, from, line + HALF_WALL, to),
        }
    }

    fn full_height(&self) -> bool {
        self.bottom == 0 && self.top == CEILING_MM
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum DecorKind {
    SectionDoor,
    ToiletDoor,
    /// A [`DoorKind::Decorative`] door of a room.
    RoomDoor,
}

/// A panel on one face of a wall: `from..to` along `axis` on grid line `line`, standing
/// [`DECOR_DEPTH_MM`] out of the face that looks towards `face`. Not an obstacle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Decor {
    pub kind: DecorKind,
    pub axis: Axis,
    pub line: u8,
    pub from: u32,
    pub to: u32,
    pub top: u32,
    pub face: Side,
    pub owner: Owner,
}

impl Decor {
    pub fn solid(&self) -> bool {
        false
    }

    pub fn surface(&self) -> Surface {
        match self.kind {
            DecorKind::SectionDoor => Surface::SectionDoor,
            DecorKind::ToiletDoor => Surface::ToiletDoor,
            DecorKind::RoomDoor => Surface::RoomDoor,
        }
    }

    pub fn footprint(&self) -> Rect {
        let line = self.line as i64 * CELL;
        let (from, to) = (self.from as i64, self.to as i64);
        let depth = DECOR_DEPTH_MM as i64;
        let (near, far) = match self.face {
            Side::MaxX | Side::MaxY => (line + HALF_WALL, line + HALF_WALL + depth),
            Side::MinX | Side::MinY => (line - HALF_WALL - depth, line - HALF_WALL),
        };
        match self.axis {
            Axis::X => Rect::new(from, near, to, far),
            Axis::Y => Rect::new(near, from, far, to),
        }
    }
}

/// Centre of a door opening on the floor, its outward side, opening width and height.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DoorAnchor {
    pub room: u8,
    pub side: Side,
    pub kind: DoorKind,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DoorAnchor {
    /// The opening as a segment on the floor plane.
    pub(super) fn opening(&self) -> Rect {
        let half = self.width as i64 / 2;
        let (x, y) = (self.x as i64, self.y as i64);
        match self.side {
            Side::MinX | Side::MaxX => Rect::new(x, y - half, x, y + half),
            Side::MinY | Side::MaxY => Rect::new(x - half, y, x + half, y),
        }
    }
}

/// Centre of a room on the floor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RoomAnchor {
    pub id: u8,
    pub x: u32,
    pub y: u32,
}

/// A place a crew member can appear: floor point and facing in 45° steps (0 = +X, 2 = +Y,
/// 4 = −X, 6 = −Y in map axes). Which player gets which point is decided elsewhere.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SpawnPoint {
    pub room: u8,
    pub x: u32,
    pub y: u32,
    pub facing: u8,
}

impl SpawnPoint {
    /// Facing as a unit vector in world space.
    pub fn direction(&self) -> Vec3 {
        let angle = self.facing as f32 * std::f32::consts::FRAC_PI_4;
        Vec3::new(angle.cos(), 0.0, angle.sin())
    }
}

/// Axis-aligned rectangle in millimetres, `x0 <= x1`, `y0 <= y1`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Rect {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl Rect {
    pub(super) fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    /// Squared distance from a point to the rectangle (0 inside).
    pub fn distance_sq(&self, x: i64, y: i64) -> i64 {
        let dx = (self.x0 - x).max(x - self.x1).max(0);
        let dy = (self.y0 - y).max(y - self.y1).max(0);
        dx * dx + dy * dy
    }

    /// Squared distance between two rectangles (0 when they touch or overlap).
    pub fn gap_sq(&self, other: &Rect) -> i64 {
        let dx = (self.x0 - other.x1).max(other.x0 - self.x1).max(0);
        let dy = (self.y0 - other.y1).max(other.y0 - self.y1).max(0);
        dx * dx + dy * dy
    }

    pub(super) fn join(&self, other: &Rect) -> Rect {
        Rect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Map cells the rectangle overlaps.
    pub(super) fn cells(&self) -> impl Iterator<Item = Cell> + use<> {
        let span = |from: i64, to: i64| from.div_euclid(CELL)..(to + CELL - 1).div_euclid(CELL);
        let (xs, ys) = (span(self.x0, self.x1), span(self.y0, self.y1));
        xs.flat_map(move |x| {
            ys.clone()
                .filter_map(move |y| Cell::new_signed(x as i32, y as i32))
        })
    }

    pub(super) fn of_cells(rect: CellRect) -> Self {
        Rect::new(
            rect.x as i64 * CELL,
            rect.y as i64 * CELL,
            (rect.x + rect.width) as i64 * CELL,
            (rect.y + rect.depth) as i64 * CELL,
        )
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct WorldDescription {
    pub slabs: Vec<Slab>,
    pub pieces: Vec<Piece>,
    /// Stage 6B: cut corners of corridors, floor to ceiling.
    pub chamfers: Vec<Chamfer>,
    pub decor: Vec<Decor>,
    pub doors: Vec<DoorAnchor>,
    pub rooms: Vec<RoomAnchor>,
    pub spawns: Vec<SpawnPoint>,
    /// Stage 5: workplaces, see [`super::stations`].
    pub stations: Vec<Station>,
    /// Last stage: what only fills the rooms. Nobody works there, but everybody walks around it.
    pub furniture: Vec<Station>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WorldError {
    TooMany(usize),
    /// Index into `doors`: opening not on its room's side, not on one line, or not a wall.
    Door(usize),
    /// Index into `mock_doors`: no single open face to hang the panel on.
    MockDoor(usize),
    /// An assembly zone that is not inside exactly one room.
    Zone(CellRect),
    Spawn {
        room: u8,
        index: usize,
        reason: &'static str,
    },
    /// The furniture of this room finds no place.
    Stations(u8),
}

impl std::fmt::Display for WorldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorldError::TooMany(count) => write!(f, "world has too many pieces ({count})"),
            WorldError::Door(index) => write!(f, "door {index} does not sit in a wall"),
            WorldError::MockDoor(index) => write!(f, "mock door {index} has no free face"),
            WorldError::Zone(rect) => write!(f, "assembly zone {rect:?} is not inside one room"),
            WorldError::Spawn {
                room,
                index,
                reason,
            } => write!(f, "spawn point {index} in room {room}: {reason}"),
            WorldError::Stations(room) => write!(f, "no place for the furniture of room {room}"),
        }
    }
}

/// Owner of every cell, by generator index.
fn owners(map: &MapDescription) -> Vec<Owner> {
    let zone = |kind: ZoneKind, cell: Cell| {
        map.zones
            .iter()
            .any(|zone| zone.kind == kind && zone.rect.contains(cell))
    };
    Cell::all()
        .map(|cell| match map.cell(cell) {
            code::CORRIDOR if zone(ZoneKind::MainCorridor, cell) => Owner::MainCorridor,
            code::CORRIDOR if zone(ZoneKind::Vestibule, cell) => Owner::Vestibule,
            code::CORRIDOR => Owner::Corridor,
            code::DOOR => map
                .rooms
                .iter()
                .find(|room| room.rect.contains(cell))
                .map_or(Owner::Void, |room| Owner::Room(room.id)),
            id @ code::ROOM_FIRST..=code::ROOM_LAST => Owner::Room(id),
            _ => Owner::Void,
        })
        .collect()
}

/// The two cells on either side of position `at` of grid line `line`: −X/−Y side first.
fn sides(axis: Axis, line: u8, at: u8) -> [Option<Cell>; 2] {
    let before = (line as usize).checked_sub(1);
    match axis {
        Axis::X => [
            before.and_then(|y| Cell::new(at as usize, y)),
            Cell::new(at as usize, line as usize),
        ],
        Axis::Y => [
            before.and_then(|x| Cell::new(x, at as usize)),
            Cell::new(line as usize, at as usize),
        ],
    }
}

/// Grid line and position of the edge of `cell` on `side`.
fn edge_place(cell: Cell, side: Side) -> (Axis, u8, u8) {
    match side {
        Side::MinX => (Axis::Y, cell.x, cell.y),
        Side::MaxX => (Axis::Y, cell.x + 1, cell.y),
        Side::MinY => (Axis::X, cell.y, cell.x),
        Side::MaxY => (Axis::X, cell.y + 1, cell.x),
    }
}

fn axis_code(axis: Axis) -> u8 {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
    }
}

pub(super) fn side_code(side: Side) -> u8 {
    match side {
        Side::MinX => 0,
        Side::MaxX => 1,
        Side::MinY => 2,
        Side::MaxY => 3,
    }
}

impl WorldDescription {
    /// Workplaces and furniture, numbered through.
    pub fn standing(&self) -> impl Iterator<Item = &Station> {
        self.stations.iter().chain(&self.furniture)
    }

    /// No wall between two points. Cut corners cannot stand between two places to stand.
    pub fn clear(&self, from: Vec3, to: Vec3) -> bool {
        !self.pieces.iter().any(|piece| {
            let r = piece.footprint();
            let (min, max) = (
                world_point(r.x0, piece.bottom as i64, r.y0),
                world_point(r.x1, piece.top as i64, r.y1),
            );
            crate::work::ray_box(from, to - from, min, max).is_some_and(|t| t < 1.0)
        })
    }

    /// Builds the world of a map that already passed [`MapDescription::validate`].
    pub fn build(map: &MapDescription) -> Result<Self, WorldError> {
        let graph = PassageGraph::new(map);
        let owners = owners(map);
        let owner = |cell: Option<Cell>| cell.map_or(Owner::Void, |c| owners[c.generator_index()]);
        let floor = |cell: Option<Cell>| cell.is_some_and(|c| graph.is_floor(c));

        let mut world = WorldDescription {
            slabs: slabs(&owners, &graph),
            chamfers: chamfers(map),
            ..Default::default()
        };

        // Door edges first: they are laid out as a whole and break wall runs.
        // Flat tables of edges, indexed by `edge_slot`: cheaper than hashing in a debug build.
        let mut door_edges = vec![false; EDGE_SLOTS];
        for (index, door) in map.doors.iter().enumerate() {
            let room = map.room(door.room).ok_or(WorldError::Door(index))?;
            let cells = door
                .inside_cells(room.rect)
                .filter(|cells| !cells.is_empty())
                .ok_or(WorldError::Door(index))?;
            let places: Vec<_> = cells.iter().map(|&c| edge_place(c, door.side)).collect();
            let (axis, line, _) = places[0];
            let first = places.iter().map(|p| p.2).min().expect("not empty");
            let last = places.iter().map(|p| p.2).max().expect("not empty");
            let contiguous = places.iter().all(|p| p.0 == axis && p.1 == line)
                && (last - first) as usize + 1 == places.len();
            let pair = sides(axis, line, first);
            let face = [owner(pair[0]), owner(pair[1])];
            let same = places
                .iter()
                .all(|&(_, _, at)| sides(axis, line, at).map(owner) == face);
            if !contiguous || !same {
                return Err(WorldError::Door(index));
            }
            let (from, to) = (first as i64 * CELL, (last as i64 + 1) * CELL);
            let along = (from + to) / 2;
            let line_mm = line as i64 * CELL;
            let (x, y) = match axis {
                Axis::X => (along, line_mm),
                Axis::Y => (line_mm, along),
            };
            if door.kind == DoorKind::Decorative {
                // A painted door on a solid wall: the wall stays, a panel goes on the room side.
                let inward = door.side.opposite();
                world.decor.push(Decor {
                    kind: DecorKind::RoomDoor,
                    axis,
                    line,
                    from: (along - DECOR_WIDTH_MM as i64 / 2) as u32,
                    to: (along + DECOR_WIDTH_MM as i64 / 2) as u32,
                    top: DECOR_HEIGHT_MM,
                    face: inward,
                    owner: Owner::Room(door.room),
                });
                continue;
            }
            for (&cell, &(_, _, at)) in cells.iter().zip(&places) {
                let open = graph.open(cell, door.side);
                let crossable = sides(axis, line, at).iter().all(|&c| floor(c));
                if door.kind == DoorKind::Regular && !(open && crossable) {
                    return Err(WorldError::Door(index));
                }
                door_edges[edge_slot(axis, line, at)] = true;
            }
            let width = (to - from) as u32;
            let opening = super::passage::door_opening_mm(door.width);
            let jamb = (width - opening) as i64 / 2;
            debug_assert_eq!(jamb, DOOR_JAMB_MM as i64);
            let piece = |kind, from: i64, to: i64, bottom, top| Piece {
                kind,
                axis,
                line,
                from: from as i32,
                to: to as i32,
                bottom,
                top,
                owners: face,
            };
            world
                .pieces
                .push(piece(PieceKind::Jamb, from, from + jamb, 0, CEILING_MM));
            world
                .pieces
                .push(piece(PieceKind::Jamb, to - jamb, to, 0, CEILING_MM));
            world.pieces.push(piece(
                PieceKind::Lintel,
                from + jamb,
                to - jamb,
                DOOR_HEIGHT_MM,
                CEILING_MM,
            ));
            if door.kind == DoorKind::MainExit {
                world.pieces.push(piece(
                    PieceKind::ExitDoor,
                    from + jamb,
                    to - jamb,
                    0,
                    DOOR_HEIGHT_MM,
                ));
            }
            world.doors.push(DoorAnchor {
                room: door.room,
                side: door.side,
                kind: door.kind,
                x: x as u32,
                y: y as u32,
                width: opening,
                height: DOOR_HEIGHT_MM,
            });
        }

        let mut barriers: Vec<Option<BarrierKind>> = vec![None; EDGE_SLOTS];
        for barrier in &map.barriers {
            for (cell, side) in barrier.segment.edges().flatten() {
                let (axis, line, at) = edge_place(cell, side);
                barriers[edge_slot(axis, line, at)] = Some(barrier.kind);
            }
        }

        // Every grid line: closed edges, then runs of equal edges.
        for axis in [Axis::X, Axis::Y] {
            for line in 0..=MAP_SIZE as u8 {
                let mut run: Option<(PieceKind, [Owner; 2], u8)> = None;
                for at in 0..=MAP_SIZE as u8 {
                    let here = (at < MAP_SIZE as u8)
                        .then(|| {
                            let pair = sides(axis, line, at);
                            if door_edges[edge_slot(axis, line, at)]
                                || !(floor(pair[0]) || floor(pair[1]))
                            {
                                return None;
                            }
                            let side = match axis {
                                Axis::X => Side::MaxY,
                                Axis::Y => Side::MaxX,
                            };
                            if pair[0].is_some_and(|c| graph.open(c, side)) {
                                return None;
                            }
                            let kind = match barriers[edge_slot(axis, line, at)] {
                                Some(BarrierKind::Partition) => PieceKind::Partition,
                                Some(BarrierKind::ArmoredGlass) => PieceKind::Glass,
                                None => PieceKind::Wall,
                            };
                            Some((kind, [owner(pair[0]), owner(pair[1])]))
                        })
                        .flatten();
                    let continues = matches!((run, here), (Some((k, o, _)), Some((hk, ho))) if k == hk && o == ho);
                    if continues {
                        continue;
                    }
                    if let Some((kind, owners, start)) = run.take() {
                        world.pieces.push(Piece {
                            kind,
                            axis,
                            line,
                            from: (start as i64 * CELL) as i32,
                            to: (at as i64 * CELL) as i32,
                            bottom: 0,
                            top: CEILING_MM,
                            owners,
                        });
                    }
                    run = here.map(|(kind, owners)| (kind, owners, at));
                }
            }
        }
        close_corners(&mut world.pieces);

        for (index, mock) in map.mock_doors.iter().enumerate() {
            let segment = mock.segment;
            let (Some(Some((cell, side))), 1) = (segment.edges().next(), segment.to - segment.from)
            else {
                return Err(WorldError::MockDoor(index));
            };
            let (axis, line, at) = edge_place(cell, side);
            if door_edges[edge_slot(axis, line, at)] || graph.open(cell, side) {
                // A panel needs a solid wall behind it.
                return Err(WorldError::MockDoor(index));
            }
            let pair = [Some(cell), cell.neighbor(side)];
            let wanted = |c: Option<Cell>| match mock.kind {
                MockDoorKind::SectionDoor => c.is_some_and(|c| {
                    map.zones
                        .iter()
                        .any(|z| z.kind == ZoneKind::Assembly && z.rect.contains(c))
                }),
                MockDoorKind::ToiletDoor => owner(c) == Owner::Corridor,
            };
            let face = match (wanted(pair[0]), wanted(pair[1])) {
                (true, false) => 0,
                (false, true) => 1,
                _ => return Err(WorldError::MockDoor(index)),
            };
            let along = (segment.from as i64 * CELL + segment.to as i64 * CELL) / 2;
            let half = DECOR_WIDTH_MM as i64 / 2;
            world.decor.push(Decor {
                kind: match mock.kind {
                    MockDoorKind::SectionDoor => DecorKind::SectionDoor,
                    MockDoorKind::ToiletDoor => DecorKind::ToiletDoor,
                },
                axis: segment.axis,
                line: segment.line,
                from: (along - half) as u32,
                to: (along + half) as u32,
                top: DECOR_HEIGHT_MM,
                // Face 0 is the −X/−Y cell, so the panel looks back towards −X/−Y.
                face: match (segment.axis, face) {
                    (Axis::X, 0) => Side::MinY,
                    (Axis::X, _) => Side::MaxY,
                    (Axis::Y, 0) => Side::MinX,
                    (Axis::Y, _) => Side::MaxX,
                },
                owner: owner(pair[face]),
            });
        }

        world.rooms = map
            .rooms
            .iter()
            .map(|room| {
                let r = Rect::of_cells(room.rect);
                RoomAnchor {
                    id: room.id,
                    x: ((r.x0 + r.x1) / 2) as u32,
                    y: ((r.y0 + r.y1) / 2) as u32,
                }
            })
            .collect();

        world.spawns = spawns(map, &world)?;
        world.stations = super::stations::place(map, &world)?;
        world.furniture = super::stations::decorate(map, &world);
        world.canonical_order();
        let total =
            world.slabs.len() + world.pieces.len() + world.chamfers.len() + world.decor.len();
        if total > MAX_WORLD_PIECES {
            return Err(WorldError::TooMany(total));
        }
        Ok(world)
    }

    fn canonical_order(&mut self) {
        self.slabs
            .sort_by_key(|s| (s.level, s.owner, s.y0, s.x0, s.y1, s.x1));
        self.pieces.sort_by_key(|p| {
            (
                p.kind,
                axis_code(p.axis),
                p.line,
                p.from,
                p.bottom,
                p.to,
                p.top,
            )
        });
        self.chamfers.sort_by_key(|c| (c.y, c.x, c.inward));
        self.decor
            .sort_by_key(|d| (d.kind, axis_code(d.axis), d.line, d.from, side_code(d.face)));
        self.doors
            .sort_by_key(|d| (d.room, side_code(d.side), d.x, d.y));
        self.rooms.sort_by_key(|r| r.id);
        self.spawns.sort_by_key(|s| (s.room, s.x, s.y));
        self.stations.sort_by_key(|s| (s.room, s.kind, s.x, s.y));
        self.furniture.sort_by_key(|s| (s.room, s.kind, s.x, s.y));
    }

    /// Canonical bytes: schema, then every list as a `u16` count and fixed-size entries,
    /// integers little-endian, in canonical order.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(WORLD_SCHEMA_VERSION.to_le_bytes());
        let count = |out: &mut Vec<u8>, n: usize| out.extend((n as u16).to_le_bytes());
        count(&mut out, self.slabs.len());
        for s in &self.slabs {
            out.push(s.level as u8);
            out.push(s.owner.code());
            for v in [s.x0, s.y0, s.x1, s.y1] {
                out.extend(v.to_le_bytes());
            }
        }
        count(&mut out, self.pieces.len());
        for p in &self.pieces {
            out.extend([p.kind as u8, axis_code(p.axis), p.line]);
            out.extend(p.from.to_le_bytes());
            out.extend(p.to.to_le_bytes());
            out.extend((p.bottom as u16).to_le_bytes());
            out.extend((p.top as u16).to_le_bytes());
            out.extend([p.owners[0].code(), p.owners[1].code()]);
        }
        count(&mut out, self.chamfers.len());
        for c in &self.chamfers {
            out.extend(c.x.to_le_bytes());
            out.extend(c.y.to_le_bytes());
            out.extend(c.inward.map(|v| v as u8));
        }
        count(&mut out, self.decor.len());
        for d in &self.decor {
            out.extend([d.kind as u8, axis_code(d.axis), d.line, side_code(d.face)]);
            out.extend(d.from.to_le_bytes());
            out.extend(d.to.to_le_bytes());
            out.extend((d.top as u16).to_le_bytes());
            out.push(d.owner.code());
        }
        count(&mut out, self.doors.len());
        for d in &self.doors {
            out.extend([d.room, side_code(d.side), d.kind as u8]);
            for v in [d.x, d.y, d.width, d.height] {
                out.extend(v.to_le_bytes());
            }
        }
        count(&mut out, self.rooms.len());
        for r in &self.rooms {
            out.push(r.id);
            out.extend(r.x.to_le_bytes());
            out.extend(r.y.to_le_bytes());
        }
        count(&mut out, self.spawns.len());
        for s in &self.spawns {
            out.push(s.room);
            out.extend(s.x.to_le_bytes());
            out.extend(s.y.to_le_bytes());
            out.push(s.facing);
        }
        count(&mut out, self.stations.len());
        for s in &self.stations {
            s.encode(&mut out);
        }
        count(&mut out, self.furniture.len());
        for s in &self.furniture {
            s.encode(&mut out);
        }
        out
    }

    /// SHA-256 of [`Self::encode`]; for diagnostics and comparison, never sent.
    pub fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.encode()).into()
    }

    /// Counts for logs and reports: slabs, walls (all pieces), openings, decor, spawns,
    /// workplaces.
    pub fn counts(&self) -> [usize; 7] {
        [
            self.slabs.len(),
            self.pieces.len() + self.chamfers.len(),
            self.doors.len(),
            self.decor.len(),
            self.spawns.len(),
            self.stations.len(),
            self.furniture.len(),
        ]
    }
}

/// Floor rectangles per space, merged greedily (rows along X, then equal rows along Y), and
/// the same rectangles as ceilings.
fn slabs(owners: &[Owner], graph: &PassageGraph) -> Vec<Slab> {
    let at = |x: usize, y: usize| Cell::new(x, y).expect("on the map");
    let mut used = vec![false; owners.len()];
    let mut out = Vec::new();
    for y in 0..MAP_SIZE {
        for x in 0..MAP_SIZE {
            let start = at(x, y);
            if used[start.generator_index()] || !graph.is_floor(start) {
                continue;
            }
            let owner = owners[start.generator_index()];
            let fits = |cx: usize, cy: usize| {
                let cell = at(cx, cy);
                !used[cell.generator_index()]
                    && graph.is_floor(cell)
                    && owners[cell.generator_index()] == owner
            };
            let mut x1 = x + 1;
            while x1 < MAP_SIZE && fits(x1, y) {
                x1 += 1;
            }
            let mut y1 = y + 1;
            while y1 < MAP_SIZE && (x..x1).all(|cx| fits(cx, y1)) {
                y1 += 1;
            }
            for cx in x..x1 {
                for cy in y..y1 {
                    used[at(cx, cy).generator_index()] = true;
                }
            }
            let mm = |v: usize| (v as i64 * CELL) as u32;
            for level in [Level::Floor, Level::Ceiling] {
                out.push(Slab {
                    level,
                    owner,
                    x0: mm(x),
                    y0: mm(y),
                    x1: mm(x1),
                    y1: mm(y1),
                });
            }
        }
    }
    out
}

/// Stretches full-height walls along X by half a thickness past every end that no collinear
/// piece continues, closing the notch where they meet walls along Y.
fn close_corners(pieces: &mut [Piece]) {
    let mut ends: HashMap<(u8, i32), usize> = HashMap::new();
    for p in pieces.iter().filter(|p| p.axis == Axis::X) {
        *ends.entry((p.line, p.from)).or_default() += 1;
        *ends.entry((p.line, p.to)).or_default() += 1;
    }
    let free = |line: u8, at: i32| ends.get(&(line, at)).copied().unwrap_or(0) == 1;
    let extend: Vec<(bool, bool)> = pieces
        .iter()
        .map(|p| {
            let eligible = p.axis == Axis::X && p.full_height();
            (
                eligible && free(p.line, p.from),
                eligible && free(p.line, p.to),
            )
        })
        .collect();
    for (p, (start, end)) in pieces.iter_mut().zip(extend) {
        if start {
            p.from -= HALF_WALL as i32;
        }
        if end {
            p.to += HALF_WALL as i32;
        }
    }
}

/// The room holding an assembly zone and the zone's rectangle in millimetres.
fn assembly_zones(map: &MapDescription) -> Result<Vec<(u8, Rect)>, WorldError> {
    map.zones
        .iter()
        .filter(|z| z.kind == ZoneKind::Assembly)
        .map(|zone| {
            let mut rooms = map.rooms.iter().filter(|room| {
                let r = room.rect;
                r.x <= zone.rect.x
                    && r.y <= zone.rect.y
                    && zone.rect.x + zone.rect.width <= r.x + r.width
                    && zone.rect.y + zone.rect.depth <= r.y + r.depth
            });
            match (rooms.next(), rooms.next()) {
                (Some(room), None) => Ok((room.id, Rect::of_cells(zone.rect))),
                _ => Err(WorldError::Zone(zone.rect)),
            }
        })
        .collect()
}

/// Count of private doors (legacy diagnostic maps have none).
fn spawn_count(map: &MapDescription, room: u8) -> usize {
    if room == super::scene::BARRACKS
        && map
            .doors
            .iter()
            .any(|d| d.room == room && d.kind == DoorKind::Decorative)
    {
        BARRACKS_SPAWNS
    } else {
        SPAWNS_PER_ZONE
    }
}

/// One spawn for each decorative private room door, facing inward into the hall.
/// The same door and the same centre are computed on the server and client.
fn private_spawns(map: &MapDescription, room: u8) -> Result<Vec<SpawnPoint>, WorldError> {
    let mut points = Vec::new();
    if room != super::scene::BARRACKS {
        return Ok(points);
    }
    let layout = map.room(room).ok_or(WorldError::Spawn {
        room,
        index: 0,
        reason: "missing barracks",
    })?;
    for (index, door) in map
        .doors
        .iter()
        .enumerate()
        .filter(|(_, d)| d.room == room && d.kind == DoorKind::Decorative)
    {
        let cells = door
            .inside_cells(layout.rect)
            .filter(|c| !c.is_empty())
            .ok_or(WorldError::Door(index))?;
        let (axis, line, first) = edge_place(cells[0], door.side);
        let along = first as i64 * CELL + door.width as i64 * CELL / 2;
        let edge = line as i64 * CELL;
        let (x, y) = match axis {
            Axis::X => (along, edge),
            Axis::Y => (edge, along),
        };
        let (dx, dy) = door.side.opposite().step();
        let facing = match door.side.opposite() {
            Side::MaxX => 0,
            Side::MaxY => 2,
            Side::MinX => 4,
            Side::MinY => 6,
        };
        points.push(SpawnPoint {
            room,
            x: (x + dx as i64 * PRIVATE_SPAWN_OFFSET_MM) as u32,
            y: (y + dy as i64 * PRIVATE_SPAWN_OFFSET_MM) as u32,
            facing,
        });
    }
    points.sort_by_key(|s| (s.x, s.y, s.facing));
    Ok(points)
}

/// The planned eight points of other assembly zones: two rows of four along the zone's long
/// axis (the main corridor's axis for a square zone), facing each other across the middle.
/// A narrow hall (barracks, ≤ 5 m) spreads them out; a wide room keeps them together.
pub fn ideal_spawns(map: &MapDescription) -> Result<Vec<SpawnPoint>, WorldError> {
    let main_axis_x = map
        .zones
        .iter()
        .find(|z| z.kind == ZoneKind::MainCorridor)
        .is_none_or(|z| z.rect.width >= z.rect.depth);
    let mut out = Vec::new();
    for (room, area) in assembly_zones(map)? {
        let private = private_spawns(map, room)?;
        if !private.is_empty() {
            out.extend(private);
            continue;
        }
        let (w, d) = (area.x1 - area.x0, area.y1 - area.y0);
        let along_x = if w != d { w > d } else { main_axis_x };
        let (offset, step) = if w.min(d) <= 5 * CELL {
            (750, 3000)
        } else {
            (1000, 1500)
        };
        let (cx, cy) = ((area.x0 + area.x1) / 2, (area.y0 + area.y1) / 2);
        for row in [-1i64, 1] {
            for k in 0..4i64 {
                let a = (2 * k - 3) * step / 2;
                let p = row * offset;
                let (x, y, facing) = if along_x {
                    (cx + a, cy + p, if row < 0 { 2 } else { 6 })
                } else {
                    (cx + p, cy + a, if row < 0 { 0 } else { 4 })
                };
                out.push(SpawnPoint {
                    room,
                    x: x.max(0) as u32,
                    y: y.max(0) as u32,
                    facing,
                });
            }
        }
    }
    Ok(out)
}

/// Grid of fallback positions tried, nearest first, when a planned point is not allowed.
const SPAWN_SEARCH_MM: i64 = 250;

/// Eight checked spawn points per assembly zone. Each planned point is used as it is when
/// allowed (on every generated map so far); otherwise the nearest allowed point of a 250 mm
/// grid in the zone takes its place, keeping its facing.
fn spawns(map: &MapDescription, world: &WorldDescription) -> Result<Vec<SpawnPoint>, WorldError> {
    let ideal = ideal_spawns(map)?;
    let mut out: Vec<SpawnPoint> = Vec::new();
    for (room, area) in assembly_zones(map)? {
        let zone = ZoneProbe::new(area, world);
        let planned: Vec<_> = ideal.iter().filter(|p| p.room == room).collect();
        if planned.len() != spawn_count(map, room) {
            return Err(WorldError::Spawn {
                room,
                index: 0,
                reason: "wrong number of spawn points",
            });
        }
        let first = out.len();
        for (index, plan) in planned.into_iter().enumerate() {
            let taken = &out[first..];
            let fits = |x: i64, y: i64| zone.reject(x, y).is_none() && spaced(taken, x, y);
            let (px, py) = (plan.x as i64, plan.y as i64);
            let spot = if fits(px, py) {
                Some((px, py))
            } else if spawn_count(map, room) == BARRACKS_SPAWNS {
                // A private-door spawn must stay at its door; regenerate an invalid map.
                None
            } else {
                let mut candidates: Vec<(i64, i64)> = (0..)
                    .map(|i| area.x0 + SPAWN_SEARCH_MM / 2 + i * SPAWN_SEARCH_MM)
                    .take_while(|&x| x < area.x1)
                    .flat_map(|x| {
                        (0..)
                            .map(|j| area.y0 + SPAWN_SEARCH_MM / 2 + j * SPAWN_SEARCH_MM)
                            .take_while(|&y| y < area.y1)
                            .map(move |y| (x, y))
                    })
                    .collect();
                candidates.sort_by_key(|&(x, y)| ((x - px).pow(2) + (y - py).pow(2), x, y));
                candidates.into_iter().find(|&(x, y)| fits(x, y))
            };
            let Some((x, y)) = spot else {
                return Err(WorldError::Spawn {
                    room,
                    index,
                    reason: zone
                        .reject(px, py)
                        .unwrap_or("overlaps another spawn point"),
                });
            };
            out.push(SpawnPoint {
                x: x as u32,
                y: y as u32,
                ..*plan
            });
        }
    }
    Ok(out)
}

/// Edges of both axes: lines 0..=64, 64 edges on each.
const EDGE_SLOTS: usize = 2 * (MAP_SIZE + 1) * MAP_SIZE;

fn edge_slot(axis: Axis, line: u8, at: u8) -> usize {
    (axis_code(axis) as usize * (MAP_SIZE + 1) + line as usize) * MAP_SIZE + at as usize
}

fn spaced(taken: &[SpawnPoint], x: i64, y: i64) -> bool {
    let spacing = SPAWN_SPACING_MM as i64;
    taken.iter().all(|other| {
        let (dx, dy) = (other.x as i64 - x, other.y as i64 - y);
        dx * dx + dy * dy >= spacing * spacing
    })
}

/// What a spawn capsule needs inside one assembly zone.
struct ZoneProbe<'a> {
    zone: Rect,
    obstacles: Vec<Rect>,
    world: &'a WorldDescription,
    /// 100 mm raster of the zone reached from its cell centres, `i * h + j`.
    reached: Vec<bool>,
    h: usize,
}

impl<'a> ZoneProbe<'a> {
    const STEP: i64 = 100;

    fn new(zone: Rect, world: &'a WorldDescription) -> Self {
        let obstacles = world
            .pieces
            .iter()
            .filter(|p| p.bottom < PROBE_HEIGHT_MM)
            .map(Piece::footprint)
            .chain(world.decor.iter().map(Decor::footprint))
            // Only what a capsule inside the zone can touch.
            .filter(|r: &Rect| {
                let reach = CAPSULE_RADIUS_MM as i64;
                r.x1 > zone.x0 - reach
                    && r.x0 < zone.x1 + reach
                    && r.y1 > zone.y0 - reach
                    && r.y0 < zone.y1 + reach
            })
            .collect();
        let (w, h) = (
            ((zone.x1 - zone.x0) / Self::STEP) as usize,
            ((zone.y1 - zone.y0) / Self::STEP) as usize,
        );
        let mut probe = Self {
            zone,
            obstacles,
            world,
            reached: vec![false; w * h],
            h,
        };
        let centre = |i: usize, j: usize| {
            (
                zone.x0 + i as i64 * Self::STEP + Self::STEP / 2,
                zone.y0 + j as i64 * Self::STEP + Self::STEP / 2,
            )
        };
        // Blocked pixels: each obstacle marks only the pixels near it.
        let radius = CAPSULE_RADIUS_MM as i64;
        let mut blocked = vec![false; w * h];
        for r in &probe.obstacles {
            let lo = |v: i64, origin: i64, n: usize| {
                ((v - radius - origin) / Self::STEP - 1).clamp(0, n as i64) as usize
            };
            let hi = |v: i64, origin: i64, n: usize| {
                ((v + radius - origin) / Self::STEP + 2).clamp(0, n as i64) as usize
            };
            for i in lo(r.x0, zone.x0, w)..hi(r.x1, zone.x0, w) {
                for j in lo(r.y0, zone.y0, h)..hi(r.y1, zone.y0, h) {
                    let (x, y) = centre(i, j);
                    if r.distance_sq(x, y) < radius * radius {
                        blocked[i * h + j] = true;
                    }
                }
            }
        }
        let mut queue = VecDeque::new();
        let per_cell = (CELL / Self::STEP) as usize;
        for i in (per_cell / 2..w).step_by(per_cell) {
            for j in (per_cell / 2..h).step_by(per_cell) {
                if !blocked[i * h + j] && !std::mem::replace(&mut probe.reached[i * h + j], true) {
                    queue.push_back((i, j));
                }
            }
        }
        while let Some((i, j)) = queue.pop_front() {
            let mut visit = |at: usize, next: (usize, usize)| {
                if !probe.reached[at] && !blocked[at] {
                    probe.reached[at] = true;
                    queue.push_back(next);
                }
            };
            if i > 0 {
                visit((i - 1) * h + j, (i - 1, j));
            }
            if i + 1 < w {
                visit((i + 1) * h + j, (i + 1, j));
            }
            if j > 0 {
                visit(i * h + j - 1, (i, j - 1));
            }
            if j + 1 < h {
                visit(i * h + j + 1, (i, j + 1));
            }
        }
        probe
    }

    fn free(&self, x: i64, y: i64) -> bool {
        let radius = CAPSULE_RADIUS_MM as i64;
        self.obstacles
            .iter()
            .all(|r| r.distance_sq(x, y) >= radius * radius)
    }

    /// Why a capsule cannot stand at `(x, y)`, or `None` when it can.
    fn reject(&self, x: i64, y: i64) -> Option<&'static str> {
        let radius = CAPSULE_RADIUS_MM as i64;
        let zone = self.zone;
        if x - radius < zone.x0
            || x + radius > zone.x1
            || y - radius < zone.y0
            || y + radius > zone.y1
        {
            return Some("capsule leaves the zone");
        }
        if !self.free(x, y) {
            return Some("capsule touches a wall or panel");
        }
        let clearance = SPAWN_DOOR_CLEARANCE_MM as i64;
        if self
            .world
            .doors
            .iter()
            .any(|d| d.opening().distance_sq(x, y) < clearance * clearance)
        {
            return Some("too close to a doorway");
        }
        let (i, j) = (
            ((x - zone.x0) / Self::STEP) as usize,
            ((y - zone.y0) / Self::STEP) as usize,
        );
        if !self.reached[i * self.h + j] {
            return Some("not reachable inside the zone");
        }
        None
    }
}

#[doc(hidden)]
pub mod audit;
#[cfg(test)]
mod tests;
