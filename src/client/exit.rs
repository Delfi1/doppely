//! Stage 10: the door of the bunker opens when the match is won, and everybody looks at it. The
//! other doors are hung here too; they never open.

use doppely::day::Day;
use doppely::map::Side;
use doppely::map::stations::room;
use doppely::map::world::{DECOR_DEPTH_MM, PieceKind, WorldDescription, world_point};
use doppely::serum::Outcome;

use super::models::{self, Models};
use super::scene::{SceneItem, SceneSource, WorldCamera};
use super::*;

/// How long the door takes, seconds.
const OPENING: f32 = 4.0;
/// The opening the model is made for, and how far aside one leaf goes, metres.
const OPENING_WIDTH: f32 = 1.2;
const LEAF_WAY: f32 = 0.58;

pub struct ExitPlugin;

impl Plugin for ExitPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                hang.run_if(models::settled).after(super::scene::sync_scene),
                (build, slide).chain(),
            ),
        )
        .add_systems(
            PostUpdate,
            watch
                .after(play::look_through)
                .before(TransformSystems::Propagate),
        );
    }
}

/// One half of the way out: where it hangs when shut and how far it goes aside.
#[derive(Component)]
struct Leaf {
    from: Vec3,
    way: Vec3,
    passed: f32,
}

/// The daylight behind it.
#[derive(Component)]
struct Outside;

/// The door as seen from inside: middle of its foot on the inner face, the way into the room,
/// width and height.
pub fn door(world: &WorldDescription) -> Option<(Vec3, Vec3, f32, f32)> {
    let piece = (world.pieces.iter()).find(|piece| piece.kind == PieceKind::ExitDoor)?;
    let r = piece.footprint();
    let (a, b) = (world_point(r.x0, 0, r.y0), world_point(r.x1, 0, r.y1));
    let middle = (a + b) / 2.0;
    let size = b - a;
    let inside = (world.slabs.iter())
        .filter(|slab| slab.owner == doppely::map::world::Owner::Room(room::EXIT))
        .map(|slab| {
            let corner = |x: u32, y: u32| world_point(x as i64, 0, y as i64);
            (corner(slab.x0, slab.y0) + corner(slab.x1, slab.y1)) / 2.0
        })
        .min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle)))?;
    let across = if size.x > size.z { Vec3::Z } else { Vec3::X };
    let way = across * (inside - middle).dot(across).signum();
    let face = middle + way * size.dot(across) / 2.0;
    let top = piece.top as f32 / 1000.0;
    Some((face, way, size.x.max(size.z), top))
}

fn won(days: &Query<&Day>) -> bool {
    (days.iter())
        .filter_map(|day| day.ending)
        .any(|ending| ending.outcome == Outcome::Victory)
}

/// Hangs all doors of a new map: the way out and those that never open.
fn hang(
    source: Res<SceneSource>,
    models: Res<Models>,
    mut done: Local<Option<u32>>,
    mut lamp: Local<Option<Handle<StandardMaterial>>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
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
    let lamp = lamp.get_or_insert_with(|| {
        materials.add(StandardMaterial {
            base_color: Color::srgb(0.45, 0.95, 0.5),
            unlit: true,
            ..default()
        })
    });
    let mut put = |name: &str, at: Vec3, way: Vec3, wide: f32| {
        // The models look along +Z.
        let place = Transform::from_translation(at)
            .with_rotation(Quat::from_rotation_y(f32::atan2(way.x, way.z)))
            .with_scale(Vec3::new(wide, 1.0, 1.0));
        let root = commands.spawn((place, Visibility::default(), tag)).id();
        for piece in models.get(name).unwrap_or_default() {
            let material = if piece.paint == "lamp" {
                lamp.clone()
            } else {
                piece.material.clone()
            };
            let mut part = commands.spawn((
                Mesh3d(piece.mesh.clone()),
                MeshMaterial3d(material),
                piece.at,
                ChildOf(root),
            ));
            let aside = match piece.node.as_str() {
                "leaf_l" => -LEAF_WAY,
                "leaf_r" => LEAF_WAY,
                _ => continue,
            };
            part.insert(Leaf {
                from: piece.at.translation,
                way: Vec3::X * aside,
                passed: 0.0,
            });
        }
    };
    if let Some((at, way, width, _)) = door(world) {
        // Partly in the wall.
        put(
            models::EXIT_DOOR,
            at + way * 0.06,
            way,
            width / OPENING_WIDTH,
        );
    }
    for decor in &world.decor {
        let r = decor.footprint();
        let middle = (world_point(r.x0, 0, r.y0) + world_point(r.x1, 0, r.y1)) / 2.0;
        let way = match decor.face {
            Side::MaxX => Vec3::X,
            Side::MinX => Vec3::NEG_X,
            Side::MaxY => Vec3::Z,
            Side::MinY => Vec3::NEG_Z,
        };
        // Its back on the wall: the footprint is thinner than the model.
        let out = 0.04 - DECOR_DEPTH_MM as f32 / 2000.0;
        put(models::of_door(decor.kind), middle + way * out, way, 1.0);
    }
}

/// The day is won: there is light behind the door.
fn build(
    days: Query<&Day>,
    source: Res<SceneSource>,
    outside: Query<(), With<Outside>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    if !won(&days) || !outside.is_empty() {
        return;
    }
    let (Some((generation, _)), Some(world)) = (source.key, &source.world) else {
        return;
    };
    let Some((at, way, width, height)) = door(world) else {
        return;
    };
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(width, height, 0.02))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.75, 0.93, 1.0),
            unlit: true,
            ..default()
        })),
        Transform::from_translation(at + Vec3::Y * height / 2.0 + way * 0.015)
            .with_rotation(Quat::from_rotation_y(f32::atan2(way.x, way.z))),
        Outside,
        SceneItem { generation },
    ));
}

fn slide(time: Res<Time>, days: Query<&Day>, mut leaves: Query<(&mut Leaf, &mut Transform)>) {
    if !won(&days) {
        return;
    }
    for (mut leaf, mut at) in &mut leaves {
        // A moment to see it shut.
        leaf.passed += time.delta_secs();
        let part = ((leaf.passed - 0.7) / OPENING).clamp(0.0, 1.0);
        at.translation = leaf.from + leaf.way * part * part * (3.0 - 2.0 * part);
    }
}

fn watch(
    days: Query<&Day>,
    source: Res<SceneSource>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    if !won(&days) {
        return;
    }
    let Some((at, way, ..)) = source.world.as_ref().and_then(door) else {
        return;
    };
    for mut camera in &mut camera {
        *camera = Transform::from_translation(at + way * 3.2 + Vec3::Y * 1.6)
            .looking_at(at + Vec3::Y * 1.15, Vec3::Y);
    }
}
