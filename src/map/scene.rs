//! Stage 3.7: what the temporary 3D scene of a match map consists of.
//!
//! A pure function of the world description (stage 3.5), so every client shows the same
//! scene and tests can compare it with the server's colliders (stage 3.6):
//! - every solid block is exactly the box of its collider, or the wedge of a cut corner;
//! - ceilings are planes facing down, visible from inside and culled from above;
//! - decorative doors are thin panels without a collider;
//! - spawn markers are shown only in the inspection mode.
//!
//! Rendering lives in the client (src/client/scene.rs); this module has no render types.

use super::DoorKind;
use super::Side;
use super::physics::{BoxKind, StaticBox, static_boxes, wedge};
use super::stations::StationKind;
use super::world::{CEILING_MM, DecorKind, DoorAnchor, Owner, WorldDescription, world_point};
use bevy::prelude::*;

/// How a block looks. One shared material per look.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Look {
    CorridorFloor,
    /// Main corridor and vestibule.
    MainFloor,
    RoomFloor(u8),
    Ceiling,
    Wall,
    Partition,
    Glass,
    /// Jambs and lintels.
    Frame,
    ExitDoor,
    SectionDoor,
    ToiletDoor,
    RoomDoor,
    Spawn,
    Furniture(StationKind),
}

impl Look {
    /// Plain distinguishable colours, no art.
    pub fn color(self) -> Color {
        match self {
            Look::CorridorFloor => Color::srgb(0.42, 0.43, 0.45),
            Look::MainFloor => Color::srgb(0.52, 0.48, 0.42),
            Look::RoomFloor(id) => {
                let hue = (id as f32 * 0.618_034).fract() * 360.0;
                Color::hsl(hue, 0.35, 0.5)
            }
            Look::Ceiling => Color::srgb(0.62, 0.62, 0.6),
            Look::Wall => Color::srgb(0.82, 0.8, 0.74),
            Look::Partition => Color::srgb(0.5, 0.34, 0.2),
            Look::Glass => Color::srgba(0.25, 0.7, 1.0, 0.5),
            Look::Frame => Color::srgb(0.25, 0.25, 0.28),
            Look::ExitDoor => Color::srgb(0.75, 0.12, 0.1),
            Look::SectionDoor => Color::srgb(0.2, 0.45, 0.75),
            Look::ToiletDoor => Color::srgb(0.2, 0.6, 0.45),
            Look::RoomDoor => Color::srgb(0.55, 0.3, 0.65),
            Look::Spawn => Color::srgb(0.15, 0.5, 0.95),
            Look::Furniture(kind) => match kind {
                StationKind::Shelf => Color::srgb(0.45, 0.5, 0.58),
                StationKind::FuelShelf => Color::srgb(0.6, 0.42, 0.25),
                StationKind::MedicineShelf => Color::srgb(0.75, 0.85, 0.85),
                StationKind::SortingTable | StationKind::LabTable => Color::srgb(0.68, 0.7, 0.72),
                StationKind::Generator => Color::srgb(0.3, 0.45, 0.32),
                StationKind::Panel => Color::srgb(0.35, 0.36, 0.4),
                StationKind::Analyzer => Color::srgb(0.5, 0.58, 0.7),
                StationKind::CrateSpot => Color::srgb(0.55, 0.5, 0.3),
                StationKind::DropZone => Color::srgb(0.9, 0.75, 0.15),
                StationKind::Capsule => Color::srgb(0.45, 0.6, 0.66),
                StationKind::Console => Color::srgb(0.32, 0.4, 0.46),
                StationKind::MixTable => Color::srgb(0.7, 0.68, 0.6),
                StationKind::SerumRack => Color::srgb(0.75, 0.78, 0.8),
                StationKind::Centrifuge => Color::srgb(0.6, 0.64, 0.68),
                StationKind::InjectorStand => Color::srgb(0.8, 0.8, 0.78),
                _ => Color::srgb(0.4, 0.44, 0.44),
            },
        }
    }

    pub fn transparent(self) -> bool {
        self == Look::Glass
    }
}

/// Which shared mesh a block uses.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    /// Unit cube scaled to the block.
    Cube,
    /// The upright wedge of a cut corner, see [`StaticBox::corner`].
    Wedge([i8; 2]),
    /// Unit plane facing −Y at the block's height.
    CeilingPlane,
    /// Spawn marker: a flat cube, inspection mode only.
    Marker,
}

/// One block of the scene in world metres.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Block {
    pub look: Look,
    pub shape: Shape,
    pub min: Vec3,
    pub max: Vec3,
    /// Stands for a collider of stage 3.6 (and must match its box).
    pub solid: bool,
}

impl Block {
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) / 2.0
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// Transform of the shared unit mesh: scale is the block size (height 1 for planes).
    pub fn transform(&self) -> Transform {
        let size = self.size();
        Transform::from_translation(self.center()).with_scale(Vec3::new(
            size.x,
            if self.shape == Shape::CeilingPlane {
                1.0
            } else {
                size.y
            },
            size.z,
        ))
    }
}

fn floor_look(owner: Owner) -> Look {
    match owner {
        Owner::Room(id) => Look::RoomFloor(id),
        Owner::MainCorridor | Owner::Vestibule => Look::MainFloor,
        Owner::Corridor | Owner::Void => Look::CorridorFloor,
    }
}

fn block_of(b: &StaticBox, look: Look) -> Block {
    Block {
        look,
        shape: b.corner.map_or(Shape::Cube, Shape::Wedge),
        min: b.world_min(),
        max: b.world_max(),
        solid: true,
    }
}

/// Every block of the scene, in a fixed order: floors, ceilings, solid pieces and furniture,
/// decor, marks on the floor, spawns.
pub fn scene_plan(world: &WorldDescription) -> Vec<Block> {
    let mut out = Vec::new();
    for b in static_boxes(world) {
        let block = match b.kind {
            BoxKind::Floor => block_of(&b, floor_look(world.slabs[b.source as usize].owner)),
            BoxKind::Ceiling => {
                // The visible ceiling is the underside of the collider.
                let mut block = block_of(&b, Look::Ceiling);
                block.shape = Shape::CeilingPlane;
                block.max.y = block.min.y;
                block.solid = false;
                block
            }
            BoxKind::Wall | BoxKind::Chamfer => block_of(&b, Look::Wall),
            BoxKind::Partition => block_of(&b, Look::Partition),
            BoxKind::Glass => block_of(&b, Look::Glass),
            BoxKind::Jamb | BoxKind::Lintel => block_of(&b, Look::Frame),
            BoxKind::ExitDoor => block_of(&b, Look::ExitDoor),
            BoxKind::Station => {
                let s = world.standing().nth(b.source as usize).expect("its box");
                block_of(&b, Look::Furniture(s.kind))
            }
        };
        out.push(block);
    }
    for d in &world.decor {
        let r = d.footprint();
        out.push(Block {
            look: match d.kind {
                DecorKind::SectionDoor => Look::SectionDoor,
                DecorKind::ToiletDoor => Look::ToiletDoor,
                DecorKind::RoomDoor => Look::RoomDoor,
            },
            shape: Shape::Cube,
            min: world_point(r.x0, 0, r.y0),
            max: world_point(r.x1, d.top as i64, r.y1),
            solid: false,
        });
    }
    for s in world.stations.iter().filter(|s| !s.kind.solid()) {
        let r = s.footprint();
        out.push(Block {
            look: Look::Furniture(s.kind),
            shape: Shape::Cube,
            min: world_point(r.x0, 0, r.y0),
            max: world_point(r.x1, s.kind.size()[2] as i64, r.y1),
            solid: false,
        });
    }
    for s in &world.spawns {
        let c = world_point(s.x as i64, 0, s.y as i64);
        out.push(Block {
            look: Look::Spawn,
            shape: Shape::Marker,
            min: c + Vec3::new(-0.25, 0.0, -0.25),
            max: c + Vec3::new(0.25, 0.04, 0.25),
            solid: false,
        });
    }
    out
}

/// A fixed camera position for checking the scene; the same on every client.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Viewpoint {
    pub name: &'static str,
    pub eye: Vec3,
    pub target: Vec3,
    /// Inside the base at eye height (checked against walls and floor by tests).
    pub inside: bool,
}

/// Grid IDs of the rooms the inspection points look at (assets/server/rooms.json).
pub const LABORATORY: u8 = 3;
pub const BARRACKS: u8 = 5;
pub const CONTAINMENT: u8 = 7;
const EYE: f32 = 1.6;

pub fn outward(side: Side) -> Vec3 {
    match side {
        Side::MinX => Vec3::NEG_X,
        Side::MaxX => Vec3::X,
        Side::MinY => Vec3::NEG_Z,
        Side::MaxY => Vec3::Z,
    }
}

fn door_center(d: &DoorAnchor) -> Vec3 {
    world_point(d.x as i64, 0, d.y as i64)
}

/// The overview: the whole 64 × 64 m base from above at an angle.
pub fn overview() -> Viewpoint {
    Viewpoint {
        name: "Overview",
        eye: Vec3::new(0.0, 55.0, 48.0),
        target: Vec3::ZERO,
        inside: false,
    }
}

/// Is `p` on the floor of `owner` (or any floor for `None`) and at least `clear` metres
/// away from every solid block?
fn free(
    world: &WorldDescription,
    solids: &[Block],
    p: Vec3,
    owner: Option<Owner>,
    clear: f32,
) -> bool {
    let on_floor = world.slabs.iter().any(|s| {
        s.level == super::world::Level::Floor && owner.is_none_or(|o| o == s.owner) && {
            let (a, b) = (
                world_point(s.x0 as i64, 0, s.y0 as i64),
                world_point(s.x1 as i64, 0, s.y1 as i64),
            );
            p.x > a.x + clear && p.x < b.x - clear && p.z > a.z + clear && p.z < b.z - clear
        }
    });
    on_floor
        && solids.iter().all(|b| {
            p.x < b.min.x - clear
                || p.x > b.max.x + clear
                || p.z < b.min.z - clear
                || p.z > b.max.z + clear
                || p.y < b.min.y - clear
                || p.y > b.max.y + clear
        })
}

/// Does the segment `a → b` pass through the box `min..max` (slab method)?
pub fn segment_crosses(a: Vec3, b: Vec3, min: Vec3, max: Vec3) -> bool {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for i in 0..3 {
        if d[i].abs() < 1e-6 {
            if a[i] < min[i] || a[i] > max[i] {
                return false;
            }
        } else {
            let (mut near, mut far) = ((min[i] - a[i]) / d[i], (max[i] - a[i]) / d[i]);
            if near > far {
                std::mem::swap(&mut near, &mut far);
            }
            t0 = t0.max(near);
            t1 = t1.min(far);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// Nothing solid between `eye` and a point 0.3 m short of `target`.
pub fn line_of_sight(solids: &[Block], eye: Vec3, target: Vec3) -> bool {
    let end = target - (target - eye).normalize_or_zero() * 0.3;
    !solids
        .iter()
        .any(|b| b.solid && b.min.y >= 0.0 && segment_crosses(eye, end, b.min, b.max))
}

/// An eye `height` metres up, about `distance` from `from` (first in the direction `away`,
/// then the other 7 of 8 directions, then closer): on the floor of `owner`, clear of walls
/// and with a free line of sight to `target`. Falls back to `from`.
#[allow(clippy::too_many_arguments)]
fn place(
    world: &WorldDescription,
    solids: &[Block],
    from: Vec3,
    away: Vec3,
    distance: f32,
    owner: Owner,
    height: f32,
    target: Vec3,
) -> Vec3 {
    let first = if away.length_squared() > 1e-6 {
        away.with_y(0.0).normalize()
    } else {
        Vec3::X
    };
    for scale in [1.0, 0.75, 0.5] {
        for i in 0..8 {
            let dir = Quat::from_rotation_y(i as f32 * std::f32::consts::FRAC_PI_4) * first;
            let p = (from + dir * distance * scale).with_y(0.0);
            let eye = p.with_y(height);
            if free(world, solids, p, Some(owner), 0.4) && line_of_sight(solids, eye, target) {
                return eye;
            }
        }
    }
    from.with_y(height)
}

/// The 8 inspection points of stage 3.7, keys 1–8. A missing feature falls back to the overview.
pub fn viewpoints(world: &WorldDescription) -> Vec<Viewpoint> {
    let solids: Vec<Block> = scene_plan(world)
        .into_iter()
        .filter(|b| b.solid && b.min.y >= -0.01)
        .collect();
    let room = |id: u8| {
        world
            .rooms
            .iter()
            .find(|r| r.id == id)
            .map(|r| world_point(r.x as i64, 0, r.y as i64))
    };
    let lift = |p: Vec3| Vec3::new(p.x, EYE, p.z);
    let inside = |name, eye: Vec3, target: Vec3| Viewpoint {
        name,
        eye,
        target,
        inside: true,
    };
    let mut out = vec![overview()];

    // 2. The laboratory from inside, looking at its first doorway.
    out.push(match room(LABORATORY) {
        Some(c) => {
            let door = world
                .doors
                .iter()
                .find(|d| d.room == LABORATORY)
                .map(door_center);
            let target = door.unwrap_or(c + Vec3::X);
            let target = Vec3::new(target.x, 1.2, target.z);
            let eye = place(
                world,
                &solids,
                c,
                c - target,
                3.0,
                Owner::Room(LABORATORY),
                EYE,
                target,
            );
            inside("Laboratory", eye, target)
        }
        None => overview(),
    });

    // 3. The main exit from 6 m inside the corridor.
    out.push(
        match world.doors.iter().find(|d| d.kind == DoorKind::MainExit) {
            Some(d) => {
                let c = door_center(d);
                inside(
                    "Main corridor and exit",
                    lift(c - outward(d.side) * 6.0),
                    c + Vec3::Y * 1.2,
                )
            }
            None => overview(),
        },
    );

    // 4. The barracks from above eye height, looking down at the spawn markers.
    out.push(match room(BARRACKS) {
        Some(c) => {
            let spawns: Vec<Vec3> = world
                .spawns
                .iter()
                .filter(|s| s.room == BARRACKS)
                .take(8)
                .map(|s| world_point(s.x as i64, 0, s.y as i64))
                .collect();
            let target = if spawns.is_empty() {
                c
            } else {
                spawns.iter().sum::<Vec3>() / spawns.len() as f32
            };
            let eye = place(
                world,
                &solids,
                target,
                target - c,
                4.0,
                Owner::Room(BARRACKS),
                2.6,
                target,
            );
            inside("Barracks", eye, target)
        }
        None => overview(),
    });

    // 5. The containment chamber, looking at its glass.
    out.push(match room(CONTAINMENT) {
        Some(c) => {
            // The glass nearest to the chamber, seen from 3.5 m inside so its frame fits the view.
            let glass = solids
                .iter()
                .filter(|b| b.look == Look::Glass)
                .map(|b| b.center())
                .min_by(|a, b| a.distance_squared(c).total_cmp(&b.distance_squared(c)));
            let target = glass.unwrap_or(c + Vec3::X);
            let target = Vec3::new(target.x, 1.2, target.z);
            let eye = place(
                world,
                &solids,
                target,
                c - target,
                3.5,
                Owner::Room(CONTAINMENT),
                EYE,
                target,
            );
            inside("Containment", eye, target)
        }
        None => overview(),
    });

    // 6. A regular doorway from 3 m inside its room.
    out.push(
        match world.doors.iter().find(|d| d.kind == DoorKind::Regular) {
            Some(d) => {
                let c = door_center(d);
                inside(
                    "Doorway",
                    lift(c - outward(d.side) * 3.0),
                    c + Vec3::Y * 1.4,
                )
            }
            None => overview(),
        },
    );

    // 7. A chunk seam (every 16 m) crossing a floor, straight from above.
    let seam = world.slabs.iter().find_map(|s| {
        if s.level != super::world::Level::Floor {
            return None;
        }
        [16_000u32, 32_000, 48_000]
            .into_iter()
            .find(|&x| s.x0 < x && x < s.x1)
            .map(|x| world_point(x as i64, 0, ((s.y0 + s.y1) / 2) as i64))
    });
    out.push(match seam {
        Some(p) => Viewpoint {
            name: "Chunk seam",
            eye: p + Vec3::Y * 9.0,
            target: p + Vec3::Z * 0.01,
            inside: false,
        },
        None => overview(),
    });

    // 8. A decorative door from 2.5 m in front of it.
    out.push(match world.decor.first() {
        Some(d) => {
            let r = d.footprint();
            let c = world_point((r.x0 + r.x1) / 2, 0, (r.y0 + r.y1) / 2);
            let f = outward(d.face);
            inside("Decorative door", lift(c + f * 2.5), c + Vec3::Y * 1.0)
        }
        None => overview(),
    });
    debug_assert_eq!(out.len(), 8);
    out
}

/// For tests: is the viewpoint's eye on a floor and clear of every solid block?
pub fn viewpoint_is_clear(world: &WorldDescription, v: &Viewpoint) -> bool {
    let solids: Vec<Block> = scene_plan(world)
        .into_iter()
        .filter(|b| b.solid && b.min.y >= -0.01)
        .collect();
    free(world, &solids, v.eye, None, 0.2) && v.eye.y < CEILING_MM as f32 / 1000.0
}

/// Stage 3.8: side of the square area whose blocks of one look become one mesh, in metres
/// (the map's 16-cell chunk). Areas keep culling of what is off screen.
pub const BATCH_AREA_M: f32 = 16.0;

/// Stage 3.8: blocks of one look inside one area as one mesh (vertex data only; the client
/// makes the render mesh). Spawn markers are not batched: the inspection mode toggles them.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub look: Look,
    /// `az * areas_per_axis + ax`, see [`area_of`].
    pub area: u16,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// Blocks merged into this batch.
    pub blocks: usize,
}

/// The area of a point: areas are counted from the map's −X/−Z corner.
pub fn area_of(p: Vec3) -> u16 {
    let side = super::MAP_SIZE as f32 * super::MM_PER_CELL as f32 / 1000.0;
    let per_axis = (side / BATCH_AREA_M).ceil() as i32;
    let index = |v: f32| (((v + side / 2.0) / BATCH_AREA_M).floor() as i32).clamp(0, per_axis - 1);
    (index(p.z) * per_axis + index(p.x)) as u16
}

/// Faces of the unit cube: outward normal and corners, counter-clockwise seen from outside.
const CUBE_FACES: [([f32; 3], [[f32; 3]; 4]); 6] = [
    (
        [1.0, 0.0, 0.0],
        [
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 1.0, 1.0],
            [1.0, 0.0, 1.0],
        ],
    ),
    (
        [-1.0, 0.0, 0.0],
        [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
            [0.0, 1.0, 0.0],
        ],
    ),
    (
        [0.0, 1.0, 0.0],
        [
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0],
        ],
    ),
    (
        [0.0, -1.0, 0.0],
        [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
        ],
    ),
    (
        [0.0, 0.0, 1.0],
        [
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 1.0, 1.0],
        ],
    ),
    (
        [0.0, 0.0, -1.0],
        [
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
        ],
    ),
];

impl Batch {
    fn push_quad(&mut self, normal: [f32; 3], corners: [Vec3; 4]) {
        let base = self.positions.len() as u32;
        for c in corners {
            self.positions.push(c.to_array());
            self.normals.push(normal);
        }
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn push(&mut self, block: &Block) {
        self.blocks += 1;
        match block.shape {
            Shape::CeilingPlane => {
                let (a, b) = (block.min, block.max);
                let y = a.y;
                self.push_quad(
                    [0.0, -1.0, 0.0],
                    [
                        Vec3::new(a.x, y, a.z),
                        Vec3::new(b.x, y, a.z),
                        Vec3::new(b.x, y, b.z),
                        Vec3::new(a.x, y, b.z),
                    ],
                );
            }
            Shape::Wedge(corner) => {
                let p = wedge(corner).map(|p| block.center() + p * block.size());
                let (x, z) = (-corner[0] as f32, -corner[1] as f32);
                let slant = Vec3::new(-x, 0.0, -z).normalize();
                // The triangles at both ends are quads with a corner in the middle of the slant.
                let (low, high) = ((p[1] + p[2]) / 2.0, (p[4] + p[5]) / 2.0);
                for (normal, corners) in [
                    (slant, [p[1], p[2], p[5], p[4]]),
                    (Vec3::Z * z, [p[0], p[1], p[4], p[3]]),
                    (Vec3::X * x, [p[0], p[2], p[5], p[3]]),
                    (Vec3::Y, [p[3], p[4], high, p[5]]),
                    (Vec3::NEG_Y, [p[0], p[1], low, p[2]]),
                ] {
                    let [a, b, c, d] = corners;
                    let outward = (b - a).cross(c - a).dot(normal) > 0.0;
                    let corners = if outward { corners } else { [a, d, c, b] };
                    self.push_quad(normal.to_array(), corners);
                }
            }
            Shape::Cube | Shape::Marker => {
                let size = block.size();
                for (normal, corners) in CUBE_FACES {
                    self.push_quad(
                        normal,
                        corners.map(|c| block.min + Vec3::from_array(c) * size),
                    );
                }
            }
        }
    }

    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Stage 3.8: the scene plan grouped by look and area, in plan order.
pub fn batches(plan: &[Block]) -> Vec<Batch> {
    let mut out: Vec<Batch> = Vec::new();
    for block in plan.iter().filter(|b| b.shape != Shape::Marker) {
        let area = area_of(block.center());
        let i = match out
            .iter()
            .position(|b| b.look == block.look && b.area == area)
        {
            Some(i) => i,
            None => {
                out.push(Batch {
                    look: block.look,
                    area,
                    positions: Vec::new(),
                    normals: Vec::new(),
                    indices: Vec::new(),
                    blocks: 0,
                });
                out.len() - 1
            }
        };
        out[i].push(block);
    }
    out
}
