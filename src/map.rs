//! Shared map contract (stage 3.1, zones and fixed core since 3.2, interiors and passages since 3.3,
//! canonical wire form and digest since 3.4, world description and spawn points since 3.5).
//!
//! The server is the only source of a layout. This module holds what server and clients
//! must agree on: grid size, cell codes, every index and coordinate conversion, and an
//! immutable description of a finished map (rooms with orientation, doors with side and
//! opening). No server tasks, Bevy resources or graphics here.
//!
//! Conventions (see docs/development/STAGE_3_1_DETAIL.md):
//! - 64×64 cells of 1×1 m, 16×16-cell chunks, 4×4 chunks.
//! - Logical `x` → world `X`, logical `y` → world `Z`, `Y` up, floor at `Y = 0`.
//! - Cell centre: `(x + 0.5 − 32, 0, y + 0.5 − 32)`. Walls lie on cell edges.
//! - Generator storage index: `x * 64 + y`. Network: chunk `cy * 4 + cx`, local `ly * 16 + lx`.
//! - Network and stored formats use integers only; never floats or struct memory.
//! - Room-local frames turn with [`Turn`]; see [`RoomLayout::local_cell`].

use bevy::math::Vec3;
use serde::{Deserialize, Serialize};

pub mod assembly;
pub mod chamfer;
pub mod passage;
pub mod physics;
pub mod scene;
pub mod stations;
pub mod wire;
pub mod world;

pub const MAP_SIZE: usize = 64;
pub const MAP_CHUNK_SIZE: usize = 16;
pub const MAP_CHUNKS_PER_AXIS: usize = MAP_SIZE / MAP_CHUNK_SIZE;
pub const MAP_CHUNK_COUNT: usize = MAP_CHUNKS_PER_AXIS * MAP_CHUNKS_PER_AXIS;
pub const MAP_CELL_COUNT: usize = MAP_SIZE * MAP_SIZE;
/// Edge length of one cell in metres.
pub const CELL_SIZE_M: f32 = 1.0;
/// Interior details are measured in whole millimetres.
pub const MM_PER_CELL: u32 = 1000;
/// World offset of cell (0, 0)'s minimum corner on X and Z.
pub const MAP_HALF_M: f32 = MAP_SIZE as f32 * CELL_SIZE_M / 2.0;

/// Version of the layout produced by the current server generator.
/// 2: fixed core from stage 3.2 (centred laboratory, 15 m main corridor, turned main exit).
/// 3: full layout from stage 3.3 (interiors, 3 m corridors without narrowing, toilet doors).
/// 4: corridors from stage 6B (main corridor 15 × 6 in line with the exit, tidy joints and turns).
pub const MAP_ALGORITHM_VERSION: u16 = 4;
/// Main corridor between the main exit and the laboratory, in cells (design: 15 × 6).
pub const MAIN_CORRIDOR_LENGTH: u8 = 15;
pub const MAIN_CORRIDOR_WIDTH: u8 = 6;

/// Raw cell codes kept for grid compatibility.
pub mod code {
    pub const VOID: u8 = 0;
    pub const CORRIDOR: u8 = 1;
    pub const ROOM_FIRST: u8 = 2;
    pub const ROOM_LAST: u8 = 13;
    /// A doorway cell. The code alone does not say which room or which side:
    /// that lives in [`super::DoorLayout`].
    pub const DOOR: u8 = 14;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellKind {
    Void,
    Corridor,
    Room(u8),
    Door,
}

impl CellKind {
    pub fn from_code(value: u8) -> Option<Self> {
        match value {
            code::VOID => Some(Self::Void),
            code::CORRIDOR => Some(Self::Corridor),
            code::ROOM_FIRST..=code::ROOM_LAST => Some(Self::Room(value)),
            code::DOOR => Some(Self::Door),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Void => code::VOID,
            Self::Corridor => code::CORRIDOR,
            Self::Room(id) => id,
            Self::Door => code::DOOR,
        }
    }

    pub fn is_walkable(self) -> bool {
        !matches!(self, Self::Void)
    }
}

/// Side of a cell or rectangle, named by axis so there is no compass ambiguity.
/// `MinY`/`MaxY` are the −Z/+Z sides in the world.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Side {
    MinX,
    MaxX,
    MinY,
    MaxY,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::MinX, Side::MaxX, Side::MinY, Side::MaxY];

    /// Outward step in logical cells.
    pub fn step(self) -> (i32, i32) {
        match self {
            Side::MinX => (-1, 0),
            Side::MaxX => (1, 0),
            Side::MinY => (0, -1),
            Side::MaxY => (0, 1),
        }
    }

    /// Outward unit normal in world space.
    pub fn world_normal(self) -> Vec3 {
        let (dx, dy) = self.step();
        Vec3::new(dx as f32, 0.0, dy as f32)
    }

    pub fn opposite(self) -> Side {
        match self {
            Side::MinX => Side::MaxX,
            Side::MaxX => Side::MinX,
            Side::MinY => Side::MaxY,
            Side::MaxY => Side::MinY,
        }
    }
}

/// One map cell with logical coordinates in `0..64`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Cell {
    pub x: u8,
    pub y: u8,
}

impl Cell {
    pub fn new(x: usize, y: usize) -> Option<Self> {
        (x < MAP_SIZE && y < MAP_SIZE).then_some(Self {
            x: x as u8,
            y: y as u8,
        })
    }

    pub fn new_signed(x: i32, y: i32) -> Option<Self> {
        if x < 0 || y < 0 {
            return None;
        }
        Self::new(x as usize, y as usize)
    }

    pub fn all() -> impl Iterator<Item = Cell> {
        (0..MAP_SIZE).flat_map(|x| (0..MAP_SIZE).map(move |y| Cell::new(x, y).unwrap()))
    }

    pub fn xy(self) -> (usize, usize) {
        (self.x as usize, self.y as usize)
    }

    /// Index in the generator's X-major storage: `x * 64 + y`.
    pub fn generator_index(self) -> usize {
        self.x as usize * MAP_SIZE + self.y as usize
    }

    pub fn from_generator_index(index: usize) -> Option<Self> {
        (index < MAP_CELL_COUNT).then(|| Self::new(index / MAP_SIZE, index % MAP_SIZE).unwrap())
    }

    /// Network chunk index: `cy * 4 + cx`.
    pub fn chunk_index(self) -> u16 {
        let cx = self.x as usize / MAP_CHUNK_SIZE;
        let cy = self.y as usize / MAP_CHUNK_SIZE;
        (cy * MAP_CHUNKS_PER_AXIS + cx) as u16
    }

    /// Index inside a network chunk: `ly * 16 + lx`.
    pub fn local_index(self) -> usize {
        let lx = self.x as usize % MAP_CHUNK_SIZE;
        let ly = self.y as usize % MAP_CHUNK_SIZE;
        ly * MAP_CHUNK_SIZE + lx
    }

    pub fn from_chunk(chunk: u16, local: usize) -> Option<Self> {
        let chunk = chunk as usize;
        if chunk >= MAP_CHUNK_COUNT || local >= MAP_CHUNK_SIZE * MAP_CHUNK_SIZE {
            return None;
        }
        let (cx, cy) = (chunk % MAP_CHUNKS_PER_AXIS, chunk / MAP_CHUNKS_PER_AXIS);
        let (lx, ly) = (local % MAP_CHUNK_SIZE, local / MAP_CHUNK_SIZE);
        Self::new(cx * MAP_CHUNK_SIZE + lx, cy * MAP_CHUNK_SIZE + ly)
    }

    /// World position of the cell centre on the floor.
    pub fn world_center(self) -> Vec3 {
        Vec3::new(
            (self.x as f32 + 0.5) * CELL_SIZE_M - MAP_HALF_M,
            0.0,
            (self.y as f32 + 0.5) * CELL_SIZE_M - MAP_HALF_M,
        )
    }

    /// World position of the centre of one cell edge (where a wall would stand).
    pub fn world_edge_center(self, side: Side) -> Vec3 {
        let (dx, dy) = self.step_half(side);
        self.world_center() + Vec3::new(dx, 0.0, dy)
    }

    fn step_half(self, side: Side) -> (f32, f32) {
        let (dx, dy) = side.step();
        (dx as f32 * CELL_SIZE_M / 2.0, dy as f32 * CELL_SIZE_M / 2.0)
    }

    /// Cell containing a world point. Points exactly on an edge belong to the cell on the
    /// +X/+Z side; the map's outer +X/+Z edges belong to no cell.
    pub fn from_world(point: Vec3) -> Option<Self> {
        let x = ((point.x + MAP_HALF_M) / CELL_SIZE_M).floor();
        let y = ((point.z + MAP_HALF_M) / CELL_SIZE_M).floor();
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        Self::new_signed(x as i32, y as i32)
    }

    pub fn neighbor(self, side: Side) -> Option<Self> {
        let (dx, dy) = side.step();
        Self::new_signed(self.x as i32 + dx, self.y as i32 + dy)
    }
}

/// Cells of one network chunk, in `ly * 16 + lx` order, read from a generator-order grid.
pub fn chunk_cells(generator_grid: &[u8], chunk: u16) -> Vec<u8> {
    assert_eq!(generator_grid.len(), MAP_CELL_COUNT, "grid must be 64×64");
    (0..MAP_CHUNK_SIZE * MAP_CHUNK_SIZE)
        .map(|local| generator_grid[Cell::from_chunk(chunk, local).unwrap().generator_index()])
        .collect()
}

/// Rebuilds a generator-order grid from network chunks. Returns `None` if a chunk is
/// missing, repeated or malformed.
pub fn grid_from_chunks<'a>(chunks: impl IntoIterator<Item = (u16, &'a [u8])>) -> Option<Vec<u8>> {
    let mut grid = vec![0; MAP_CELL_COUNT];
    let mut seen = [false; MAP_CHUNK_COUNT];
    for (index, cells) in chunks {
        let slot = seen.get_mut(index as usize)?;
        if *slot || cells.len() != MAP_CHUNK_SIZE * MAP_CHUNK_SIZE {
            return None;
        }
        *slot = true;
        for (local, &value) in cells.iter().enumerate() {
            grid[Cell::from_chunk(index, local)?.generator_index()] = value;
        }
    }
    seen.iter().all(|&s| s).then_some(grid)
}

/// Half-open rectangle of cells: `x..x + width`, `y..y + depth`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct CellRect {
    pub x: u8,
    pub y: u8,
    pub width: u8,
    pub depth: u8,
}

impl CellRect {
    pub fn fits_map(self) -> bool {
        self.width > 0
            && self.depth > 0
            && self.x as usize + self.width as usize <= MAP_SIZE
            && self.y as usize + self.depth as usize <= MAP_SIZE
    }

    pub fn contains(self, cell: Cell) -> bool {
        (self.x..self.x + self.width).contains(&cell.x)
            && (self.y..self.y + self.depth).contains(&cell.y)
    }

    pub fn intersects(self, other: CellRect) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.depth
            && other.y < self.y + self.depth
    }

    pub fn cells(self) -> impl Iterator<Item = Cell> {
        (self.x..self.x + self.width)
            .flat_map(move |x| (self.y..self.y + self.depth).map(move |y| Cell { x, y }))
    }

    /// Length of a side in cells.
    pub fn side_length(self, side: Side) -> u8 {
        match side {
            Side::MinX | Side::MaxX => self.depth,
            Side::MinY | Side::MaxY => self.width,
        }
    }

    /// The `offset`-th cell along a side, counted from the side's minimum corner.
    pub fn side_cell(self, side: Side, offset: u8) -> Option<Cell> {
        if !self.fits_map() || offset >= self.side_length(side) {
            return None;
        }
        Some(match side {
            Side::MinX => Cell {
                x: self.x,
                y: self.y + offset,
            },
            Side::MaxX => Cell {
                x: self.x + self.width - 1,
                y: self.y + offset,
            },
            Side::MinY => Cell {
                x: self.x + offset,
                y: self.y,
            },
            Side::MaxY => Cell {
                x: self.x + offset,
                y: self.y + self.depth - 1,
            },
        })
    }
}

/// Quarter turns of a room's local frame. Odd turns swap local width and length on the map.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Turn {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Turn {
    pub fn swaps_axes(self) -> bool {
        matches!(self, Turn::R90 | Turn::R270)
    }

    /// Map side of a side given in the room's own frame (see [`RoomLayout::local_cell`]).
    pub fn apply_side(self, local: Side) -> Side {
        use Side::*;
        match (self, local) {
            (Turn::R0, side) => side,
            (Turn::R90, MinX) => MinY,
            (Turn::R90, MaxX) => MaxY,
            (Turn::R90, MinY) => MaxX,
            (Turn::R90, MaxY) => MinX,
            (Turn::R180, side) => side.opposite(),
            (Turn::R270, MinX) => MaxY,
            (Turn::R270, MaxX) => MinY,
            (Turn::R270, MinY) => MinX,
            (Turn::R270, MaxY) => MaxX,
        }
    }
}

/// A placed room: its ID, the occupied rectangle in map cells and the local frame's turn.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct RoomLayout {
    pub id: u8,
    pub rect: CellRect,
    pub turn: Turn,
}

impl RoomLayout {
    /// Size in the room's own frame (width, length), independent of placement.
    pub fn local_size(self) -> (u8, u8) {
        if self.turn.swaps_axes() {
            (self.rect.depth, self.rect.width)
        } else {
            (self.rect.width, self.rect.depth)
        }
    }

    /// Map cell of a cell in the room's own frame. Local `x` runs across the width,
    /// local `y` along the length. Turns: `R0` local +x → map +x, +y → map +y;
    /// `R90` +x → map +y, +y → map −x; `R180` +x → −x, +y → −y; `R270` +x → −y, +y → +x.
    /// In the world map +y is +Z, so `R90` is a −90° rotation about world Y.
    pub fn local_cell(self, x: u8, y: u8) -> Option<Cell> {
        let (width, length) = self.local_size();
        if x >= width || y >= length || !self.rect.fits_map() {
            return None;
        }
        let (dx, dy) = match self.turn {
            Turn::R0 => (x, y),
            Turn::R90 => (length - 1 - y, x),
            Turn::R180 => (width - 1 - x, length - 1 - y),
            Turn::R270 => (y, width - 1 - x),
        };
        Some(Cell {
            x: self.rect.x + dx,
            y: self.rect.y + dy,
        })
    }

    /// Map cell and map side of one edge of a cell given in the room's own frame.
    pub fn local_edge(self, x: u8, y: u8, local_side: Side) -> Option<(Cell, Side)> {
        Some((self.local_cell(x, y)?, self.turn.apply_side(local_side)))
    }

    /// Map rectangle of a rectangle in the room's own frame (interior parts such as the
    /// containment glass or barracks sections).
    pub fn local_rect(self, local: LocalRect) -> Option<CellRect> {
        if local.width == 0 || local.length == 0 {
            return None;
        }
        let a = self.local_cell(local.x, local.y)?;
        let b = self.local_cell(
            local.x.checked_add(local.width - 1)?,
            local.y.checked_add(local.length - 1)?,
        )?;
        Some(CellRect {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            width: a.x.abs_diff(b.x) + 1,
            depth: a.y.abs_diff(b.y) + 1,
        })
    }
}

/// Rectangle in a room's own frame: `x..x + width` across, `y..y + length` along the room.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct LocalRect {
    pub x: u8,
    pub y: u8,
    pub width: u8,
    pub length: u8,
}

/// Areas with fixed meaning that are not rooms.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum ZoneKind {
    /// The 15 × 5 corridor between the main exit and the laboratory. Never widened,
    /// extended or crossed by generated corridors.
    MainCorridor,
    /// Empty space outside the main exit door: no rooms and no corridors.
    ExitReserve,
    /// Where the crew gathers and appears: the laboratory and the barracks hall.
    Assembly,
    /// The fixed 1 × 3 passage between the laboratory and its storage; exempt from the
    /// 3 m corridor width rule.
    Vestibule,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct ZoneLayout {
    pub kind: ZoneKind,
    pub rect: CellRect,
}

/// Direction a [`GridSegment`] runs in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Axis {
    X,
    Y,
}

/// A run of cell edges on one grid line, where walls stand. `Axis::X`: the line `y = line`
/// between cell rows `line − 1` and `line`, over cells `x` in `from..to`. `Axis::Y`: the line
/// `x = line`, over cells `y` in `from..to`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct GridSegment {
    pub axis: Axis,
    pub line: u8,
    pub from: u8,
    pub to: u8,
}

impl GridSegment {
    /// The single edge on `side` of `cell`.
    pub fn edge(cell: Cell, side: Side) -> Self {
        let (axis, line, at) = match side {
            Side::MinX => (Axis::Y, cell.x, cell.y),
            Side::MaxX => (Axis::Y, cell.x + 1, cell.y),
            Side::MinY => (Axis::X, cell.y, cell.x),
            Side::MaxY => (Axis::X, cell.y + 1, cell.x),
        };
        Self {
            axis,
            line,
            from: at,
            to: at + 1,
        }
    }

    /// Edges on `side` of every cell from `a` to `b`; `None` unless they share one line.
    pub fn spanning(a: Cell, b: Cell, side: Side) -> Option<Self> {
        let (first, last) = (Self::edge(a, side), Self::edge(b, side));
        (first.axis == last.axis && first.line == last.line).then(|| Self {
            from: first.from.min(last.from),
            to: first.to.max(last.to),
            ..first
        })
    }

    /// Each edge as the cell on its −X/−Y side and that cell's `MaxX`/`MaxY` side. `None`
    /// where the line is the map's outer border.
    pub fn edges(self) -> impl Iterator<Item = Option<(Cell, Side)>> {
        (self.from..self.to).map(move |at| match self.axis {
            Axis::X => Some((
                Cell::new(at as usize, (self.line as usize).checked_sub(1)?)?,
                Side::MaxY,
            )),
            Axis::Y => Some((
                Cell::new((self.line as usize).checked_sub(1)?, at as usize)?,
                Side::MaxX,
            )),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum BarrierKind {
    /// The armored glass in front of the doppelganger's cell in containment.
    ArmoredGlass,
    /// Walls of the closed barracks sections.
    Partition,
}

/// An impassable wall inside one room.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Barrier {
    pub room: u8,
    pub kind: BarrierKind,
    pub segment: GridSegment,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum MockDoorKind {
    /// Closed door of a barracks section, on a partition.
    SectionDoor,
    /// Single toilet door on a blank wall of an ordinary corridor; cannot be entered.
    ToiletDoor,
}

/// A door that never opens: it changes neither the grid nor the passages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct MockDoor {
    pub kind: MockDoorKind,
    pub segment: GridSegment,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum DoorKind {
    /// Opening between a room and the corridor network.
    Regular,
    /// The base's exit. Its outer side leads outside the playable grid.
    MainExit,
    /// Decorative door on a solid wall: no opening and no grid change.
    Decorative,
}

/// A doorway in a room wall: which room, which side, and the opening along that side.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct DoorLayout {
    pub room: u8,
    pub side: Side,
    /// First cell of the opening, counted from the side's minimum corner.
    pub start: u8,
    /// Opening width in cells.
    pub width: u8,
    pub kind: DoorKind,
}

impl DoorLayout {
    /// Room cells forming the opening, along the given room's side.
    pub fn inside_cells(self, room: CellRect) -> Option<Vec<Cell>> {
        (self.start..self.start.checked_add(self.width)?)
            .map(|offset| room.side_cell(self.side, offset))
            .collect()
    }
}

/// Immutable description of a finished map, as published by the server.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MapDescription {
    pub algorithm: u16,
    pub seed: u64,
    /// Fingerprint of the generator settings (rooms.json and constants), computed by the server.
    pub settings_fingerprint: u64,
    /// Cell codes in generator order. Read through [`Cell::generator_index`] only.
    pub grid: Vec<u8>,
    pub rooms: Vec<RoomLayout>,
    pub doors: Vec<DoorLayout>,
    pub zones: Vec<ZoneLayout>,
    pub barriers: Vec<Barrier>,
    pub mock_doors: Vec<MockDoor>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MapError {
    GridSize(usize),
    UnknownCode {
        cell: Cell,
        value: u8,
    },
    BadRoomId(u8),
    DuplicateRoom(u8),
    RoomOutOfMap(u8),
    RoomsOverlap(u8, u8),
    RoomCellMismatch {
        room: u8,
        cell: Cell,
        value: u8,
    },
    StrayRoomCell {
        room: u8,
        cell: Cell,
    },
    DoorWithoutRoom(u8),
    DoorOutsideSide {
        room: u8,
        side: Side,
    },
    DoorCellMismatch {
        room: u8,
        cell: Cell,
        value: u8,
    },
    DoorWithoutApproach {
        room: u8,
        cell: Cell,
    },
    ZoneOutOfMap(ZoneKind),
    ZoneCount {
        kind: ZoneKind,
        count: usize,
    },
    MainCorridorCell {
        cell: Cell,
        value: u8,
    },
    MainCorridorShape {
        length: u8,
        width: u8,
    },
    /// An end of the main corridor does not face exactly one room along its whole width.
    MainCorridorEnd(Side),
    ExitReserveCell {
        cell: Cell,
        value: u8,
    },
    AssemblyOutsideRoom,
    MainExitCount(usize),
    /// The main exit door is not on one of its room's long sides.
    MainExitSide(Side),
    MainExitOutside {
        cell: Cell,
    },
    /// The main corridor must join the exit room on the side opposite the main exit door.
    MainCorridorNotOppositeExit,
    VestibuleCell {
        cell: Cell,
        value: u8,
    },
    /// Index into `barriers`: off the map, empty, or not inside its room.
    BadBarrier(usize),
    /// Index into `mock_doors`: not on a partition (sections) or a blank corridor wall (toilets).
    BadMockDoor(usize),
    /// A room with no part that a door opens into.
    RoomUnreachable(u8),
    /// An open cell that a crew member cannot reach from an assembly zone.
    UnreachableCell(Cell),
    /// A cell reachable from an assembly zone that should be closed off.
    ExtraReachable(Cell),
    /// Something is reachable on both sides of a barrier or closed door.
    BarrierLeak {
        cell: Cell,
        side: Side,
    },
    /// An ordinary corridor cell that is not part of any 3 × 3 block of corridor.
    CorridorTooNarrow(Cell),
    /// A reachable cell the probe capsule cannot get to.
    CapsuleBlocked(Cell),
    /// A door the probe capsule cannot pass through.
    DoorTooNarrow {
        room: u8,
        side: Side,
    },
}

impl MapDescription {
    pub fn cell(&self, cell: Cell) -> u8 {
        self.grid[cell.generator_index()]
    }

    pub fn room(&self, id: u8) -> Option<&RoomLayout> {
        self.rooms.iter().find(|room| room.id == id)
    }

    /// Checks that grid, rooms and doors agree with each other.
    pub fn validate(&self) -> Result<(), MapError> {
        if self.grid.len() != MAP_CELL_COUNT {
            return Err(MapError::GridSize(self.grid.len()));
        }
        for cell in Cell::all() {
            let value = self.cell(cell);
            if CellKind::from_code(value).is_none() {
                return Err(MapError::UnknownCode { cell, value });
            }
        }
        for (i, room) in self.rooms.iter().enumerate() {
            if !(code::ROOM_FIRST..=code::ROOM_LAST).contains(&room.id) {
                return Err(MapError::BadRoomId(room.id));
            }
            if self.rooms[..i].iter().any(|other| other.id == room.id) {
                return Err(MapError::DuplicateRoom(room.id));
            }
            if !room.rect.fits_map() {
                return Err(MapError::RoomOutOfMap(room.id));
            }
            if let Some(other) = self.rooms[..i]
                .iter()
                .find(|o| o.rect.intersects(room.rect))
            {
                return Err(MapError::RoomsOverlap(other.id, room.id));
            }
            for cell in room.rect.cells() {
                let value = self.cell(cell);
                if value != room.id && value != code::DOOR {
                    return Err(MapError::RoomCellMismatch {
                        room: room.id,
                        cell,
                        value,
                    });
                }
            }
        }
        for cell in Cell::all() {
            if let Some(CellKind::Room(id)) = CellKind::from_code(self.cell(cell)) {
                let inside = self.room(id).is_some_and(|room| room.rect.contains(cell));
                if !inside {
                    return Err(MapError::StrayRoomCell { room: id, cell });
                }
            }
        }
        for door in &self.doors {
            let room = self
                .room(door.room)
                .ok_or(MapError::DoorWithoutRoom(door.room))?;
            let cells = door
                .inside_cells(room.rect)
                .filter(|cells| !cells.is_empty())
                .ok_or(MapError::DoorOutsideSide {
                    room: door.room,
                    side: door.side,
                })?;
            if door.kind == DoorKind::Decorative {
                continue;
            }
            for cell in cells {
                let value = self.cell(cell);
                if value != code::DOOR {
                    return Err(MapError::DoorCellMismatch {
                        room: door.room,
                        cell,
                        value,
                    });
                }
                if door.kind == DoorKind::Regular {
                    let approach = cell.neighbor(door.side).map(|outside| self.cell(outside));
                    if approach != Some(code::CORRIDOR) {
                        return Err(MapError::DoorWithoutApproach {
                            room: door.room,
                            cell,
                        });
                    }
                }
            }
        }
        self.validate_core()?;
        self.validate_interiors()?;
        self.validate_passages()
    }

    fn single_zone(&self, kind: ZoneKind) -> Result<CellRect, MapError> {
        let mut zones = self.zones.iter().filter(|zone| zone.kind == kind);
        match (zones.next(), zones.count()) {
            (Some(zone), 0) => Ok(zone.rect),
            (first, rest) => Err(MapError::ZoneCount {
                kind,
                count: first.map_or(0, |_| 1 + rest),
            }),
        }
    }

    /// The room every cell beyond one side of `rect` belongs to, if it is a single room.
    fn room_beyond(&self, rect: CellRect, side: Side) -> Option<u8> {
        let mut found = None;
        for offset in 0..rect.side_length(side) {
            let outside = rect.side_cell(side, offset)?.neighbor(side)?;
            let room = self.rooms.iter().find(|room| room.rect.contains(outside))?;
            if found.is_some_and(|id| id != room.id) {
                return None;
            }
            found = Some(room.id);
        }
        found
    }

    /// Zones and the fixed core: main corridor, exit reserve, assembly area, main exit door.
    fn validate_core(&self) -> Result<(), MapError> {
        if let Some(zone) = self.zones.iter().find(|zone| !zone.rect.fits_map()) {
            return Err(MapError::ZoneOutOfMap(zone.kind));
        }
        let corridor = self.single_zone(ZoneKind::MainCorridor)?;
        let reserve = self.single_zone(ZoneKind::ExitReserve)?;

        for cell in corridor.cells() {
            let value = self.cell(cell);
            if value != code::CORRIDOR {
                return Err(MapError::MainCorridorCell { cell, value });
            }
        }
        let along_x = corridor.width >= corridor.depth;
        let (length, width) = if along_x {
            (corridor.width, corridor.depth)
        } else {
            (corridor.depth, corridor.width)
        };
        if (length, width) != (MAIN_CORRIDOR_LENGTH, MAIN_CORRIDOR_WIDTH) {
            return Err(MapError::MainCorridorShape { length, width });
        }
        let ends = if along_x {
            [Side::MinX, Side::MaxX]
        } else {
            [Side::MinY, Side::MaxY]
        };
        let mut end_rooms = [0u8; 2];
        for (slot, side) in end_rooms.iter_mut().zip(ends) {
            *slot = self
                .room_beyond(corridor, side)
                .ok_or(MapError::MainCorridorEnd(side))?;
        }

        for cell in reserve.cells() {
            let value = self.cell(cell);
            if value != code::VOID {
                return Err(MapError::ExitReserveCell { cell, value });
            }
        }

        let assembly: Vec<_> = self
            .zones
            .iter()
            .filter(|zone| zone.kind == ZoneKind::Assembly)
            .collect();
        if assembly.len() != 2 {
            return Err(MapError::ZoneCount {
                kind: ZoneKind::Assembly,
                count: assembly.len(),
            });
        }
        for zone in self
            .zones
            .iter()
            .filter(|zone| zone.kind == ZoneKind::Vestibule)
        {
            for cell in zone.rect.cells() {
                let value = self.cell(cell);
                if value != code::CORRIDOR {
                    return Err(MapError::VestibuleCell { cell, value });
                }
            }
        }
        for zone in assembly {
            let inside = self
                .rooms
                .iter()
                .any(|room| zone.rect.cells().all(|cell| room.rect.contains(cell)));
            if !inside {
                return Err(MapError::AssemblyOutsideRoom);
            }
        }

        let exits: Vec<_> = self
            .doors
            .iter()
            .filter(|door| door.kind == DoorKind::MainExit)
            .collect();
        let [exit] = exits[..] else {
            return Err(MapError::MainExitCount(exits.len()));
        };
        let room = self
            .room(exit.room)
            .ok_or(MapError::DoorWithoutRoom(exit.room))?;
        let long_side = room.rect.width.max(room.rect.depth);
        if room.rect.side_length(exit.side) != long_side {
            return Err(MapError::MainExitSide(exit.side));
        }
        for cell in exit.inside_cells(room.rect).unwrap_or_default() {
            let outside = cell.neighbor(exit.side);
            if !outside.is_some_and(|outside| reserve.contains(outside)) {
                return Err(MapError::MainExitOutside { cell });
            }
        }
        let corridor_meets_exit = ends
            .iter()
            .zip(end_rooms)
            .any(|(&side, id)| id == exit.room && side == exit.side);
        if !corridor_meets_exit {
            return Err(MapError::MainCorridorNotOppositeExit);
        }
        Ok(())
    }

    /// Barriers lie inside their room; section doors on partitions; toilet doors on a blank
    /// wall of an ordinary corridor (corridor on one side, void on the other).
    fn validate_interiors(&self) -> Result<(), MapError> {
        let mut partitions = std::collections::HashSet::new();
        for (index, barrier) in self.barriers.iter().enumerate() {
            let room = self.room(barrier.room).ok_or(MapError::BadBarrier(index))?;
            let segment = barrier.segment;
            if segment.from >= segment.to || segment.to as usize > MAP_SIZE {
                return Err(MapError::BadBarrier(index));
            }
            for edge in segment.edges() {
                let (cell, side) = edge.ok_or(MapError::BadBarrier(index))?;
                let inside = cell
                    .neighbor(side)
                    .is_some_and(|other| room.rect.contains(cell) && room.rect.contains(other));
                if !inside {
                    return Err(MapError::BadBarrier(index));
                }
                if barrier.kind == BarrierKind::Partition {
                    partitions.insert((cell, side));
                }
            }
        }
        let special: Vec<CellRect> = self
            .zones
            .iter()
            .filter(|zone| matches!(zone.kind, ZoneKind::MainCorridor | ZoneKind::Vestibule))
            .map(|zone| zone.rect)
            .collect();
        for (index, door) in self.mock_doors.iter().enumerate() {
            let segment = door.segment;
            if segment.from >= segment.to || segment.to as usize > MAP_SIZE {
                return Err(MapError::BadMockDoor(index));
            }
            for edge in segment.edges() {
                let (cell, side) = edge.ok_or(MapError::BadMockDoor(index))?;
                let valid = match door.kind {
                    MockDoorKind::SectionDoor => partitions.contains(&(cell, side)),
                    MockDoorKind::ToiletDoor => cell.neighbor(side).is_some_and(|other| {
                        let corridor = |c: Cell| {
                            self.cell(c) == code::CORRIDOR
                                && !special.iter().any(|rect| rect.contains(c))
                        };
                        let pair = [(cell, other), (other, cell)];
                        pair.into_iter()
                            .any(|(a, b)| corridor(a) && self.cell(b) == code::VOID)
                    }),
                };
                if !valid {
                    return Err(MapError::BadMockDoor(index));
                }
            }
        }
        Ok(())
    }

    /// Passage graph, corridor width and capsule probe; see [`passage`].
    fn validate_passages(&self) -> Result<(), MapError> {
        passage::check_reachability(self)?;
        passage::check_corridor_width(self)?;
        passage::check_capsule(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(x: usize, y: usize) -> Cell {
        Cell::new(x, y).unwrap()
    }

    #[test]
    fn every_cell_round_trips_through_all_index_spaces() {
        let mut seen_generator = vec![false; MAP_CELL_COUNT];
        let mut seen_network = vec![false; MAP_CELL_COUNT];
        for cell in Cell::all() {
            let g = cell.generator_index();
            assert_eq!(Cell::from_generator_index(g), Some(cell));
            assert!(!std::mem::replace(&mut seen_generator[g], true));

            let (chunk, local) = (cell.chunk_index(), cell.local_index());
            assert_eq!(Cell::from_chunk(chunk, local), Some(cell));
            let n = chunk as usize * MAP_CHUNK_SIZE * MAP_CHUNK_SIZE + local;
            assert!(!std::mem::replace(&mut seen_network[n], true));

            assert_eq!(Cell::from_world(cell.world_center()), Some(cell));
        }
        assert!(seen_generator.iter().all(|&s| s) && seen_network.iter().all(|&s| s));
    }

    #[test]
    fn documented_index_formulas() {
        assert_eq!(c(1, 0).generator_index(), 64);
        assert_eq!(c(0, 1).generator_index(), 1);
        assert_eq!(c(16, 0).chunk_index(), 1);
        assert_eq!(c(0, 16).chunk_index(), 4);
        assert_eq!(c(63, 63).chunk_index(), 15);
        assert_eq!(c(1, 0).local_index(), 1);
        assert_eq!(c(0, 1).local_index(), 16);
        assert_eq!(c(17, 33).local_index(), 16 + 1);
    }

    #[test]
    fn chunk_boundaries() {
        for (a, b) in [(15, 16), (31, 32), (47, 48)] {
            assert_ne!(c(a, 0).chunk_index(), c(b, 0).chunk_index());
            assert_ne!(c(0, a).chunk_index(), c(0, b).chunk_index());
            assert_eq!(c(a, 0).local_index(), 15);
            assert_eq!(c(b, 0).local_index(), 0);
            assert_eq!(c(0, a).local_index(), 15 * 16);
            assert_eq!(c(0, b).local_index(), 0);
            // The shared edge of neighbouring cells is the same world line.
            assert_eq!(
                c(a, 7).world_edge_center(Side::MaxX),
                c(b, 7).world_edge_center(Side::MinX)
            );
            assert_eq!(
                c(7, a).world_edge_center(Side::MaxY),
                c(7, b).world_edge_center(Side::MinY)
            );
        }
    }

    #[test]
    fn world_coordinates_corners_and_negative_values() {
        assert_eq!(c(0, 0).world_center(), Vec3::new(-31.5, 0.0, -31.5));
        assert_eq!(c(63, 0).world_center(), Vec3::new(31.5, 0.0, -31.5));
        assert_eq!(c(0, 63).world_center(), Vec3::new(-31.5, 0.0, 31.5));
        assert_eq!(c(63, 63).world_center(), Vec3::new(31.5, 0.0, 31.5));
        assert_eq!(c(31, 32).world_center(), Vec3::new(-0.5, 0.0, 0.5));
        assert_eq!(
            Cell::from_world(Vec3::new(-32.0, 5.0, -32.0)),
            Some(c(0, 0))
        );
        assert_eq!(
            Cell::from_world(Vec3::new(-0.01, 0.0, 0.0)),
            Some(c(31, 32))
        );
        assert_eq!(
            Cell::from_world(Vec3::new(0.0, 0.0, -0.01)),
            Some(c(32, 31))
        );
        assert_eq!(Cell::from_world(Vec3::new(-32.01, 0.0, 0.0)), None);
        assert_eq!(Cell::from_world(Vec3::new(32.0, 0.0, 0.0)), None);
        assert_eq!(Cell::from_world(Vec3::new(f32::NAN, 0.0, 0.0)), None);
        assert_eq!(Cell::new(64, 0), None);
        assert_eq!(Cell::new_signed(-1, 3), None);
    }

    #[test]
    fn asymmetric_marks_are_not_mirrored() {
        let mut grid = vec![code::VOID; MAP_CELL_COUNT];
        grid[c(1, 0).generator_index()] = code::CORRIDOR;
        grid[c(0, 2).generator_index()] = code::DOOR;
        grid[c(50, 3).generator_index()] = 5;
        let chunks: Vec<(u16, Vec<u8>)> = (0..MAP_CHUNK_COUNT as u16)
            .map(|i| (i, chunk_cells(&grid, i)))
            .collect();
        assert_eq!(chunks[0].1[1], code::CORRIDOR, "x=1 is local x");
        assert_eq!(chunks[0].1[2 * 16], code::DOOR, "y=2 is local row 2");
        assert_eq!(chunks[3].1[3 * 16 + 2], 5, "x=50 is chunk 3, local x 2");
        let rebuilt = grid_from_chunks(chunks.iter().map(|(i, v)| (*i, v.as_slice()))).unwrap();
        assert_eq!(rebuilt, grid);
        // Logical x grows along world +X, logical y along world +Z.
        assert!(c(1, 0).world_center().x > c(0, 0).world_center().x);
        assert_eq!(c(1, 0).world_center().z, c(0, 0).world_center().z);
        assert!(c(0, 2).world_center().z > c(0, 0).world_center().z);
    }

    #[test]
    fn grid_from_chunks_rejects_bad_input() {
        let grid = vec![0u8; MAP_CELL_COUNT];
        let chunks: Vec<(u16, Vec<u8>)> = (0..MAP_CHUNK_COUNT as u16)
            .map(|i| (i, chunk_cells(&grid, i)))
            .collect();
        let missing = chunks[1..].iter().map(|(i, v)| (*i, v.as_slice()));
        assert!(grid_from_chunks(missing).is_none());
        let repeated = chunks
            .iter()
            .chain(&chunks[..1])
            .map(|(i, v)| (*i, v.as_slice()));
        assert!(grid_from_chunks(repeated).is_none());
        let short = [(0u16, &[0u8; 10][..])];
        assert!(grid_from_chunks(short).is_none());
    }

    #[test]
    fn cell_codes() {
        assert_eq!(CellKind::from_code(0), Some(CellKind::Void));
        assert_eq!(CellKind::from_code(1), Some(CellKind::Corridor));
        for id in 2..=13 {
            assert_eq!(CellKind::from_code(id), Some(CellKind::Room(id)));
            assert_eq!(CellKind::Room(id).code(), id);
        }
        assert_eq!(CellKind::from_code(14), Some(CellKind::Door));
        assert_eq!(CellKind::from_code(15), None);
        assert_eq!(CellKind::from_code(255), None);
        assert!(!CellKind::Void.is_walkable() && CellKind::Door.is_walkable());
    }

    #[test]
    fn rect_sides_and_turns() {
        let r = CellRect {
            x: 10,
            y: 20,
            width: 7,
            depth: 5,
        };
        assert_eq!(r.side_length(Side::MinX), 5);
        assert_eq!(r.side_length(Side::MinY), 7);
        assert_eq!(r.side_cell(Side::MinX, 0), Some(c(10, 20)));
        assert_eq!(r.side_cell(Side::MaxX, 4), Some(c(16, 24)));
        assert_eq!(r.side_cell(Side::MaxY, 6), Some(c(16, 24)));
        assert_eq!(r.side_cell(Side::MinY, 7), None);
        let room = RoomLayout {
            id: 7,
            rect: r,
            turn: Turn::R90,
        };
        assert_eq!(room.local_size(), (5, 7));
        assert_eq!(
            RoomLayout {
                turn: Turn::R180,
                ..room
            }
            .local_size(),
            (7, 5)
        );
        assert!(!r.intersects(CellRect {
            x: 17,
            y: 20,
            width: 2,
            depth: 2
        }));
        assert!(r.intersects(CellRect {
            x: 16,
            y: 24,
            width: 2,
            depth: 2
        }));
        assert_eq!(Side::MaxY.world_normal(), Vec3::Z);
        assert_eq!(Side::MinX.opposite(), Side::MaxX);
    }

    pub(super) fn sample() -> MapDescription {
        let mut grid = vec![code::VOID; MAP_CELL_COUNT];
        // Room 5 (7 × 5) north of the laboratory: rows 10–11 closed behind a partition,
        // rows 12–14 open with a 2-cell door on MaxY and a 3-wide corridor down to the lab.
        let room = CellRect {
            x: 24,
            y: 10,
            width: 7,
            depth: 5,
        };
        // Fixed core: exit 5×6 at x 4..9, corridor 15×6 at x 9..24, lab 15×15 at x 24..39.
        let exit = CellRect {
            x: 4,
            y: 40,
            width: 5,
            depth: 6,
        };
        let corridor = CellRect {
            x: 9,
            y: 40,
            width: 15,
            depth: 6,
        };
        let lab = CellRect {
            x: 24,
            y: 36,
            width: 15,
            depth: 15,
        };
        let reserve = CellRect {
            x: 0,
            y: 38,
            width: 4,
            depth: 10,
        };
        let link = CellRect {
            x: 28,
            y: 15,
            width: 3,
            depth: 21,
        };
        for (rect, id) in [(room, 5), (exit, 2), (lab, 3)] {
            for cell in rect.cells() {
                grid[cell.generator_index()] = id;
            }
        }
        for cell in corridor.cells().chain(link.cells()) {
            grid[cell.generator_index()] = code::CORRIDOR;
        }
        let door = |room, side, start, width, kind| DoorLayout {
            room,
            side,
            start,
            width,
            kind,
        };
        let doors = vec![
            door(5, Side::MaxY, 5, 2, DoorKind::Regular),
            door(2, Side::MaxX, 1, 3, DoorKind::Regular),
            door(3, Side::MinX, 5, 3, DoorKind::Regular),
            door(2, Side::MinX, 2, 2, DoorKind::MainExit),
            door(3, Side::MinY, 5, 2, DoorKind::Regular),
        ];
        let rooms = vec![
            RoomLayout {
                id: 5,
                rect: room,
                turn: Turn::R0,
            },
            RoomLayout {
                id: 2,
                rect: exit,
                turn: Turn::R90,
            },
            RoomLayout {
                id: 3,
                rect: lab,
                turn: Turn::R0,
            },
        ];
        for door in &doors {
            let room = rooms.iter().find(|room| room.id == door.room).unwrap();
            for cell in door.inside_cells(room.rect).unwrap() {
                grid[cell.generator_index()] = code::DOOR;
            }
        }
        let zone = |kind, rect| ZoneLayout { kind, rect };
        MapDescription {
            algorithm: MAP_ALGORITHM_VERSION,
            seed: 1,
            settings_fingerprint: 0,
            grid,
            rooms,
            doors,
            zones: vec![
                zone(ZoneKind::MainCorridor, corridor),
                zone(ZoneKind::ExitReserve, reserve),
                zone(ZoneKind::Assembly, lab),
                zone(
                    ZoneKind::Assembly,
                    CellRect {
                        x: 24,
                        y: 12,
                        width: 7,
                        depth: 3,
                    },
                ),
            ],
            barriers: vec![Barrier {
                room: 5,
                kind: BarrierKind::Partition,
                segment: GridSegment {
                    axis: Axis::X,
                    line: 12,
                    from: 24,
                    to: 31,
                },
            }],
            mock_doors: vec![
                MockDoor {
                    kind: MockDoorKind::SectionDoor,
                    segment: GridSegment::edge(c(27, 11), Side::MaxY),
                },
                MockDoor {
                    kind: MockDoorKind::ToiletDoor,
                    segment: GridSegment::edge(c(28, 25), Side::MinX),
                },
            ],
        }
    }

    #[test]
    fn core_validation() {
        let good = sample();
        assert_eq!(good.validate(), Ok(()));
        let at = |x, y| c(x, y).generator_index();

        let mut bad = good.clone();
        bad.grid[at(15, 42)] = code::VOID;
        assert_eq!(
            bad.validate(),
            Err(MapError::MainCorridorCell {
                cell: c(15, 42),
                value: code::VOID
            })
        );

        let mut bad = good.clone();
        bad.zones[0].rect.width = 14;
        assert_eq!(
            bad.validate(),
            Err(MapError::MainCorridorShape {
                length: 14,
                width: 6
            })
        );

        let mut bad = good.clone();
        bad.zones[0].rect.depth = 4;
        assert!(matches!(
            bad.validate(),
            Err(MapError::MainCorridorShape { width: 4, .. })
        ));

        let mut bad = good.clone();
        bad.grid[at(1, 40)] = code::CORRIDOR;
        assert!(matches!(
            bad.validate(),
            Err(MapError::ExitReserveCell { .. })
        ));

        let mut bad = good.clone();
        bad.zones[2].rect.x = 30;
        assert_eq!(bad.validate(), Err(MapError::AssemblyOutsideRoom));

        let mut bad = good.clone();
        bad.zones.remove(1);
        assert_eq!(
            bad.validate(),
            Err(MapError::ZoneCount {
                kind: ZoneKind::ExitReserve,
                count: 0
            })
        );

        let mut bad = good.clone();
        bad.zones.push(bad.zones[0]);
        assert_eq!(
            bad.validate(),
            Err(MapError::ZoneCount {
                kind: ZoneKind::MainCorridor,
                count: 2
            })
        );

        let mut bad = good.clone();
        bad.doors[3].kind = DoorKind::Regular;
        assert!(matches!(
            bad.validate(),
            Err(MapError::DoorWithoutApproach { room: 2, .. })
        ));

        let mut bad = good.clone();
        bad.doors.remove(3);
        assert_eq!(bad.validate(), Err(MapError::MainExitCount(0)));

        // Exit door on a short (5-cell) side.
        let mut bad = good.clone();
        bad.doors[3] = DoorLayout {
            side: Side::MinY,
            start: 1,
            ..bad.doors[3]
        };
        bad.grid[at(4, 42)] = 2;
        bad.grid[at(4, 43)] = 2;
        bad.grid[at(5, 40)] = code::DOOR;
        bad.grid[at(6, 40)] = code::DOOR;
        assert_eq!(bad.validate(), Err(MapError::MainExitSide(Side::MinY)));

        // Reserve no longer covers the space outside the exit door.
        let mut bad = good.clone();
        bad.zones[1].rect.y = 44;
        assert!(matches!(
            bad.validate(),
            Err(MapError::MainExitOutside { .. })
        ));

        // A room that does not span the corridor end.
        let mut bad = good.clone();
        bad.rooms[1].rect.depth = 3;
        for y in 43..46 {
            bad.grid[at(4, y)] = code::VOID;
            for x in 5..9 {
                bad.grid[at(x, y)] = code::VOID;
            }
        }
        bad.doors.truncate(3);
        bad.doors[1].width = 2;
        assert_eq!(bad.validate(), Err(MapError::MainCorridorEnd(Side::MinX)));
    }

    #[test]
    fn room_local_frames_turn_with_the_room() {
        let rect = |width, depth| CellRect {
            x: 20,
            y: 30,
            width,
            depth,
        };
        // Containment 7 × 5: the glass cell is the last 2 m of its length.
        let glass = LocalRect {
            x: 0,
            y: 3,
            width: 7,
            length: 2,
        };
        let cases = [
            (Turn::R0, rect(7, 5), rect(7, 2), (20, 33)),
            (Turn::R90, rect(5, 7), rect(2, 7), (20, 30)),
            (Turn::R180, rect(7, 5), rect(7, 2), (20, 30)),
            (Turn::R270, rect(5, 7), rect(2, 7), (23, 30)),
        ];
        for (turn, placed, glass_size, glass_corner) in cases {
            let room = RoomLayout {
                id: 7,
                rect: placed,
                turn,
            };
            assert_eq!(room.local_size(), (7, 5), "{turn:?}");
            let expected = CellRect {
                x: glass_corner.0,
                y: glass_corner.1,
                ..glass_size
            };
            assert_eq!(room.local_rect(glass), Some(expected), "{turn:?}");
            // Every local cell lands on a distinct cell of the room.
            let mut seen = std::collections::HashSet::new();
            for x in 0..7 {
                for y in 0..5 {
                    let cell = room.local_cell(x, y).unwrap();
                    assert!(placed.contains(cell) && seen.insert(cell), "{turn:?}");
                }
            }
            assert_eq!(room.local_cell(7, 0), None);
            assert_eq!(room.local_cell(0, 5), None);
            assert_eq!(room.local_rect(LocalRect { width: 8, ..glass }), None);
        }
        // Axis directions: R90 turns local +x to map +y and local +y to map −x.
        let room = RoomLayout {
            id: 7,
            rect: rect(5, 7),
            turn: Turn::R90,
        };
        let origin = room.local_cell(0, 0).unwrap();
        assert_eq!(
            room.local_cell(1, 0),
            Some(Cell {
                y: origin.y + 1,
                ..origin
            })
        );
        assert_eq!(
            room.local_cell(0, 1),
            Some(Cell {
                x: origin.x - 1,
                ..origin
            })
        );
    }

    #[test]
    fn description_validation() {
        let good = sample();
        assert_eq!(good.validate(), Ok(()));

        let mut bad = good.clone();
        bad.doors[0].side = Side::MinY;
        assert!(matches!(
            bad.validate(),
            Err(MapError::DoorCellMismatch { .. })
        ));

        let mut bad = good.clone();
        bad.doors[0].start = 6;
        assert!(matches!(
            bad.validate(),
            Err(MapError::DoorOutsideSide { .. })
        ));

        let mut bad = good.clone();
        bad.rooms.push(RoomLayout {
            id: 7,
            rect: CellRect {
                x: 26,
                y: 11,
                width: 3,
                depth: 3,
            },
            turn: Turn::R0,
        });
        assert!(matches!(bad.validate(), Err(MapError::RoomsOverlap(5, 7))));

        let mut bad = good.clone();
        bad.rooms[0].rect = CellRect {
            x: 62,
            y: 10,
            width: 4,
            depth: 3,
        };
        assert!(matches!(bad.validate(), Err(MapError::RoomOutOfMap(5))));

        let mut bad = good.clone();
        bad.grid[c(50, 50).generator_index()] = 5;
        assert!(matches!(
            bad.validate(),
            Err(MapError::StrayRoomCell { room: 5, .. })
        ));

        let mut bad = good.clone();
        bad.grid[c(29, 15).generator_index()] = code::VOID;
        assert!(matches!(
            bad.validate(),
            Err(MapError::DoorWithoutApproach { .. })
        ));

        let mut bad = good.clone();
        bad.grid[0] = 15;
        assert!(matches!(
            bad.validate(),
            Err(MapError::UnknownCode { value: 15, .. })
        ));

        let mut bad = good;
        bad.grid.pop();
        assert_eq!(bad.validate(), Err(MapError::GridSize(MAP_CELL_COUNT - 1)));
    }

    #[test]
    fn interiors_and_passages() {
        let good = sample();
        let at = |x, y| c(x, y).generator_index();

        // A corridor along a wall without a door gives no way in.
        let mut bad = good.clone();
        bad.doors.remove(4);
        bad.grid[at(29, 36)] = 3;
        bad.grid[at(30, 36)] = 3;
        assert!(matches!(bad.validate(), Err(MapError::UnreachableCell(_))));

        // A partition with a gap lets one walk around it.
        let mut bad = good.clone();
        bad.barriers[0].segment.to = 30;
        assert_eq!(
            bad.validate(),
            Err(MapError::BarrierLeak {
                cell: c(24, 11),
                side: Side::MaxY
            })
        );

        // A door into the closed part makes a second way into the room.
        let mut bad = good.clone();
        bad.doors.push(DoorLayout {
            room: 5,
            side: Side::MinY,
            start: 1,
            width: 2,
            kind: DoorKind::Regular,
        });
        bad.grid[at(25, 10)] = code::DOOR;
        bad.grid[at(26, 10)] = code::DOOR;
        for x in 24..28 {
            for y in 6..10 {
                bad.grid[at(x, y)] = code::CORRIDOR;
            }
        }
        assert_eq!(bad.validate(), Err(MapError::ExtraReachable(c(24, 12))));

        // Stage 3.9: the room touches the corridor along a wall, but its door is gone (the door
        // cells are plain room cells again): touching without a passage gives no way in.
        let mut bad = good.clone();
        bad.doors.remove(0);
        bad.grid[at(29, 14)] = 5;
        bad.grid[at(30, 14)] = 5;
        assert_eq!(bad.validate(), Err(MapError::RoomUnreachable(5)));

        // A corridor piece nobody can get to.
        let mut bad = good.clone();
        for x in 50..53 {
            for y in 5..8 {
                bad.grid[at(x, y)] = code::CORRIDOR;
            }
        }
        assert_eq!(bad.validate(), Err(MapError::UnreachableCell(c(50, 5))));

        // Corridor narrowed to one and to two cells.
        let mut bad = good.clone();
        bad.grid[at(28, 20)] = code::VOID;
        bad.grid[at(30, 20)] = code::VOID;
        assert_eq!(bad.validate(), Err(MapError::CorridorTooNarrow(c(29, 20))));
        let mut bad = good.clone();
        bad.grid[at(28, 20)] = code::VOID;
        assert_eq!(bad.validate(), Err(MapError::CorridorTooNarrow(c(29, 20))));

        // A one-cell door leaves a 0.2 m opening: the probe does not fit.
        let mut bad = good.clone();
        bad.doors[0].width = 1;
        bad.grid[at(30, 14)] = 5;
        assert_eq!(
            bad.validate(),
            Err(MapError::DoorTooNarrow {
                room: 5,
                side: Side::MaxY
            })
        );

        // One assembly zone instead of two.
        let mut bad = good.clone();
        bad.zones.pop();
        assert_eq!(
            bad.validate(),
            Err(MapError::ZoneCount {
                kind: ZoneKind::Assembly,
                count: 1
            })
        );

        // Barriers stay inside their room.
        let mut bad = good.clone();
        bad.barriers[0].segment.to = 33;
        assert_eq!(bad.validate(), Err(MapError::BadBarrier(0)));

        // A section door off the partition, a toilet door facing a room.
        let mut bad = good.clone();
        bad.mock_doors[0].segment = GridSegment::edge(c(27, 12), Side::MaxY);
        assert_eq!(bad.validate(), Err(MapError::BadMockDoor(0)));
        let mut bad = good.clone();
        bad.mock_doors[1].segment = GridSegment::edge(c(29, 35), Side::MaxY);
        assert_eq!(bad.validate(), Err(MapError::BadMockDoor(1)));
        let mut bad = good;
        bad.mock_doors[1].segment = GridSegment::edge(c(15, 40), Side::MinY);
        assert_eq!(bad.validate(), Err(MapError::BadMockDoor(1)));
    }

    #[test]
    fn segments_and_turned_sides() {
        let segment = GridSegment::spanning(c(3, 7), c(5, 7), Side::MaxY).unwrap();
        assert_eq!(
            segment,
            GridSegment {
                axis: Axis::X,
                line: 8,
                from: 3,
                to: 6
            }
        );
        let edges: Vec<_> = segment.edges().collect();
        assert_eq!(
            edges,
            vec![
                Some((c(3, 7), Side::MaxY)),
                Some((c(4, 7), Side::MaxY)),
                Some((c(5, 7), Side::MaxY))
            ]
        );
        assert_eq!(GridSegment::spanning(c(3, 7), c(5, 8), Side::MaxY), None);
        assert_eq!(
            GridSegment::edge(c(0, 4), Side::MinX).edges().next(),
            Some(None)
        );
        // A local side turns exactly like local cells do.
        for turn in [Turn::R0, Turn::R90, Turn::R180, Turn::R270] {
            let room = RoomLayout {
                id: 7,
                rect: CellRect {
                    x: 20,
                    y: 30,
                    width: if turn.swaps_axes() { 5 } else { 7 },
                    depth: if turn.swaps_axes() { 7 } else { 5 },
                },
                turn,
            };
            let a = room.local_cell(2, 2).unwrap();
            for (side, (dx, dy)) in [
                (Side::MinX, (-1i32, 0i32)),
                (Side::MaxX, (1, 0)),
                (Side::MinY, (0, -1)),
                (Side::MaxY, (0, 1)),
            ] {
                let b = room.local_cell((2 + dx) as u8, (2 + dy) as u8).unwrap();
                assert_eq!(
                    a.neighbor(turn.apply_side(side)),
                    Some(b),
                    "{turn:?} {side:?}"
                );
            }
        }
        assert_eq!(passage::door_opening_mm(2), 1200);
        assert_eq!(passage::door_opening_mm(3), 2200);
    }
}
