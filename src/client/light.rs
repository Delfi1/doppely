//! Last stage: lamps of the base.
//!
//! What does not move is lit once, when the map is built: [`Glow::at`] gives every corner of a
//! floor, wall or ceiling its light, with the shadows of walls and furniture. That costs nothing
//! while playing and lamps do not shine through walls. What moves — people, things, models — gets
//! point lights without shadows from the same lamps.
//!
//! All of it follows from the map alone, so every window shows the same light.

use doppely::day::Day;
use doppely::map::physics::{BoxKind, static_boxes};
use doppely::map::stations::room;
use doppely::map::world::{Level, Owner, WorldDescription, world_point};
use doppely::work::ray_box;

use super::models::{self, Models};
use super::scene::{SceneAssets, SceneItem, SceneSource, WorldCamera};
use super::*;

/// Under the ceiling, metres.
const HANG: f32 = 2.86;
/// Lamps do not reach further.
const REACH: f32 = 10.0;
/// Between two lamps of a room and of a corridor.
const ROOM_STEP: f32 = 4.6;
const CORRIDOR_STEP: f32 = 5.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    pub at: Vec3,
    /// Linear colour times strength.
    pub color: Vec3,
    /// Its tubes run along X.
    pub along_x: bool,
    /// Broken: it hangs there and gives nothing.
    pub dead: bool,
}

fn tone(owner: Owner) -> Vec3 {
    match owner {
        // Cold and clean.
        Owner::Room(room::LABORATORY | room::STORAGE | room::MEDICAL) => Vec3::new(0.82, 0.97, 1.0),
        Owner::Room(room::CONTAINMENT) => Vec3::new(1.0, 0.3, 0.22),
        // Where people live it is warm.
        Owner::Room(room::BARRACKS | room::RECREATION) => Vec3::new(1.0, 0.72, 0.42) * 1.1,
        Owner::Room(room::GENERATOR | room::ENGINEERING) => Vec3::new(1.0, 0.68, 0.36),
        Owner::Room(room::COMMS | room::SECURITY) => Vec3::new(0.62, 0.95, 0.86) * 0.85,
        Owner::Room(_) => Vec3::new(1.0, 0.86, 0.64) * 0.9,
        Owner::MainCorridor | Owner::Vestibule => Vec3::new(1.0, 0.93, 0.8) * 0.9,
        _ => Vec3::new(0.72, 0.92, 0.86) * 0.75,
    }
}

/// The same number for the same place on every computer.
fn chance(at: Vec3) -> u32 {
    let (x, z) = ((at.x * 10.0).round() as i32, (at.z * 10.0).round() as i32);
    let mixed = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
    (mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D) >> 16
}

pub fn lamps(world: &WorldDescription) -> Vec<Lamp> {
    let mut spaces: Vec<(Owner, Vec3, Vec3)> = Vec::new();
    for slab in world.slabs.iter().filter(|s| s.level == Level::Floor) {
        let min = world_point(slab.x0 as i64, 0, slab.y0 as i64);
        let max = world_point(slab.x1 as i64, 0, slab.y1 as i64);
        let known = (spaces.iter_mut())
            .find(|(owner, ..)| *owner == slab.owner && matches!(owner, Owner::Room(_)));
        match known {
            Some((_, a, b)) => (*a, *b) = (a.min(min), b.max(max)),
            None => spaces.push((slab.owner, min, max)),
        }
    }
    let mut out: Vec<Lamp> = Vec::new();
    for (owner, min, max) in spaces {
        let size = max - min;
        let inside = matches!(owner, Owner::Room(_));
        let step = if inside { ROOM_STEP } else { CORRIDOR_STEP };
        let count = |length: f32| (length / step).round().max(1.0) as u32;
        let (nx, nz) = (count(size.x), count(size.z));
        for i in 0..nx * nz {
            let part = |i: u32, n: u32| (i as f32 + 0.5) / n as f32;
            let at = min + size * Vec3::new(part(i % nx, nx), 0.0, part(i / nx, nz));
            let at = at.with_y(HANG);
            // Corridors are cut into many pieces: not every one needs a lamp of its own.
            if !inside && (out.iter()).any(|lamp| lamp.at.distance(at) < CORRIDOR_STEP * 0.62) {
                continue;
            }
            out.push(Lamp {
                at,
                color: tone(owner),
                along_x: size.x >= size.z,
                dead: !inside && chance(at) % 6 == 0,
            });
        }
    }
    out
}

/// What is left where no lamp reaches.
const DUSK: Vec3 = Vec3::new(0.12, 0.135, 0.15);
const DARK_DUSK: Vec3 = Vec3::new(0.075, 0.085, 0.095);

pub(super) fn dark_requested() -> bool {
    !(doppely::perf::enabled() && std::env::args_os().any(|a| a == "--perf-light-reference"))
}

/// The light of all lamps on what stands still.
pub struct Glow {
    /// With the boxes that can stand between it and something it reaches.
    lamps: Vec<(Lamp, Vec<(Vec3, Vec3)>)>,
    dusk: Vec3,
    bounce: f32,
    blocked_bounce: f32,
}

impl Glow {
    pub fn new(world: &WorldDescription) -> Self {
        let mut boxes: Vec<(Vec3, Vec3)> = (static_boxes(world).iter())
            .filter(|b| {
                let through = matches!(b.kind, BoxKind::Floor | BoxKind::Ceiling | BoxKind::Glass);
                !through && b.corner.is_none()
            })
            // A little smaller: a face does not lie in its own shadow.
            .map(|b| {
                let skin = Vec3::splat(0.02);
                (b.world_min() + skin, b.world_max() - skin)
            })
            .collect();
        // Walls first: behind one of them nothing else matters.
        boxes.sort_by(|a, b| b.1.y.total_cmp(&a.1.y));
        let near = |lamp: &Lamp| {
            (boxes.iter().copied())
                .filter(|&(min, max)| lamp.at.distance(lamp.at.clamp(min, max)) < REACH)
                .collect()
        };
        let dark = dark_requested();
        Self {
            dusk: if dark { DARK_DUSK } else { DUSK },
            bounce: if dark { 0.065 } else { 0.10 },
            blocked_bounce: if dark { 0.022 } else { 0.035 },
            lamps: (lamps(world).into_iter())
                .filter(|lamp| !lamp.dead)
                .map(|lamp| {
                    let near = near(&lamp);
                    (lamp, near)
                })
                .collect(),
        }
    }

    /// Linear colour of the light on a face.
    pub fn at(&self, p: Vec3, normal: Vec3) -> [f32; 4] {
        // Never quite black.
        let mut light = self.dusk;
        let from = p + normal * 0.06;
        for (lamp, boxes) in &self.lamps {
            let way = lamp.at - from;
            let far = way.length();
            if far > REACH {
                continue;
            }
            let edge = 1.0 - (far / REACH).powi(4);
            // The lamp shines down: pools of light with dusk between them.
            let down = (way.y / far.max(0.01)).max(0.0);
            let strength = edge * edge * 7.2 / (1.0 + far * far * 0.42);
            // Straight on it, and what the room throws back.
            let straight = way.dot(normal).max(0.0) / far.max(0.01);
            let gained = strength * (0.95 * straight * down * down * down + self.bounce);
            if gained < 0.01 {
                continue;
            }
            // Behind furniture it is dim, not dark: walls and ceiling still shine on it. Behind a
            // wall nothing arrives.
            let mut part = gained;
            for &(min, max) in boxes {
                if ray_box(from, way, min, max).is_some_and(|t| t < 1.0) {
                    part = if max.y > 2.9 {
                        0.0
                    } else {
                        strength * self.blocked_bounce
                    };
                    if part == 0.0 {
                        break;
                    }
                }
            }
            light += lamp.color * part;
        }
        // Dirt and less light where walls meet the floor and the ceiling.
        if normal.y.abs() < 0.5 {
            let corner = p.y.min(3.0 - p.y).clamp(0.0, 0.75) / 0.75;
            light *= 0.72 + 0.28 * corner;
        }
        [light.x, light.y, light.z, 1.0]
    }
}

pub struct LightPlugin;

impl Plugin for LightPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                hang.run_if(models::settled).after(super::scene::sync_scene),
                dim,
                haze,
                turn_fans,
            ),
        );
    }
}

/// Light for what moves; `full` is what it gives with electricity.
#[derive(Component)]
struct Bulb {
    full: Color,
}

/// The tubes of the lamps that work and the rays under them: gone without electricity.
#[derive(Component)]
struct Tube;

const BULB: f32 = 150_000.0;
/// Spatial index of only the lights whose visible shafts can reach a particle.
/// The grid is built once per map. A particle checks a local list of lamps,
// not every lamp or box in the base.
pub struct DustLights {
    glow: Glow,
    cells: std::collections::HashMap<IVec2, Vec<usize>>,
}
fn dust_cell(p: Vec3) -> IVec2 {
    (p.xz() / 2.0).floor().as_ivec2()
}

// Match the outermost shell in air::rays: rectangular tube widening down to
// 2.5 m below the fixture, fading at its edges and along its length.
fn shaft_light(lamp: &Lamp, at: Vec3) -> f32 {
    let down = (2.88 - at.y) / 2.5;
    if !(0.0..1.0).contains(&down) {
        return 0.0;
    }
    let long = 0.58 + 0.62 * down;
    let wide = 0.13 + 0.75 * down;
    let local = (at - lamp.at).abs();
    let (a, b) = if lamp.along_x {
        (local.x, local.z)
    } else {
        (local.z, local.x)
    };
    let side = (1.0 - (a / long).max(b / wide)).clamp(0.0, 1.0);
    if side == 0.0 {
        return 0.0;
    }
    let edge = side * side * (3.0 - 2.0 * side);
    let axial = if down < 0.35 {
        1.0 - 0.5 * down / 0.35
    } else if down < 0.7 {
        0.5 - 0.34 * (down - 0.35) / 0.35
    } else {
        0.16 * (1.0 - down) / 0.3
    };
    edge * axial
}
impl DustLights {
    pub fn new(world: &WorldDescription) -> Self {
        Self::from_glow(Glow::new(world))
    }
    fn from_glow(glow: Glow) -> Self {
        let mut cells = std::collections::HashMap::<IVec2, Vec<usize>>::new();
        for (i, (lamp, _)) in glow.lamps.iter().enumerate() {
            let min = dust_cell(lamp.at - Vec3::splat(1.25));
            let max = dust_cell(lamp.at + Vec3::splat(1.25));
            for x in min.x..=max.x {
                for y in min.y..=max.y {
                    cells.entry(IVec2::new(x, y)).or_default().push(i);
                }
            }
        }
        Self { glow, cells }
    }
    pub fn at(&self, p: Vec3) -> f32 {
        let Some(indices) = self.cells.get(&dust_cell(p)) else {
            return 0.0;
        };
        let mut light = 0.0f32;
        for &i in indices {
            let (lamp, boxes) = &self.glow.lamps[i];
            let brightness = shaft_light(lamp, p);
            if brightness <= light {
                continue;
            }
            let way = lamp.at - p;
            if boxes
                .iter()
                .any(|&(min, max)| ray_box(p, way, min, max).is_some_and(|t| t < 0.98))
            {
                continue;
            }
            light = brightness;
        }
        light
    }
}

/// Of the emergency light.
const RED: Color = Color::linear_rgb(1.0, 0.12, 0.08);

#[allow(clippy::too_many_arguments)]
fn hang(
    source: Res<SceneSource>,
    models: Res<Models>,
    mut done: Local<Option<u32>>,
    mut looks: Local<Option<[Handle<StandardMaterial>; 4]>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut commands: Commands,
) {
    let generation = source.key.map(|key| key.0);
    if *done == generation {
        return;
    }
    *done = generation;
    let (Some(generation), Some(world)) = (generation, &source.world) else {
        return;
    };
    let tag = SceneItem { generation };
    let [lit, out, red, screen] = looks
        .get_or_insert_with(|| {
            [
                Color::srgb(1.0, 0.98, 0.92),
                Color::srgb(0.12, 0.12, 0.12),
                Color::srgb(0.85, 0.1, 0.06),
                Color::srgb(0.42, 0.66, 0.6),
            ]
            .map(|base_color| {
                materials.add(StandardMaterial {
                    base_color,
                    unlit: true,
                    ..default()
                })
            })
        })
        .clone();
    for (thing, at, looks) in trinkets(world) {
        // The models look along +Z and stand on the middle of their base.
        let turn = Quat::from_rotation_y(f32::atan2(looks.x, looks.z));
        let place = Transform::from_translation(at).with_rotation(turn);
        let root = commands.spawn((place, Visibility::default(), tag)).id();
        if thing.0 == "cei_fan" {
            commands.entity(root).insert(Fan);
        }
        for piece in models.get(thing.0).unwrap_or_default() {
            let material = match (piece.paint.as_str(), thing.0) {
                ("tint", "pip_alarm") => red.clone(),
                ("lamp", _) => lit.clone(),
                ("screen", _) => screen.clone(),
                _ => piece.material.clone(),
            };
            commands.spawn((
                Mesh3d(piece.mesh.clone()),
                MeshMaterial3d(material),
                piece.at,
                ChildOf(root),
            ));
        }
    }
    let shining = lamps(world);
    let (look, everywhere) = air::ray_look();
    commands.spawn((
        Mesh3d(meshes.add(air::rays(&shining))),
        MeshMaterial3d(materials.add(look)),
        Transform::IDENTITY,
        everywhere,
        Tube,
        tag,
    ));
    for lamp in shining {
        let turn = if lamp.along_x {
            0.0
        } else {
            std::f32::consts::FRAC_PI_2
        };
        let place = Transform::from_translation(lamp.at.with_y(3.0 - 0.12))
            .with_rotation(Quat::from_rotation_y(turn));
        let root = commands.spawn((place, Visibility::default(), tag)).id();
        for piece in models.get("fix_lamp").unwrap_or_default() {
            let shines = piece.paint == "lamp";
            let material = match (shines, lamp.dead) {
                (false, _) => piece.material.clone(),
                (true, false) => lit.clone(),
                (true, true) => out.clone(),
            };
            let mut part = commands.spawn((
                Mesh3d(piece.mesh.clone()),
                MeshMaterial3d(material),
                piece.at,
                ChildOf(root),
            ));
            if shines && !lamp.dead {
                part.insert(Tube);
            }
        }
        if !lamp.dead {
            let full = Color::linear_rgb(lamp.color.x, lamp.color.y, lamp.color.z);
            commands.spawn((
                PointLight {
                    color: full,
                    intensity: BULB,
                    range: REACH * 0.8,
                    shadow_maps_enabled: false,
                    ..default()
                },
                // Lower than the tubes: whoever stands under it is lit from the side too.
                Transform::from_translation(lamp.at - Vec3::Y * 0.25),
                Bulb { full },
                tag,
            ));
        }
    }
}

/// A thing without a body. Model, its lower edge and its size: width, depth and height, metres.
/// Where it belongs: rooms, [`CORRIDOR`], or anywhere when there are none.
struct Trinket(&'static str, f32, [f32; 3], &'static [u8]);

/// Stands for corridors among the numbers of rooms.
const CORRIDOR: u8 = 0;
const TECHNICAL: &[u8] = &[
    CORRIDOR,
    room::ENGINEERING,
    room::GENERATOR,
    room::WAREHOUSE,
    room::EXIT,
    room::CONTAINMENT,
    room::COMMS,
];
const CLEAN: &[u8] = &[room::LABORATORY, room::STORAGE, room::MEDICAL];
const HOME: &[u8] = &[room::BARRACKS, room::RECREATION];

const ON_WALLS: [Trinket; 27] = [
    // Of one or two rooms: they say where one is.
    Trinket(
        "wal_whiteboard",
        1.0,
        [1.5, 0.08, 1.0],
        &[room::LABORATORY, room::SECURITY],
    ),
    Trinket(
        "wal_samples",
        1.2,
        [1.2, 0.2, 0.7],
        &[room::LABORATORY, room::STORAGE],
    ),
    Trinket(
        "wal_med_cabinet",
        1.1,
        [0.8, 0.2, 0.8],
        &[room::MEDICAL, room::BARRACKS],
    ),
    Trinket("wal_eye_chart", 1.1, [0.5, 0.03, 0.9], &[room::MEDICAL]),
    Trinket("wal_xray", 1.2, [0.9, 0.1, 0.65], &[room::MEDICAL]),
    Trinket(
        "wal_tv",
        1.75,
        [0.9, 0.28, 0.6],
        &[room::RECREATION, room::SECURITY],
    ),
    Trinket(
        "wal_darts",
        1.45,
        [0.5, 0.08, 0.5],
        &[room::RECREATION, room::BARRACKS],
    ),
    Trinket(
        "wal_coats",
        1.0,
        [1.1, 0.22, 1.0],
        &[room::BARRACKS, room::EXIT],
    ),
    Trinket(
        "wal_tools",
        1.1,
        [1.3, 0.14, 0.8],
        &[room::ENGINEERING, room::GENERATOR],
    ),
    Trinket(
        "wal_keys",
        1.25,
        [0.6, 0.1, 0.6],
        &[room::SECURITY, room::WAREHOUSE],
    ),
    Trinket(
        "wal_rules",
        1.0,
        [0.8, 0.04, 1.1],
        &[room::CONTAINMENT, room::BARRACKS, room::EXIT],
    ),
    Trinket(
        "pip_gauges",
        1.0,
        [0.8, 0.16, 0.9],
        &[room::GENERATOR, room::CONTAINMENT, room::ENGINEERING],
    ),
    // Everywhere of their sort.
    Trinket("pip_riser_a", 0.0, [0.9, 0.22, 2.6], TECHNICAL),
    Trinket("pip_riser_b", 0.0, [0.5, 0.2, 2.6], &[]),
    Trinket("pip_valves", 0.45, [1.9, 0.24, 0.8], TECHNICAL),
    Trinket("pip_cables", 1.95, [1.8, 0.14, 0.5], TECHNICAL),
    Trinket("pip_duct", 2.12, [1.9, 0.32, 0.42], &[]),
    Trinket("pip_radiator", 0.12, [1.2, 0.16, 0.7], &[]),
    Trinket(
        "pip_shelf",
        1.45,
        [1.2, 0.28, 0.45],
        &[
            room::LABORATORY,
            room::STORAGE,
            room::MEDICAL,
            room::BARRACKS,
            room::RECREATION,
            room::ENGINEERING,
            room::COMMS,
        ],
    ),
    Trinket("pip_alarm", 2.15, [0.3, 0.18, 0.35], &[]),
    Trinket("wal_speaker", 2.15, [0.35, 0.25, 0.35], &[]),
    Trinket("fix_extinguisher", 0.75, [0.3, 0.2, 0.75], &[]),
    Trinket("fix_poster_a", 1.15, [0.6, 0.03, 0.85], &[]),
    Trinket("fix_vent", 1.95, [0.9, 0.08, 0.6], &[]),
    Trinket("fix_fuse_box", 1.0, [0.6, 0.16, 0.85], TECHNICAL),
    Trinket("fix_poster_b", 1.2, [1.1, 0.05, 0.75], &[]),
    Trinket("fix_hose", 0.9, [0.75, 0.2, 0.85], &[]),
];

const ON_FLOORS: [Trinket; 4] = [
    Trinket(
        "flo_papers",
        0.0,
        [0.9, 0.7, 0.012],
        &[
            room::LABORATORY,
            room::MEDICAL,
            room::SECURITY,
            room::COMMS,
            room::RECREATION,
        ],
    ),
    Trinket("flo_grate", 0.0, [1.2, 0.8, 0.02], TECHNICAL),
    Trinket(
        "flo_cables",
        0.0,
        [1.6, 1.0, 0.04],
        &[
            room::GENERATOR,
            room::ENGINEERING,
            room::COMMS,
            room::CONTAINMENT,
            room::LABORATORY,
        ],
    ),
    Trinket("flo_drain", 0.0, [0.5, 0.5, 0.015], CLEAN),
];

const ON_CEILINGS: [Trinket; 2] = [
    Trinket("cei_fan", 2.65, [1.2, 1.2, 0.35], HOME),
    Trinket(
        "cei_duct",
        2.7,
        [2.2, 0.5, 0.3],
        &[
            CORRIDOR,
            room::ENGINEERING,
            room::GENERATOR,
            room::WAREHOUSE,
            room::CONTAINMENT,
            room::LABORATORY,
            room::COMMS,
            room::EXIT,
            room::STORAGE,
        ],
    ),
];

impl Trinket {
    fn belongs(&self, place: u8) -> bool {
        self.3.is_empty() || self.3.contains(&place)
    }
}

/// What it is, the middle of its base and the way its face looks.
type Hung = (&'static Trinket, Vec3, Vec3);

fn place_of(owner: Owner) -> Option<u8> {
    match owner {
        Owner::Room(id) => Some(id),
        Owner::Void => None,
        _ => Some(CORRIDOR),
    }
}

/// Boxes of what already stands somewhere.
fn standing(world: &WorldDescription) -> Vec<(Vec3, Vec3)> {
    let mut taken: Vec<(Vec3, Vec3)> = (world.standing())
        .map(|s| {
            let r = s.footprint();
            let top = if s.kind.solid() { s.kind.size()[2] } else { 20 };
            (
                world_point(r.x0, 0, r.y0),
                world_point(r.x1, top.into(), r.y1),
            )
        })
        .collect();
    // Door panels keep their walls to themselves.
    taken.extend(world.decor.iter().map(|d| {
        let r = d.footprint();
        (world_point(r.x0, 0, r.y0), world_point(r.x1, 3000, r.y1))
    }));
    taken
}

/// Whether nothing of `taken` comes nearer than `air` to the box.
fn is_free(taken: &[(Vec3, Vec3)], low: Vec3, high: Vec3, air: f32) -> bool {
    (taken.iter()).all(|&(min, max)| (low.max(min) - high.min(max)).max_element() > air)
}

/// On the walls, all along them.
fn on_walls(world: &WorldDescription) -> Vec<Hung> {
    let walls: Vec<_> = (static_boxes(world).iter())
        .filter(|b| {
            matches!(
                b.kind,
                BoxKind::Wall | BoxKind::Partition | BoxKind::Chamfer
            )
        })
        .map(|b| (b.world_min(), b.world_max(), b.corner.is_some()))
        .collect();
    // Thin walls and door jambs may stand across a wall between the two ends that are checked.
    let solid: Vec<_> = (static_boxes(world).iter())
        .filter(|b| {
            matches!(
                b.kind,
                BoxKind::Wall | BoxKind::Partition | BoxKind::Jamb | BoxKind::Chamfer
            )
        })
        .map(|b| (b.world_min(), b.world_max()))
        .collect();
    let mut taken = standing(world);
    // The plane of a whole wall straight ahead, no further than this.
    let ahead = |from: Vec3, way: Vec3| {
        (walls.iter())
            .filter_map(|&(min, max, cut)| Some((ray_box(from, way, min, max)?, min, max, cut)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|&(t, min, max, cut)| t <= 1.0 && !cut && min.y < 0.1 && max.y > 2.9)
            .map(|(t, ..)| t)
    };
    let mut out: Vec<Hung> = Vec::new();
    for slab in world.slabs.iter().filter(|s| s.level == Level::Floor) {
        let Some(place) = place_of(slab.owner) else {
            continue;
        };
        let min = world_point(slab.x0 as i64, 1500, slab.y0 as i64);
        let max = world_point(slab.x1 as i64, 1500, slab.y1 as i64);
        let (middle, half) = ((min + max) / 2.0, (max - min) / 2.0);
        for out_of in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
            let along = Vec3::Y.cross(out_of);
            let length = along.abs().dot(half) * 2.0;
            for i in 0..(length * 2.0) as u32 {
                let off = i as f32 / 2.0 + 0.25 - length / 2.0;
                let from = middle + out_of * (out_of.abs().dot(half) - 0.4) + along * off;
                let lot = chance(from + out_of) as usize;
                // Some of the wall stays bare.
                if lot % 7 == 0 {
                    continue;
                }
                let Some(t) = ahead(from, out_of) else {
                    continue;
                };
                let at = (from + out_of * t).with_y(0.0);
                let fits = |thing: &&'static Trinket| {
                    let Trinket(_, low, size, _) = **thing;
                    let side = along * (size[0] / 2.0 + 0.1);
                    let same = [-side, side].into_iter().all(|side| {
                        ahead(from + side, out_of).is_some_and(|u| (u - t).abs() < 0.01)
                    });
                    let deep = at - out_of * size[1];
                    let (a, b) = (
                        (at - side.abs()).min(deep - side.abs()),
                        at.max(deep) + side.abs(),
                    );
                    // The same thing again only out of sight of the first.
                    let apart = if place == CORRIDOR { 8.0 } else { 5.5 };
                    thing.belongs(place)
                        && same
                        && is_free(&taken, a.with_y(low), b.with_y(low + size[2]), 0.04)
                        && is_free(&solid, a.with_y(low), b.with_y(low + size[2]), -0.02)
                        && (out.iter()).all(|(other, p, _)| {
                            other.0 != thing.0 || p.with_y(0.0).distance(at) > apart
                        })
                };
                // What only this room has comes first, now and then.
                let own = ON_WALLS.iter().filter(|t| (1..4).contains(&t.3.len()));
                let turn = lot / 7 % ON_WALLS.len();
                let any = ON_WALLS.iter().cycle().skip(turn).take(ON_WALLS.len());
                let first = usize::from(lot % 3 != 0) * ON_WALLS.len();
                let Some(thing) = own.take(first).chain(any).find(fits) else {
                    continue;
                };
                let Trinket(_, low, size, _) = *thing;
                let side = along.abs() * (size[0] / 2.0 + 0.08);
                let deep = at - out_of * size[1];
                taken.push((
                    (at.min(deep) - side).with_y(low),
                    (at.max(deep) + side).with_y(low + size[2]),
                ));
                out.push((thing, (at - out_of * size[1] / 2.0).with_y(low), -out_of));
            }
        }
    }
    out
}

/// On floors and ceilings: `things` somewhere in their rooms, `every` so many square metres.
fn scattered(
    world: &WorldDescription,
    things: &'static [Trinket],
    every: f32,
    mut taken: Vec<(Vec3, Vec3)>,
) -> Vec<Hung> {
    let mut out: Vec<Hung> = Vec::new();
    for slab in world.slabs.iter().filter(|s| s.level == Level::Floor) {
        let Some(place) = place_of(slab.owner) else {
            continue;
        };
        let min = world_point(slab.x0 as i64, 0, slab.y0 as i64);
        let max = world_point(slab.x1 as i64, 0, slab.y1 as i64);
        let size = max - min;
        let mut left = (size.x * size.z / every).ceil() as usize;
        for i in 0..60u32 {
            let spot = |salt: u32| {
                let salt = Vec3::new(i as f32 * 1.3, 0.0, salt as f32 * 77.1);
                chance(min + salt) as f32 / 65536.0
            };
            let at = min + size * Vec3::new(spot(1), 0.0, spot(2));
            let lot = chance(at) as usize;
            let along_x = if place == CORRIDOR {
                size.x > size.z
            } else {
                lot % 2 == 0
            };
            let fits = |thing: &&'static Trinket| {
                let [w, d, h] = thing.2;
                let half = if along_x {
                    Vec3::new(w, 0.0, d)
                } else {
                    Vec3::new(d, 0.0, w)
                } / 2.0;
                let (a, b) = (at - half, at + half);
                let air = Vec3::new(0.3, 0.0, 0.3);
                let inside = (a - air).cmpge(min).all() && (b + air).cmple(max).all();
                (thing.belongs(place)
                    && inside
                    && is_free(&taken, a.with_y(thing.1), b.with_y(thing.1 + h), 0.1)
                    && (out.iter()).all(|(other, p, _)| {
                        other.0 != thing.0 || p.with_y(0.0).distance(at) > 4.0
                    }))
                .then_some((a.with_y(thing.1), b.with_y(thing.1 + h)))
            };
            let turn = lot % things.len();
            let found = (things.iter().cycle().skip(turn).take(things.len()))
                .find_map(|thing| Some((thing, fits(&thing)?)));
            let Some((thing, body)) = found else {
                continue;
            };
            taken.push(body);
            let looks = if along_x { Vec3::Z } else { Vec3::X };
            out.push((thing, at.with_y(thing.1), looks));
            left -= 1;
            if left == 0 {
                break;
            }
        }
    }
    out
}

fn trinkets(world: &WorldDescription) -> Vec<Hung> {
    let mut out = on_walls(world);
    out.extend(scattered(world, &ON_FLOORS, 16.0, standing(world)));
    let lamps = (lamps(world).iter())
        .map(|lamp| {
            let half = Vec3::new(0.75, 0.0, 0.75);
            ((lamp.at - half).with_y(2.0), (lamp.at + half).with_y(3.0))
        })
        .collect();
    out.extend(scattered(world, &ON_CEILINGS, 22.0, lamps));
    out
}

/// Without electricity only the emergency lights are left.
#[allow(clippy::too_many_arguments)]
fn dim(
    days: Query<&Day>,
    around: Option<ResMut<GlobalAmbientLight>>,
    assets: Option<Res<SceneAssets>>,
    mut suns: Query<&mut DirectionalLight>,
    mut bulbs: Query<(&mut PointLight, &Bulb)>,
    fresh: Query<(), Added<Bulb>>,
    mut tubes: Query<&mut Visibility, With<Tube>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut full: Local<Option<(f32, f32)>>,
    mut was: Local<bool>,
) {
    let dark = days.iter().any(|day| day.repair.is_some());
    let (Some(mut around), Some(assets), Ok(mut sun)) = (around, assets, suns.single_mut()) else {
        return;
    };
    let changed = dark != std::mem::replace(&mut *was, dark);
    if !changed && (fresh.is_empty() || !dark) {
        return;
    }
    let (brightness, illuminance) = *full.get_or_insert((around.brightness, sun.illuminance));
    let part = if dark { 0.25 } else { 1.0 };
    around.brightness = brightness * part;
    sun.illuminance = illuminance * part;
    for (mut light, bulb) in &mut bulbs {
        light.color = if dark { RED } else { bulb.full };
        light.intensity = BULB * if dark { 0.3 } else { 1.0 };
    }
    for mut tube in &mut tubes {
        *tube = if dark {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
    }
    for (material, color) in assets.lit() {
        if let Some(mut material) = materials.get_mut(material) {
            let c = color.to_linear();
            material.base_color = if dark {
                Color::linear_rgba(c.red * 0.3, c.green * 0.06, c.blue * 0.05, c.alpha)
            } else {
                color
            };
        }
    }
}

#[derive(Component)]
struct Fan;

fn turn_fans(time: Res<Time>, days: Query<&Day>, mut fans: Query<&mut Transform, With<Fan>>) {
    // They stand still without electricity.
    if days.iter().all(|day| day.repair.is_none()) {
        for mut fan in &mut fans {
            fan.rotate_y(time.delta_secs() * 1.6);
        }
    }
}

/// Far ends of corridors sink into the dark; from above the whole base is seen.
fn haze(
    mut cameras: Query<(Entity, &Transform, Option<&mut DistanceFog>), With<WorldCamera>>,
    mut commands: Commands,
) {
    for (camera, place, fog) in &mut cameras {
        let inside = place.translation.y < 3.2;
        let (start, end) = if inside { (9.0, 42.0) } else { (300.0, 400.0) };
        match fog {
            Some(fog) if matches!(fog.falloff, FogFalloff::Linear { start: s, .. } if s == start) =>
                {}
            _ => {
                commands.entity(camera).insert(DistanceFog {
                    color: Color::srgb(0.03, 0.04, 0.045),
                    falloff: FogFalloff::Linear { start, end },
                    ..default()
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::map::world::{Piece, PieceKind, Slab};
    use doppely::map::{Axis, MM_PER_CELL};

    #[test]
    fn nothing_hangs_through_a_jamb() {
        let piece = |kind, axis, line: i32, from, to| Piece {
            kind,
            axis,
            line: (line / MM_PER_CELL as i32) as u8,
            from,
            to,
            bottom: 0,
            top: 3000,
            owners: [Owner::Room(3); 2],
        };
        let (start, end) = (20_000, 44_000);
        let mut pieces = Vec::new();
        for line in [start, end] {
            pieces.push(piece(PieceKind::Wall, Axis::X, line, start, end));
            pieces.push(piece(PieceKind::Wall, Axis::Y, line, start, end));
        }
        // Short stubs standing out of two of the walls.
        for x in (start + 1500..end).step_by(1500) {
            pieces.push(piece(PieceKind::Jamb, Axis::Y, x, start, start + 250));
            pieces.push(piece(PieceKind::Jamb, Axis::Y, x, end - 250, end));
        }
        let world = WorldDescription {
            slabs: vec![Slab {
                level: Level::Floor,
                owner: Owner::Room(3),
                x0: start as u32,
                y0: start as u32,
                x1: end as u32,
                y1: end as u32,
            }],
            pieces,
            ..default()
        };
        let solid: Vec<_> = (static_boxes(&world).iter())
            .filter(|b| b.kind != BoxKind::Floor)
            .map(|b| (b.world_min(), b.world_max()))
            .collect();
        let hung = on_walls(&world);
        assert!(!hung.is_empty());
        for (thing, at, looks) in hung {
            let [width, depth, height] = thing.2;
            let half = looks.abs() * (depth / 2.0) + Vec3::Y.cross(looks).abs() * (width / 2.0);
            let (low, high) = (at - half, at + half + Vec3::Y * height);
            assert!(is_free(&solid, low, high, -0.02), "{} at {at}", thing.0);
        }
    }

    #[test]
    fn dust_is_illuminated_only_inside_an_unblocked_shaft() {
        let lamp = Lamp {
            at: Vec3::new(0.0, HANG, 0.0),
            color: Vec3::ONE,
            along_x: true,
            dead: false,
        };
        let at = Vec3::new(0.0, 2.0, 0.0);
        let edge = Vec3::new(0.6, 2.0, 0.0);
        assert!(shaft_light(&lamp, at) > shaft_light(&lamp, edge));
        assert_eq!(shaft_light(&lamp, Vec3::new(0.0, 2.0, 2.0)), 0.0);
        assert_eq!(shaft_light(&lamp, Vec3::new(0.0, 0.1, 0.0)), 0.0);
        let glow = |boxes| Glow {
            lamps: vec![(lamp, boxes)],
            dusk: DARK_DUSK,
            bounce: 0.065,
            blocked_bounce: 0.022,
        };
        let clear = DustLights::from_glow(glow(vec![]));
        assert!(clear.at(at) > 0.0);
        assert_eq!(clear.at(Vec3::new(20.0, 2.0, 0.0)), 0.0);
        let blocked = DustLights::from_glow(glow(vec![(
            Vec3::new(-1.0, 2.2, -1.0),
            Vec3::new(1.0, 2.4, 1.0),
        )]));
        assert_eq!(blocked.at(at), 0.0);
    }

    #[test]
    fn lamps_light_their_own_room() {
        let slab = |owner, x0, x1| Slab {
            level: Level::Floor,
            owner,
            x0,
            y0: 30_000,
            x1,
            y1: 36_000,
        };
        let world = WorldDescription {
            slabs: vec![slab(Owner::Room(3), 30_000, 40_000)],
            ..default()
        };
        let lamps = lamps(&world);
        assert_eq!(lamps.len(), 2);
        assert!(lamps.iter().all(|lamp| !lamp.dead));
        let glow = Glow::new(&world);
        let sum = |p: Vec3| glow.at(p, Vec3::Y)[..3].iter().sum::<f32>();
        let under = lamps[0].at.with_y(0.0);
        assert!(sum(under) > 1.5 * sum(under + Vec3::Z * 3.0));
        // Nothing of them arrives far away.
        assert_eq!(sum(Vec3::splat(40.0).with_y(0.0)), glow.dusk.element_sum());
    }
}
