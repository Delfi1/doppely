//! Client-side map assembly (stage 3.4).
//!
//! One assembler for the windowed client and `--headless`. It takes the replicated
//! [`MapHeader`] and [`MapChunk`]s in whatever order and repetition they arrive and declares a
//! map ready only when all 16 chunks of the header's generation are present, the content
//! digest matches, [`MapDescription::validate`] passes on the client and the world description
//! builds from it (stage 3.5). Pure logic: time is
//! passed in, so tests drive every ordering without a network.

use std::{sync::Arc, time::Duration};

use super::wire::{self, MapDigest, WireError};
use super::world::{WorldDescription, WorldError};
use super::*;
use crate::{MapChunk, MapHeader};

/// How long a generation may stay incomplete after its first piece arrived.
pub const ASSEMBLY_TIMEOUT: Duration = Duration::from_secs(15);
const CHUNK_CELLS: usize = MAP_CHUNK_SIZE * MAP_CHUNK_SIZE;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AssembledMap {
    pub generation: u32,
    pub digest: MapDigest,
    pub description: MapDescription,
    /// Built here from `description`, exactly as the server builds its own.
    pub world: WorldDescription,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AssemblyError {
    Header(String),
    Layout(WireError),
    ChunkIndex(u16),
    ChunkLength { index: u16, len: usize },
    Conflict { index: Option<u16> },
    Digest,
    Invalid(MapError),
    World(WorldError),
    Timeout { header: bool, missing: Vec<u16> },
}

impl std::fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AssemblyError::Header(reason) => write!(f, "Unsupported map header: {reason}"),
            AssemblyError::Layout(e) => write!(f, "Damaged map data: {e}"),
            AssemblyError::ChunkIndex(i) => write!(f, "Map chunk index {i} out of range"),
            AssemblyError::ChunkLength { index, len } => {
                write!(
                    f,
                    "Map chunk {index} has {len} cells instead of {CHUNK_CELLS}"
                )
            }
            AssemblyError::Conflict { index: Some(i) } => {
                write!(f, "Conflicting data for map chunk {i}")
            }
            AssemblyError::Conflict { index: None } => write!(f, "Conflicting map header"),
            AssemblyError::Digest => write!(f, "Map checksum mismatch"),
            AssemblyError::Invalid(e) => write!(f, "Received map is invalid: {e:?}"),
            AssemblyError::World(e) => write!(f, "Map world cannot be built: {e}"),
            AssemblyError::Timeout { header, missing } => {
                write!(f, "Map data incomplete:")?;
                if !header {
                    write!(f, " missing header")?;
                }
                if !missing.is_empty() {
                    let list: Vec<_> = missing.iter().map(u16::to_string).collect();
                    write!(f, " missing chunks {}", list.join(", "))?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum AssemblyState {
    /// Nothing received on this connection yet.
    #[default]
    Idle,
    Collecting,
    Ready(Arc<AssembledMap>),
    Failed(AssemblyError),
}

#[derive(Default)]
pub struct MapAssembler {
    /// Generation currently assembled; pieces of older ones are ignored.
    generation: Option<u32>,
    header: Option<MapHeader>,
    layout: Option<wire::MapLayout>,
    chunks: [Option<Vec<u8>>; MAP_CHUNK_COUNT],
    /// When the first piece of `generation` arrived.
    since: Option<Duration>,
    state: AssemblyState,
}

impl MapAssembler {
    pub fn state(&self) -> &AssemblyState {
        &self.state
    }

    pub fn ready(&self) -> Option<&AssembledMap> {
        match &self.state {
            AssemblyState::Ready(map) => Some(map),
            _ => None,
        }
    }

    /// Forgets everything: on disconnect or a new connection.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Moves to `generation` if it is newer. Returns `false` for pieces of an older one.
    fn enter(&mut self, generation: u32, now: Duration) -> bool {
        match self.generation {
            Some(current) if generation < current => false,
            Some(current) if generation == current => true,
            _ => {
                *self = Self {
                    generation: Some(generation),
                    since: Some(now),
                    state: AssemblyState::Collecting,
                    ..Self::default()
                };
                true
            }
        }
    }

    fn fail(&mut self, error: AssemblyError) {
        self.state = AssemblyState::Failed(error);
    }

    fn failed(&self) -> bool {
        matches!(self.state, AssemblyState::Failed(_))
    }

    pub fn header(&mut self, header: &MapHeader, now: Duration) {
        if !self.enter(header.generation, now) || self.failed() {
            return;
        }
        if let Some(known) = &self.header {
            if known != header {
                self.fail(AssemblyError::Conflict { index: None });
            }
            return;
        }
        let expected = (
            wire::MAP_SCHEMA_VERSION,
            MAP_SIZE as u8,
            MAP_CHUNK_SIZE as u8,
            MAP_CHUNK_COUNT as u16,
        );
        let got = (
            header.schema,
            header.size,
            header.chunk_size,
            header.chunk_count,
        );
        if got != expected {
            self.fail(AssemblyError::Header(format!(
                "schema {} size {} chunk {} count {}",
                got.0, got.1, got.2, got.3
            )));
            return;
        }
        match wire::decode_layout(&header.layout) {
            Ok(layout) => self.layout = Some(layout),
            Err(e) => {
                self.fail(AssemblyError::Layout(e));
                return;
            }
        }
        self.header = Some(header.clone());
        self.complete();
    }

    pub fn chunk(&mut self, chunk: &MapChunk, now: Duration) {
        if !self.enter(chunk.generation, now) || self.failed() {
            return;
        }
        let Some(slot) = self.chunks.get_mut(chunk.index as usize) else {
            self.fail(AssemblyError::ChunkIndex(chunk.index));
            return;
        };
        if chunk.cells.len() != CHUNK_CELLS {
            self.fail(AssemblyError::ChunkLength {
                index: chunk.index,
                len: chunk.cells.len(),
            });
            return;
        }
        match slot {
            Some(known) if *known == chunk.cells => {}
            Some(_) => self.fail(AssemblyError::Conflict {
                index: Some(chunk.index),
            }),
            None => {
                *slot = Some(chunk.cells.clone());
                self.complete();
            }
        }
    }

    /// Declares the generation failed if it stays incomplete for [`ASSEMBLY_TIMEOUT`].
    pub fn tick(&mut self, now: Duration) {
        if self.state != AssemblyState::Collecting {
            return;
        }
        let Some(since) = self.since else {
            return;
        };
        if now.saturating_sub(since) >= ASSEMBLY_TIMEOUT {
            let missing = (0..MAP_CHUNK_COUNT as u16)
                .filter(|&i| self.chunks[i as usize].is_none())
                .collect();
            self.fail(AssemblyError::Timeout {
                header: self.header.is_some(),
                missing,
            });
        }
    }

    fn complete(&mut self) {
        if self.state != AssemblyState::Collecting
            || self.header.is_none()
            || self.chunks.iter().any(Option::is_none)
        {
            return;
        }
        let header = self.header.as_ref().unwrap();
        let grid = grid_from_chunks(
            self.chunks
                .iter()
                .enumerate()
                .map(|(i, cells)| (i as u16, cells.as_deref().unwrap())),
        )
        .expect("16 checked chunks form a grid");
        if wire::map_digest(&grid, &header.layout) != header.digest {
            self.fail(AssemblyError::Digest);
            return;
        }
        let description = self
            .layout
            .clone()
            .unwrap()
            .into_description(header.seed, grid);
        if let Err(e) = description.validate() {
            self.fail(AssemblyError::Invalid(e));
            return;
        }
        let world = match WorldDescription::build(&description) {
            Ok(world) => world,
            Err(e) => {
                self.fail(AssemblyError::World(e));
                return;
            }
        };
        self.state = AssemblyState::Ready(Arc::new(AssembledMap {
            generation: header.generation,
            digest: header.digest,
            description,
            world,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn pieces(map: &MapDescription, generation: u32) -> (MapHeader, Vec<MapChunk>) {
        let layout = wire::encode_layout(map);
        let header = MapHeader {
            generation,
            schema: wire::MAP_SCHEMA_VERSION,
            algorithm: map.algorithm,
            size: MAP_SIZE as u8,
            chunk_size: MAP_CHUNK_SIZE as u8,
            chunk_count: MAP_CHUNK_COUNT as u16,
            seed: map.seed,
            digest: wire::map_digest(&map.grid, &layout),
            layout,
        };
        let chunks = (0..MAP_CHUNK_COUNT as u16)
            .map(|index| MapChunk {
                generation,
                index,
                cells: chunk_cells(&map.grid, index),
            })
            .collect();
        (header, chunks)
    }

    fn expected() -> MapDescription {
        let mut map = sample();
        wire::canonical_order(&mut map);
        map
    }

    fn assert_ready(a: &MapAssembler, generation: u32) {
        let map = a
            .ready()
            .unwrap_or_else(|| panic!("not ready: {:?}", a.state()));
        assert_eq!(map.generation, generation);
        assert_eq!(map.description, expected());
    }

    #[test]
    fn header_before_or_after_chunks() {
        let (header, chunks) = pieces(&sample(), 1);
        let mut a = MapAssembler::default();
        assert_eq!(*a.state(), AssemblyState::Idle);
        a.header(&header, S);
        for c in &chunks {
            assert!(a.ready().is_none());
            a.chunk(c, S);
        }
        assert_ready(&a, 1);

        let mut b = MapAssembler::default();
        for c in &chunks {
            b.chunk(c, S);
        }
        assert_eq!(*b.state(), AssemblyState::Collecting);
        b.header(&header, S);
        assert_ready(&b, 1);
    }

    #[test]
    fn any_order_with_repeats() {
        let (header, chunks) = pieces(&sample(), 7);
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..10 {
            // Header, every chunk and a few repeats, shuffled (xorshift: no extra dependency).
            let mut order: Vec<Option<usize>> =
                (0..16).map(Some).chain([None, Some(3), None]).collect();
            for i in (1..order.len()).rev() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                order.swap(i, (state % (i as u64 + 1)) as usize);
            }
            let mut a = MapAssembler::default();
            for piece in order {
                match piece {
                    Some(i) => a.chunk(&chunks[i], S),
                    None => a.header(&header, S),
                }
            }
            assert_ready(&a, 7);
            // ECS may report the same components again: nothing changes.
            a.header(&header, S * 2);
            a.chunk(&chunks[0], S * 2);
            assert_ready(&a, 7);
        }
    }

    #[test]
    fn timeout_names_what_is_missing() {
        let (header, chunks) = pieces(&sample(), 1);
        let mut a = MapAssembler::default();
        a.header(&header, S);
        for c in chunks.iter().filter(|c| c.index != 3 && c.index != 7) {
            a.chunk(c, S);
        }
        a.tick(S + ASSEMBLY_TIMEOUT - Duration::from_millis(1));
        assert_eq!(*a.state(), AssemblyState::Collecting);
        a.tick(S + ASSEMBLY_TIMEOUT);
        let AssemblyState::Failed(error) = a.state() else {
            panic!("{:?}", a.state())
        };
        assert_eq!(
            *error,
            AssemblyError::Timeout {
                header: true,
                missing: vec![3, 7]
            }
        );
        assert_eq!(
            error.to_string(),
            "Map data incomplete: missing chunks 3, 7"
        );
        // Late pieces do not revive a failed generation.
        a.chunk(&chunks[3], S * 30);
        a.chunk(&chunks[7], S * 30);
        assert!(matches!(a.state(), AssemblyState::Failed(_)));

        let mut b = MapAssembler::default();
        for c in &chunks {
            b.chunk(c, S);
        }
        b.tick(S + ASSEMBLY_TIMEOUT);
        assert_eq!(
            *b.state(),
            AssemblyState::Failed(AssemblyError::Timeout {
                header: false,
                missing: vec![]
            })
        );
    }

    fn fails(pieces: impl FnOnce(&mut MapAssembler)) -> AssemblyError {
        let mut a = MapAssembler::default();
        pieces(&mut a);
        match a.state() {
            AssemblyState::Failed(e) => e.clone(),
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn damaged_or_conflicting_data_fails() {
        let (header, chunks) = pieces(&sample(), 1);

        let mut other = chunks[5].clone();
        other.cells[0] ^= 1;
        assert_eq!(
            fails(|a| {
                a.chunk(&chunks[5], S);
                a.chunk(&other, S);
            }),
            AssemblyError::Conflict { index: Some(5) }
        );
        let mut changed = header.clone();
        changed.seed ^= 1;
        assert_eq!(
            fails(|a| {
                a.header(&header, S);
                a.header(&changed, S);
            }),
            AssemblyError::Conflict { index: None }
        );

        let mut far = chunks[0].clone();
        far.index = 16;
        assert_eq!(fails(|a| a.chunk(&far, S)), AssemblyError::ChunkIndex(16));
        let mut short = chunks[0].clone();
        short.cells.pop();
        assert_eq!(
            fails(|a| a.chunk(&short, S)),
            AssemblyError::ChunkLength { index: 0, len: 255 }
        );

        let mut schema = header.clone();
        schema.schema += 1;
        assert!(matches!(
            fails(|a| a.header(&schema, S)),
            AssemblyError::Header(_)
        ));
        let mut size = header.clone();
        size.chunk_count = 17;
        assert!(matches!(
            fails(|a| a.header(&size, S)),
            AssemblyError::Header(_)
        ));
        let mut layout = header.clone();
        layout.layout.pop();
        assert!(matches!(
            fails(|a| a.header(&layout, S)),
            AssemblyError::Layout(_)
        ));

        // A flipped digest byte, or one cell changed in transit: the checksum catches both.
        let mut digest = header.clone();
        digest.digest[0] ^= 1;
        let all = |a: &mut MapAssembler, h: &MapHeader, cs: &[MapChunk]| {
            a.header(h, S);
            for c in cs {
                a.chunk(c, S);
            }
        };
        assert_eq!(fails(|a| all(a, &digest, &chunks)), AssemblyError::Digest);
        let mut tampered = chunks.clone();
        tampered[9].cells[100] ^= 1;
        assert_eq!(fails(|a| all(a, &header, &tampered)), AssemblyError::Digest);

        // Consistent checksum but an impossible map: validation on the client refuses it.
        let mut broken = sample();
        broken.grid[Cell::new(29, 20).unwrap().generator_index()] = code::VOID;
        let (h, cs) = pieces(&broken, 1);
        assert!(matches!(
            fails(|a| all(a, &h, &cs)),
            AssemblyError::Invalid(_)
        ));
    }

    #[test]
    fn generations_and_disconnect() {
        let map = sample();
        let (h1, c1) = pieces(&map, 1);
        let (h2, c2) = pieces(&map, 2);

        // Old pieces after a newer generation started are ignored.
        let mut a = MapAssembler::default();
        a.chunk(&c1[0], S);
        a.header(&h2, S);
        for c in &c2 {
            a.chunk(c, S);
        }
        let mut stale = c1[1].clone();
        stale.cells[0] ^= 1;
        a.chunk(&stale, S);
        a.header(&h1, S);
        assert_ready(&a, 2);

        // A newer generation replaces a ready one and assembles from scratch.
        let (h3, c3) = pieces(&map, 3);
        a.chunk(&c3[0], S);
        assert_eq!(*a.state(), AssemblyState::Collecting);
        a.header(&h3, S);
        for c in &c3 {
            a.chunk(c, S);
        }
        assert_ready(&a, 3);
        // A newer generation also clears a failure.
        let mut bad = h3.clone();
        bad.generation = 4;
        bad.digest[0] ^= 1;
        a.header(&bad, S);
        for c in &c3 {
            let mut c = c.clone();
            c.generation = 4;
            a.chunk(&c, S);
        }
        assert_eq!(*a.state(), AssemblyState::Failed(AssemblyError::Digest));
        let (h5, c5) = pieces(&map, 5);
        a.header(&h5, S);
        for c in &c5 {
            a.chunk(c, S);
        }
        assert_ready(&a, 5);

        // Disconnect forgets everything, so the same generation on a new link starts over.
        a.reset();
        assert_eq!(*a.state(), AssemblyState::Idle);
        a.header(&h1, S);
        for c in &c1 {
            a.chunk(c, S);
        }
        assert_ready(&a, 1);
    }
}
