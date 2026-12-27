//! Canonical byte form of a finished map (stage 3.4).
//!
//! One format serves both the network and the content digest, so a client that decodes the
//! bytes and rebuilds the grid gets exactly what the server hashed:
//!
//! - fixed field order, fixed-width integers, little-endian;
//! - every list sorted by a documented key, so the same map always gives the same bytes;
//! - lengths checked against hard limits **before** anything is allocated.
//!
//! The digest is SHA-256 over `schema header ‖ 4096 cells in chunk order ‖ layout bytes`.
//! The generation number and the seed are not content and stay out of it.

use sha2::{Digest, Sha256};

use super::*;

/// Version of the byte layout below. Bump on any change of order, width or meaning.
pub const MAP_SCHEMA_VERSION: u16 = 1;

/// Upper bound for [`encode_layout`] output; a decoder refuses anything longer.
pub const MAX_LAYOUT_BYTES: usize = 4096;
pub const MAX_ROOMS: usize = (code::ROOM_LAST - code::ROOM_FIRST + 1) as usize;
pub const MAX_DOORS: usize = 64;
pub const MAX_ZONES: usize = 16;
pub const MAX_BARRIERS: usize = 128;
pub const MAX_MOCK_DOORS: usize = 64;

pub type MapDigest = [u8; 32];

/// Everything of a [`MapDescription`] except the grid and the seed, in canonical order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MapLayout {
    pub algorithm: u16,
    pub settings_fingerprint: u64,
    pub rooms: Vec<RoomLayout>,
    pub doors: Vec<DoorLayout>,
    pub zones: Vec<ZoneLayout>,
    pub barriers: Vec<Barrier>,
    pub mock_doors: Vec<MockDoor>,
}

impl MapLayout {
    /// Joins received layout, grid and diagnostic seed back into a description.
    pub fn into_description(self, seed: u64, grid: Vec<u8>) -> MapDescription {
        MapDescription {
            algorithm: self.algorithm,
            seed,
            settings_fingerprint: self.settings_fingerprint,
            grid,
            rooms: self.rooms,
            doors: self.doors,
            zones: self.zones,
            barriers: self.barriers,
            mock_doors: self.mock_doors,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WireError {
    TooLarge(usize),
    Truncated,
    TrailingBytes(usize),
    Schema(u16),
    TooMany { what: &'static str, count: usize },
    BadValue { what: &'static str, value: u8 },
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WireError::TooLarge(n) => write!(f, "layout of {n} bytes exceeds {MAX_LAYOUT_BYTES}"),
            WireError::Truncated => write!(f, "layout is truncated"),
            WireError::TrailingBytes(n) => write!(f, "{n} unexpected bytes after layout"),
            WireError::Schema(v) => write!(f, "unsupported map schema {v}"),
            WireError::TooMany { what, count } => write!(f, "too many {what}: {count}"),
            WireError::BadValue { what, value } => write!(f, "bad {what} value {value}"),
        }
    }
}

// Discriminants on the wire. Explicit tables instead of `as u8` keep the format stable when
// someone reorders an enum in the source.
fn side_code(side: Side) -> u8 {
    match side {
        Side::MinX => 0,
        Side::MaxX => 1,
        Side::MinY => 2,
        Side::MaxY => 3,
    }
}
fn turn_code(turn: Turn) -> u8 {
    match turn {
        Turn::R0 => 0,
        Turn::R90 => 1,
        Turn::R180 => 2,
        Turn::R270 => 3,
    }
}
fn door_kind_code(kind: DoorKind) -> u8 {
    match kind {
        DoorKind::Regular => 0,
        DoorKind::MainExit => 1,
        DoorKind::Decorative => 2,
    }
}
fn zone_kind_code(kind: ZoneKind) -> u8 {
    match kind {
        ZoneKind::MainCorridor => 0,
        ZoneKind::ExitReserve => 1,
        ZoneKind::Assembly => 2,
        ZoneKind::Vestibule => 3,
    }
}
fn axis_code(axis: Axis) -> u8 {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
    }
}
fn barrier_kind_code(kind: BarrierKind) -> u8 {
    match kind {
        BarrierKind::ArmoredGlass => 0,
        BarrierKind::Partition => 1,
    }
}
fn mock_door_kind_code(kind: MockDoorKind) -> u8 {
    match kind {
        MockDoorKind::SectionDoor => 0,
        MockDoorKind::ToiletDoor => 1,
    }
}

fn segment_key(s: GridSegment) -> (u8, u8, u8, u8) {
    (axis_code(s.axis), s.line, s.from, s.to)
}

/// Sorts every list of a description into the canonical order used on the wire.
pub fn canonical_order(description: &mut MapDescription) {
    description.rooms.sort_by_key(|r| r.id);
    description.doors.sort_by_key(|d| {
        (
            d.room,
            side_code(d.side),
            d.start,
            d.width,
            door_kind_code(d.kind),
        )
    });
    description.zones.sort_by_key(|z| {
        (
            zone_kind_code(z.kind),
            z.rect.x,
            z.rect.y,
            z.rect.width,
            z.rect.depth,
        )
    });
    description
        .barriers
        .sort_by_key(|b| (b.room, barrier_kind_code(b.kind), segment_key(b.segment)));
    description
        .mock_doors
        .sort_by_key(|m| (mock_door_kind_code(m.kind), segment_key(m.segment)));
}

fn put_count(out: &mut Vec<u8>, what: &'static str, count: usize, max: usize) {
    assert!(count <= max, "map has too many {what}: {count} > {max}");
    out.push(count as u8);
}

fn put_segment(out: &mut Vec<u8>, s: GridSegment) {
    out.extend([axis_code(s.axis), s.line, s.from, s.to]);
}

/// Canonical layout bytes of a description (everything but grid and seed).
///
/// Panics if the description exceeds the format's limits: the server never publishes such a
/// map, and a validated map is far below them.
pub fn encode_layout(description: &MapDescription) -> Vec<u8> {
    let mut d = description.clone();
    canonical_order(&mut d);
    let mut out = Vec::with_capacity(1024);
    out.extend(MAP_SCHEMA_VERSION.to_le_bytes());
    out.extend(d.algorithm.to_le_bytes());
    out.extend(d.settings_fingerprint.to_le_bytes());
    put_count(&mut out, "rooms", d.rooms.len(), MAX_ROOMS);
    for r in &d.rooms {
        out.extend([
            r.id,
            r.rect.x,
            r.rect.y,
            r.rect.width,
            r.rect.depth,
            turn_code(r.turn),
        ]);
    }
    put_count(&mut out, "doors", d.doors.len(), MAX_DOORS);
    for door in &d.doors {
        out.extend([
            door.room,
            side_code(door.side),
            door.start,
            door.width,
            door_kind_code(door.kind),
        ]);
    }
    put_count(&mut out, "zones", d.zones.len(), MAX_ZONES);
    for z in &d.zones {
        out.extend([
            zone_kind_code(z.kind),
            z.rect.x,
            z.rect.y,
            z.rect.width,
            z.rect.depth,
        ]);
    }
    put_count(&mut out, "barriers", d.barriers.len(), MAX_BARRIERS);
    for b in &d.barriers {
        out.extend([b.room, barrier_kind_code(b.kind)]);
        put_segment(&mut out, b.segment);
    }
    put_count(&mut out, "mock doors", d.mock_doors.len(), MAX_MOCK_DOORS);
    for m in &d.mock_doors {
        out.push(mock_door_kind_code(m.kind));
        put_segment(&mut out, m.segment);
    }
    assert!(
        out.len() <= MAX_LAYOUT_BYTES,
        "layout too large: {}",
        out.len()
    );
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        let end = self.at.checked_add(n).ok_or(WireError::Truncated)?;
        let part = self.bytes.get(self.at..end).ok_or(WireError::Truncated)?;
        self.at = end;
        Ok(part)
    }
    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, WireError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    /// Reads a count and checks that the limit and the remaining bytes allow it, so no list is
    /// allocated for data that is not there.
    fn count(&mut self, what: &'static str, max: usize, item: usize) -> Result<usize, WireError> {
        let count = self.u8()? as usize;
        if count > max {
            return Err(WireError::TooMany { what, count });
        }
        if count * item > self.bytes.len() - self.at {
            return Err(WireError::Truncated);
        }
        Ok(count)
    }
    fn coded<T>(
        &mut self,
        what: &'static str,
        decode: fn(u8) -> Option<T>,
    ) -> Result<T, WireError> {
        let value = self.u8()?;
        decode(value).ok_or(WireError::BadValue { what, value })
    }
    fn segment(&mut self) -> Result<GridSegment, WireError> {
        Ok(GridSegment {
            axis: self.coded("axis", |v| [Axis::X, Axis::Y].get(v as usize).copied())?,
            line: self.u8()?,
            from: self.u8()?,
            to: self.u8()?,
        })
    }
}

fn decode_side(v: u8) -> Option<Side> {
    [Side::MinX, Side::MaxX, Side::MinY, Side::MaxY]
        .get(v as usize)
        .copied()
}
fn decode_turn(v: u8) -> Option<Turn> {
    [Turn::R0, Turn::R90, Turn::R180, Turn::R270]
        .get(v as usize)
        .copied()
}
fn decode_door_kind(v: u8) -> Option<DoorKind> {
    [DoorKind::Regular, DoorKind::MainExit, DoorKind::Decorative]
        .get(v as usize)
        .copied()
}
fn decode_zone_kind(v: u8) -> Option<ZoneKind> {
    [
        ZoneKind::MainCorridor,
        ZoneKind::ExitReserve,
        ZoneKind::Assembly,
        ZoneKind::Vestibule,
    ]
    .get(v as usize)
    .copied()
}
fn decode_barrier_kind(v: u8) -> Option<BarrierKind> {
    [BarrierKind::ArmoredGlass, BarrierKind::Partition]
        .get(v as usize)
        .copied()
}
fn decode_mock_door_kind(v: u8) -> Option<MockDoorKind> {
    [MockDoorKind::SectionDoor, MockDoorKind::ToiletDoor]
        .get(v as usize)
        .copied()
}

/// Parses layout bytes. Structure only: whether the map makes sense is
/// [`MapDescription::validate`]'s job once the grid is joined.
pub fn decode_layout(bytes: &[u8]) -> Result<MapLayout, WireError> {
    if bytes.len() > MAX_LAYOUT_BYTES {
        return Err(WireError::TooLarge(bytes.len()));
    }
    let mut r = Reader { bytes, at: 0 };
    let schema = r.u16()?;
    if schema != MAP_SCHEMA_VERSION {
        return Err(WireError::Schema(schema));
    }
    let algorithm = r.u16()?;
    let settings_fingerprint = r.u64()?;

    let n = r.count("rooms", MAX_ROOMS, 6)?;
    let mut rooms = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.u8()?;
        let rect = CellRect {
            x: r.u8()?,
            y: r.u8()?,
            width: r.u8()?,
            depth: r.u8()?,
        };
        let turn = r.coded("turn", decode_turn)?;
        rooms.push(RoomLayout { id, rect, turn });
    }
    let n = r.count("doors", MAX_DOORS, 5)?;
    let mut doors = Vec::with_capacity(n);
    for _ in 0..n {
        doors.push(DoorLayout {
            room: r.u8()?,
            side: r.coded("side", decode_side)?,
            start: r.u8()?,
            width: r.u8()?,
            kind: r.coded("door kind", decode_door_kind)?,
        });
    }
    let n = r.count("zones", MAX_ZONES, 5)?;
    let mut zones = Vec::with_capacity(n);
    for _ in 0..n {
        let kind = r.coded("zone kind", decode_zone_kind)?;
        let rect = CellRect {
            x: r.u8()?,
            y: r.u8()?,
            width: r.u8()?,
            depth: r.u8()?,
        };
        zones.push(ZoneLayout { kind, rect });
    }
    let n = r.count("barriers", MAX_BARRIERS, 6)?;
    let mut barriers = Vec::with_capacity(n);
    for _ in 0..n {
        barriers.push(Barrier {
            room: r.u8()?,
            kind: r.coded("barrier kind", decode_barrier_kind)?,
            segment: r.segment()?,
        });
    }
    let n = r.count("mock doors", MAX_MOCK_DOORS, 5)?;
    let mut mock_doors = Vec::with_capacity(n);
    for _ in 0..n {
        mock_doors.push(MockDoor {
            kind: r.coded("mock door kind", decode_mock_door_kind)?,
            segment: r.segment()?,
        });
    }
    if r.at != bytes.len() {
        return Err(WireError::TrailingBytes(bytes.len() - r.at));
    }
    Ok(MapLayout {
        algorithm,
        settings_fingerprint,
        rooms,
        doors,
        zones,
        barriers,
        mock_doors,
    })
}

/// Content digest of a map: SHA-256 over the schema header, all cells in network chunk order
/// and the layout bytes. `grid` is in generator order.
pub fn map_digest(grid: &[u8], layout: &[u8]) -> MapDigest {
    assert_eq!(grid.len(), MAP_CELL_COUNT, "grid must be 64×64");
    let mut hash = Sha256::new();
    hash.update(MAP_SCHEMA_VERSION.to_le_bytes());
    hash.update([MAP_SIZE as u8, MAP_CHUNK_SIZE as u8]);
    hash.update((MAP_CHUNK_COUNT as u16).to_le_bytes());
    for chunk in 0..MAP_CHUNK_COUNT as u16 {
        hash.update(chunk_cells(grid, chunk));
    }
    hash.update(layout);
    hash.finalize().into()
}

/// Lowercase hex, for logs and reports.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    fn canonical(mut d: MapDescription) -> MapDescription {
        canonical_order(&mut d);
        d
    }

    #[test]
    fn layout_round_trips_in_canonical_order() {
        let map = sample();
        let bytes = encode_layout(&map);
        let back = decode_layout(&bytes)
            .unwrap()
            .into_description(map.seed, map.grid.clone());
        assert_eq!(back, canonical(map.clone()));
        back.validate().unwrap();

        // Same map in another order: the same bytes, and validation does not care.
        let mut shuffled = map.clone();
        shuffled.rooms.reverse();
        shuffled.doors.reverse();
        shuffled.zones.reverse();
        shuffled.barriers.reverse();
        shuffled.mock_doors.reverse();
        shuffled.validate().unwrap();
        assert_eq!(encode_layout(&shuffled), bytes);
    }

    #[test]
    fn golden_digest_of_the_sample() {
        // Changes only when the byte format or the sample changes: bump MAP_SCHEMA_VERSION.
        let map = sample();
        let layout = encode_layout(&map);
        assert_eq!(layout.len(), GOLDEN_LAYOUT_LEN);
        assert_eq!(hex(&map_digest(&map.grid, &layout)), GOLDEN_DIGEST);
        // Seed is diagnostics, not content.
        let mut other_seed = map.clone();
        other_seed.seed ^= 1;
        assert_eq!(encode_layout(&other_seed), layout);
        // Any cell counts.
        let mut grid = map.grid.clone();
        grid[Cell::new(0, 0).unwrap().generator_index()] ^= 1;
        assert_ne!(map_digest(&grid, &layout), map_digest(&map.grid, &layout));
    }

    const GOLDEN_LAYOUT_LEN: usize = 96;
    const GOLDEN_DIGEST: &str = "018af73bfb49831865e393ca325ac1636249086525a8efd85f8f854c22f6d7c2";

    #[test]
    fn decoder_refuses_bad_bytes() {
        let bytes = encode_layout(&sample());
        for len in 0..bytes.len() {
            assert!(decode_layout(&bytes[..len]).is_err(), "prefix {len}");
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(decode_layout(&extra), Err(WireError::TrailingBytes(1)));
        let mut schema = bytes.clone();
        schema[0] = 2;
        assert_eq!(decode_layout(&schema), Err(WireError::Schema(2)));
        assert_eq!(
            decode_layout(&vec![0; MAX_LAYOUT_BYTES + 1]),
            Err(WireError::TooLarge(MAX_LAYOUT_BYTES + 1))
        );
        // Offsets: schema 2, algorithm 2, settings 8, then the room count and rooms.
        let mut rooms = bytes.clone();
        rooms[12] = 13;
        assert_eq!(
            decode_layout(&rooms),
            Err(WireError::TooMany {
                what: "rooms",
                count: 13
            })
        );
        let mut turn = bytes.clone();
        turn[18] = 4;
        assert_eq!(
            decode_layout(&turn),
            Err(WireError::BadValue {
                what: "turn",
                value: 4
            })
        );
        // A count the remaining bytes cannot hold is refused before any list is allocated.
        let mut short = bytes[..13].to_vec();
        short[12] = 12;
        assert_eq!(decode_layout(&short), Err(WireError::Truncated));
    }
}
