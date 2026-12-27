//! `client --render-probe models`: GLB models from `models/library` placed by the map
//! contract — an 8×8 m room with a door and a corridor, crates, lamps and three
//! employees (idle in place, walk and run on circles at the speeds from their NOTES.md).
//!
//! Controls: 1/2/3 camera presets, A/D orbit, W/S distance, Q/E height,
//! Space pause movement, H hide/show the UI; look keys are in [`super::look`].

use super::look::{self, Look};
use bevy::render::view::Tonemapping;
use bevy::world_serialization::WorldInstanceReady;
use doppely::map::{Cell, Side};
use doppely::*;
use std::f32::consts::{PI, TAU};

/// Separate asset source, so the game's own `assets` folder is left as is.
const SOURCE: &str = "models";
const LIBRARY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../models/library");

const FLOOR: &str = "environment/env_floor_1m/env_floor_1m.glb";
const WALLS: [&str; 3] = [
    "environment/env_wall_1m/env_wall_1m.glb",
    "environment/env_wall_1m_b/env_wall_1m_b.glb",
    "environment/env_wall_1m_c/env_wall_1m_c.glb",
];
const DOOR: &str = "environment/env_door_frame_1m/env_door_frame_1m.glb";
const CRATE: &str = "props/common/prp_crate_large/prp_crate_large.glb";
const EMPLOYEE: &str = "characters/chr_employee/chr_employee.glb";

/// Room cells x 28..36, y 28..36 (world −4..4 m); door in the MinY wall at x = 31,
/// corridor x = 31, y 25..28.
const ROOM: (usize, usize, usize, usize) = (28, 28, 8, 8);
const DOOR_X: usize = 31;
const CORRIDOR_Y: usize = 25;

/// Walk 1.5 m/s and run 4 m/s — speeds the animation cycles were made for.
const WALK_SPEED: f32 = 1.5;
const RUN_SPEED: f32 = 4.0;

pub fn register_source(app: &mut App) {
    app.register_asset_source(
        SOURCE,
        bevy::asset::io::AssetSourceBuilder::platform_default(LIBRARY, None),
    );
}

pub fn add(app: &mut App) {
    app.insert_resource(Orbit::preset(1))
        .insert_resource(Paused(false))
        .add_systems(Startup, spawn)
        .add_systems(Update, (controls, apply_orbit, move_on_tracks).chain())
        .add_observer(start_animation);
    look::add(app);
    println!(
        "PROBE models from {LIBRARY}\n\
         PROBE keys: 1/2/3 camera, A/D orbit, W/S distance, Q/E height, Space pause, H UI"
    );
}

fn path(file: &str) -> String {
    format!("{SOURCE}://{file}")
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Clip {
    Idle,
    Walk,
    Run,
}

impl Clip {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::Run => "run",
        }
    }
}

/// Moves a character along a circle around the room centre, facing the direction of travel.
#[derive(Component)]
struct Track {
    radius: f32,
    speed: f32,
    angle: f32,
}

#[derive(Resource)]
struct Paused(bool);

#[derive(Resource)]
struct EmployeeGltf(Handle<Gltf>);

fn spawn(mut commands: Commands, assets: Res<AssetServer>) {
    let scene =
        |file: &str| WorldAssetRoot(assets.load(GltfAssetLabel::Scene(0).from_asset(path(file))));
    let place = |commands: &mut Commands, file: &str, at: Vec3, facing: Vec3| {
        commands.spawn((
            scene(file),
            Transform::from_translation(at)
                .with_rotation(Quat::from_rotation_y(facing.x.atan2(facing.z))),
        ));
    };

    let (rx, ry, w, d) = ROOM;
    let room = |x: usize, y: usize| (rx..rx + w).contains(&x) && (ry..ry + d).contains(&y);
    let corridor = |x: usize, y: usize| x == DOOR_X && (CORRIDOR_Y..ry).contains(&y);
    let walkable = |x: usize, y: usize| room(x, y) || corridor(x, y);

    let mut variant = 0;
    for x in rx - 1..=rx + w {
        for y in CORRIDOR_Y - 1..=ry + d {
            if !walkable(x, y) {
                continue;
            }
            let cell = Cell::new(x, y).expect("probe room is inside the map");
            place(&mut commands, FLOOR, cell.world_center(), Vec3::Z);
            for side in [Side::MinX, Side::MaxX, Side::MinY, Side::MaxY] {
                let (dx, dy) = side_step(side);
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if walkable(nx as usize, ny as usize)
                    && !(room(x, y) && corridor(nx as usize, ny as usize))
                {
                    continue;
                }
                // Facade (+Z in glTF) looks into the cell; the panel sits on the cell edge.
                let facing = -side.world_normal();
                let doorway = room(x, y) && corridor(nx as usize, ny as usize);
                let file = if doorway {
                    DOOR
                } else {
                    variant += 1;
                    WALLS[variant % WALLS.len()]
                };
                place(&mut commands, file, cell.world_edge_center(side), facing);
            }
        }
    }

    // Crates: one in a corner, a stack of two in another, one by the door.
    let corner = |x: usize, y: usize| Cell::new(x, y).unwrap().world_center();
    place(&mut commands, CRATE, corner(rx, ry + d - 1), Vec3::X);
    place(
        &mut commands,
        CRATE,
        corner(rx + w - 1, ry + d - 1),
        Vec3::NEG_Z,
    );
    place(
        &mut commands,
        CRATE,
        corner(rx + w - 1, ry + d - 1) + Vec3::Y * 0.6,
        Vec3::new(-1.0, 0.0, -0.8),
    );
    place(&mut commands, CRATE, corner(DOOR_X + 2, ry), Vec3::Z);

    // Employees.
    commands.insert_resource(EmployeeGltf(assets.load(path(EMPLOYEE))));
    let employee = scene(EMPLOYEE);
    commands.spawn((
        employee.clone(),
        Clip::Idle,
        Transform::from_xyz(-1.2, 0.0, 1.0).with_rotation(Quat::from_rotation_y(-2.5)),
    ));
    commands.spawn((
        employee.clone(),
        Clip::Walk,
        Track {
            radius: 1.8,
            speed: WALK_SPEED,
            angle: 0.0,
        },
        Transform::default(),
    ));
    commands.spawn((
        employee,
        Clip::Run,
        Track {
            radius: 3.0,
            speed: RUN_SPEED,
            angle: PI,
        },
        Transform::default(),
    ));

    // Dim bunker lighting: warm ceiling lamps, cold light in the corridor.
    commands.insert_resource(ClearColor(Color::srgb(0.02, 0.02, 0.025)));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.6, 0.7, 0.8),
        brightness: 60.0,
        affects_lightmapped_meshes: true,
    });
    for (i, (x, z)) in [(-2.0, -2.0), (2.0, -2.0), (-2.0, 2.0), (2.0, 2.0)]
        .into_iter()
        .enumerate()
    {
        commands.spawn((
            PointLight {
                color: Color::srgb(1.0, 0.85, 0.65),
                intensity: 120_000.0,
                range: 12.0,
                shadow_maps_enabled: i == 0,
                ..default()
            },
            Transform::from_xyz(x, 2.8, z),
        ));
    }
    commands.spawn((
        PointLight {
            color: Color::srgb(0.55, 0.8, 1.0),
            intensity: 50_000.0,
            range: 8.0,
            ..default()
        },
        Transform::from_translation(
            Cell::new(DOOR_X, CORRIDOR_Y).unwrap().world_center() + Vec3::Y * 2.6,
        ),
    ));

    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 0,
            ..default()
        },
        Tonemapping::Reinhard,
        Transform::default(),
        look::camera_effects(),
    ));
}

fn side_step(side: Side) -> (isize, isize) {
    let n = side.world_normal();
    (n.x as isize, n.z as isize)
}

/// When an employee's scene is spawned, give its animation player a graph and start its clip.
fn start_animation(
    ready: On<WorldInstanceReady>,
    clips: Query<&Clip>,
    children: Query<&Children>,
    players: Query<(), With<AnimationPlayer>>,
    gltf: Res<EmployeeGltf>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut commands: Commands,
) {
    let Ok(&clip) = clips.get(ready.entity) else {
        return;
    };
    let Some(gltf) = gltfs.get(&gltf.0) else {
        println!("PROBE employee glTF is not loaded yet");
        return;
    };
    let Some(handle) = gltf.named_animations.get(clip.name()) else {
        println!(
            "PROBE employee has no animation {:?}; has {:?}",
            clip.name(),
            gltf.named_animations.keys().collect::<Vec<_>>()
        );
        return;
    };
    let (graph, node) = AnimationGraph::from_clip(handle.clone());
    let graph = graphs.add(graph);
    for entity in children.iter_descendants(ready.entity) {
        if players.contains(entity) {
            let mut player = AnimationPlayer::default();
            player.play(node).repeat();
            commands
                .entity(entity)
                .insert((player, AnimationGraphHandle(graph.clone())));
        }
    }
    println!("PROBE employee animation {} started", clip.name());
}

fn move_on_tracks(
    time: Res<Time>,
    paused: Res<Paused>,
    mut movers: Query<(&mut Track, &mut Transform)>,
) {
    for (mut circle, mut transform) in &mut movers {
        if !paused.0 {
            circle.angle = (circle.angle + circle.speed / circle.radius * time.delta_secs()) % TAU;
        }
        let (s, c) = circle.angle.sin_cos();
        transform.translation = Vec3::new(c * circle.radius, 0.0, s * circle.radius);
        // Counter-clockwise seen from above: velocity (−sin, cos).
        transform.rotation = Quat::from_rotation_y((-s).atan2(c));
    }
}

#[derive(Resource)]
struct Orbit {
    target: Vec3,
    yaw: f32,
    distance: f32,
    height: f32,
}

impl Orbit {
    fn preset(n: u8) -> Self {
        match n {
            // Eye level from the corridor, looking into the room through the door frame.
            2 => Self {
                target: Vec3::new(-0.5, 1.5, 0.0),
                yaw: PI,
                distance: 6.6,
                height: 0.1,
            },
            // Close-up of the characters.
            3 => Self {
                target: Vec3::new(0.0, 1.0, 0.0),
                yaw: 0.6,
                distance: 3.6,
                height: 0.5,
            },
            _ => Self {
                target: Vec3::new(0.0, 0.0, -1.0),
                yaw: 0.5,
                distance: 11.0,
                height: 9.0,
            },
        }
    }
}

fn controls(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut orbit: ResMut<Orbit>,
    mut paused: ResMut<Paused>,
    mut ui: Query<&mut Camera, With<IsDefaultUiCamera>>,
) {
    for (key, n) in [
        (KeyCode::Digit1, 1),
        (KeyCode::Digit2, 2),
        (KeyCode::Digit3, 3),
    ] {
        if keys.just_pressed(key) {
            *orbit = Orbit::preset(n);
        }
    }
    let dt = time.delta_secs();
    let axis = |neg: KeyCode, pos: KeyCode| {
        keys.pressed(pos) as i32 as f32 - keys.pressed(neg) as i32 as f32
    };
    orbit.yaw += axis(KeyCode::KeyA, KeyCode::KeyD) * 1.5 * dt;
    orbit.distance =
        (orbit.distance + axis(KeyCode::KeyW, KeyCode::KeyS) * 5.0 * dt).clamp(1.0, 30.0);
    orbit.height = (orbit.height + axis(KeyCode::KeyQ, KeyCode::KeyE) * 4.0 * dt).clamp(-1.0, 25.0);
    if keys.just_pressed(KeyCode::Space) {
        paused.0 = !paused.0;
    }
    if keys.just_pressed(KeyCode::KeyH) {
        for mut camera in &mut ui {
            camera.is_active = !camera.is_active;
        }
    }
}

fn apply_orbit(
    orbit: Res<Orbit>,
    look: Res<Look>,
    time: Res<Time<Real>>,
    mut cameras: Query<&mut Transform, (With<Camera3d>, Without<Track>)>,
) {
    let (s, c) = orbit.yaw.sin_cos();
    let eye = orbit.target + Vec3::new(s * orbit.distance, orbit.height, c * orbit.distance);
    for mut transform in &mut cameras {
        *transform = Transform::from_translation(eye).looking_at(orbit.target, Vec3::Y);
        look::sway(&look, time.elapsed_secs(), &mut transform);
    }
}
