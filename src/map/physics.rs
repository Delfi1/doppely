//! Static colliders of the map (stage 3.6).
//!
//! One axis-aligned box per solid element of the [`WorldDescription`]: floor and ceiling
//! slabs, walls, partitions, glass, door jambs, lintels, the closed exit door and furniture.
//! Decor and marks on the floor get none. The boxes are plain data in whole millimetres, like the world itself, so the server
//! (and in stage 4 the clients) turns the same description into the same colliders; nothing
//! here is sent over the network.

use avian3d::prelude::*;
use bevy::prelude::*;
use sha2::{Digest, Sha256};

use super::chamfer::CHAMFER_MM;
use super::world::{CEILING_MM, Level, PieceKind, WorldDescription, world_point};

/// Version of [`encode`]'s byte layout.
pub const PHYSICS_SCHEMA_VERSION: u16 = 3;
/// Floor slabs reach this far below the floor, ceiling slabs this far above the ceiling.
pub const SLAB_THICKNESS_MM: i64 = 200;

/// Collision layers. Map statics are `World`; `Character` is reserved for stage 4.
#[derive(PhysicsLayer, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GameLayer {
    #[default]
    Default,
    World,
    Character,
    /// Workplaces: they stop whoever walks, but one sees and reaches over them.
    Furniture,
}

/// What a box stands for, in the order boxes are listed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum BoxKind {
    Floor,
    Ceiling,
    Wall,
    Partition,
    Glass,
    Jamb,
    Lintel,
    ExitDoor,
    /// A cut corner ([`StaticBox::corner`]).
    Chamfer,
    Station,
}

/// An axis-aligned static box, or the half of one that fills a cut corner, in map millimetres: `[x, height, y]`, x and y from the map's
/// corner as in [`world_point`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StaticBox {
    pub kind: BoxKind,
    /// Index of the source slab (floor, ceiling), workplace or piece (the rest) in the world.
    pub source: u16,
    pub min: [i64; 3],
    pub max: [i64; 3],
    /// For a cut corner: only the upright wedge at the corner opposite to this direction (map x, y)
    /// is solid.
    pub corner: Option<[i8; 2]>,
}

impl StaticBox {
    pub fn world_min(&self) -> Vec3 {
        world_point(self.min[0], self.min[1], self.min[2])
    }

    pub fn world_max(&self) -> Vec3 {
        world_point(self.max[0], self.max[1], self.max[2])
    }

    pub fn center(&self) -> Vec3 {
        (self.world_min() + self.world_max()) / 2.0
    }

    pub fn size(&self) -> Vec3 {
        self.world_max() - self.world_min()
    }

    pub fn collider(&self) -> Collider {
        let size = self.size();
        if let Some(corner) = self.corner {
            let points = wedge(corner).map(|p| p * size);
            return Collider::convex_hull(&points).expect("a wedge has a volume");
        }
        Collider::cuboid(size.x, size.y, size.z)
    }
}

/// Corners of the unit wedge around the origin: the right angle, then the ends of both outer
/// walls (along x, along z), at the bottom and again at the top.
pub fn wedge(corner: [i8; 2]) -> [Vec3; 6] {
    let (x, z) = (corner[0] as f32 / 2.0, corner[1] as f32 / 2.0);
    let flat = [(-x, -z), (x, -z), (-x, z)];
    std::array::from_fn(|i| {
        let y = if i < 3 { -0.5 } else { 0.5 };
        Vec3::new(flat[i % 3].0, y, flat[i % 3].1)
    })
}

/// Every solid element of `world` as one box, in the world's canonical order: slabs first,
/// then pieces, cut corners and solid workplaces.
pub fn static_boxes(world: &WorldDescription) -> Vec<StaticBox> {
    let slabs = world.slabs.iter().enumerate().map(|(i, s)| {
        let (kind, bottom, top) = match s.level {
            Level::Floor => (BoxKind::Floor, -SLAB_THICKNESS_MM, 0),
            Level::Ceiling => (
                BoxKind::Ceiling,
                CEILING_MM as i64,
                CEILING_MM as i64 + SLAB_THICKNESS_MM,
            ),
        };
        StaticBox {
            kind,
            source: i as u16,
            min: [s.x0 as i64, bottom, s.y0 as i64],
            max: [s.x1 as i64, top, s.y1 as i64],
            corner: None,
        }
    });
    let pieces = world
        .pieces
        .iter()
        .enumerate()
        .filter(|(_, p)| p.solid())
        .map(|(i, p)| {
            let r = p.footprint();
            StaticBox {
                kind: match p.kind {
                    PieceKind::Wall => BoxKind::Wall,
                    PieceKind::Partition => BoxKind::Partition,
                    PieceKind::Glass => BoxKind::Glass,
                    PieceKind::Jamb => BoxKind::Jamb,
                    PieceKind::Lintel => BoxKind::Lintel,
                    PieceKind::ExitDoor => BoxKind::ExitDoor,
                },
                source: i as u16,
                min: [r.x0, p.bottom as i64, r.y0],
                max: [r.x1, p.top as i64, r.y1],
                corner: None,
            }
        });
    let chamfers = world.chamfers.iter().enumerate().map(|(i, c)| {
        let span = |corner: u32, inward: i8| {
            let (a, b) = (corner as i64, corner as i64 + inward as i64 * CHAMFER_MM);
            (a.min(b), a.max(b))
        };
        let ((x0, x1), (y0, y1)) = (span(c.x, c.inward[0]), span(c.y, c.inward[1]));
        StaticBox {
            kind: BoxKind::Chamfer,
            source: i as u16,
            min: [x0, 0, y0],
            max: [x1, CEILING_MM as i64, y1],
            corner: Some(c.inward),
        }
    });
    let stations = world
        .standing()
        .enumerate()
        .filter(|(_, s)| s.kind.solid())
        .map(|(i, s)| {
            let r = s.footprint();
            StaticBox {
                kind: BoxKind::Station,
                source: i as u16,
                min: [r.x0, 0, r.y0],
                max: [r.x1, s.kind.size()[2] as i64, r.y1],
                corner: None,
            }
        });
    (slabs.chain(pieces))
        .chain(chamfers)
        .chain(stations)
        .collect()
}

/// Canonical bytes of the boxes: little-endian, schema first.
pub fn encode(boxes: &[StaticBox]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + boxes.len() * 53);
    out.extend(PHYSICS_SCHEMA_VERSION.to_le_bytes());
    out.extend((boxes.len() as u16).to_le_bytes());
    for b in boxes {
        out.push(b.kind as u8);
        out.extend(b.source.to_le_bytes());
        out.extend(b.corner.unwrap_or_default().map(|v| v as u8));
        for v in b.min.iter().chain(&b.max) {
            out.extend(v.to_le_bytes());
        }
    }
    out
}

/// SHA-256 of [`encode`], for logs and reports.
pub fn digest(boxes: &[StaticBox]) -> [u8; 32] {
    Sha256::digest(encode(boxes)).into()
}

/// Layers of a map static: in `World` or `Furniture`, colliding with characters and the
/// default layer.
pub fn static_layers(kind: BoxKind) -> CollisionLayers {
    let layer = match kind {
        BoxKind::Station => GameLayer::Furniture,
        _ => GameLayer::World,
    };
    CollisionLayers::new(layer, [GameLayer::Default, GameLayer::Character])
}

/// Components of one static collider. `Position`/`Rotation` are authoritative (transform sync
/// is off); the `Transform` is still needed: Avian 0.8 takes a new collider's scale from
/// `GlobalTransform` and shrinks a collider without one to a point (stage 3.1 probe).
pub fn collider_components(b: &StaticBox) -> impl Bundle {
    let center = b.center();
    (
        RigidBody::Static,
        b.collider(),
        Position(center),
        Rotation::default(),
        Transform::from_translation(center),
        static_layers(b.kind),
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    #[test]
    fn one_box_per_solid_element_and_none_for_decor() {
        let map = sample();
        let world = WorldDescription::build(&map).unwrap();
        let boxes = static_boxes(&world);
        let furniture = world.standing().filter(|s| s.kind.solid()).count();
        assert!(furniture > 0);
        assert_eq!(
            boxes.len(),
            world.slabs.len() + world.pieces.len() + world.chamfers.len() + furniture
        );
        assert!(!world.decor.is_empty());
        for b in &boxes {
            assert!((0..3).all(|i| b.min[i] < b.max[i]), "{b:?}");
        }
        let floors: Vec<_> = boxes.iter().filter(|b| b.kind == BoxKind::Floor).collect();
        assert!(
            floors
                .iter()
                .all(|b| b.max[1] == 0 && b.min[1] == -SLAB_THICKNESS_MM)
        );
        let area: i64 = floors
            .iter()
            .map(|b| (b.max[0] - b.min[0]) * (b.max[2] - b.min[2]) / 1_000_000)
            .sum();
        let graph = super::super::passage::PassageGraph::new(&map);
        let cells = super::super::Cell::all()
            .filter(|&c| graph.is_floor(c))
            .count();
        assert_eq!(area, cells as i64);
        assert!(
            boxes
                .iter()
                .filter(|b| b.kind == BoxKind::Ceiling)
                .all(|b| b.min[1] == CEILING_MM as i64)
        );
        let exit: Vec<_> = boxes
            .iter()
            .filter(|b| b.kind == BoxKind::ExitDoor)
            .collect();
        assert_eq!(exit.len(), 1);
        assert_eq!((exit[0].min[1], exit[0].max[1]), (0, 2200));
        // Walls are 100 mm thick, centred on their grid line.
        for b in boxes.iter().filter(|b| b.kind == BoxKind::Wall) {
            let thin = (b.max[0] - b.min[0]).min(b.max[2] - b.min[2]);
            assert_eq!(thin, 100, "{b:?}");
        }
    }

    #[test]
    fn boxes_convert_to_world_space() {
        let b = StaticBox {
            kind: BoxKind::Wall,
            source: 0,
            min: [0, 0, 31_950],
            max: [16_000, 3000, 32_050],
            corner: None,
        };
        assert_eq!(b.center(), Vec3::new(-24.0, 1.5, 0.0));
        assert!((b.size() - Vec3::new(16.0, 3.0, 0.1)).abs().max_element() < 1e-5);
        let collider = b.collider();
        let aabb = collider.aabb(b.center(), Rotation::default(), 0.0);
        assert!((aabb.min - b.world_min()).abs().max_element() < 1e-4);
        assert!((aabb.max - b.world_max()).abs().max_element() < 1e-4);
    }

    #[test]
    fn digest_follows_the_world() {
        let map = sample();
        let world = WorldDescription::build(&map).unwrap();
        let boxes = static_boxes(&world);
        assert_eq!(digest(&boxes), digest(&static_boxes(&world)));
        let mut moved = boxes.clone();
        moved[0].max[0] += 1;
        assert_ne!(digest(&moved), digest(&boxes));
        assert_eq!(encode(&boxes).len(), 4 + boxes.len() * 53);
    }
}
