//! Stage 5: workplaces of the base — shelves, generators, analysers and the rest.
//!
//! A part of the world description: placed by one pure function from the map alone, so the
//! server and every client put them at the same places and the world digest covers them.
//!
//! - Furniture stands with its back to a wall, clear of doorways, spawn points, mock door
//!   panels and other furniture, with free floor in front to work from.
//! - [`Grid`] knows which cells of a room furniture leaves for walking; a layout that would cut
//!   off a part of the room or the front of a workplace is not used.
//! - Crate spots and drop zones are marks on the floor: one walks over them.
//!
//! Sizes are those of the model list (models/GPT_STAGE_5_PROMPT.md).

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};

use bevy::math::Vec3;

use super::passage::{CAPSULE_RADIUS_MM, PassageGraph, WALL_THICKNESS_MM};
use super::world::{Decor, Rect, WorldDescription, WorldError, side_code, world_point};
use super::{Cell, MAP_CELL_COUNT, MM_PER_CELL, MapDescription, RoomLayout, Side};

/// Rooms by their grid IDs (assets/server/rooms.json).
pub mod room {
    pub const EXIT: u8 = 2;
    pub const LABORATORY: u8 = 3;
    pub const STORAGE: u8 = 4;
    pub const BARRACKS: u8 = 5;
    pub const MEDICAL: u8 = 6;
    pub const CONTAINMENT: u8 = 7;
    pub const WAREHOUSE: u8 = 8;
    pub const ENGINEERING: u8 = 9;
    pub const GENERATOR: u8 = 10;
    pub const COMMS: u8 = 11;
    pub const SECURITY: u8 = 12;
    pub const RECREATION: u8 = 13;

    /// Name on the sign at the door and in the task list.
    pub fn name(id: u8) -> &'static str {
        match id {
            EXIT => "MAIN EXIT",
            LABORATORY => "LABORATORY",
            STORAGE => "LAB STORAGE",
            BARRACKS => "BARRACKS",
            MEDICAL => "MEDICAL",
            CONTAINMENT => "CONTAINMENT",
            WAREHOUSE => "WAREHOUSE",
            ENGINEERING => "ENGINEERING",
            GENERATOR => "GENERATOR",
            COMMS => "COMMS",
            SECURITY => "SECURITY",
            RECREATION => "RECREATION",
            _ => "the corridor",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum StationKind {
    /// Metal shelf for parcels.
    Shelf,
    /// The same shelf, for fuel canisters.
    FuelShelf,
    MedicineShelf,
    /// Table with three trays.
    SortingTable,
    Generator,
    /// Electrical panel with four switches.
    Panel,
    /// Research station: analyser and screen.
    Analyzer,
    /// Table with the sample rack and the three reagents.
    LabTable,
    /// Where a crate waits to be moved.
    CrateSpot,
    /// Where a crate has to be put.
    DropZone,
    /// Stage 9: the glass cylinder the doppelganger is kept in until the third day.
    Capsule,
    /// Communications desk with a dial and two buttons.
    Console,
    /// Table with three flasks.
    MixTable,
    /// Stage 10: rack with the four flasks of the serum.
    SerumRack,
    Centrifuge,
    /// Small table the injector lies on in the morning.
    InjectorStand,
    // Last stage: furniture nobody works at, see [`decorate`]. Never among the workplaces.
    Bunk,
    Lockers,
    MessTable,
    Sofa,
    Vending,
    Kitchen,
    Desk,
    Cabinet,
    MedBed,
    SuitRack,
    Barrels,
    Crates,
    CrateIsland,
    Workbench,
    Servers,
    MonitorWall,
    GasRack,
    Tank,
    LabBench,
    LabIsland,
    FumeHood,
}

impl StationKind {
    /// Width along the wall, depth from it and height, millimetres.
    pub const fn size(self) -> [u32; 3] {
        match self {
            Self::Shelf | Self::FuelShelf => [1200, 500, 2000],
            Self::MedicineShelf => [1200, 400, 1800],
            Self::SortingTable => [1800, 700, 900],
            Self::Generator => [2000, 1200, 1600],
            Self::Panel => [1000, 300, 1800],
            Self::Analyzer => [1600, 800, 1600],
            Self::LabTable => [2000, 900, 950],
            Self::CrateSpot => [1000, 800, 10],
            Self::DropZone => [1200, 1000, 10],
            Self::Capsule => [1400, 1300, 2400],
            Self::Console => [1400, 700, 1500],
            Self::MixTable => [1500, 700, 950],
            Self::SerumRack => [1000, 450, 1500],
            Self::Centrifuge => [800, 700, 1100],
            Self::InjectorStand => [600, 400, 900],
            Self::Bunk => [2000, 900, 1800],
            Self::Lockers => [1500, 500, 1950],
            Self::MessTable => [2200, 1600, 800],
            Self::Sofa => [1900, 850, 850],
            Self::Vending => [1000, 850, 1950],
            Self::Kitchen => [1800, 650, 1900],
            Self::Desk => [1500, 750, 1300],
            Self::Cabinet => [1000, 500, 1350],
            Self::MedBed => [2000, 900, 1100],
            Self::SuitRack => [1400, 550, 1950],
            Self::Barrels => [1400, 750, 950],
            Self::Crates => [1500, 1000, 1500],
            Self::CrateIsland => [1800, 1400, 1400],
            Self::Workbench => [1800, 700, 1750],
            Self::Servers => [1400, 700, 2050],
            Self::MonitorWall => [1800, 650, 1850],
            Self::GasRack => [1100, 450, 1600],
            Self::Tank => [1300, 1000, 2200],
            Self::LabBench => [2000, 750, 1600],
            Self::LabIsland => [2400, 1200, 1450],
            Self::FumeHood => [1400, 800, 2300],
        }
    }

    /// Whether it stops whoever walks.
    pub const fn solid(self) -> bool {
        !matches!(self, Self::CrateSpot | Self::DropZone)
    }
}

/// One workplace: the centre of its back edge on the floor, map millimetres, and where its
/// front faces.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Station {
    pub kind: StationKind,
    pub room: u8,
    pub x: u32,
    pub y: u32,
    pub facing: Side,
}

impl Station {
    /// Floor rectangle from the back edge to `depth`, `width` along the wall.
    fn rect(&self, width: i64, from: i64, to: i64) -> Rect {
        let (x, y) = (self.x as i64, self.y as i64);
        let half = width / 2;
        match self.facing {
            Side::MaxX => Rect::new(x + from, y - half, x + to, y + half),
            Side::MinX => Rect::new(x - to, y - half, x - from, y + half),
            Side::MaxY => Rect::new(x - half, y + from, x + half, y + to),
            Side::MinY => Rect::new(x - half, y - to, x + half, y - from),
        }
    }

    pub fn footprint(&self) -> Rect {
        let [width, depth, _] = self.kind.size();
        self.rect(width as i64, 0, depth as i64)
    }

    /// Floor to stand on while working here.
    fn front(&self) -> Rect {
        let [width, depth, _] = self.kind.size();
        self.rect(width as i64, depth as i64, depth as i64 + FRONT_MM)
    }

    /// World position of a point given as seen from the front: metres to the right, forward from
    /// the back edge and up.
    pub fn point(&self, right: f32, forward: f32, up: f32) -> Vec3 {
        let way = self.direction();
        world_point(self.x as i64, 0, self.y as i64)
            + Vec3::Y.cross(way) * right
            + way * forward
            + Vec3::Y * up
    }

    /// Everything a worker has to reach here, in world space. The order is part of the rules:
    /// trays, levers and reagents are addressed by it.
    pub fn spots(&self) -> Vec<Vec3> {
        use StationKind::*;
        let spots: &[[f32; 3]] = match self.kind {
            Shelf | FuelShelf | MedicineShelf => {
                &[[-0.38, 0.25, 1.1], [0.0, 0.25, 1.1], [0.38, 0.25, 1.1]]
            }
            SortingTable => &[[-0.6, 0.35, 0.97], [0.0, 0.35, 0.97], [0.6, 0.35, 0.97]],
            Generator => &[[-0.6, 1.2, 1.1]],
            Panel => &[
                [-0.3, 0.3, 1.1],
                [-0.1, 0.3, 1.1],
                [0.1, 0.3, 1.1],
                [0.3, 0.3, 1.1],
            ],
            // Sample holder, reagent holder.
            Analyzer => &[[-0.4, 0.65, 1.0], [0.35, 0.65, 1.0]],
            // Sample rack, then the three reagents.
            LabTable => &[
                [-0.6, 0.5, 1.02],
                [0.1, 0.5, 1.04],
                [0.4, 0.5, 1.04],
                [0.7, 0.5, 1.04],
            ],
            CrateSpot => &[[0.0, 0.4, 0.0]],
            DropZone => &[[0.0, 0.5, 0.0]],
            Capsule => &[[0.0, 1.3, 1.1]],
            // Left and right.
            Console => &[[-0.35, 0.58, 1.0], [0.35, 0.58, 1.0]],
            MixTable => &[[-0.45, 0.42, 1.06], [0.0, 0.42, 1.06], [0.45, 0.42, 1.06]],
            SerumRack => &[[0.0, 0.45, 1.1]],
            Centrifuge => &[[0.0, 0.5, 1.05]],
            InjectorStand => &[[0.0, 0.2, 0.9]],
            _ => &[],
        };
        spots
            .iter()
            .map(|&[right, forward, up]| self.point(right, forward, up))
            .collect()
    }

    /// Where the front faces, in world space.
    pub fn direction(&self) -> Vec3 {
        match self.facing {
            Side::MinX => Vec3::NEG_X,
            Side::MaxX => Vec3::X,
            Side::MinY => Vec3::NEG_Z,
            Side::MaxY => Vec3::Z,
        }
    }

    /// Turn about the vertical that makes -Z look where the front does, radians.
    pub fn yaw(&self) -> f32 {
        let way = self.direction();
        f32::atan2(-way.x, -way.z)
    }

    pub(super) fn encode(&self, out: &mut Vec<u8>) {
        out.extend([self.kind as u8, self.room, side_code(self.facing)]);
        out.extend(self.x.to_le_bytes());
        out.extend(self.y.to_le_bytes());
    }
}

/// Free floor kept in front of a workplace.
const FRONT_MM: i64 = 900;
/// Furniture keeps this far from any door opening, floor marks half of it.
const DOOR_MM: i64 = 1300;
/// Furniture keeps this far from spawn points.
const SPAWN_MM: i64 = 600;
/// Gap between neighbours along a wall.
const GAP_MM: i64 = 100;
/// Step of the places tried along a wall.
const STEP_MM: i64 = 250;
/// How close a walking body may come, with a little to spare.
const BODY_MM: i64 = CAPSULE_RADIUS_MM as i64 + 60;
const CELL: i64 = MM_PER_CELL as i64;

/// What stands in each room; the largest first, because it is the hardest to place.
const PLAN: [(u8, &[(StationKind, usize)]); 11] = {
    use StationKind::*;
    [
        (
            room::LABORATORY,
            &[
                (LabTable, 1),
                (Analyzer, 3),
                (SerumRack, 1),
                (Centrifuge, 1),
                (DropZone, 1),
            ],
        ),
        (
            room::STORAGE,
            &[(SortingTable, 1), (MedicineShelf, 1), (MixTable, 1)],
        ),
        (room::BARRACKS, &[(Shelf, 1), (DropZone, 1)]),
        (
            room::MEDICAL,
            &[(Shelf, 1), (InjectorStand, 1), (DropZone, 1)],
        ),
        (
            room::WAREHOUSE,
            &[(Shelf, 1), (FuelShelf, 1), (CrateSpot, 7)],
        ),
        (room::ENGINEERING, &[(Shelf, 1), (DropZone, 1)]),
        (room::GENERATOR, &[(Generator, 2), (Panel, 2)]),
        (room::COMMS, &[(Shelf, 1), (DropZone, 1), (Console, 1)]),
        (room::SECURITY, &[(Shelf, 1), (DropZone, 1)]),
        (room::RECREATION, &[(Shelf, 1), (DropZone, 1)]),
        (room::CONTAINMENT, &[(Capsule, 1)]),
    ]
};

type Counts = &'static [(StationKind, usize)];

/// What only fills the rooms, as far as there is a place: first what stands free in the middle,
/// then what stands along the walls. Workplaces were placed before and keep their places.
const EXTRAS: [(u8, Counts, Counts); 12] = {
    use StationKind::*;
    [
        (
            room::LABORATORY,
            &[(LabIsland, 4)],
            &[
                (LabBench, 3),
                (FumeHood, 2),
                (Servers, 1),
                (SuitRack, 1),
                (GasRack, 1),
                (Desk, 2),
                (Cabinet, 1),
            ],
        ),
        (
            room::STORAGE,
            &[],
            &[(Crates, 1), (GasRack, 1), (Barrels, 1), (Cabinet, 1)],
        ),
        (room::BARRACKS, &[], &[(Lockers, 2), (Cabinet, 1)]),
        (
            room::MEDICAL,
            &[],
            &[(MedBed, 3), (LabBench, 1), (Cabinet, 1), (Desk, 1)],
        ),
        (
            room::WAREHOUSE,
            &[(CrateIsland, 2)],
            &[(Crates, 3), (Barrels, 2), (GasRack, 1), (Cabinet, 1)],
        ),
        (
            room::ENGINEERING,
            &[(CrateIsland, 1)],
            &[
                (Workbench, 2),
                (Tank, 1),
                (Lockers, 1),
                (Cabinet, 1),
                (GasRack, 1),
                (Barrels, 1),
                (Crates, 1),
            ],
        ),
        (
            room::GENERATOR,
            &[],
            &[
                (Tank, 1),
                (Workbench, 1),
                (Barrels, 1),
                (GasRack, 1),
                (Lockers, 1),
                (Crates, 1),
            ],
        ),
        (
            room::COMMS,
            &[],
            &[
                (Servers, 2),
                (Desk, 1),
                (Cabinet, 1),
                (Lockers, 1),
                (GasRack, 1),
                (Crates, 1),
            ],
        ),
        (
            room::SECURITY,
            &[],
            &[
                (MonitorWall, 1),
                (Lockers, 1),
                (Desk, 1),
                (Cabinet, 1),
                (Sofa, 1),
                (GasRack, 1),
            ],
        ),
        (
            room::RECREATION,
            &[(MessTable, 1)],
            &[
                (Sofa, 1),
                (Vending, 1),
                (Kitchen, 1),
                (Cabinet, 1),
                (Desk, 1),
            ],
        ),
        (
            room::CONTAINMENT,
            &[],
            &[
                (Servers, 1),
                (GasRack, 1),
                (Desk, 1),
                (Barrels, 1),
                (Cabinet, 1),
            ],
        ),
        (
            room::EXIT,
            &[],
            &[(SuitRack, 1), (Lockers, 1), (Crates, 1), (Barrels, 1)],
        ),
    ]
};

/// Which cells people can walk through when furniture stands in the rooms.
#[derive(Clone)]
pub struct Grid<'a> {
    graph: Cow<'a, PassageGraph>,
    /// Cells whose centre is too close to furniture, by generator index.
    taken: Vec<bool>,
    /// Edges the furniture closes although both centres are free.
    closed: HashSet<(Cell, Side)>,
}

impl Grid<'static> {
    /// With everything that stands in the world.
    pub fn of(map: &MapDescription, world: &WorldDescription) -> Self {
        let mut grid = Self::new(map, &world.stations);
        for piece in &world.furniture {
            grid.put(piece);
        }
        grid
    }

    pub fn new(map: &MapDescription, stations: &[Station]) -> Self {
        Self::over(Cow::Owned(PassageGraph::new(map)), stations)
    }
}

impl<'a> Grid<'a> {
    fn over(graph: Cow<'a, PassageGraph>, stations: &[Station]) -> Self {
        let mut grid = Self {
            graph,
            taken: vec![false; MAP_CELL_COUNT],
            closed: HashSet::new(),
        };
        for station in stations {
            grid.put(station);
        }
        grid
    }

    fn put(&mut self, station: &Station) {
        if !station.kind.solid() {
            return;
        }
        let (cells, edges) = blocked(&station.footprint());
        for cell in cells {
            self.taken[cell.generator_index()] = true;
        }
        self.closed.extend(edges);
    }

    /// Whether one can stand in the middle of the cell.
    pub fn free(&self, cell: Cell) -> bool {
        self.graph.standable(cell) && !self.taken[cell.generator_index()]
    }

    pub fn open(&self, cell: Cell, side: Side) -> bool {
        self.graph.open(cell, side)
            && self.free(cell)
            && cell.neighbor(side).is_some_and(|next| self.free(next))
            && !self.closed.contains(&(cell, side))
    }

    /// Shortest walk from a cell to the nearest one that `goal` accepts, both included. The
    /// start may be a cell furniture reaches into: somebody can still stand there.
    pub fn route(&self, from: Cell, goal: impl Fn(Cell) -> bool) -> Option<Vec<Cell>> {
        let mut came: Vec<Option<Cell>> = vec![None; MAP_CELL_COUNT];
        let mut queue = VecDeque::from([from]);
        came[from.generator_index()] = Some(from);
        while let Some(cell) = queue.pop_front() {
            if goal(cell) && self.free(cell) {
                let mut route = vec![cell];
                while let Some(&last) = route.last()
                    && last != from
                {
                    route.push(came[last.generator_index()]?);
                }
                route.reverse();
                return Some(route);
            }
            for side in Side::ALL {
                let leaves = cell == from
                    && self.graph.open(cell, side)
                    && cell.neighbor(side).is_some_and(|next| self.free(next));
                if !leaves && !self.open(cell, side) {
                    continue;
                }
                let next = cell.neighbor(side)?;
                if came[next.generator_index()].is_none() {
                    came[next.generator_index()] = Some(cell);
                    queue.push_back(next);
                }
            }
        }
        None
    }

    /// Steps from a cell to every other one that can be reached, by generator index.
    pub fn distances(&self, from: Cell) -> Vec<Option<u32>> {
        let mut steps = vec![None; MAP_CELL_COUNT];
        let mut queue = VecDeque::from([from]);
        steps[from.generator_index()] = Some(0);
        while let Some(cell) = queue.pop_front() {
            let next_steps = steps[cell.generator_index()].map(|n: u32| n + 1);
            for side in Side::ALL {
                let Some(next) = cell.neighbor(side) else {
                    continue;
                };
                let leaves = cell == from && self.graph.open(cell, side) && self.free(next);
                if (leaves || self.open(cell, side)) && steps[next.generator_index()].is_none() {
                    steps[next.generator_index()] = next_steps;
                    queue.push_back(next);
                }
            }
        }
        steps
    }

    /// Cells one can walk to from `starts`, by generator index.
    pub fn flood(&self, starts: impl IntoIterator<Item = Cell>) -> Vec<bool> {
        let mut reached = vec![false; MAP_CELL_COUNT];
        let mut stack: Vec<Cell> = starts.into_iter().filter(|&c| self.free(c)).collect();
        for cell in &stack {
            reached[cell.generator_index()] = true;
        }
        while let Some(cell) = stack.pop() {
            for side in Side::ALL {
                if self.open(cell, side)
                    && let Some(next) = cell.neighbor(side)
                    && !std::mem::replace(&mut reached[next.generator_index()], true)
                {
                    stack.push(next);
                }
            }
        }
        reached
    }
}

/// Cells and edges a body cannot pass because of a solid rectangle.
fn blocked(r: &Rect) -> (Vec<Cell>, Vec<(Cell, Side)>) {
    let centre = |cell: Cell| {
        (
            cell.x as i64 * CELL + CELL / 2,
            cell.y as i64 * CELL + CELL / 2,
        )
    };
    let near = |v: i64| ((v - BODY_MM) / CELL - 1).max(0);
    let far = |v: i64| (v + BODY_MM) / CELL + 1;
    let (mut cells, mut edges) = (Vec::new(), Vec::new());
    for x in near(r.x0)..=far(r.x1) {
        for y in near(r.y0)..=far(r.y1) {
            let Some(cell) = Cell::new(x as usize, y as usize) else {
                continue;
            };
            let (cx, cy) = centre(cell);
            if r.distance_sq(cx, cy) < BODY_MM * BODY_MM {
                cells.push(cell);
            }
            for side in Side::ALL {
                let Some(next) = cell.neighbor(side) else {
                    continue;
                };
                let (nx, ny) = centre(next);
                if Rect::new(cx, cy, nx, ny).gap_sq(r) < BODY_MM * BODY_MM {
                    edges.push((cell, side));
                }
            }
        }
    }
    (cells, edges)
}

/// Everything furniture of one room has to respect.
struct Floor<'a> {
    map: &'a MapDescription,
    room: &'a RoomLayout,
    graph: &'a PassageGraph,
    /// Cells of the room people walk through, before any furniture.
    walked: Vec<Cell>,
    doors: Vec<Rect>,
    panels: Vec<Rect>,
    spawns: Vec<(i64, i64)>,
}

impl Floor<'_> {
    /// Every place along a wall or partition of the room where the kind could stand, clockwise
    /// by wall.
    fn places(&self, kind: StationKind) -> Vec<Station> {
        let half = kind.size()[0] as i64 / 2;
        let wall = WALL_THICKNESS_MM as i64 / 2;
        let mut out = Vec::new();
        for side in [Side::MinY, Side::MaxX, Side::MaxY, Side::MinX] {
            for (line, from, to) in self.runs(side) {
                if kind == StationKind::Capsule {
                    let glass: Vec<_> = self
                        .map
                        .barriers
                        .iter()
                        .filter(|b| {
                            b.room == self.room.id && b.kind == super::BarrierKind::ArmoredGlass
                        })
                        .collect();
                    if !glass.is_empty()
                        && !glass.iter().any(|b| {
                            b.segment.edges().flatten().any(|(cell, edge)| {
                                let (x, y) = (i64::from(cell.x), i64::from(cell.y));
                                let (plane, at) = match edge {
                                    Side::MinX => (x * CELL, y * CELL),
                                    Side::MaxX => ((x + 1) * CELL, y * CELL),
                                    Side::MinY => (y * CELL, x * CELL),
                                    Side::MaxY => ((y + 1) * CELL, x * CELL),
                                };
                                (side == edge || side == edge.opposite())
                                    && plane == line
                                    && at >= from
                                    && at < to
                            })
                        })
                    {
                        continue;
                    }
                }
                let (first, last) = (from + wall + half + 50, to - wall - half - 50);
                for i in 0.. {
                    let along = first + i * STEP_MM;
                    if along > last {
                        break;
                    }
                    let (x, y) = match side {
                        Side::MinY => (along, line + wall),
                        Side::MaxY => (along, line - wall),
                        Side::MinX => (line + wall, along),
                        Side::MaxX => (line - wall, along),
                    };
                    out.push(Station {
                        kind,
                        room: self.room.id,
                        x: x as u32,
                        y: y as u32,
                        facing: side.opposite(),
                    });
                }
            }
        }
        out.retain(|s| self.allows(s));
        out
    }

    /// Straight walls on this side of walked cells: the grid line and the span along it.
    fn runs(&self, side: Side) -> Vec<(i64, i64, i64)> {
        let mut edges: Vec<(i64, i64)> = self
            .walked
            .iter()
            .filter(|&&cell| !self.graph.open(cell, side))
            .map(|cell| {
                let (x, y) = (cell.x as i64, cell.y as i64);
                match side {
                    Side::MinX => (x, y),
                    Side::MaxX => (x + 1, y),
                    Side::MinY => (y, x),
                    Side::MaxY => (y + 1, x),
                }
            })
            .collect();
        edges.sort();
        let mut runs: Vec<(i64, i64, i64)> = Vec::new();
        for (line, at) in edges {
            match runs.last_mut() {
                Some((l, _, to)) if *l == line && *to == at => *to += 1,
                _ => runs.push((line, at, at + 1)),
            }
        }
        runs.iter()
            .map(|&(line, from, to)| (line * CELL, from * CELL, to * CELL))
            .collect()
    }

    /// The rules that do not depend on other furniture.
    fn allows(&self, s: &Station) -> bool {
        let body = s.footprint();
        let solid = s.kind.solid();
        let door = if solid { DOOR_MM } else { DOOR_MM / 2 };
        let whole = body.join(&s.front());
        let inside = whole.cells().all(|cell| {
            self.room.rect.contains(cell) && self.walked.contains(&cell) && self.joined(cell, whole)
        });
        inside
            && self.doors.iter().all(|d| d.gap_sq(&body) >= door * door)
            && self.panels.iter().all(|p| p.gap_sq(&whole) > 0)
            && (!solid
                || self
                    .spawns
                    .iter()
                    .all(|&(x, y)| body.distance_sq(x, y) >= SPAWN_MM * SPAWN_MM))
            && self.map.room(s.room).is_some()
    }

    /// No partition between this cell and the others `within` the place.
    fn joined(&self, cell: Cell, within: Rect) -> bool {
        [Side::MaxX, Side::MaxY].into_iter().all(|side| {
            cell.neighbor(side).is_none_or(|next| {
                !within.cells().any(|c| c == next) || self.graph.open(cell, side)
            })
        })
    }

    /// Whether `s` leaves room for the others and they for it.
    fn fits(&self, s: &Station, placed: &[Station]) -> bool {
        let (body, front) = (s.footprint(), s.front());
        placed.iter().all(|other| {
            let theirs = other.footprint();
            body.gap_sq(&theirs) >= GAP_MM * GAP_MM
                && (!other.kind.solid() || front.gap_sq(&theirs) > 0)
                && (!s.kind.solid() || other.front().gap_sq(&body) > 0)
        })
    }

    /// Every place in the middle of the room, clear of its walls all around.
    fn islands(&self, kind: StationKind) -> Vec<Station> {
        let [width, depth, _] = kind.size().map(i64::from);
        let r = self.room.rect;
        let span = |from: u8, cells: u8| from as i64 * CELL..(from + cells) as i64 * CELL;
        let mut out = Vec::new();
        for y in span(r.y, r.depth).step_by(STEP_MM as usize * 2) {
            for x in span(r.x, r.width).step_by(STEP_MM as usize * 2) {
                for facing in [Side::MaxY, Side::MaxX] {
                    let s = Station {
                        kind,
                        room: self.room.id,
                        x: x as u32,
                        y: y as u32,
                        facing,
                    };
                    let around = s.rect(width + 2 * LANE_MM, -LANE_MM, depth + LANE_MM);
                    let inside = around.cells().all(|cell| {
                        r.contains(cell) && self.walked.contains(&cell) && self.joined(cell, around)
                    });
                    if inside && self.clear_of_people(&s.footprint()) {
                        out.push(s);
                    }
                }
            }
        }
        out
    }

    fn clear_of_people(&self, body: &Rect) -> bool {
        (self.doors.iter()).all(|d| d.gap_sq(body) >= DOOR_MM * DOOR_MM)
            && (self.spawns.iter()).all(|&(x, y)| body.distance_sq(x, y) >= SPAWN_MM * SPAWN_MM)
    }

    /// Whether furniture leaves the workplaces their front and the islands a lane around.
    fn suits(&self, s: &Station, island: bool, stations: &[Station], placed: &[Station]) -> bool {
        let body = s.footprint();
        let free = |other: &Station, lane: i64| {
            let gap = other.footprint().gap_sq(&body);
            gap >= if other.kind.solid() { lane * lane } else { 1 }
        };
        let lane = |other: bool| if island || other { LANE_MM } else { GAP_MM };
        (stations.iter()).all(|other| free(other, lane(false)) && other.front().gap_sq(&body) > 0)
            && (placed.iter()).all(|other| free(other, lane(ISLANDS.contains(&other.kind))))
    }

    /// Whether somebody who falls in the middle of the cell finds room to lie between `around`:
    /// there or a step aside.
    fn roomy(cell: Cell, around: &[Rect]) -> bool {
        let at = |v: u8| i64::from(v) * CELL + CELL / 2;
        let [long, wide] = LYING_MM.map(|mm| mm / 2);
        let steps = || (-4..=4i64).map(|n| n * 200);
        steps()
            .flat_map(|x| steps().map(move |y| (x, y)))
            .any(|(x, y)| {
                let (x, y) = (at(cell.x) + x, at(cell.y) + y);
                [(long, wide), (wide, long)].into_iter().any(|(w, d)| {
                    (around.iter())
                        .all(|r| r.x1 <= x - w || r.x0 >= x + w || r.y1 <= y - d || r.y0 >= y + d)
                })
            })
    }

    /// Into how many parts the walkable floor of the room falls.
    fn parts(&self, grid: &Grid) -> usize {
        let mut left: HashSet<Cell> = (self.walked.iter().copied())
            .filter(|&cell| grid.free(cell))
            .collect();
        let mut parts = 0;
        for &start in &self.walked {
            if !left.remove(&start) {
                continue;
            }
            parts += 1;
            let mut stack = vec![start];
            while let Some(cell) = stack.pop() {
                for side in Side::ALL {
                    if grid.open(cell, side)
                        && let Some(next) = cell.neighbor(side)
                        && left.remove(&next)
                    {
                        stack.push(next);
                    }
                }
            }
        }
        parts
    }

    /// One still gets through every door of the room and from there to every workplace.
    fn passable(&self, placed: &[Station]) -> bool {
        let grid = Grid::over(Cow::Borrowed(self.graph), placed);
        let doors = self.room_doors();
        let Some(&start) = doors.first() else {
            return false;
        };
        let reached = grid.flood([start]);
        let reached: Vec<Cell> = self
            .walked
            .iter()
            .copied()
            .filter(|c| reached[c.generator_index()])
            .collect();
        doors.iter().all(|c| reached.contains(c))
            && placed
                .iter()
                .flat_map(Station::spots)
                .all(|spot| reached.iter().any(|&cell| reaches(cell, spot)))
    }

    fn room_doors(&self) -> Vec<Cell> {
        self.map
            .doors
            .iter()
            .filter(|d| d.room == self.room.id && d.kind == super::DoorKind::Regular)
            .flat_map(|d| d.inside_cells(self.room.rect).unwrap_or_default())
            .collect()
    }
}

/// Whether somebody in the middle of the cell gets at the spot: a bit closer than the rules of
/// interaction demand ([`crate::work::REACH`]).
pub fn reaches(cell: Cell, spot: Vec3) -> bool {
    (cell.world_center() - spot).with_y(0.0).length() < crate::work::REACH - 0.2
}

/// Places the workplaces of every room; the walls, doors, decor and spawns of `world` are ready.
pub(super) fn place(
    map: &MapDescription,
    world: &WorldDescription,
) -> Result<Vec<Station>, WorldError> {
    let graph = PassageGraph::new(map);
    let spawns: Vec<(i64, i64)> = world
        .spawns
        .iter()
        .map(|s| (s.x as i64, s.y as i64))
        .collect();
    let starts = spawns
        .iter()
        .filter_map(|&(x, y)| Cell::new((x / CELL) as usize, (y / CELL) as usize));
    let walked = graph.flood(starts);
    let mut out = Vec::new();
    for (id, kinds) in PLAN {
        let Some(room) = map.room(id) else {
            // Only hand-made test maps lack rooms.
            continue;
        };
        let floor = Floor {
            map,
            room,
            graph: &graph,
            walked: room
                .rect
                .cells()
                .filter(|c| walked[c.generator_index()])
                .collect(),
            doors: world.doors.iter().map(|d| d.opening()).collect(),
            panels: world.decor.iter().map(Decor::footprint).collect(),
            spawns: spawns.clone(),
        };
        let wanted: Vec<StationKind> = kinds
            .iter()
            .flat_map(|&(kind, count)| std::iter::repeat_n(kind, count))
            .collect();
        out.extend(furnish(&floor, &wanted).ok_or(WorldError::Stations(id))?);
    }
    Ok(out)
}

/// Free floor kept around what stands in the middle of a room: somebody who falls there lies on
/// 1.6 m of it, see [`crate::fall`].
const LANE_MM: i64 = 1650;
/// As much of the floor as somebody who fell takes up, a little askew.
const LYING_MM: [i64; 2] = [2200, 1750];
/// What is further from somebody is not in the way of a fall.
const NEAR_MM: i64 = 2300;
const ISLANDS: [StationKind; 3] = [
    StationKind::LabIsland,
    StationKind::MessTable,
    StationKind::CrateIsland,
];

/// Fills the rooms: nothing may take away a place to work, a door, a place to wake up, or cut
/// the floor of a room into more parts than before. What finds no place is left out.
pub(super) fn decorate(map: &MapDescription, world: &WorldDescription) -> Vec<Station> {
    let graph = PassageGraph::new(map);
    let spawns: Vec<(i64, i64)> = (world.spawns.iter())
        .map(|s| (s.x as i64, s.y as i64))
        .collect();
    let starts =
        (spawns.iter()).filter_map(|&(x, y)| Cell::new((x / CELL) as usize, (y / CELL) as usize));
    let walked = graph.flood(starts);
    let walls: Vec<Rect> = (world.pieces.iter())
        .filter(|p| p.bottom < 1000)
        .map(|p| p.footprint())
        .collect();
    let mut out = Vec::new();
    for (id, islands, along) in EXTRAS {
        let Some(room) = map.room(id) else {
            continue;
        };
        let floor = Floor {
            map,
            room,
            graph: &graph,
            walked: (room.rect.cells())
                .filter(|c| walked[c.generator_index()])
                .collect(),
            doors: world.doors.iter().map(|d| d.opening()).collect(),
            panels: world.decor.iter().map(Decor::footprint).collect(),
            spawns: spawns.clone(),
        };
        let stations: Vec<Station> = (world.stations.iter().copied())
            .filter(|s| s.room == id)
            .collect();
        let mut grid = Grid::over(Cow::Borrowed(&graph), &stations);
        // Doors have to stay joined through the room, not only by what is left of it.
        let doors: Vec<Cell> = (floor.room_doors().into_iter())
            .filter(|&cell| grid.free(cell))
            .collect();
        let parts = floor.parts(&grid);
        // From where every workplace can be used; one of them has to stay.
        let uses: Vec<Vec<Cell>> = (stations.iter().flat_map(|s| s.spots()))
            .map(|spot| {
                let sees = |cell: Cell| {
                    let eye = cell.world_center().with_y(crate::character::EYE_HEIGHT);
                    grid.free(cell) && reaches(cell, spot) && world.clear(eye, spot)
                };
                floor.walked.iter().copied().filter(|&c| sees(c)).collect()
            })
            .collect();
        let mut placed: Vec<Station> = Vec::new();
        let salt = room.rect.x as usize * 7 + room.rect.y as usize * 13;
        let kinds = (islands.iter().map(|k| (k, true))).chain(along.iter().map(|k| (k, false)));
        for (n, (&(kind, count), island)) in kinds.enumerate() {
            let places = if island {
                floor.islands(kind)
            } else {
                floor.places(kind)
            };
            let mut from = (salt + n * 11) % places.len().max(1);
            for _ in 0..count {
                let found = (0..places.len()).find_map(|k| {
                    let at = (from + k) % places.len();
                    let s = places[at];
                    if !floor.suits(&s, island, &stations, &placed) {
                        return None;
                    }
                    let mut with = grid.clone();
                    with.put(&s);
                    let open = doors.iter().all(|&cell| with.free(cell))
                        && (uses.iter()).all(|from| from.iter().any(|&cell| with.free(cell)));
                    let body = s.footprint();
                    let falls = || {
                        (floor.walked.iter().copied()).all(|cell| {
                            let at = |v: u8| i64::from(v) * CELL + CELL / 2;
                            let far = |r: &Rect| r.distance_sq(at(cell.x), at(cell.y));
                            if far(&body) > NEAR_MM * NEAR_MM || !with.free(cell) {
                                return true;
                            }
                            let mut around: Vec<Rect> = (walls.iter().copied())
                                .chain((stations.iter()).map(Station::footprint))
                                .chain((placed.iter()).map(Station::footprint))
                                .filter(|r| far(r) < NEAR_MM * NEAR_MM)
                                .collect();
                            // Already narrow by the workplaces: nothing more next to it.
                            let narrow = !Floor::roomy(cell, &around);
                            around.push(body);
                            Floor::roomy(cell, &around) || (narrow && far(&body) > 1400i64.pow(2))
                        })
                    };
                    (open && falls() && floor.parts(&with) <= parts).then_some((at, s, with))
                });
                let Some((at, s, with)) = found else {
                    break;
                };
                // The next one of the kind stands beside it.
                from = at;
                grid = with;
                placed.push(s);
            }
        }
        out.append(&mut placed);
    }
    out
}

/// How many ways to arrange a room are tried, and how many steps one of them may take.
const TRIES: usize = 24;

/// Puts everything along the walls. Each try starts at another place, so rooms of different maps
/// differ; the first passable arrangement is taken.
fn furnish(floor: &Floor, wanted: &[StationKind]) -> Option<Vec<Station>> {
    let places: Vec<Vec<Station>> = wanted.iter().map(|&kind| floor.places(kind)).collect();
    let salt = floor.room.rect.x as usize * 7 + floor.room.rect.y as usize * 13;
    (0..TRIES).find_map(|attempt| {
        let mut placed: Vec<Station> = Vec::new();
        for (i, places) in places.iter().enumerate() {
            // Equal things go side by side, different ones to other walls when possible.
            let same = i > 0 && wanted[i] == wanted[i - 1];
            let from = if wanted[i] == StationKind::Capsule && attempt == 0 {
                // In the small observation bay the attached capsule must not leave a
                // dead-end pocket against either side wall. Prefer the middle of the glass.
                let r = floor.room.rect;
                places
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, s)| match s.facing {
                        Side::MinY | Side::MaxY => (i64::from(s.x)
                            - (i64::from(r.x) * CELL + i64::from(r.width) * CELL / 2))
                            .abs(),
                        Side::MinX | Side::MaxX => (i64::from(s.y)
                            - (i64::from(r.y) * CELL + i64::from(r.depth) * CELL / 2))
                            .abs(),
                    })
                    .map_or(0, |(index, _)| index)
            } else if attempt + 1 == TRIES {
                0
            } else {
                (salt + attempt * 5 + i * 11) % places.len().max(1)
            };
            let mut choice = None;
            for k in 0..places.len() {
                let s = &places[(from + k) % places.len()];
                if !floor.fits(s, &placed) {
                    continue;
                }
                let cost = if same {
                    let last = placed.last().expect("the one before");
                    last.footprint().gap_sq(&s.footprint())
                } else {
                    k as i64
                };
                if choice.is_none_or(|(best, _)| cost < best) {
                    choice = Some((cost, *s));
                }
            }
            placed.push(choice?.1);
        }
        floor.passable(&placed).then_some(placed)
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    #[test]
    fn points_are_given_as_seen_from_the_front() {
        let mut s = Station {
            kind: StationKind::Shelf,
            room: 8,
            x: 32_000,
            y: 32_000,
            facing: Side::MaxY,
        };
        let close = |a: Vec3, b: Vec3| (a - b).length() < 1e-5;
        assert!(close(s.point(0.0, 0.5, 1.0), Vec3::new(0.0, 1.0, 0.5)));
        for (facing, right) in [
            (Side::MaxY, Vec3::X),
            (Side::MinY, Vec3::NEG_X),
            (Side::MaxX, Vec3::NEG_Z),
            (Side::MinX, Vec3::Z),
        ] {
            s.facing = facing;
            // The worker faces against the front.
            let worker = -s.direction();
            assert!(close(worker.cross(Vec3::Y), right), "{facing:?}");
            assert!(close(s.point(1.0, 0.0, 0.0), right), "{facing:?}");
            let turned = bevy::math::Quat::from_rotation_y(s.yaw()) * Vec3::NEG_Z;
            assert!(close(turned, s.direction()), "{facing:?}");
            let r = s.footprint();
            assert_eq!((r.x1 - r.x0) * (r.y1 - r.y0), 1200 * 500);
        }
    }

    #[test]
    fn furniture_closes_cells_and_edges() {
        let map = sample();
        let free = Grid::new(&map, &[]);
        let cell = Cell::all().find(|&c| free.free(c)).unwrap();
        // A thin post between two centres blocks the way but neither of the cells.
        let (x, y) = (cell.x as i64 * CELL + CELL, cell.y as i64 * CELL + CELL / 2);
        let (cells, edges) = blocked(&Rect::new(x - 10, y - 10, x + 10, y + 10));
        assert!(cells.is_empty());
        assert!(edges.contains(&(cell, Side::MaxX)));
        assert!(!edges.contains(&(cell, Side::MinX)));
    }
}
