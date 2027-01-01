//! Last stage: textures of floors, walls and ceilings, built into the client.
//!
//! The batches of [`doppely::map::scene`] stay as they are, tests compare them with the
//! colliders. Here their faces are sorted by what covers them: a wall takes the covering of the
//! room it looks into, so one block can have different sides, cut where the owner of the floor
//! in front of it changes. Texture coordinates follow the world, 2 m a repeat, so neighbouring
//! blocks join without a seam.

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageSampler,
    ImageSamplerDescriptor, ImageType,
};
use bevy::mesh::{Indices, PrimitiveTopology};
use doppely::map::physics::{BoxKind, static_boxes};
use doppely::map::scene::{Batch, Look};
use doppely::map::world::{Level, Owner, WorldDescription, world_point};
use doppely::*;

use super::light::Glow;

/// Metres one repeat of a texture takes, along the floor and up the wall.
const REPEAT: f32 = 2.0;
const WALL: f32 = 3.0;
/// The light is worked out this often, metres.
const FINE: f32 = 0.5;
/// Of the texel sizes: a plain mean of four halves the picture.
const MIPS: u32 = 6;

macro_rules! coverings {
    ($($name:ident $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Covering { $($name),* }

        impl Covering {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name),*];

            fn file(self) -> &'static [u8] {
                match self {
                    $(Self::$name => include_bytes!(concat!("../../assets/surfaces/", $file, ".png"))),*
                }
            }
        }
    };
}

coverings! {
    FloorCorridor "variants/light/floor_corridor",
    FloorMain "variants/clean/floor_main",
    FloorClean "variants/light/floor_clean",
    FloorTechnical "variants/moderate/floor_technical",
    FloorLiving "variants/light/floor_living",
    FloorContainment "variants/moderate/floor_containment",
    WallCorridor "variants/moderate/wall_corridor",
    WallClean "variants/moderate/wall_clean",
    WallTechnical "variants/light/wall_technical",
    WallLiving "variants/moderate/wall_living",
    WallContainment "variants/light/wall_containment",
    Ceiling "variants/moderate/ceiling",
}

/// What a face is drawn with: a texture, possibly dyed with the colour of the look, or that
/// colour alone.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Finish {
    Covered(Covering),
    Dyed(Covering, Look),
    Plain(Look),
    /// Pipes along the ceiling, by number.
    Pipe(u8),
}

/// Floor and walls of a room (assets/server/rooms.json).
fn room(id: u8) -> (Covering, Covering) {
    use Covering::*;
    match id {
        // Laboratory, its storage, medical office.
        3 | 4 | 6 => (FloorClean, WallClean),
        // Exit, warehouse, engineering, generators.
        2 | 8 | 9 | 10 => (FloorTechnical, WallTechnical),
        7 => (FloorContainment, WallContainment),
        _ => (FloorLiving, WallLiving),
    }
}

fn wall(owner: Option<Owner>) -> Covering {
    match owner {
        Some(Owner::Room(id)) => room(id).1,
        _ => Covering::WallCorridor,
    }
}

/// Floors as rectangles of the world, to look up what a wall faces.
struct Floors(Vec<(Vec3, Vec3, Owner)>);

impl Floors {
    fn new(world: &WorldDescription) -> Self {
        let floors = world.slabs.iter().filter(|s| s.level == Level::Floor);
        Self(
            floors
                .map(|s| {
                    let min = world_point(s.x0 as i64, 0, s.y0 as i64);
                    (min, world_point(s.x1 as i64, 0, s.y1 as i64), s.owner)
                })
                .collect(),
        )
    }

    fn owner(&self, p: Vec3) -> Option<Owner> {
        (self.0.iter())
            .find(|(a, b, _)| p.x >= a.x && p.x < b.x && p.z >= a.z && p.z < b.z)
            .map(|&(.., owner)| owner)
    }
}

/// Faces with one finish.
#[derive(Default)]
pub struct Skin {
    pub positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    /// The light of the lamps, see [`Glow`].
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl Skin {
    /// `way` are the indices of the face, from its first corner on.
    fn push(&mut self, glow: &Glow, corners: [Vec3; 4], normal: Vec3, way: [u32; 6]) {
        let [a, b, c, d] = corners;
        let steps = |length: f32| (length / FINE).ceil().max(1.0) as u32;
        let (n, m) = (steps(a.distance(b)), steps(b.distance(c)));
        // The ends of cut corners are no rectangles and hidden in the floor and the ceiling.
        if (b - a - (c - d)).length() > 0.001 {
            let light = corners.map(|p| glow.at(p, normal));
            return self.tile(corners, light, normal, way);
        }
        let at =
            |x: u32, y: u32| a + (b - a) * (x as f32 / n as f32) + (d - a) * (y as f32 / m as f32);
        // Neighbouring tiles share their corners.
        let light: Vec<[f32; 4]> = (0..(n + 1) * (m + 1))
            .map(|i| glow.at(at(i % (n + 1), i / (n + 1)), normal))
            .collect();
        for i in 0..n * m {
            let (x, y) = (i % n, i / n);
            let ring = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)];
            let lit = ring.map(|(x, y)| light[(y * (n + 1) + x) as usize]);
            self.tile(ring.map(|(x, y)| at(x, y)), lit, normal, way);
        }
    }

    fn tile(&mut self, corners: [Vec3; 4], light: [[f32; 4]; 4], normal: Vec3, way: [u32; 6]) {
        let base = self.positions.len() as u32;
        for (p, light) in corners.into_iter().zip(light) {
            self.positions.push(p.to_array());
            self.normals.push(normal.to_array());
            self.colors.push(light);
            let uv = if normal.y.abs() > 0.5 {
                Vec2::new(p.x, p.z) / REPEAT
            } else {
                // To the right of whoever looks at it.
                let along = Vec3::Y.cross(normal);
                Vec2::new(p.dot(along) / REPEAT, 1.0 - p.y / WALL)
            };
            self.uvs.push(uv.to_array());
        }
        self.indices.extend(way.map(|i| base + i));
    }

    pub fn mesh(self) -> Mesh {
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
        .with_inserted_indices(Indices::U32(self.indices))
    }
}

/// Covers the batches of a map; in the order of the batches.
/// A vertical face projected onto its horizontal tangent and height.
#[derive(Clone, Copy)]
struct FaceRect {
    lo: Vec2,
    hi: Vec2,
}

impl FaceRect {
    fn subtract(self, other: Self, out: &mut Vec<Self>) {
        let a = self.lo.max(other.lo);
        let b = self.hi.min(other.hi);
        if (b - a).min_element() < 0.0005 {
            out.push(self);
            return;
        }
        for (lo, hi) in [
            (self.lo, Vec2::new(a.x, self.hi.y)),
            (Vec2::new(b.x, self.lo.y), self.hi),
            (Vec2::new(a.x, self.lo.y), Vec2::new(b.x, a.y)),
            (Vec2::new(a.x, b.y), Vec2::new(b.x, self.hi.y)),
        ] {
            if (hi - lo).min_element() > 0.0005 {
                out.push(Self { lo, hi });
            }
        }
    }
}

/// Trim only rendered vertical wall/frame faces. The collider layout stays identical.
/// Adjacent jambs and perpendicular walls can have overlapping or buried faces; a single
/// exposed surface must own each coplanar region rather than competing in the depth buffer.
fn exposed_faces(
    corners: [Vec3; 4],
    normal: Vec3,
    solids: &[(Vec3, Vec3)],
    claimed: &mut Vec<(Vec3, f32, FaceRect)>,
) -> Vec<[Vec3; 4]> {
    if normal.y.abs() > 0.01 || normal.x.abs().max(normal.z.abs()) < 0.999 {
        return vec![corners];
    }
    let along = Vec3::Y.cross(normal);
    let p = |v: Vec3| Vec2::new(v.dot(along), v.y);
    let plane = corners[0].dot(normal);
    let rect = FaceRect {
        lo: corners.iter().map(|&v| p(v)).reduce(Vec2::min).unwrap(),
        hi: corners.iter().map(|&v| p(v)).reduce(Vec2::max).unwrap(),
    };
    let mut parts = vec![rect];
    let mut remove = |r: FaceRect| {
        let mut next = Vec::new();
        for part in parts.drain(..) {
            part.subtract(r, &mut next);
        }
        parts = next;
    };
    for &(min, max) in solids {
        let n0 = min.dot(normal);
        let n1 = max.dot(normal);
        // Only a wall extending outward from this face hides it, not its own solid.
        if n0.min(n1) <= plane + 0.0005 && n0.max(n1) > plane + 0.0005 {
            remove(FaceRect {
                lo: p(min).min(p(max)),
                hi: p(min).max(p(max)),
            });
        }
    }
    for &(way, at, other) in claimed.iter() {
        if way == normal && (at - plane).abs() < 0.0005 {
            remove(other);
        }
    }
    let mut result = Vec::new();
    for part in parts {
        let vertices = corners.map(|v| {
            let from = p(v);
            let to = from.clamp(part.lo, part.hi);
            v + along * (to.x - from.x) + Vec3::Y * (to.y - from.y)
        });
        claimed.push((normal, plane, part));
        result.push(vertices);
    }
    result
}

pub fn cover(world: &WorldDescription, batches: &[Batch]) -> Vec<(Finish, Skin)> {
    let floors = Floors::new(world);
    let glow = Glow::new(world);
    let mut out = Vec::new();
    let solids: Vec<_> = static_boxes(world)
        .iter()
        .filter(|b| {
            b.corner.is_none()
                && matches!(
                    b.kind,
                    BoxKind::Wall | BoxKind::Partition | BoxKind::Jamb | BoxKind::Lintel
                )
        })
        .map(|b| (b.world_min(), b.world_max()))
        .collect();
    let mut claimed = Vec::new();
    // Prefer the visible door frame material when two coplanar regions overlap.
    let mut order: Vec<_> = batches.iter().collect();
    order.sort_by_key(|batch| batch.look != Look::Frame);
    for batch in order {
        let mut skins: Vec<(Finish, Skin)> = Vec::new();
        let mut push = |finish, corners, normal, way| {
            let i = (skins.iter().position(|(f, _)| *f == finish)).unwrap_or_else(|| {
                skins.push((finish, Skin::default()));
                skins.len() - 1
            });
            skins[i].1.push(&glow, corners, normal, way);
        };
        for (face, way) in batch.indices.chunks_exact(6).enumerate() {
            let first = face * 4;
            let corners: [Vec3; 4] =
                std::array::from_fn(|i| Vec3::from_array(batch.positions[first + i]));
            let normal = Vec3::from_array(batch.normals[first]);
            let way = std::array::from_fn(|i| way[i] - first as u32);
            let parts = if matches!(batch.look, Look::Wall | Look::Frame | Look::Partition) {
                exposed_faces(corners, normal, &solids, &mut claimed)
            } else {
                vec![corners]
            };
            for corners in parts {
                if matches!(batch.look, Look::Wall | Look::Frame) {
                    for (corners, owner) in cut(&floors, corners, normal) {
                        for (pipe, corners, normal) in pipes(corners, normal, owner) {
                            push(Finish::Pipe(pipe), corners, normal, [0, 1, 2, 0, 2, 3]);
                        }
                    }
                }
                match batch.look {
                    Look::CorridorFloor => push(
                        Finish::Covered(Covering::FloorCorridor),
                        corners,
                        normal,
                        way,
                    ),
                    Look::MainFloor => {
                        push(Finish::Covered(Covering::FloorMain), corners, normal, way)
                    }
                    Look::RoomFloor(id) => push(Finish::Covered(room(id).0), corners, normal, way),
                    Look::Ceiling => push(Finish::Covered(Covering::Ceiling), corners, normal, way),
                    Look::Wall | Look::Partition if normal.y.abs() < 0.5 => {
                        for (corners, owner) in cut(&floors, corners, normal) {
                            push(Finish::Covered(wall(owner)), corners, normal, way);
                        }
                    }
                    Look::Wall | Look::Partition => push(
                        Finish::Covered(Covering::WallCorridor),
                        corners,
                        normal,
                        way,
                    ),
                    Look::Frame
                    | Look::ExitDoor
                    | Look::SectionDoor
                    | Look::ToiletDoor
                    | Look::RoomDoor => push(
                        Finish::Dyed(Covering::WallContainment, batch.look),
                        corners,
                        normal,
                        way,
                    ),
                    look => push(Finish::Plain(look), corners, normal, way),
                }
            }
        }
        out.append(&mut skins);
    }
    out
}

/// Pipes under the ceiling of corridors and technical rooms: six sides each.
fn pipes(corners: [Vec3; 4], normal: Vec3, owner: Option<Owner>) -> Vec<(u8, [Vec3; 4], Vec3)> {
    let technical = match owner {
        Some(Owner::Room(id)) => matches!(room(id).1, Covering::WallTechnical),
        Some(Owner::Void) | None => false,
        Some(_) => true,
    };
    let (low, high) = corners
        .iter()
        .fold((corners[0], corners[0]), |(a, b), &p| (a.min(p), b.max(p)));
    if !technical || normal.y.abs() > 0.01 || high.y < 2.95 || low.y > 2.6 {
        return Vec::new();
    }
    let along = Vec3::Y.cross(normal);
    let at = corners.map(|p| p.dot(along));
    let (from, to) = (
        at.into_iter().fold(f32::MAX, f32::min),
        at.into_iter().fold(f32::MIN, f32::max),
    );
    let wall = corners[0].dot(normal);
    let mut out = Vec::new();
    // Number, height, distance from the wall and radius.
    for (pipe, height, off, radius) in [
        (0, 2.88, 0.1, 0.065),
        (1, 2.74, 0.075, 0.04),
        (2, 2.66, 0.06, 0.022),
        (1, 0.16, 0.05, 0.035),
        (2, 0.07, 0.04, 0.02),
    ] {
        if height - radius < low.y {
            continue;
        }
        let ring = |i: usize| {
            let turn = std::f32::consts::TAU * i as f32 / 6.0;
            (normal * turn.cos() + Vec3::Y * turn.sin(), turn)
        };
        for i in 0..6 {
            let ((one, _), (two, _)) = (ring(i), ring(i + 1));
            let middle = normal * (wall + off) + Vec3::Y * height;
            let place = |s: f32, way: Vec3| middle + along * s + way * radius;
            let mut side = [
                place(from, one),
                place(to, one),
                place(to, two),
                place(from, two),
            ];
            let way = (one + two).normalize();
            if (side[1] - side[0]).cross(side[3] - side[0]).dot(way) < 0.0 {
                side = [side[1], side[0], side[3], side[2]];
            }
            out.push((pipe, side, way));
        }
    }
    out
}

/// Cuts an upright face where the floor in front of it changes its owner.
fn cut(floors: &Floors, corners: [Vec3; 4], normal: Vec3) -> Vec<([Vec3; 4], Option<Owner>)> {
    let along = Vec3::Y.cross(normal);
    let at = corners.map(|p| p.dot(along));
    let (from, to) = (
        at.into_iter().fold(f32::MAX, f32::min),
        at.into_iter().fold(f32::MIN, f32::max),
    );
    let origin = corners[0] - along * at[0];
    let front = |s: f32| (origin + along * s + normal * 0.05).with_y(0.0);
    let mut marks = vec![from, to];
    // A cut corner looks into one place; straight walls run along an axis.
    if normal.x.abs() > 0.99 || normal.z.abs() > 0.99 {
        for (a, b, _) in &floors.0 {
            marks.extend(
                [a, b]
                    .map(|p| p.dot(along))
                    .into_iter()
                    .filter(|&s| s > from + 0.01 && s < to - 0.01),
            );
        }
        marks.sort_by(f32::total_cmp);
        marks.dedup_by(|a, b| (*a - *b).abs() < 0.001);
    }
    let mut parts: Vec<(f32, f32, Option<Owner>)> = Vec::new();
    for pair in marks.windows(2) {
        let owner = floors.owner(front((pair[0] + pair[1]) / 2.0));
        match parts.last_mut() {
            Some(last) if wall(last.2) == wall(owner) => last.1 = pair[1],
            _ => parts.push((pair[0], pair[1], owner)),
        }
    }
    (parts.into_iter())
        .map(|(a, b, owner)| {
            let part = std::array::from_fn(|i| corners[i] + along * (at[i].clamp(a, b) - at[i]));
            (part, owner)
        })
        .collect()
}

/// The picture with smaller copies of itself: sharp texels near by, no flicker far away.
fn picture(covering: Covering) -> Image {
    let mut image = Image::from_buffer(
        covering.file(),
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Nearest,
            min_filter: ImageFilterMode::Linear,
            mipmap_filter: ImageFilterMode::Linear,
            ..default()
        }),
        RenderAssetUsages::RENDER_WORLD,
    )
    .expect("a picture built into the client");
    let size = image.size();
    let (mut width, mut height) = (size.x as usize, size.y as usize);
    let mut data = image.data.take().expect("pixels");
    let mut from = 0;
    for _ in 1..MIPS {
        let (w, h) = (width / 2, height / 2);
        let small: Vec<u8> = (0..w * h * 4)
            .map(|i| {
                let (x, y, part) = (i / 4 % w * 2, i / 4 / w * 2, i % 4);
                let texel = |x: usize, y: usize| u32::from(data[from + (y * width + x) * 4 + part]);
                ((texel(x, y) + texel(x + 1, y) + texel(x, y + 1) + texel(x + 1, y + 1)) / 4) as u8
            })
            .collect();
        from = data.len();
        data.extend(small);
        (width, height) = (w, h);
    }
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = MIPS;
    image
}

/// Under white light.
pub fn color(finish: Finish) -> Color {
    match finish {
        Finish::Covered(_) => Color::WHITE,
        // The picture is dark by itself.
        Finish::Dyed(_, Look::Frame) => Color::linear_rgb(0.9, 0.9, 0.9),
        Finish::Dyed(_, look) => (look.color().to_linear() * 2.5).with_alpha(1.0).into(),
        // Seen through, not looked at.
        Finish::Plain(Look::Glass) => Color::srgba(0.55, 0.75, 0.8, 0.16),
        Finish::Plain(look) => look.color(),
        Finish::Pipe(0) => Color::srgb(0.3, 0.36, 0.35),
        Finish::Pipe(1) => Color::srgb(0.5, 0.27, 0.14),
        Finish::Pipe(_) => Color::srgb(0.1, 0.1, 0.11),
    }
}

pub fn material(finish: Finish, images: &mut Assets<Image>) -> StandardMaterial {
    let covering = match finish {
        Finish::Covered(covering) | Finish::Dyed(covering, _) => Some(covering),
        _ => None,
    };
    StandardMaterial {
        base_color: color(finish),
        base_color_texture: covering.map(|covering| images.add(picture(covering))),
        alpha_mode: match finish {
            Finish::Plain(look) if look.transparent() => AlphaMode::Blend,
            _ => AlphaMode::Opaque,
        },
        // The lamps are in the colours of the corners already.
        unlit: true,
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::map::scene::{batches, scene_plan};
    use doppely::map::world::Slab;

    #[test]
    fn pictures_have_all_their_sizes() {
        for &covering in Covering::ALL {
            let image = picture(covering);
            let size = image.size();
            assert!(
                size.x == 128 && (size.y == 128 || size.y == 192),
                "{covering:?}"
            );
            let whole: u32 = (0..MIPS).map(|i| (size.x >> i) * (size.y >> i) * 4).sum();
            assert_eq!(image.data.unwrap().len(), whole as usize);
        }
    }

    /// A wall between a corridor and two rooms: one covering behind, two in front.
    #[test]
    fn overlapping_wall_and_jamb_faces_are_drawn_only_once() {
        let face = |from, to| {
            [
                Vec3::new(from, 0.0, 0.0),
                Vec3::new(to, 0.0, 0.0),
                Vec3::new(to, 3.0, 0.0),
                Vec3::new(from, 3.0, 0.0),
            ]
        };
        let mut claimed = Vec::new();
        let solids = [(Vec3::new(1.5, 0.0, -0.1), Vec3::new(2.0, 3.0, 0.1))];
        let first = exposed_faces(face(0.0, 1.0), Vec3::Z, &solids, &mut claimed);
        let next = exposed_faces(face(0.5, 3.0), Vec3::Z, &solids, &mut claimed);
        let area = |faces: &Vec<[Vec3; 4]>| {
            faces
                .iter()
                .map(|q| (q[1] - q[0]).cross(q[3] - q[0]).length())
                .sum::<f32>()
        };
        assert!((area(&first) - 3.0).abs() < 0.001);
        assert!((area(&next) - 4.5).abs() < 0.001);
        assert!(next.len() == 2);
    }

    #[test]
    fn walls_look_like_what_they_face() {
        let slab = |owner, x0, y0, x1, y1| Slab {
            level: Level::Floor,
            owner,
            x0,
            y0,
            x1,
            y1,
        };
        let world = WorldDescription {
            slabs: vec![
                slab(Owner::Corridor, 30_000, 30_000, 34_000, 31_000),
                slab(Owner::Room(3), 30_000, 31_000, 32_000, 34_000),
                slab(Owner::Room(10), 32_000, 31_000, 34_000, 34_000),
            ],
            ..default()
        };
        let floors = Floors::new(&world);
        let face = |y: i64, side: f32| {
            let [a, b] = [30_000, 34_000].map(|x| world_point(x, 0, y));
            let corners = [a, b, b + Vec3::Y * 3.0, a + Vec3::Y * 3.0];
            cut(&floors, corners, Vec3::Z * side)
        };
        let coverings = |parts: &[([Vec3; 4], Option<Owner>)]| -> Vec<Covering> {
            parts.iter().map(|(_, owner)| wall(*owner)).collect()
        };
        assert_eq!(coverings(&face(30_900, -1.0)), [Covering::WallCorridor]);
        let mut rooms = coverings(&face(31_100, 1.0));
        rooms.sort_by_key(|c| *c as u8);
        assert_eq!(rooms, [Covering::WallClean, Covering::WallTechnical]);
        let width: f32 = (face(31_100, 1.0).iter())
            .map(|(c, _)| c[0].distance(c[1]))
            .sum();
        assert!((width - 4.0).abs() < 1e-3);
        // Everything of the plan is drawn, and nothing beside it.
        let merged = batches(&scene_plan(&world));
        let area = |positions: &[[f32; 3]]| -> f32 {
            (positions.chunks_exact(4))
                .map(|c| {
                    let [a, b, c, d] = std::array::from_fn(|i| Vec3::from_array(c[i]));
                    ((c - a).cross(d - b)).length() / 2.0
                })
                .sum()
        };
        let skins = cover(&world, &merged);
        let drawn: f32 = skins.iter().map(|(_, s)| area(&s.positions)).sum();
        let planned: f32 = merged.iter().map(|b| area(&b.positions)).sum();
        assert!(
            (drawn - planned).abs() < 0.01 * planned,
            "{drawn} {planned}"
        );
    }
}
