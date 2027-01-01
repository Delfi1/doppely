//! Seeded, grid-based map generation for the server.
//!
//! Stage 3.2 fixed the core (laboratory, main corridor, main exit, storage). Stage 3.3 builds
//! the rest by the design rules: barracks with a central aisle and visual private room doors, the
//! security and communications rooms on one stretch of corridor, containment with its cell
//! behind armored glass, 3 m corridors routed by a full 3 × 3 footprint into one network that
//! grows from the laboratory's north and south doors, and decorative toilet doors. A map is
//! published only after [`contract::MapDescription::validate`] proves it passable.
//!
//! Stage 3.4: one map per match, prepared in explicit phases ([`MatchMap`]) and replicated as a
//! [`MapHeader`] with canonical layout and digest plus 16 chunks of the same generation.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::Instant;

use avian3d::prelude::ColliderAabb;
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};
use doppely::map::physics::{self, StaticBox};
use doppely::map::wire::{self, MapDigest};
use doppely::map::world::WorldDescription;
use doppely::map::{
    self as contract, Barrier, BarrierKind, Cell, CellRect, DoorKind, DoorLayout, GridSegment,
    LocalRect, MAIN_CORRIDOR_LENGTH, MAIN_CORRIDOR_WIDTH, MockDoor, MockDoorKind, RoomLayout, Side,
    Turn, ZoneKind, ZoneLayout,
};
use doppely::{MapChunk, MapHeader, MapStatus};
use lightyear::prelude::*;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};

use super::rooms::{MapSettings, Room, ValidRoom, validate_rooms};

pub const MAP_SIZE: usize = doppely::MAP_SIZE;
const CELL_COUNT: usize = MAP_SIZE * MAP_SIZE;
const CORRIDOR_ID: u8 = 1;
const DOOR_ID: u8 = 14;

/// Doors of the fixed core between exit, main corridor, laboratory and storage (decision 2).
const CORE_DOOR_WIDTH: usize = 3;
/// Both ends of the main corridor.
const MAIN_DOOR_WIDTH: usize = 4;
/// Closed outer door of the main exit (decision 2).
const EXIT_DOOR_WIDTH: usize = 2;
/// The exit reserve reaches this many cells past the exit room on both sides along the door.
const EXIT_RESERVE_SIDE: usize = 3;
/// Generated corridor centrelines keep this distance from protected areas, so a carved
/// ordinary corridor (radius 1) never touches them.
const PROTECTED_MARGIN: usize = 2;
/// Ordinary room doors, 1.2 m opening in the middle (3.3 decision 1).
const ROOM_DOOR_WIDTH: usize = 2;
/// A door's approach centreline runs this far from the wall: the corridor covers the first
/// three cells outside the door across its full 3 m width.
const APPROACH_DISTANCE: usize = 2;
/// Extra cost of a turn while routing, so corridors run straight where they can.
const TURN_COST: u32 = 4;
/// A corridor goes straight at least this far between turns, crossings and doors ...
const MIN_STRAIGHT: usize = 4;
/// ... or pays this; also for a joint this close to the end of the other corridor.
const SHORT_COST: u32 = 24;
/// Each cell beside another corridor, with a gap of up to two cells.
const BESIDE_COST: u32 = 2;
/// How often the rooms of a map are joined; the tidiest corridors stay.
const CORRIDOR_VARIANTS: usize = 6;
const ON_LINE: u8 = 16;
/// Decorative toilet doors per map (3.3 decision 3).
const TOILET_DOORS: usize = 3;
/// A toilet door needs this much blank straight wall on both sides along the corridor.
const TOILET_CLEAR_WALL: usize = 2;
/// Minimum distance between two toilet doors, in cells.
const TOILET_SPACING: usize = 4;
/// A private door every three metres along either long wall. No room is generated behind it.
const SECTION_WIDTH: usize = 3;
/// Depth of the containment cell behind the armored glass.
const GLASS_DEPTH: usize = 2;
const PAIR_GAP: usize = 3;
const PLACEMENT_CLEARANCE: usize = 3;
const MAX_MAP_ATTEMPTS: usize = 32;
const GROUP_PLACEMENT_ATTEMPTS: usize = 256;
const TURNS: [Turn; 4] = [Turn::R0, Turn::R90, Turn::R180, Turn::R270];

/// The map stores 0 for empty, 1 for corridor, 2–13 for rooms, and 14 for doors.
#[derive(Resource, Clone)]
pub struct MapGenerator {
    /// X-major grid stored on the heap to avoid large stack allocations.
    pub map: Vec<u8>,
    pub rooms: Vec<RoomPlacement>,
    pub doors: Vec<DoorPlacement>,
    pub zones: Vec<ZoneLayout>,
    pub barriers: Vec<Barrier>,
    pub mock_doors: Vec<MockDoor>,
    /// Main corridor, exit reserve and storage vestibule: no rooms, no generated corridors.
    protected: Vec<CellRect>,
    /// Room cells behind glass or partitions: never a door there.
    closed: Vec<bool>,
    /// Centrelines of the corridors joined to the laboratory's north or south door: 0 for other
    /// cells, else [`ON_LINE`] and a bit for every side the line goes on to.
    lines: Vec<u8>,
    /// Fixed barracks entrances, at the ends of the inner corridor.
    barracks_entrances: Vec<DoorSpot>,
    /// Corridor stretch both security and communications open onto.
    security_stretch: Option<(CellRect, Side)>,
    /// The stretch until it is joined: other corridors keep away from it.
    pending: Option<CellRect>,
    pub seed: u64,
    /// Full-map attempts this seed needed (1 = first try).
    pub attempts: usize,
    /// Why each earlier attempt failed, in order.
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomPlacement {
    pub room: Room,
    pub id: u8,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub turn: Turn,
}

impl RoomPlacement {
    fn rect(self) -> CellRect {
        rect(self.x, self.y, self.width, self.height)
    }

    fn layout(self) -> RoomLayout {
        RoomLayout {
            id: self.id,
            rect: self.rect(),
            turn: self.turn,
        }
    }
}

/// A doorway: its first cell inside the room, the adjacent cell outside it, and how many
/// cells it spans along the wall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorPlacement {
    pub room: Room,
    pub x: usize,
    pub y: usize,
    pub outside_x: usize,
    pub outside_y: usize,
    pub width: usize,
    pub kind: DoorKind,
}

impl DoorPlacement {
    pub fn side(self) -> Option<Side> {
        match direction((self.x, self.y), (self.outside_x, self.outside_y)) {
            (-1, 0) => Some(Side::MinX),
            (1, 0) => Some(Side::MaxX),
            (0, -1) => Some(Side::MinY),
            (0, 1) => Some(Side::MaxY),
            _ => None,
        }
    }

    /// (inside, outside) cell pairs across the whole opening.
    pub fn cells(self) -> impl Iterator<Item = ((usize, usize), (usize, usize))> {
        let along = match self.side() {
            Some(Side::MinX | Side::MaxX) => (0, 1),
            _ => (1, 0),
        };
        (0..self.width).map(move |i| {
            (
                (self.x + i * along.0, self.y + i * along.1),
                (self.outside_x + i * along.0, self.outside_y + i * along.1),
            )
        })
    }
}

#[derive(Clone, Copy)]
struct RoomSize {
    room: Room,
    id: u8,
    width: usize,
    height: usize,
    turn: Turn,
}

/// A possible room door: `ROOM_DOOR_WIDTH` cells on `side` from `start`, with the approach
/// centreline in front of door cell `start + lane`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DoorSpot {
    room: Room,
    side: Side,
    start: usize,
    lane: usize,
}

impl MapGenerator {
    pub fn generate(settings: &MapSettings, seed: u64) -> Result<Self, String> {
        let sizes = configured_room_sizes(settings)?;
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed);

        let mut failures = Vec::new();
        for attempt in 1..=MAX_MAP_ATTEMPTS {
            let built = Self::attempt(&sizes, &mut rng, seed, attempt).and_then(|generator| {
                generator
                    .description(settings)
                    .validate()
                    .map_err(|error| format!("validation: {error:?}"))?;
                Ok(generator)
            });
            match built {
                Ok(mut generator) => {
                    generator.failures = failures;
                    return Ok(generator);
                }
                Err(reason) => failures.push(reason),
            }
        }

        let reasons: Vec<_> = failures
            .iter()
            .enumerate()
            .map(|(i, reason)| format!("#{}: {reason}", i + 1))
            .collect();
        Err(format!(
            "could not generate map after {MAX_MAP_ATTEMPTS} attempts (seed {seed}): {}",
            reasons.join("; ")
        ))
    }

    fn attempt<R: Rng>(
        sizes: &[RoomSize],
        rng: &mut R,
        seed: u64,
        attempt: usize,
    ) -> Result<Self, String> {
        let mut generator = Self {
            map: vec![0; CELL_COUNT],
            rooms: Vec::new(),
            doors: Vec::new(),
            zones: Vec::new(),
            barriers: Vec::new(),
            mock_doors: Vec::new(),
            protected: Vec::new(),
            closed: vec![false; CELL_COUNT],
            lines: vec![0; CELL_COUNT],
            barracks_entrances: Vec::new(),
            security_stretch: None,
            pending: None,
            seed,
            attempts: attempt,
            failures: Vec::new(),
        };
        generator.place_core(sizes)?;
        // Large and linked blocks first.
        generator.place_barracks(size_for(sizes, Room::Barracks)?, rng)?;
        generator.place_security_block(
            size_for(sizes, Room::SecurityRoom)?,
            size_for(sizes, Room::CommunicationsRoom)?,
            rng,
        )?;
        generator.place_containment(size_for(sizes, Room::Containment)?, rng)?;
        // Groups only spread rooms over the map; they are not a game rule.
        let groups = [
            &[Room::Engineering, Room::GeneratorRoom][..],
            &[Room::RecreationRoom, Room::MedicalOffice][..],
            &[Room::Warehouse][..],
        ];
        for group in groups {
            generator.place_random_group(group, sizes, rng)?;
        }
        let mut best: Option<(usize, Self)> = None;
        let mut failure = String::new();
        for _ in 0..CORRIDOR_VARIANTS {
            let mut joined = generator.clone();
            if let Err(reason) =
                (joined.connect_all(rng)).and_then(|()| joined.place_toilet_doors(rng))
            {
                failure = reason;
                continue;
            }
            let score = tidy::flaws(&joined).score();
            if best.as_ref().is_none_or(|(least, _)| score < *least) {
                best = Some((score, joined));
            }
            if score == 0 {
                break;
            }
        }
        best.map(|(_, joined)| joined).ok_or(failure)
    }

    /// Immutable shared description of this map (stage 3.1 contract, zones since 3.2,
    /// interiors since 3.3).
    pub fn description(&self, settings: &MapSettings) -> contract::MapDescription {
        let rooms = self.rooms.iter().map(|placed| placed.layout()).collect();
        let mut doors: Vec<DoorLayout> = self
            .doors
            .iter()
            .filter_map(|door| {
                let placed = self.room(door.room)?;
                let side = door.side()?;
                let start = match side {
                    Side::MinX | Side::MaxX => door.y - placed.y,
                    Side::MinY | Side::MaxY => door.x - placed.x,
                };
                Some(DoorLayout {
                    room: placed.id,
                    side,
                    start: start as u8,
                    width: door.width as u8,
                    kind: door.kind,
                })
            })
            .collect();
        if let Some(barracks) = self.room(Room::Barracks).map(|p| p.layout()) {
            let (width, length) = barracks.local_size();
            for x in (1..width).step_by(SECTION_WIDTH) {
                for (y, side) in [(0, Side::MinY), (length - 1, Side::MaxY)] {
                    let Some((cell, side)) = barracks.local_edge(x, y, side) else {
                        continue;
                    };
                    let start = match side {
                        Side::MinX | Side::MaxX => cell.y - barracks.rect.y,
                        Side::MinY | Side::MaxY => cell.x - barracks.rect.x,
                    };
                    doors.push(DoorLayout {
                        room: barracks.id,
                        side,
                        start,
                        width: 1,
                        kind: DoorKind::Decorative,
                    });
                }
            }
        }
        contract::MapDescription {
            algorithm: contract::MAP_ALGORITHM_VERSION,
            seed: self.seed,
            settings_fingerprint: settings_fingerprint(settings),
            grid: self.map.clone(),
            rooms,
            doors,
            zones: self.zones.clone(),
            barriers: self.barriers.clone(),
            mock_doors: self.mock_doors.clone(),
        }
    }

    pub fn cell(&self, x: usize, y: usize) -> Option<u8> {
        (x < MAP_SIZE && y < MAP_SIZE).then(|| self.map[cell_index((x, y))])
    }

    fn code(&self, cell: Cell) -> u8 {
        self.map[cell.generator_index()]
    }

    /// Fixed core (stage 3.2 plan, step 3): centred laboratory, 15 × 6 main corridor to the
    /// west, the main exit turned so both 6 m sides face along the corridor, an empty reserve
    /// outside the exit, and the storage east of the laboratory behind a 1 × 3 vestibule.
    fn place_core(&mut self, sizes: &[RoomSize]) -> Result<(), String> {
        let lab = size_for(sizes, Room::MainLaboratory)?;
        // The exit's configured width carries the doors, so it runs along Y.
        let exit = turned(size_for(sizes, Room::MainExit)?, Turn::R90);
        // The storage's long side faces the laboratory.
        let storage = turned(size_for(sizes, Room::MainLaboratoryStorage)?, Turn::R90);
        let corridor_length = MAIN_CORRIDOR_LENGTH as usize;
        let corridor_width = MAIN_CORRIDOR_WIDTH as usize;
        let no_fit = || format!("fixed core does not fit the {MAP_SIZE}×{MAP_SIZE} map");

        let lab_x = (MAP_SIZE - lab.width) / 2;
        let lab_y = (MAP_SIZE - lab.height) / 2;
        let corridor_y = lab_y + lab.height.checked_sub(corridor_width).ok_or_else(no_fit)? / 2;
        let corridor_x = lab_x.checked_sub(corridor_length).ok_or_else(no_fit)?;
        let exit_x = corridor_x.checked_sub(exit.width).ok_or_else(no_fit)?;
        // Both have the same width, so their long walls are in line.
        let exit_y = (corridor_y + corridor_width / 2)
            .checked_sub(exit.height / 2)
            .ok_or_else(no_fit)?;
        let reserve_y = exit_y.checked_sub(EXIT_RESERVE_SIDE).ok_or_else(no_fit)?;
        let reserve_depth = exit.height + 2 * EXIT_RESERVE_SIDE;
        let storage_x = lab_x + lab.width + 1;
        let storage_y = (lab_y + lab.height.div_ceil(2))
            .checked_sub(storage.height / 2)
            .ok_or_else(no_fit)?;
        if exit_x == 0
            || reserve_y + reserve_depth > MAP_SIZE
            || storage_x + storage.width > MAP_SIZE
            || storage_y + storage.height > MAP_SIZE
            || corridor_width < MAIN_DOOR_WIDTH
            || lab.height < CORE_DOOR_WIDTH
        {
            return Err(no_fit());
        }

        self.place_room(exit, exit_x, exit_y)?;
        self.place_room(lab, lab_x, lab_y)?;
        self.place_room_adjacent(storage, storage_x, storage_y)?;

        let corridor = rect(corridor_x, corridor_y, corridor_length, corridor_width);
        self.carve_rect(corridor)?;
        let main_door_y = corridor_y + (corridor_width - MAIN_DOOR_WIDTH) / 2;
        let door_y = lab_y + (lab.height - CORE_DOOR_WIDTH) / 2;
        let vestibule = rect(lab_x + lab.width, door_y, 1, CORE_DOOR_WIDTH);
        self.carve_rect(vestibule)?;
        let reserve = rect(0, reserve_y, exit_x, reserve_depth);
        if reserve.cells().any(|cell| self.code(cell) != 0) {
            return Err("exit reserve is not empty".into());
        }

        let regular = DoorKind::Regular;
        self.add_wide_door(
            Room::MainExit,
            Side::MaxX,
            main_door_y - exit_y,
            MAIN_DOOR_WIDTH,
            regular,
        )?;
        self.add_wide_door(
            Room::MainLaboratory,
            Side::MinX,
            main_door_y - lab_y,
            MAIN_DOOR_WIDTH,
            regular,
        )?;
        self.add_wide_door(
            Room::MainLaboratory,
            Side::MaxX,
            door_y - lab_y,
            CORE_DOOR_WIDTH,
            regular,
        )?;
        self.add_wide_door(
            Room::MainLaboratoryStorage,
            Side::MinX,
            door_y - storage_y,
            CORE_DOOR_WIDTH,
            regular,
        )?;
        let exit_door = exit
            .height
            .checked_sub(EXIT_DOOR_WIDTH)
            .ok_or_else(no_fit)?
            / 2;
        self.add_wide_door(
            Room::MainExit,
            Side::MinX,
            exit_door,
            EXIT_DOOR_WIDTH,
            DoorKind::MainExit,
        )?;

        self.protected = vec![corridor, reserve, vestibule];
        let zone = |kind, rect| ZoneLayout { kind, rect };
        self.zones = vec![
            zone(ZoneKind::MainCorridor, corridor),
            zone(ZoneKind::ExitReserve, reserve),
            zone(ZoneKind::Vestibule, vestibule),
            zone(
                ZoneKind::Assembly,
                rect(lab_x, lab_y, lab.width, lab.height),
            ),
        ];
        Ok(())
    }

    /// A door of the fixed core: `width` cells along `side`, from `start`. Regular doors need
    /// a corridor outside every cell; the main exit door needs empty space outside.
    fn add_wide_door(
        &mut self,
        room: Room,
        side: Side,
        start: usize,
        width: usize,
        kind: DoorKind,
    ) -> Result<(), String> {
        let placement = self
            .room(room)
            .ok_or_else(|| format!("cannot add a door to missing room {room:?}"))?;
        let mut first = None;
        for offset in start..start + width {
            let inside = u8::try_from(offset)
                .ok()
                .and_then(|offset| placement.rect().side_cell(side, offset))
                .ok_or_else(|| format!("door of {room:?} runs off its {side:?} side"))?;
            let outside = inside
                .neighbor(side)
                .ok_or_else(|| format!("door of {room:?} opens off the map"))?;
            let expected = if kind == DoorKind::MainExit {
                0
            } else {
                CORRIDOR_ID
            };
            if self.code(outside) != expected {
                return Err(format!(
                    "door of {room:?} at {inside:?} has a wrong approach"
                ));
            }
            if self.closed[inside.generator_index()] {
                return Err(format!(
                    "door of {room:?} at {inside:?} opens a closed part"
                ));
            }
            self.map[inside.generator_index()] = DOOR_ID;
            first.get_or_insert((inside.xy(), outside.xy()));
        }
        let ((x, y), (outside_x, outside_y)) =
            first.ok_or_else(|| format!("door of {room:?} has no width"))?;
        self.doors.push(DoorPlacement {
            room,
            x,
            y,
            outside_x,
            outside_y,
            width,
            kind,
        });
        Ok(())
    }

    /// A free spot for a `width` × `height` area, `PLACEMENT_CLEARANCE` from rooms, protected
    /// areas and the map edge, that `accept` also agrees to.
    fn find_spot<R: Rng>(
        &self,
        width: usize,
        height: usize,
        rng: &mut R,
        accept: impl Fn(&Self, CellRect) -> bool,
    ) -> Option<CellRect> {
        let margin = PLACEMENT_CLEARANCE;
        if width + 2 * margin >= MAP_SIZE || height + 2 * margin >= MAP_SIZE {
            return None;
        }
        for _ in 0..GROUP_PLACEMENT_ATTEMPTS {
            let x = rng.random_range(margin..MAP_SIZE - width - margin);
            let y = rng.random_range(margin..MAP_SIZE - height - margin);
            let area = rect(x, y, width, height);
            if self.area_free(area) && accept(self, area) {
                return Some(area);
            }
        }
        None
    }

    /// Barracks 15 × 6: a 4 m assembly aisle with solid private-room facades on both sides.
    /// The private rooms are implied by their doors and do not consume walkable space.
    fn place_barracks<R: Rng>(&mut self, size: RoomSize, rng: &mut R) -> Result<(), String> {
        let (width, length) = (size.width, size.height);
        let hall = 4;
        if length < hall || width % SECTION_WIDTH != 0 {
            return Err("barracks aisle does not fit its size".into());
        }
        let size = turned(size, TURNS[rng.random_range(0..4)]);
        let area = self
            .find_spot(size.width, size.height, rng, |_, _| true)
            .ok_or("could not place Barracks")?;
        self.write_room(size, area.x as usize, area.y as usize);
        let room = self.room(Room::Barracks).expect("just placed").layout();

        let (w, front) = (width as u8, ((length - hall) / 2) as u8);
        let last_x = w - 1;
        // Preserve the central assembly rows and both end entrances.
        let hall_rect = room
            .local_rect(LocalRect {
                x: 0,
                y: front,
                width: w,
                length: hall as u8,
            })
            .ok_or("bad barracks hall")?;
        self.zones.push(ZoneLayout {
            kind: ZoneKind::Assembly,
            rect: hall_rect,
        });

        // Entrances in the middle of the hall's ends, on the local MinX and MaxX walls.
        let door_y = front + ((hall - ROOM_DOOR_WIDTH) / 2) as u8;
        for (x, local_side) in [(0, Side::MinX), (last_x, Side::MaxX)] {
            let a = room.local_cell(x, door_y).ok_or("bad entrance")?;
            let b = room.local_cell(x, door_y + 1).ok_or("bad entrance")?;
            let side = room.turn.apply_side(local_side);
            let along = |cell: Cell| match side {
                Side::MinX | Side::MaxX => cell.y as usize - area.y as usize,
                Side::MinY | Side::MaxY => cell.x as usize - area.x as usize,
            };
            self.barracks_entrances.push(DoorSpot {
                room: Room::Barracks,
                side,
                start: along(a).min(along(b)),
                lane: rng.random_range(0..ROOM_DOOR_WIDTH),
            });
        }
        Ok(())
    }

    /// Security and communications side by side, both doors on one straight stretch of
    /// ordinary corridor along their common front (3.3 decision 2).
    fn place_security_block<R: Rng>(
        &mut self,
        security: RoomSize,
        communications: RoomSize,
        rng: &mut R,
    ) -> Result<(), String> {
        let side = Side::ALL[rng.random_range(0..4)];
        // The local front (MinY) of both rooms faces the stretch.
        let turn = TURNS
            .into_iter()
            .find(|turn| turn.apply_side(Side::MinY) == side)
            .expect("every side has a turn");
        let (first, second) = if rng.random_bool(0.5) {
            (security, communications)
        } else {
            (communications, security)
        };
        let (first, second) = (turned(first, turn), turned(second, turn));
        let along_x = matches!(side, Side::MinY | Side::MaxY);
        let (width, height) = if along_x {
            (first.width + second.width, first.height)
        } else {
            (first.width, first.height + second.height)
        };
        let same_depth = if along_x {
            first.height == second.height
        } else {
            first.width == second.width
        };
        if !same_depth {
            return Err("security and communications need the same depth".into());
        }
        let stretch_of = |area: CellRect| {
            let depth = ORDINARY_CORRIDOR_WIDTH as i32;
            let (x, y, w, h) = (
                area.x as i32,
                area.y as i32,
                area.width as i32,
                area.depth as i32,
            );
            let (sx, sy, sw, sh) = match side {
                Side::MinY => (x, y - depth, w, depth),
                Side::MaxY => (x, y + h, w, depth),
                Side::MinX => (x - depth, y, depth, h),
                Side::MaxX => (x + w, y, depth, h),
            };
            (sx >= 0 && sy >= 0).then(|| rect(sx as usize, sy as usize, sw as usize, sh as usize))
        };
        let area = self
            .find_spot(width, height, rng, |generator, area| {
                stretch_of(area).is_some_and(|stretch| {
                    stretch.fits_map()
                        && stretch.cells().all(|cell| generator.code(cell) == 0)
                        && stretch_centres(stretch, side)
                            .all(|centre| generator.centre_free(centre))
                })
            })
            .ok_or("could not place SecurityRoom and CommunicationsRoom")?;
        let stretch = stretch_of(area).expect("checked by find_spot");
        let (x, y) = (area.x as usize, area.y as usize);
        self.write_room(first, x, y);
        if along_x {
            self.write_room(second, x + first.width, y);
        } else {
            self.write_room(second, x, y + first.height);
        }
        self.carve_rect(stretch)?;
        for room in [first.room, second.room] {
            let length = self
                .room(room)
                .expect("just placed")
                .rect()
                .side_length(side) as usize;
            let spot = DoorSpot {
                room,
                side,
                start: rng.random_range(1..=length - ROOM_DOOR_WIDTH - 1),
                lane: 0,
            };
            self.open_door(spot)?;
        }
        self.security_stretch = Some((stretch, side));
        self.pending = Some(stretch);
        Ok(())
    }

    /// Containment 7 × 5: the last 2 m of its length is the cell behind armored glass.
    fn place_containment<R: Rng>(&mut self, size: RoomSize, rng: &mut R) -> Result<(), String> {
        let (width, length) = (size.width as u8, size.height as u8);
        let open = length
            .checked_sub(GLASS_DEPTH as u8)
            .filter(|&open| open >= 2)
            .ok_or("containment is too short for its cell")?;
        let size = turned(size, TURNS[rng.random_range(0..4)]);
        let area = self
            .find_spot(size.width, size.height, rng, |_, _| true)
            .ok_or("could not place Containment")?;
        self.write_room(size, area.x as usize, area.y as usize);
        let room = self.room(Room::Containment).expect("just placed").layout();
        self.add_barrier(
            room,
            BarrierKind::ArmoredGlass,
            (0, open - 1),
            (width - 1, open - 1),
            Side::MaxY,
        )?;
        for x in 0..width {
            for y in open..length {
                let cell = room.local_cell(x, y).ok_or("bad containment cell")?;
                self.closed[cell.generator_index()] = true;
            }
        }
        Ok(())
    }

    /// A barrier along local cells `a`..=`b` on their `local_side`.
    fn add_barrier(
        &mut self,
        room: RoomLayout,
        kind: BarrierKind,
        a: (u8, u8),
        b: (u8, u8),
        local_side: Side,
    ) -> Result<(), String> {
        let (first, side) = room
            .local_edge(a.0, a.1, local_side)
            .ok_or("barrier outside its room")?;
        let (last, _) = room
            .local_edge(b.0, b.1, local_side)
            .ok_or("barrier outside its room")?;
        let segment = GridSegment::spanning(first, last, side).ok_or("barrier is not straight")?;
        self.barriers.push(Barrier {
            room: room.id,
            kind,
            segment,
        });
        Ok(())
    }

    fn place_random_group<R: Rng>(
        &mut self,
        group: &[Room],
        sizes: &[RoomSize],
        rng: &mut R,
    ) -> Result<(), String> {
        let first = turned(size_for(sizes, group[0])?, TURNS[rng.random_range(0..4)]);
        let second = group
            .get(1)
            .map(|room| size_for(sizes, *room))
            .transpose()?
            .map(|size| turned(size, TURNS[rng.random_range(0..4)]));

        let horizontal = rng.random_bool(0.5);
        let (group_width, group_height) = match second {
            None => (first.width, first.height),
            Some(second) if horizontal => (
                first.width + PAIR_GAP + second.width,
                first.height.max(second.height),
            ),
            Some(second) => (
                first.width.max(second.width),
                first.height + PAIR_GAP + second.height,
            ),
        };
        let area = self
            .find_spot(group_width, group_height, rng, |_, _| true)
            .ok_or_else(|| format!("could not place room group {group:?}"))?;
        let (x, y) = (area.x as usize, area.y as usize);
        if horizontal {
            self.write_room(first, x, y + (group_height - first.height) / 2);
        } else {
            self.write_room(first, x + (group_width - first.width) / 2, y);
        }
        if let Some(second) = second {
            if horizontal {
                let second_x = x + first.width + PAIR_GAP;
                self.write_room(second, second_x, y + (group_height - second.height) / 2);
            } else {
                let second_y = y + first.height + PAIR_GAP;
                self.write_room(second, x + (group_width - second.width) / 2, second_y);
            }
        }
        Ok(())
    }

    /// Whether an area keeps `PLACEMENT_CLEARANCE` from every room and protected area and
    /// stays inside the map.
    fn area_free(&self, area: CellRect) -> bool {
        let (x, y) = (area.x as usize, area.y as usize);
        if x + area.width as usize >= MAP_SIZE || y + area.depth as usize >= MAP_SIZE {
            return false;
        }
        self.protected
            .iter()
            .copied()
            .chain(self.rooms.iter().map(|placed| placed.rect()))
            .all(|other| !expanded(other, PLACEMENT_CLEARANCE).intersects(area))
    }

    fn place_room(&mut self, size: RoomSize, x: usize, y: usize) -> Result<(), String> {
        if !self.area_free(rect(x, y, size.width, size.height)) {
            return Err(format!(
                "room {:?} overlaps or is outside the map",
                size.room
            ));
        }
        self.write_room(size, x, y);
        Ok(())
    }

    fn place_room_adjacent(&mut self, size: RoomSize, x: usize, y: usize) -> Result<(), String> {
        let inside_bounds = x + size.width <= MAP_SIZE && y + size.height <= MAP_SIZE;
        let area = rect(x, y, size.width, size.height);
        let overlaps = self.rooms.iter().any(|room| room.rect().intersects(area));
        if !inside_bounds || overlaps {
            return Err(format!(
                "adjacent room {:?} overlaps or is outside the map",
                size.room
            ));
        }
        self.write_room(size, x, y);
        Ok(())
    }

    fn write_room(&mut self, size: RoomSize, x: usize, y: usize) {
        for cell_x in x..x + size.width {
            for cell_y in y..y + size.height {
                self.map[cell_index((cell_x, cell_y))] = size.id;
            }
        }
        self.rooms.push(RoomPlacement {
            room: size.room,
            id: size.id,
            x,
            y,
            width: size.width,
            height: size.height,
            turn: size.turn,
        });
    }

    /// Grows the corridor network from the laboratory's north and south doors (3.3 decision 4)
    /// and joins every room or block to its nearest point, nearest rooms first.
    fn connect_all<R: Rng>(&mut self, rng: &mut R) -> Result<(), String> {
        let lab = self
            .room(Room::MainLaboratory)
            .ok_or("missing MainLaboratory")?;
        for side in [Side::MinY, Side::MaxY] {
            let length = lab.rect().side_length(side) as usize;
            let spots: Vec<_> = (1..=length - ROOM_DOOR_WIDTH - 1)
                .flat_map(|start| {
                    (0..ROOM_DOOR_WIDTH).map(move |lane| DoorSpot {
                        room: Room::MainLaboratory,
                        side,
                        start,
                        lane,
                    })
                })
                .filter(|&spot| self.spot_centre(spot).is_some_and(|c| self.centre_free(c)))
                .collect();
            let spot = *spots
                .get(rng.random_range(0..spots.len().max(1)))
                .ok_or("no room for a laboratory door")?;
            let centre = self.spot_centre(spot).expect("filtered");
            self.carve_path(&[centre]);
            self.mark_line(&[centre]);
            self.open_door(spot)?;
        }

        let core = [
            Room::MainExit,
            Room::MainLaboratory,
            Room::MainLaboratoryStorage,
            Room::CommunicationsRoom,
        ];
        let lab_centre = centre_of(lab.rect());
        let mut units: Vec<RoomPlacement> = self
            .rooms
            .iter()
            .filter(|placed| !core.contains(&placed.room))
            .copied()
            .collect();
        units.sort_by_key(|placed| manhattan(centre_of(placed.rect()), lab_centre));

        for unit in units {
            match unit.room {
                Room::Barracks => {
                    // Both ends if both can be joined, otherwise one (3.3 decision 5).
                    let mut joined = 0;
                    for spot in self.barracks_entrances.clone() {
                        if self.connect_spots(&[spot], rng).is_ok() {
                            joined += 1;
                        }
                    }
                    if joined == 0 {
                        return Err("could not connect Barracks".into());
                    }
                }
                Room::SecurityRoom => {
                    let (stretch, side) =
                        self.security_stretch.ok_or("missing security stretch")?;
                    let centres: Vec<_> = stretch_centres(stretch, side).collect();
                    let last = centres.len() - 1;
                    let (back, on) = along(side);
                    // Away from the rooms, not close to the ends, or on from an end.
                    let mut sources: Vec<_> = (centres.iter().enumerate())
                        .map(|(i, &centre)| {
                            let end = i.min(last - i);
                            let short = (1..MIN_STRAIGHT).contains(&end);
                            (centre, side, u32::from(short) * SHORT_COST)
                        })
                        .collect();
                    sources.extend([(centres[0], back, 0), (centres[last], on, 0)]);
                    self.pending = None;
                    let (_, path) = self
                        .route(&sources, rng)
                        .ok_or("could not connect SecurityRoom and CommunicationsRoom")?;
                    self.carve_path(&path);
                    self.mark_line(&centres);
                    self.mark_line(&path);
                }
                room => {
                    let spots = self.door_spots(room);
                    self.connect_spots(&spots, rng)?;
                }
            }
        }
        Ok(())
    }

    /// Every allowed door on a room's walls: off the corners, out of closed parts.
    fn door_spots(&self, room: Room) -> Vec<DoorSpot> {
        let Some(placed) = self.room(room) else {
            return Vec::new();
        };
        let mut spots = Vec::new();
        for side in Side::ALL {
            let length = placed.rect().side_length(side) as usize;
            if length < ROOM_DOOR_WIDTH + 2 {
                continue;
            }
            for start in 1..=length - ROOM_DOOR_WIDTH - 1 {
                for lane in 0..ROOM_DOOR_WIDTH {
                    let spot = DoorSpot {
                        room,
                        side,
                        start,
                        lane,
                    };
                    let open = self.spot_cells(spot).is_some_and(|cells| {
                        cells
                            .iter()
                            .all(|(inside, _)| !self.closed[inside.generator_index()])
                    });
                    if open {
                        spots.push(spot);
                    }
                }
            }
        }
        spots
    }

    /// (inside, outside) cells of a door spot.
    fn spot_cells(&self, spot: DoorSpot) -> Option<Vec<(Cell, Cell)>> {
        let placed = self.room(spot.room)?;
        (spot.start..spot.start + ROOM_DOOR_WIDTH)
            .map(|offset| {
                let inside = placed.rect().side_cell(spot.side, offset as u8)?;
                Some((inside, inside.neighbor(spot.side)?))
            })
            .collect()
    }

    /// Centreline cell of a door's approach.
    fn spot_centre(&self, spot: DoorSpot) -> Option<Cell> {
        let placed = self.room(spot.room)?;
        let mut cell = placed
            .rect()
            .side_cell(spot.side, (spot.start + spot.lane) as u8)?;
        for _ in 0..APPROACH_DISTANCE {
            cell = cell.neighbor(spot.side)?;
        }
        Some(cell)
    }

    /// Routes from the cheapest of `spots` to the network and opens that door.
    fn connect_spots<R: Rng>(&mut self, spots: &[DoorSpot], rng: &mut R) -> Result<(), String> {
        let room = spots.first().map(|spot| spot.room);
        let sources: Vec<_> = spots
            .iter()
            .map(|&spot| (self.spot_centre(spot), spot.side))
            .collect();
        let usable: Vec<_> = sources
            .iter()
            .enumerate()
            .filter_map(|(i, &(centre, side))| Some((i, (centre?, side, 0))))
            .collect();
        let candidates: Vec<_> = usable.iter().map(|&(_, source)| source).collect();
        let (index, path) = self
            .route(&candidates, rng)
            .ok_or_else(|| format!("could not connect {room:?}"))?;
        self.carve_path(&path);
        self.mark_line(&path);
        self.open_door(spots[usable[index].0])
    }

    /// Turns a door spot into a door; its approach must already be corridor.
    fn open_door(&mut self, spot: DoorSpot) -> Result<(), String> {
        let cells = self
            .spot_cells(spot)
            .ok_or_else(|| format!("door of {:?} is off its wall", spot.room))?;
        let (first_inside, first_outside) = cells[0];
        for (inside, outside) in &cells {
            if self.code(*outside) != CORRIDOR_ID {
                return Err(format!(
                    "door of {:?} at {inside:?} has no approach",
                    spot.room
                ));
            }
            if self.closed[inside.generator_index()] {
                return Err(format!("door of {:?} opens a closed part", spot.room));
            }
        }
        for (inside, _) in &cells {
            self.map[inside.generator_index()] = DOOR_ID;
        }
        self.doors.push(DoorPlacement {
            room: spot.room,
            x: first_inside.x as usize,
            y: first_inside.y as usize,
            outside_x: first_outside.x as usize,
            outside_y: first_outside.y as usize,
            width: ROOM_DOOR_WIDTH,
            kind: DoorKind::Regular,
        });
        Ok(())
    }

    /// Whether a corridor centreline may pass here: its whole 3 × 3 footprint is on the map
    /// and free of rooms, and it keeps away from protected areas.
    fn centre_free(&self, centre: Cell) -> bool {
        footprint(centre)
            .is_some_and(|cells| cells.iter().all(|&cell| self.code(cell) <= CORRIDOR_ID))
            && !self.near_protected(centre, PROTECTED_MARGIN)
            && !(self.pending)
                .is_some_and(|stretch| expanded(stretch, 1 + PROTECTED_MARGIN).contains(centre))
    }

    /// Cheapest centreline path from one of `sources` (centre, outward side, cost) to the
    /// centreline of the network. Turns, short straights and other corridors close by cost
    /// extra; equal routes are split by the seed.
    fn route<R: Rng>(
        &self,
        sources: &[(Cell, Side, u32)],
        rng: &mut R,
    ) -> Option<(usize, Vec<Cell>)> {
        let cell_at = |index: usize| Cell::from_generator_index(index).expect("on the map");
        let free: Vec<bool> = (0..CELL_COUNT)
            .map(|i| self.centre_free(cell_at(i)))
            .collect();
        let beside = self.beside_corridors();
        // Cells passed since the last turn: 0 at the start, where turning is free.
        const RUNS: usize = MIN_STRAIGHT + 1;
        let states = CELL_COUNT * 4 * RUNS;
        // One more state per cell, heading and run: joined to the network.
        let mut best = vec![u32::MAX; states * 2];
        let mut parent = vec![usize::MAX; states * 2];
        let mut origin = vec![usize::MAX; states * 2];
        let mut heap = BinaryHeap::new();
        for (i, &(centre, side, cost)) in sources.iter().enumerate() {
            let state = (centre.generator_index() * 4 + side_index(side)) * RUNS;
            if free[centre.generator_index()] && best[state] > cost {
                best[state] = cost;
                origin[state] = i;
                heap.push(Reverse((cost, rng.random::<u32>(), state)));
            }
        }
        let short = |run: usize| u32::from((1..MIN_STRAIGHT).contains(&run)) * SHORT_COST;
        while let Some(Reverse((cost, _, state))) = heap.pop() {
            if cost > best[state] {
                continue;
            }
            if state >= states {
                let mut path = Vec::new();
                let mut cursor = parent[state];
                while cursor != usize::MAX {
                    path.push(cell_at(cursor / RUNS / 4));
                    cursor = parent[cursor];
                }
                path.reverse();
                return Some((origin[state], path));
            }
            let (run, heading, index) = (state % RUNS, state / RUNS % 4, state / RUNS / 4);
            let cell = cell_at(index);
            let mut reach = |next_state: usize, next_cost: u32| {
                if next_cost < best[next_state] {
                    best[next_state] = next_cost;
                    parent[next_state] = state;
                    origin[next_state] = origin[state];
                    heap.push(Reverse((next_cost, rng.random::<u32>(), next_state)));
                }
            };
            if self.lines[index] != 0 {
                let joint = self.joint_cost(cell, Side::ALL[heading]);
                reach(states + state, cost + short(run) + joint);
                continue;
            }
            for side in Side::ALL {
                let Some(next) = cell.neighbor(side) else {
                    continue;
                };
                let (heading_next, next_index) = (side_index(side), next.generator_index());
                let back = Side::ALL[heading].opposite() == side;
                if !free[next_index] || (back && run > 0) {
                    continue;
                }
                let (turn, run) = if heading_next == heading {
                    (0, (run + 1).min(MIN_STRAIGHT))
                } else {
                    (TURN_COST + short(run), 1)
                };
                let next_cost = cost + 1 + turn + beside[next_index];
                reach((next_index * 4 + heading_next) * RUNS + run, next_cost);
            }
        }
        None
    }

    /// [`BESIDE_COST`] for every centre whose corridor would touch another one or leave only a
    /// narrow gap to it.
    fn beside_corridors(&self) -> Vec<u32> {
        let mut beside = vec![0; CELL_COUNT];
        // Centre to the nearest cell across a gap of two.
        const REACH: usize = 4;
        for cell in Cell::all() {
            if self.code(cell) != CORRIDOR_ID || self.near_protected(cell, 0) {
                continue;
            }
            let (x, y) = cell.xy();
            for x in x.saturating_sub(REACH)..(x + REACH + 1).min(MAP_SIZE) {
                for y in y.saturating_sub(REACH)..(y + REACH + 1).min(MAP_SIZE) {
                    beside[cell_index((x, y))] = BESIDE_COST;
                }
            }
        }
        beside
    }

    /// Extra cost of joining a corridor's centreline at `cell` going `heading`: the other
    /// corridor should not turn or end right next to the joint.
    fn joint_cost(&self, cell: Cell, heading: Side) -> u32 {
        let close = |side: Side| {
            let mut here = cell;
            for passed in 0..MIN_STRAIGHT {
                if self.lines[here.generator_index()] & (1 << side_index(side)) == 0 {
                    return passed > 0;
                }
                here = here.neighbor(side).expect("lines stay on the map");
            }
            false
        };
        let (back, on) = along(heading);
        (u32::from(close(back)) + u32::from(close(on))) * SHORT_COST
    }

    /// Adds a path to the centrelines of the network.
    fn mark_line(&mut self, path: &[Cell]) {
        for &cell in path {
            self.lines[cell.generator_index()] |= ON_LINE;
        }
        for pair in path.windows(2) {
            for side in Side::ALL {
                if pair[0].neighbor(side) == Some(pair[1]) {
                    self.lines[pair[0].generator_index()] |= 1 << side_index(side);
                    self.lines[pair[1].generator_index()] |= 1 << side_index(side.opposite());
                }
            }
        }
    }

    /// Decorative toilet doors on blank straight walls of ordinary corridors, away from
    /// openings, crossings and turns (3.3 decision 3). They change neither grid nor passages.
    fn place_toilet_doors<R: Rng>(&mut self, rng: &mut R) -> Result<(), String> {
        let ordinary = |cell: Cell| {
            self.code(cell) == CORRIDOR_ID && !self.protected.iter().any(|area| area.contains(cell))
        };
        let blank = |cell: Cell, side: Side| {
            ordinary(cell)
                && cell
                    .neighbor(side)
                    .is_some_and(|other| self.code(other) == 0)
        };
        let mut candidates = Vec::new();
        for cell in Cell::all() {
            for side in Side::ALL {
                let along = match side {
                    Side::MinX | Side::MaxX => [Side::MinY, Side::MaxY],
                    Side::MinY | Side::MaxY => [Side::MinX, Side::MaxX],
                };
                let straight = along.iter().all(|&direction| {
                    let mut cursor = Some(cell);
                    (0..=TOILET_CLEAR_WALL).all(|_| {
                        let here = cursor.filter(|&c| blank(c, side));
                        cursor = here.and_then(|c| c.neighbor(direction));
                        here.is_some()
                    })
                });
                if straight {
                    candidates.push((cell, side));
                }
            }
        }
        candidates.shuffle(rng);
        let mut chosen: Vec<Cell> = Vec::new();
        for (cell, side) in candidates {
            if chosen.len() == TOILET_DOORS {
                break;
            }
            let near = chosen.iter().any(|other| {
                other.x.abs_diff(cell.x).max(other.y.abs_diff(cell.y)) < TOILET_SPACING as u8
            });
            if near {
                continue;
            }
            chosen.push(cell);
            self.mock_doors.push(MockDoor {
                kind: MockDoorKind::ToiletDoor,
                segment: GridSegment::edge(cell, side),
            });
        }
        if chosen.len() < TOILET_DOORS {
            return Err(format!(
                "only {} of {TOILET_DOORS} toilet doors fit",
                chosen.len()
            ));
        }
        Ok(())
    }

    fn room(&self, room: Room) -> Option<RoomPlacement> {
        self.rooms
            .iter()
            .find(|placed| placed.room == room)
            .copied()
    }

    fn near_protected(&self, cell: Cell, margin: usize) -> bool {
        self.protected
            .iter()
            .any(|&area| expanded(area, margin).contains(cell))
    }

    /// Writes the full 3 × 3 footprint of every centre; rooms are never touched.
    fn carve_path(&mut self, path: &[Cell]) {
        for &centre in path {
            for cell in footprint(centre).expect("routed centres have a full footprint") {
                let code = &mut self.map[cell.generator_index()];
                if *code == 0 {
                    *code = CORRIDOR_ID;
                }
            }
        }
    }

    /// Turns a free rectangle into corridor; fails if it touches a room.
    fn carve_rect(&mut self, area: CellRect) -> Result<(), String> {
        if !area.fits_map() || area.cells().any(|cell| self.code(cell) > CORRIDOR_ID) {
            return Err(format!(
                "corridor {area:?} intersects a room or the map boundary"
            ));
        }
        for cell in area.cells() {
            self.map[cell.generator_index()] = CORRIDOR_ID;
        }
        Ok(())
    }
}

const ORDINARY_CORRIDOR_WIDTH: usize = contract::passage::ORDINARY_CORRIDOR_WIDTH as usize;

/// The 3 × 3 cells around a centreline cell, if all are on the map.
fn footprint(centre: Cell) -> Option<[Cell; 9]> {
    let mut cells = [centre; 9];
    for (i, slot) in cells.iter_mut().enumerate() {
        let (dx, dy) = (i as i32 % 3 - 1, i as i32 / 3 - 1);
        *slot = Cell::new_signed(centre.x as i32 + dx, centre.y as i32 + dy)?;
    }
    Some(cells)
}

/// Centres along the middle line of a corridor stretch whose footprint stays inside it.
fn stretch_centres(stretch: CellRect, side: Side) -> impl Iterator<Item = Cell> {
    let (x, y, w, h) = (stretch.x, stretch.y, stretch.width, stretch.depth);
    let along_x = matches!(side, Side::MinY | Side::MaxY);
    let count = if along_x { w } else { h }.saturating_sub(2);
    (0..count).map(move |i| {
        if along_x {
            Cell {
                x: x + 1 + i,
                y: y + 1,
            }
        } else {
            Cell {
                x: x + 1,
                y: y + 1 + i,
            }
        }
    })
}

/// The two directions across `side`: towards -X/-Y first.
fn along(side: Side) -> (Side, Side) {
    match side {
        Side::MinX | Side::MaxX => (Side::MinY, Side::MaxY),
        Side::MinY | Side::MaxY => (Side::MinX, Side::MaxX),
    }
}

fn side_index(side: Side) -> usize {
    match side {
        Side::MinX => 0,
        Side::MaxX => 1,
        Side::MinY => 2,
        Side::MaxY => 3,
    }
}

fn centre_of(area: CellRect) -> (usize, usize) {
    (
        area.x as usize + area.width as usize / 2,
        area.y as usize + area.depth as usize / 2,
    )
}

fn configured_room_sizes(settings: &MapSettings) -> Result<Vec<RoomSize>, String> {
    let rooms = validate_rooms(&settings.rooms).map_err(|error| format!("rooms.json: {error}"))?;
    Ok(rooms.into_iter().map(room_size).collect())
}

fn room_size(room: ValidRoom) -> RoomSize {
    RoomSize {
        room: room.room,
        id: room.id,
        width: room.width as usize,
        height: room.length as usize,
        turn: Turn::R0,
    }
}

fn rect(x: usize, y: usize, width: usize, depth: usize) -> CellRect {
    CellRect {
        x: x as u8,
        y: y as u8,
        width: width as u8,
        depth: depth as u8,
    }
}

/// `area` grown by `margin` cells on every side, clipped to the map.
fn expanded(area: CellRect, margin: usize) -> CellRect {
    let x = (area.x as usize).saturating_sub(margin);
    let y = (area.y as usize).saturating_sub(margin);
    let max_x = (area.x as usize + area.width as usize + margin).min(MAP_SIZE);
    let max_y = (area.y as usize + area.depth as usize + margin).min(MAP_SIZE);
    rect(x, y, max_x - x, max_y - y)
}

fn size_for(sizes: &[RoomSize], room: Room) -> Result<RoomSize, String> {
    sizes
        .iter()
        .find(|size| size.room == room)
        .copied()
        .ok_or_else(|| format!("missing dimensions for {room:?}"))
}

/// The room with its local frame turned: odd turns run the configured width along map Y.
fn turned(mut size: RoomSize, turn: Turn) -> RoomSize {
    if turn.swaps_axes() {
        std::mem::swap(&mut size.width, &mut size.height);
    }
    size.turn = turn;
    size
}

fn direction(from: (usize, usize), to: (usize, usize)) -> (isize, isize) {
    (
        to.0 as isize - from.0 as isize,
        to.1 as isize - from.1 as isize,
    )
}

fn cell_index((x, y): (usize, usize)) -> usize {
    debug_assert!(x < MAP_SIZE && y < MAP_SIZE, "cell out of map: ({x}, {y})");
    Cell::new(x, y).map_or(x * MAP_SIZE + y, Cell::generator_index)
}

/// FNV-1a over the room table in ID order: changes whenever generator input changes.
fn settings_fingerprint(settings: &MapSettings) -> u64 {
    let mut specs: Vec<_> = settings.rooms.iter().collect();
    specs.sort_by_key(|spec| spec.id);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(&contract::MAP_ALGORITHM_VERSION.to_le_bytes());
    for spec in specs {
        feed(&[spec.id]);
        feed(format!("{:?}", spec.room).as_bytes());
        feed(&spec.dimensions.width.to_bits().to_le_bytes());
        feed(&spec.dimensions.length.to_bits().to_le_bytes());
    }
    hash
}

fn manhattan(a: (usize, usize), b: (usize, usize)) -> usize {
    a.0.abs_diff(b.0) + a.1.abs_diff(b.1)
}

pub struct MapPlugin;

impl Plugin for MapPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MatchMap>()
            .add_systems(Update, advance_match_map);
    }
}

/// A map that passed validation and was handed to replication.
#[derive(Clone)]
pub struct PublishedMap {
    pub generation: u32,
    pub seed: u64,
    pub digest: MapDigest,
    pub settings: u64,
    pub description: contract::MapDescription,
    /// Stage 3.5: every surface and the spawn points, built once from `description`.
    pub world: WorldDescription,
    /// Stage 3.6: one static box per solid element of `world`, spawned as colliders.
    pub physics: Vec<StaticBox>,
}

type Generation = (Result<MapGenerator, String>, u128);

/// Phases of the upcoming match's map (stage 3.4). One map per match: once published it is
/// not replaced, not by a host leaving, a roster change or a reloaded rooms.json.
#[derive(Default)]
pub enum MapPhase {
    #[default]
    WaitingConfig,
    Generating {
        seed: u64,
        settings: Box<MapSettings>,
        task: Task<Generation>,
    },
    Validating {
        seed: u64,
        settings: Box<MapSettings>,
        map: Box<MapGenerator>,
    },
    /// Header, chunks and colliders are spawned; waits for them to be in the world.
    Installing(Box<PublishedMap>),
    Ready(Box<PublishedMap>),
    Failed(String),
}

#[derive(Resource, Default)]
pub struct MatchMap {
    pub phase: MapPhase,
    last_generation: u32,
    settings_warned: u64,
}

impl MatchMap {
    pub fn status(&self) -> MapStatus {
        match self.phase {
            MapPhase::Ready(_) => MapStatus::Ready,
            MapPhase::Failed(_) => MapStatus::Failed,
            _ => MapStatus::Pending,
        }
    }

    /// Generation the lobby may bind a match to: only a fully installed map.
    pub fn ready_generation(&self) -> Option<u32> {
        match &self.phase {
            MapPhase::Ready(map) => Some(map.generation),
            _ => None,
        }
    }

    pub fn published(&self) -> Option<&PublishedMap> {
        match &self.phase {
            MapPhase::Installing(map) | MapPhase::Ready(map) => Some(map),
            _ => None,
        }
    }
}

/// Replicated pieces of one map generation, all despawned together.
#[derive(Component)]
pub struct MapPiece(pub u32);

/// A static collider of one map generation (stage 3.6): `index` into
/// `PublishedMap::physics`. Server only, never replicated.
#[derive(Component, Clone, Copy, Debug)]
pub struct MapCollider {
    pub generation: u32,
    pub index: u32,
}

/// Whether Avian has registered `b`: the collider's AABB covers the box (a collider that
/// lost its scale collapses to a point and fails) and is no more than 5 cm larger.
pub fn collider_registered(b: &StaticBox, aabb: &ColliderAabb) -> bool {
    let (lo, hi) = (b.world_min(), b.world_max());
    let (min, max) = (aabb.min, aabb.max);
    let tolerance = 0.001;
    let slack = 0.05;
    (min - lo).max_element() <= tolerance
        && (hi - max).max_element() <= tolerance
        && (lo - min).max_element() <= slack
        && (max - hi).max_element() <= slack
}

/// Builds the replicated header and chunks of a validated description.
pub fn map_entities(
    generation: u32,
    seed: u64,
    description: &contract::MapDescription,
) -> Result<(MapHeader, Vec<MapChunk>, MapDigest), String> {
    let layout = wire::encode_layout(description);
    // The client rebuilds the map from these bytes, so the server proves it can too.
    let decoded = wire::decode_layout(&layout).map_err(|e| format!("layout encoding: {e}"))?;
    let mut canonical = description.clone();
    wire::canonical_order(&mut canonical);
    let rebuilt = decoded.into_description(seed, description.grid.clone());
    if rebuilt != canonical {
        return Err("layout does not survive encoding".into());
    }
    rebuilt
        .validate()
        .map_err(|e| format!("canonical order fails validation: {e:?}"))?;
    let digest = wire::map_digest(&description.grid, &layout);
    let header = MapHeader {
        generation,
        schema: wire::MAP_SCHEMA_VERSION,
        algorithm: description.algorithm,
        size: contract::MAP_SIZE as u8,
        chunk_size: contract::MAP_CHUNK_SIZE as u8,
        chunk_count: contract::MAP_CHUNK_COUNT as u16,
        seed,
        digest,
        layout,
    };
    let chunks = (0..contract::MAP_CHUNK_COUNT as u16)
        .map(|index| MapChunk {
            generation,
            index,
            cells: contract::chunk_cells(&description.grid, index),
        })
        .collect();
    Ok((header, chunks, digest))
}

/// Stage 3.8: `server --perf-maps N` prepares seeds `0..N` the way a match does (generation,
/// validation, replicated pieces, world, colliders) without a network and prints one `PERF maps`
/// line. Run from the kit folder: reads `assets/server/rooms.json`.
pub fn perf_maps(count: u64) -> Result<(), String> {
    use doppely::perf::Spread;
    let bytes =
        std::fs::read("assets/server/rooms.json").map_err(|e| format!("rooms.json: {e}"))?;
    let settings = MapSettings {
        rooms: super::rooms::parse_rooms_file(&bytes)?.rooms,
        loaded: true,
    };
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let [
        mut generate,
        mut validate,
        mut world_ms,
        mut physics_ms,
        mut total,
    ] = std::array::from_fn::<Vec<f64>, 5, _>(|_| Vec::new());
    let mut attempts = 0;
    for seed in 0..count {
        let start = Instant::now();
        let map =
            MapGenerator::generate(&settings, seed).map_err(|e| format!("seed {seed}: {e}"))?;
        generate.push(ms(start));
        attempts = attempts.max(map.attempts);
        let t = Instant::now();
        let description = map.description(&settings);
        description
            .validate()
            .map_err(|e| format!("seed {seed}: {e:?}"))?;
        validate.push(ms(t));
        let t = Instant::now();
        map_entities(1, seed, &description)?;
        let world = WorldDescription::build(&description).map_err(|e| format!("world: {e}"))?;
        world_ms.push(ms(t));
        let t = Instant::now();
        std::hint::black_box(physics::static_boxes(&world));
        physics_ms.push(ms(t));
        total.push(ms(start));
    }
    let show = |name: &str, v: &mut Vec<f64>| {
        let s = Spread::of(v);
        let mut sorted = v.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted.get(sorted.len() / 2).copied().unwrap_or_default();
        format!(
            "{name}_median_ms={median:.2} {name}_p95_ms={:.2} {name}_max_ms={:.2}",
            s.p95, s.max
        )
    };
    println!(
        "PERF maps count={count} worst_attempts={attempts} {} {} {} {} {}",
        show("generate", &mut generate),
        show("validate", &mut validate),
        show("world", &mut world_ms),
        show("physics", &mut physics_ms),
        show("total", &mut total),
    );
    Ok(())
}

/// Stage 3.8: measurement runs (`--perf --seed N`) compare the same map; never in a normal game.
fn perf_seed() -> Option<u64> {
    if !doppely::perf::enabled() {
        return None;
    }
    let mut args = std::env::args().skip_while(|arg| arg != "--seed").skip(1);
    args.next()?.parse().ok()
}

fn advance_match_map(
    settings: Res<MapSettings>,
    mut state: ResMut<MatchMap>,
    headers: Query<&MapHeader>,
    chunks: Query<&MapChunk>,
    colliders: Query<(&MapCollider, &ColliderAabb)>,
    mut commands: Commands,
) {
    let state = &mut *state;
    match std::mem::take(&mut state.phase) {
        MapPhase::WaitingConfig if settings.loaded => {
            // A rematch gets another map in measurements too.
            let earlier = u64::from(state.last_generation);
            let seed = perf_seed().map_or_else(rand::random, |seed| seed.wrapping_add(earlier));
            let snapshot = settings.clone();
            let task = AsyncComputeTaskPool::get().spawn(async move {
                let started = Instant::now();
                let result = MapGenerator::generate(&snapshot, seed);
                (result, started.elapsed().as_millis())
            });
            info!("Map generation started: seed={seed}");
            state.phase = MapPhase::Generating {
                seed,
                settings: Box::new(settings.clone()),
                task,
            };
        }
        MapPhase::Generating {
            seed,
            settings: snapshot,
            mut task,
        } => match block_on(poll_once(&mut task)) {
            None => {
                state.phase = MapPhase::Generating {
                    seed,
                    settings: snapshot,
                    task,
                }
            }
            Some((Ok(map), elapsed_ms)) => {
                for (i, reason) in map.failures.iter().enumerate() {
                    warn!("Map attempt {} failed (seed={seed}): {reason}", i + 1);
                }
                info!(
                    // The start of this line is awaited by tests/network.py and the launcher.
                    "Map generated: {} rooms, seed={} generation={} algorithm={} settings={:016x} attempt={} elapsed_ms={}",
                    map.rooms.len(),
                    seed,
                    state.last_generation + 1,
                    contract::MAP_ALGORITHM_VERSION,
                    settings_fingerprint(&snapshot),
                    map.attempts,
                    elapsed_ms
                );
                state.phase = MapPhase::Validating {
                    seed,
                    settings: snapshot,
                    map: Box::new(map),
                };
            }
            Some((Err(error), _)) => {
                error!("Failed to generate map, not retrying: {error}");
                state.phase = MapPhase::Failed(error);
            }
        },
        MapPhase::Validating {
            seed,
            settings: snapshot,
            map,
        } => {
            let description = map.description(&snapshot);
            let generation = state.last_generation + 1;
            let started = Instant::now();
            match description
                .validate()
                .map_err(|e| format!("{e:?}"))
                .and_then(|()| map_entities(generation, seed, &description))
                .and_then(|entities| {
                    let world =
                        WorldDescription::build(&description).map_err(|e| format!("world: {e}"))?;
                    Ok((entities, world))
                }) {
                Ok(((header, pieces, digest), world)) => {
                    let [slabs, walls, openings, decor, spawns, stations, furniture] =
                        world.counts();
                    info!(
                        "World built: generation={} slabs={} walls={} openings={} decor={} spawns={} stations={} furniture={} digest={} elapsed_ms={}",
                        generation,
                        slabs,
                        walls,
                        openings,
                        decor,
                        spawns,
                        stations,
                        furniture,
                        wire::hex(&world.digest()),
                        started.elapsed().as_millis()
                    );
                    state.last_generation = generation;
                    commands.spawn((
                        header,
                        MapPiece(generation),
                        Replicate::to_clients(NetworkTarget::All),
                    ));
                    for chunk in pieces {
                        commands.spawn((
                            chunk,
                            MapPiece(generation),
                            Replicate::to_clients(NetworkTarget::All),
                        ));
                    }
                    let physics_started = Instant::now();
                    let boxes = physics::static_boxes(&world);
                    for (index, b) in boxes.iter().enumerate() {
                        commands.spawn((
                            physics::collider_components(b),
                            MapCollider {
                                generation,
                                index: index as u32,
                            },
                        ));
                    }
                    info!(
                        "Physics built: generation={} colliders={} digest={} elapsed_ms={}",
                        generation,
                        boxes.len(),
                        wire::hex(&physics::digest(&boxes)),
                        physics_started.elapsed().as_millis()
                    );
                    state.phase = MapPhase::Installing(Box::new(PublishedMap {
                        generation,
                        seed,
                        digest,
                        settings: settings_fingerprint(&snapshot),
                        description,
                        world,
                        physics: boxes,
                    }));
                }
                Err(error) => {
                    error!("Generated map rejected, not retrying: {error}");
                    state.phase = MapPhase::Failed(error);
                }
            }
        }
        MapPhase::Installing(map) => {
            // Ready only once the spawned entities are really in the world and Avian has
            // registered every collider of this generation (stage 3.6).
            let header = headers.iter().any(|h| h.generation == map.generation);
            let count = chunks
                .iter()
                .filter(|c| c.generation == map.generation)
                .count();
            let registered = colliders
                .iter()
                .filter(|(c, aabb)| {
                    c.generation == map.generation
                        && map
                            .physics
                            .get(c.index as usize)
                            .is_some_and(|b| collider_registered(b, aabb))
                })
                .count();
            if header && count == contract::MAP_CHUNK_COUNT && registered == map.physics.len() {
                info!(
                    "Map ready: generation={} digest={}",
                    map.generation,
                    wire::hex(&map.digest)
                );
                state.phase = MapPhase::Ready(map);
            } else {
                state.phase = MapPhase::Installing(map);
            }
        }
        phase => state.phase = phase,
    }

    if settings.is_changed()
        && let Some(map) = state.published()
    {
        let now = settings_fingerprint(&settings);
        if now != map.settings && now != state.settings_warned {
            warn!(
                "Room settings changed after the map was prepared; generation {} stays until the next match",
                map.generation
            );
            state.settings_warned = now;
        }
    }
}

/// Removes the current map: replicated entities, colliders and phase. The next one is prepared
/// at once.
pub fn dispose_match_map(world: &mut World) {
    let pieces: Vec<Entity> = world
        .query_filtered::<Entity, Or<(With<MapPiece>, With<MapCollider>)>>()
        .iter(world)
        .collect();
    for entity in pieces {
        world.despawn(entity);
    }
    world.resource_mut::<MatchMap>().phase = MapPhase::WaitingConfig;
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::rooms::parse_rooms_file;
    use super::*;
    use doppely::map::passage;

    const SEEDS: u64 = 128;
    /// Seeds kept as regressions from tuning stage 3.3 (and extreme values).
    const REGRESSION_SEEDS: &[u64] = &[u64::MAX, u64::MAX - 1, 1 << 40, 0xD0_99E1_1E5];

    /// Generator input straight from the shipped assets/server/rooms.json.
    pub(super) fn test_settings() -> MapSettings {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/server/rooms.json"
        ))
        .unwrap();
        MapSettings {
            rooms: parse_rooms_file(&bytes).unwrap().rooms,
            loaded: true,
        }
    }

    pub(super) fn generate(settings: &MapSettings, seed: u64) -> MapGenerator {
        MapGenerator::generate(settings, seed)
            .unwrap_or_else(|error| panic!("seed {seed} failed: {error}"))
    }

    /// An edge named by the cell on its −X/−Y side.
    fn edge_key(cell: Cell, side: Side) -> (Cell, Side) {
        match side {
            Side::MinX => (cell.neighbor(side).unwrap(), Side::MaxX),
            Side::MinY => (cell.neighbor(side).unwrap(), Side::MaxY),
            _ => (cell, side),
        }
    }

    fn edges(segments: impl IntoIterator<Item = GridSegment>) -> HashSet<(Cell, Side)> {
        segments
            .into_iter()
            .flat_map(|segment| segment.edges().map(Option::unwrap))
            .collect()
    }

    /// Design rules of stage 3.3 on one generated map.
    pub(super) fn check_design(generated: &MapGenerator, map: &contract::MapDescription) {
        let seed = generated.seed;
        let regular = |room: Room| -> Vec<DoorPlacement> {
            generated
                .doors
                .iter()
                .filter(|door| door.room == room && door.kind == DoorKind::Regular)
                .copied()
                .collect()
        };
        let layout = |room: Room| generated.room(room).unwrap().layout();

        // Ordinary room doors are two cells; the laboratory opens north and south.
        for door in &generated.doors {
            let core = door.width >= CORE_DOOR_WIDTH || door.kind == DoorKind::MainExit;
            assert!(
                core || door.width == ROOM_DOOR_WIDTH,
                "seed {seed}: {door:?}"
            );
        }
        let lab_sides: HashSet<_> = regular(Room::MainLaboratory)
            .iter()
            .map(|door| door.side().unwrap())
            .collect();
        assert_eq!(lab_sides, Side::ALL.into_iter().collect(), "seed {seed}");

        // Security and communications open onto one straight stretch of corridor.
        let (security, communications) = (
            regular(Room::SecurityRoom),
            regular(Room::CommunicationsRoom),
        );
        assert_eq!(
            (security.len(), communications.len()),
            (1, 1),
            "seed {seed}"
        );
        let (a, b) = (security[0], communications[0]);
        let side = a.side().unwrap();
        assert_eq!(b.side(), Some(side), "seed {seed}");
        let along_x = matches!(side, Side::MinY | Side::MaxY);
        let (line_a, line_b) = if along_x {
            (a.outside_y, b.outside_y)
        } else {
            (a.outside_x, b.outside_x)
        };
        assert_eq!(line_a, line_b, "seed {seed}: doors on different walls");
        let ends = |door: DoorPlacement| if along_x { door.x } else { door.y };
        let (from, to) = (ends(a).min(ends(b)), ends(a).max(ends(b)) + ROOM_DOOR_WIDTH);
        let (dx, dy) = side.step();
        for along in from..to {
            for depth in 0..ORDINARY_CORRIDOR_WIDTH as isize {
                let (x, y) = if along_x {
                    (along as isize, line_a as isize + dy as isize * depth)
                } else {
                    (line_a as isize + dx as isize * depth, along as isize)
                };
                assert_eq!(
                    generated.cell(x as usize, y as usize),
                    Some(CORRIDOR_ID),
                    "seed {seed}: stretch broken at ({x}, {y})"
                );
            }
        }

        // Containment: glass over the whole width before the last 2 m, doors in front of it.
        let containment = layout(Room::Containment);
        let (width, length) = containment.local_size();
        let glass: Vec<_> = map
            .barriers
            .iter()
            .filter(|barrier| barrier.kind == BarrierKind::ArmoredGlass)
            .collect();
        assert_eq!(glass.len(), 1, "seed {seed}");
        assert_eq!(glass[0].room, containment.id);
        let expected: HashSet<_> = (0..width)
            .map(|x| {
                let (cell, side) = containment.local_edge(x, length - 3, Side::MaxY).unwrap();
                edge_key(cell, side)
            })
            .collect();
        assert_eq!(edges([glass[0].segment]), expected, "seed {seed}");
        let cell_rect = containment
            .local_rect(LocalRect {
                x: 0,
                y: length - GLASS_DEPTH as u8,
                width,
                length: GLASS_DEPTH as u8,
            })
            .unwrap();
        let doors = regular(Room::Containment);
        assert!(!doors.is_empty(), "seed {seed}");
        for door in doors {
            for (inside, _) in door.cells() {
                let inside = Cell::new(inside.0, inside.1).unwrap();
                assert!(
                    !cell_rect.contains(inside),
                    "seed {seed}: door into the cell"
                );
            }
        }

        // Barracks: 4 m assembly aisle, decorative private-room doors on solid long walls.
        let barracks = layout(Room::Barracks);
        let (width, length) = barracks.local_size();
        assert_eq!((width, length), (15, 6));
        let hall = barracks
            .local_rect(LocalRect {
                x: 0,
                y: 1,
                width: 15,
                length: 4,
            })
            .unwrap();
        let assembly: Vec<_> = map
            .zones
            .iter()
            .filter(|zone| zone.kind == ZoneKind::Assembly)
            .map(|zone| zone.rect)
            .collect();
        assert_eq!(assembly, vec![layout(Room::MainLaboratory).rect, hall]);
        let partitions = edges(
            map.barriers
                .iter()
                .filter(|barrier| barrier.kind == BarrierKind::Partition)
                .map(|barrier| barrier.segment),
        );
        assert!(
            partitions.is_empty(),
            "seed {seed}: obsolete closed section walls"
        );
        let sections: Vec<_> = map
            .mock_doors
            .iter()
            .filter(|door| door.kind == MockDoorKind::SectionDoor)
            .collect();
        assert!(
            sections.is_empty(),
            "seed {seed}: obsolete decorative doors"
        );
        let private: Vec<_> = map
            .doors
            .iter()
            .filter(|d| d.room == barracks.id && d.kind == DoorKind::Decorative)
            .collect();
        assert_eq!(private.len(), 10, "seed {seed}: ten implied private rooms");
        let graph = passage::PassageGraph::new(&map);
        let long_sides = [
            barracks.turn.apply_side(Side::MinY),
            barracks.turn.apply_side(Side::MaxY),
        ];
        for side in long_sides {
            assert_eq!(private.iter().filter(|d| d.side == side).count(), 5);
        }
        for d in private {
            assert!(
                d.inside_cells(barracks.rect)
                    .unwrap()
                    .iter()
                    .all(|&c| !graph.open(c, d.side))
            );
        }
        let entrances = regular(Room::Barracks);
        assert!((1..=2).contains(&entrances.len()), "seed {seed}");
        let ends = [
            barracks.turn.apply_side(Side::MinX),
            barracks.turn.apply_side(Side::MaxX),
        ];
        for door in entrances {
            assert!(ends.contains(&door.side().unwrap()), "seed {seed}");
            for (inside, _) in door.cells() {
                assert!(hall.contains(Cell::new(inside.0, inside.1).unwrap()));
            }
        }

        // Toilet doors: the agreed number, on blank walls of ordinary corridors.
        let toilets = map
            .mock_doors
            .iter()
            .filter(|door| door.kind == MockDoorKind::ToiletDoor)
            .count();
        assert_eq!(toilets, TOILET_DOORS, "seed {seed}");
    }

    #[test]
    fn layouts_for_many_seeds() {
        let settings = test_settings();
        let valid = validate_rooms(&settings.rooms).unwrap();
        let seeds: Vec<u64> = (0..512).chain(REGRESSION_SEEDS.iter().copied()).collect();
        let started = Instant::now();
        let mut attempts = Vec::new();
        let mut checks = std::time::Duration::ZERO;
        let mut capsule = std::time::Duration::ZERO;
        // Stage 6B: steps, stubs, lumps, slits and cut corners of the corridors.
        let mut looks = [0usize; 5];
        for &seed in &seeds {
            let generated = generate(&settings, seed);
            attempts.push(generated.attempts);
            let map = generated.description(&settings);
            let timer = Instant::now();
            if let Err(error) = map.validate() {
                panic!("seed {seed}: {error:?}");
            }
            checks += timer.elapsed();
            let timer = Instant::now();
            passage::check_capsule(&map).unwrap();
            capsule += timer.elapsed();
            assert_eq!(map.algorithm, 4);
            assert_eq!(map.rooms.len(), 12);
            for room in &map.rooms {
                let config = valid.iter().find(|v| v.id == room.id).unwrap();
                assert_eq!(
                    room.local_size(),
                    (config.width, config.length),
                    "seed {seed}"
                );
            }
            check_design(&generated, &map);
            let flaws = tidy::flaws(&generated);
            let cut = doppely::map::chamfer::chamfers(&map).len();
            let found = [flaws.steps, flaws.stubs, flaws.lumps, flaws.slits, cut];
            looks.iter_mut().zip(found).for_each(|(sum, n)| *sum += n);
        }
        let n = seeds.len();
        let mean = attempts.iter().sum::<usize>() as f64 / n as f64;
        let worst = attempts.iter().max().copied().unwrap_or(0);
        eprintln!(
            "GENERATION ok={n}/{n} mean_attempts={mean:.3} worst={worst} elapsed_ms={} \
             validate_ms_per_map={:.2} capsule_ms_per_map={:.2}",
            started.elapsed().as_millis(),
            checks.as_secs_f64() * 1000.0 / n as f64,
            capsule.as_secs_f64() * 1000.0 / n as f64,
        );
        let per_map = looks.map(|sum| sum as f64 / n as f64);
        eprintln!("CORRIDORS per map: steps, stubs, lumps, slits, cut corners {per_map:.2?}");
        // Before stage 6B: 6.06, 5.23, 8.91, 2.69 and no cut corners.
        assert!(per_map[0] < 0.2 && per_map[1] < 0.5 && per_map[2] < 1.0 && per_map[3] < 0.7);
        assert!(per_map[4] > 1.0);
        // Stop point of the plan: the worst seed must stay well below the attempt limit.
        assert!(worst <= MAX_MAP_ATTEMPTS / 2, "close to the attempt limit");
    }

    #[test]
    fn fixed_core_matches_the_approved_plan() {
        let settings = test_settings();
        let r = |x, y, width, depth| CellRect { x, y, width, depth };
        for seed in 0..SEEDS {
            let generated = generate(&settings, seed);
            let placed = |room| generated.room(room).unwrap();
            let lab = placed(Room::MainLaboratory);
            let exit = placed(Room::MainExit);
            let storage = placed(Room::MainLaboratoryStorage);
            assert_eq!((lab.rect(), lab.turn), (r(24, 24, 15, 15), Turn::R0));
            assert_eq!((exit.rect(), exit.turn), (r(4, 28, 5, 6), Turn::R90));
            assert_eq!((storage.rect(), storage.turn), (r(40, 28, 5, 8), Turn::R90));
            let zone = |kind, rect| ZoneLayout { kind, rect };
            assert_eq!(
                generated.zones[..4],
                [
                    zone(ZoneKind::MainCorridor, r(9, 28, 15, 6)),
                    zone(ZoneKind::ExitReserve, r(0, 25, 4, 12)),
                    zone(ZoneKind::Vestibule, r(39, 30, 1, 3)),
                    zone(ZoneKind::Assembly, r(24, 24, 15, 15)),
                ]
            );
            let core_doors: Vec<_> = generated
                .doors
                .iter()
                .filter(|door| door.width >= CORE_DOOR_WIDTH || door.kind == DoorKind::MainExit)
                .map(|door| {
                    (
                        door.room,
                        door.side().unwrap(),
                        door.x,
                        door.y,
                        door.width,
                        door.kind,
                    )
                })
                .collect();
            let regular = DoorKind::Regular;
            assert_eq!(
                core_doors,
                vec![
                    (Room::MainExit, Side::MaxX, 8, 29, 4, regular),
                    (Room::MainLaboratory, Side::MinX, 24, 29, 4, regular),
                    (Room::MainLaboratory, Side::MaxX, 38, 30, 3, regular),
                    (Room::MainLaboratoryStorage, Side::MinX, 40, 30, 3, regular),
                    (Room::MainExit, Side::MinX, 4, 30, 2, DoorKind::MainExit),
                ],
                "seed {seed}"
            );
            // The exit and the main corridor are in line on both sides.
            assert_eq!(
                (exit.rect().y, exit.rect().depth),
                (generated.zones[0].rect.y, generated.zones[0].rect.depth)
            );
            // Nothing touches the main corridor's long walls, the vestibule or the reserve.
            for x in 9..24 {
                assert_eq!(generated.cell(x, 27), Some(0), "seed {seed}: x={x}");
                assert_eq!(generated.cell(x, 34), Some(0), "seed {seed}: x={x}");
            }
            for y in 30..33 {
                assert_eq!(generated.cell(39, y), Some(CORRIDOR_ID));
            }
            assert_eq!(generated.cell(39, 29), Some(0));
            assert_eq!(generated.cell(39, 33), Some(0));
            for x in 0..4 {
                for y in 25..37 {
                    assert_eq!(generated.cell(x, y), Some(0), "seed {seed}: reserve used");
                }
            }
            // No generated door opens onto the main corridor.
            let corridor = r(9, 28, 15, 6);
            for door in generated
                .doors
                .iter()
                .filter(|door| door.width == ROOM_DOOR_WIDTH)
            {
                for (_, outside) in door.cells() {
                    let outside = Cell::new(outside.0, outside.1).unwrap();
                    assert!(!corridor.contains(outside), "seed {seed}: {door:?}");
                }
            }
        }
    }

    /// Chunks exactly as the pre-3.1 server built them (cy*4+cx, ly*16+lx, x*64+y).
    fn legacy_chunks(map: &[u8]) -> Vec<Vec<u8>> {
        let mut chunks = Vec::new();
        for chunk_y in 0..4 {
            for chunk_x in 0..4 {
                let mut cells = Vec::new();
                for local_y in 0..16 {
                    for local_x in 0..16 {
                        let (x, y) = (chunk_x * 16 + local_x, chunk_y * 16 + local_y);
                        cells.push(map[x * 64 + y]);
                    }
                }
                chunks.push(cells);
            }
        }
        chunks
    }

    #[test]
    fn shared_chunks_match_legacy_layout_and_rebuild_grid() {
        let settings = test_settings();
        for seed in 0..SEEDS / 4 {
            let generated = generate(&settings, seed);
            let legacy = legacy_chunks(&generated.map);
            let shared: Vec<Vec<u8>> = (0..16u16)
                .map(|i| contract::chunk_cells(&generated.map, i))
                .collect();
            assert_eq!(shared, legacy, "seed {seed}");
            let rebuilt = contract::grid_from_chunks(
                shared
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (i as u16, c.as_slice())),
            );
            assert_eq!(
                rebuilt.as_deref(),
                Some(generated.map.as_slice()),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn same_seed_same_map_and_fingerprint_tracks_settings() {
        let settings = test_settings();
        for seed in [0, 7, u64::MAX] {
            let a = generate(&settings, seed);
            let b = generate(&settings, seed);
            assert_eq!(a.description(&settings), b.description(&settings));
            assert_eq!((a.attempts, &a.failures), (b.attempts, &b.failures));
        }
        let mut other = test_settings();
        other.rooms[0].dimensions.width += 1.0;
        assert_ne!(
            settings_fingerprint(&settings),
            settings_fingerprint(&other)
        );
    }

    #[test]
    fn invalid_config_stops_generation() {
        let mut settings = test_settings();
        settings.rooms[0].dimensions.width = 7.5;
        let error = MapGenerator::generate(&settings, 1).err().unwrap();
        assert!(error.starts_with("rooms.json:"), "{error}");
    }

    /// Stage 3.4: what the server replicates is exactly what a client assembles, for every
    /// seed of the quick set plus 0, `u64::MAX` and the seed of the manual 1–2 acceptance.
    #[test]
    fn published_pieces_assemble_on_a_client() {
        use doppely::map::assembly::MapAssembler;
        let settings = test_settings();
        let seeds = (0..SEEDS).chain([u64::MAX, 716578730570696810]);
        let (mut largest_header, mut largest_layout) = (0, 0);
        let mut digests = HashSet::new();
        for seed in seeds {
            let map = generate(&settings, seed).description(&settings);
            let (header, chunks, digest) = map_entities(9, seed, &map).unwrap();
            assert_eq!(header.digest, digest);
            largest_header = largest_header.max(header.max_encoded_len());
            largest_layout = largest_layout.max(header.layout.len());
            digests.insert(digest);
            // Reverse order with the header last: the hardest case for buffering.
            let mut client = MapAssembler::default();
            for chunk in chunks.iter().rev() {
                client.chunk(chunk, std::time::Duration::ZERO);
            }
            client.header(&header, std::time::Duration::ZERO);
            let ready = client
                .ready()
                .unwrap_or_else(|| panic!("seed {seed}: {:?}", client.state()));
            let mut expected = map.clone();
            wire::canonical_order(&mut expected);
            assert_eq!(ready.description, expected, "seed {seed}");
            assert_eq!(ready.generation, 9);
            // Stage 3.5: the client's own world equals the one the server built.
            let server_world = WorldDescription::build(&map).unwrap();
            assert_eq!(ready.world.digest(), server_world.digest(), "seed {seed}");
            // A different seed is content (rooms move), so the digest differs.
        }
        assert_eq!(
            digests.len(),
            SEEDS as usize + 2,
            "digests must differ between maps"
        );
        // One header has to fit in one datagram (MTU about 1200 bytes) with room to spare.
        eprintln!("MESSAGES header_max={largest_header} layout_max={largest_layout} chunk_max=266");
        assert!(largest_header <= 1000, "header {largest_header} bytes");
    }

    /// Stage 3.5 over generated maps: floors, one wall per closed edge, door frames, decor,
    /// closed corners, the capsule reaching exactly what the passage graph allows (with and
    /// without decor), and the planned spawn points used unchanged.
    #[test]
    fn worlds_for_many_seeds() {
        /// Workplaces of a whole base.
        const STATIONS: usize = 38;
        use doppely::map::world::audit;
        let settings = test_settings();
        let (mut build_us, mut worst_us, mut pieces_max, mut count) = (0u128, 0u128, 0, 0u128);
        let mut graph_us = 0u128;
        let (mut digests, mut furniture) = (HashSet::new(), Vec::new());
        for seed in (0..SEEDS).chain([u64::MAX, 716578730570696810]) {
            let map = generate(&settings, seed).description(&settings);
            let started = std::time::Instant::now();
            let world =
                WorldDescription::build(&map).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            let us = started.elapsed().as_micros();
            let graph_started = std::time::Instant::now();
            let _ = passage::PassageGraph::new(&map);
            graph_us += graph_started.elapsed().as_micros();
            build_us += us;
            worst_us = worst_us.max(us);
            count += 1;
            pieces_max = pieces_max.max(world.pieces.len());
            digests.insert(world.digest());
            audit::check_world(&map, &world);
            audit::check_against_passages(&map, &world);
            audit::check_stations(&map, &world);
            assert_eq!(world.stations.len(), STATIONS, "seed {seed}");
            // The rooms are not empty: at least half of what is planned finds a place.
            furniture.push(world.furniture.len());
            assert!(
                audit::planned_spawns(&map, &world),
                "seed {seed}: spawn fallback used"
            );
            assert_eq!(WorldDescription::build(&map).unwrap(), world, "seed {seed}");
        }
        assert_eq!(digests.len() as u128, count);
        furniture.sort();
        eprintln!(
            "FURNITURE least={} middle={}",
            furniture[0],
            furniture[furniture.len() / 2]
        );
        assert!(furniture[0] >= 30);
        eprintln!(
            "WORLD maps={count} build_ms_mean={:.2} build_ms_worst={:.2} passage_graph_ms_mean={:.2} pieces_max={pieces_max}",
            build_us as f64 / count as f64 / 1000.0,
            worst_us as f64 / 1000.0,
            graph_us as f64 / count as f64 / 1000.0
        );
    }

    /// Stage 10: wherever somebody stands, whatever way they look, the body finds room to lie.
    #[test]
    fn there_is_room_for_a_fall_on_many_maps() {
        use doppely::fall::Fall;
        use doppely::map::stations::Grid;
        use rand::{Rng, SeedableRng};
        let settings = test_settings();
        let mut rng = rand::rngs::StdRng::seed_from_u64(10);
        let (mut all, mut turned, mut aside, mut worst) = (0u32, 0u32, 0u32, 0u128);
        let mut stuck = Vec::new();
        for seed in 0..12u64 {
            let map = generate(&settings, seed).description(&settings);
            let world = WorldDescription::build(&map).unwrap();
            let grid = Grid::of(&map, &world);
            let cells: Vec<Cell> = Cell::all().filter(|&cell| grid.free(cell)).collect();
            for _ in 0..60 {
                let cell = cells[rng.random_range(0..cells.len())];
                // Up to where a body of 0.35 m touches a wall on the edge of the cell.
                let mut off = || rng.random_range(-100..=100i64);
                let mm = |at: u8| i64::from(at) * 1000 + 500;
                let at =
                    doppely::map::world::world_point(mm(cell.x) + off(), 900, mm(cell.y) + off());
                let yaw = rng.random_range(-3.1..3.1f32);
                let started = std::time::Instant::now();
                let fall = Fall::choose(&world, at, yaw);
                worst = worst.max(started.elapsed().as_micros());
                let (turn, gone) = fall.at(doppely::fall::FALL);
                all += 1;
                turned += u32::from(turn.abs() > 0.1);
                aside += u32::from(gone.length() > 0.1);
                if !fall.fits(&world, at, yaw) {
                    stuck.push((seed, cell, yaw));
                }
            }
        }
        eprintln!(
            "FALL places={all} turned={turned} aside={aside} stuck={} worst_us={worst}",
            stuck.len()
        );
        assert!(stuck.is_empty(), "{stuck:?}");
    }

    /// Dumps the worlds of a few seeds as `WORLDJSON` lines for the stage report's pictures:
    /// `cargo test --bin server --features server world_dump -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn world_dump() {
        let settings = test_settings();
        for seed in [0u64, 1, 2, 3] {
            let map = generate(&settings, seed).description(&settings);
            let world = WorldDescription::build(&map).unwrap();
            let rect = |r: doppely::map::world::Rect| [r.x0, r.y0, r.x1, r.y1];
            let floor: Vec<_> = Cell::all()
                .filter(|&c| passage::PassageGraph::new(&map).is_floor(c))
                .map(|c| [c.x, c.y])
                .collect();
            let json = serde_json::json!({
                "seed": seed,
                "digest": wire::hex(&world.digest()),
                "counts": world.counts(),
                "floor": floor,
                "pieces": world.pieces.iter()
                    .map(|p| (format!("{:?}", p.kind), rect(p.footprint())))
                    .collect::<Vec<_>>(),
                "decor": world.decor.iter().map(|d| rect(d.footprint())).collect::<Vec<_>>(),
                "spawns": world.spawns.iter().map(|s| [s.x, s.y, s.facing as u32]).collect::<Vec<_>>(),
                "zones": map.zones.iter().map(|z| (format!("{:?}", z.kind),
                    [z.rect.x, z.rect.y, z.rect.width, z.rect.depth])).collect::<Vec<_>>(),
            });
            println!("WORLDJSON {json}");
        }
    }

    /// Damage the world step refuses; `advance_match_map` turns any such error into `Failed`.
    #[test]
    fn world_failure_fails_the_generation() {
        let settings = test_settings();
        let mut map = generate(&settings, 1).description(&settings);
        let door = map
            .doors
            .iter()
            .position(|d| d.kind == DoorKind::Regular)
            .unwrap();
        map.doors[door].room = 0;
        assert!(WorldDescription::build(&map).is_err());
    }

    /// The server's map and physics systems without networking: fixed 16 ms frames, the
    /// project's Avian set, no `TransformPlugin` (as in the server).
    pub(super) fn lifecycle_app(settings: MapSettings) -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
        ))
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(16),
        ))
        .insert_resource(settings)
        .add_plugins(doppely::physics_plugins())
        .add_plugins(MapPlugin);
        app.finish();
        app.cleanup();
        app
    }

    fn pieces(app: &mut App) -> (Vec<u32>, usize) {
        let world = app.world_mut();
        let headers = world
            .query::<&MapHeader>()
            .iter(world)
            .map(|h| h.generation)
            .collect();
        let chunks = world.query::<&MapChunk>().iter(world).count();
        (headers, chunks)
    }

    /// Runs frames until the map is ready, checking that `Ready` never comes before the
    /// replicated entities are in the world.
    pub(super) fn run_until_ready(app: &mut App) -> u32 {
        for _ in 0..2000 {
            app.update();
            if let Some(generation) = app.world().resource::<MatchMap>().ready_generation() {
                let (headers, chunks) = pieces(app);
                assert_eq!(headers, vec![generation]);
                assert_eq!(chunks, contract::MAP_CHUNK_COUNT);
                return generation;
            }
            assert!(
                !matches!(
                    app.world().resource::<MatchMap>().phase,
                    MapPhase::Failed(_)
                ),
                "generation failed"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("map not ready in time");
    }

    #[test]
    fn match_map_lifecycle() {
        let mut waiting = test_settings();
        waiting.loaded = false;
        let mut app = lifecycle_app(waiting);
        for _ in 0..5 {
            app.update();
        }
        assert!(matches!(
            app.world().resource::<MatchMap>().phase,
            MapPhase::WaitingConfig
        ));
        assert_eq!(
            app.world().resource::<MatchMap>().status(),
            MapStatus::Pending
        );

        app.world_mut().resource_mut::<MapSettings>().loaded = true;
        let first = run_until_ready(&mut app);
        assert_eq!(first, 1);
        let digest = app
            .world()
            .resource::<MatchMap>()
            .published()
            .unwrap()
            .digest;

        // A reloaded rooms.json does not replace the prepared map.
        app.world_mut().resource_mut::<MapSettings>().rooms[0]
            .dimensions
            .width += 1.0;
        for _ in 0..20 {
            app.update();
        }
        let state = app.world().resource::<MatchMap>();
        assert_eq!(state.ready_generation(), Some(1));
        assert_eq!(state.published().unwrap().digest, digest);
        assert_eq!(pieces(&mut app), (vec![1], contract::MAP_CHUNK_COUNT));

        // Disposal removes everything; the next map is a new generation in the same app.
        app.world_mut().resource_mut::<MapSettings>().rooms = test_settings().rooms;
        dispose_match_map(app.world_mut());
        assert_eq!(pieces(&mut app), (vec![], 0));
        assert_eq!(run_until_ready(&mut app), 2);

        // Stage 3.8: ten more maps leave no extra entities or colliders behind.
        let mut sizes = Vec::new();
        for expected in 3..=12 {
            dispose_match_map(app.world_mut());
            assert_eq!(run_until_ready(&mut app), expected);
            let world = app.world_mut();
            let entities = world.query::<()>().iter(world).count();
            let colliders = world.query::<&MapCollider>().iter(world).count();
            let published = world.resource::<MatchMap>().published().unwrap();
            assert_eq!(colliders, published.physics.len());
            assert!(
                world
                    .query::<&MapCollider>()
                    .iter(world)
                    .all(|c| c.generation == expected)
            );
            sizes.push(entities - colliders);
        }
        assert!(sizes.windows(2).all(|w| w[0] == w[1]), "{sizes:?}");
    }

    #[test]
    fn failed_generation_is_not_retried() {
        let mut settings = test_settings();
        settings.rooms[0].dimensions.width = 7.5;
        let mut app = lifecycle_app(settings);
        let mut failed_at = None;
        for frame in 0..500 {
            app.update();
            if let MapPhase::Failed(reason) = &app.world().resource::<MatchMap>().phase {
                assert!(reason.starts_with("rooms.json:"), "{reason}");
                failed_at.get_or_insert(frame);
                if frame > failed_at.unwrap() + 50 {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(failed_at.is_some(), "generation did not fail");
        let state = app.world().resource::<MatchMap>();
        assert!(matches!(state.phase, MapPhase::Failed(_)));
        assert_eq!(state.status(), MapStatus::Failed);
        assert_eq!(state.last_generation, 0);
        assert_eq!(pieces(&mut app), (vec![], 0));
    }

    /// One layout as text: row = y from 0, column = x from 0; `.` void, `#` corridor,
    /// `+` door, rooms by ID in hex; then barriers and mock doors as grid segments.
    fn print_layout(generated: &MapGenerator, settings: &MapSettings) {
        eprintln!(
            "LAYOUT seed={} attempts={}",
            generated.seed, generated.attempts
        );
        for y in 0..MAP_SIZE {
            let row: String = (0..MAP_SIZE)
                .map(|x| match generated.cell(x, y).unwrap() {
                    0 => '.',
                    CORRIDOR_ID => '#',
                    DOOR_ID => '+',
                    id => char::from_digit(id as u32, 16).unwrap(),
                })
                .collect();
            eprintln!("{row}");
        }
        let map = generated.description(settings);
        for barrier in &map.barriers {
            let s = barrier.segment;
            eprintln!(
                "SEGMENT {:?} {:?} {} {} {}",
                barrier.kind, s.axis, s.line, s.from, s.to
            );
        }
        for door in &map.mock_doors {
            let s = door.segment;
            eprintln!(
                "SEGMENT {:?} {:?} {} {} {}",
                door.kind, s.axis, s.line, s.from, s.to
            );
        }
        for c in doppely::map::chamfer::chamfers(&map) {
            let leg = doppely::map::chamfer::CHAMFER_MM;
            let along = |corner: u32, i: usize| corner as i64 + c.inward[i] as i64 * leg;
            let (x, y) = (c.x, c.y);
            eprintln!("CUT {} {y} {x} {} {x} {y}", along(x, 0), along(y, 1));
        }
        for zone in &map.zones {
            let r = zone.rect;
            eprintln!(
                "ZONE {:?} {} {} {} {}",
                zone.kind, r.x, r.y, r.width, r.depth
            );
        }
    }

    /// Prints layouts for the report: `cargo test ... print_layouts -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_layouts() {
        let settings = test_settings();
        for seed in 0..8 {
            print_layout(&generate(&settings, seed), &settings);
        }
    }

    /// Replays one seed with every failed attempt:
    /// `DOPPELY_MAP_SEED=123 cargo test ... replay_seed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn replay_seed() {
        let seed: u64 = std::env::var("DOPPELY_MAP_SEED")
            .ok()
            .and_then(|value| value.parse().ok())
            .expect("set DOPPELY_MAP_SEED to a u64");
        let settings = test_settings();
        match MapGenerator::generate(&settings, seed) {
            Ok(generated) => {
                for (i, reason) in generated.failures.iter().enumerate() {
                    eprintln!("attempt {} failed: {reason}", i + 1);
                }
                print_layout(&generated, &settings);
            }
            Err(error) => eprintln!("{error}"),
        }
    }
}

mod tidy;

#[cfg(test)]
mod character_tests;

#[cfg(test)]
mod physics_tests;

#[cfg(test)]
mod scene_tests;
