//! Stage 3.1 render probe (feature `render-probe`, not part of the game build).
//!
//! `client --render-probe 3d` draws a minimal 3D scene (floor, asymmetric test walls,
//! lights) under the regular React UI; `client --render-probe 2d` keeps only the UI
//! camera and serves as the baseline. `client --render-probe models` shows GLB models
//! from models/library (see [`models`]). All modes print frame statistics to stdout.

mod look;
mod models;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::render::view::Tonemapping;
use bevy::window::PresentMode;
use doppely::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProbeMode {
    Ui2d,
    Scene3d,
    Models,
}

impl ProbeMode {
    pub fn parse(arg: Option<&str>) -> Option<Self> {
        match arg {
            Some("2d") => Some(Self::Ui2d),
            Some("3d") | None => Some(Self::Scene3d),
            Some("models") => Some(Self::Models),
            _ => None,
        }
    }
}

#[derive(Resource)]
struct Probe {
    mode: ProbeMode,
    started: f64,
    next_report: f64,
    frames: u64,
    frame_ms_sum: f64,
    worst_ms: f64,
}

/// Window settings for measurement: no vsync, so frame time is not capped by the display.
pub fn window_plugin() -> WindowPlugin {
    WindowPlugin {
        primary_window: Some(Window {
            title: "Doppely render probe".into(),
            present_mode: PresentMode::AutoNoVsync,
            ..default()
        }),
        ..default()
    }
}

/// Runs before `DefaultPlugins`: asset sources must exist when the asset server is built.
pub fn before_plugins(app: &mut App, mode: ProbeMode) {
    if mode == ProbeMode::Models {
        models::register_source(app);
    }
}

pub fn add(app: &mut App, mode: ProbeMode) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .insert_resource(Probe {
            mode,
            started: -1.0,
            next_report: 0.0,
            frames: 0,
            frame_ms_sum: 0.0,
            worst_ms: 0.0,
        })
        .add_systems(Update, report);
    match mode {
        ProbeMode::Scene3d => {
            app.add_systems(Startup, spawn_scene);
        }
        ProbeMode::Models => models::add(app),
        ProbeMode::Ui2d => {}
    }
    if mode != ProbeMode::Ui2d {
        app.add_systems(PostStartup, ui_over_scene);
    }
    println!("PROBE mode={mode:?}");
}

/// Asymmetric test layout in cells (x, y, width, depth): an L-shaped room, a corridor
/// and a marker block at the +X edge so mirroring is visible at a glance.
const TEST_WALLS: [(i32, i32, i32, i32); 9] = [
    (24, 24, 15, 1),
    (24, 38, 15, 1),
    (24, 25, 1, 13),
    (38, 25, 1, 5),
    (38, 33, 1, 5),
    (9, 29, 15, 1),
    (9, 33, 15, 1),
    (4, 29, 1, 6),
    (60, 2, 3, 3),
];

fn cell_center(x: f32, y: f32) -> Vec3 {
    Vec3::new(x - MAP_SIZE as f32 / 2.0, 0.0, y - MAP_SIZE as f32 / 2.0)
}

fn spawn_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 0,
            ..default()
        },
        Tonemapping::Reinhard,
        Transform::from_xyz(0.0, 55.0, 48.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 8_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(20.0, 40.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::WHITE,
        brightness: 300.0,
        affects_lightmapped_meshes: true,
    });

    let size = MAP_SIZE as f32;
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(size, 0.1, size))),
        MeshMaterial3d(materials.add(Color::srgb(0.35, 0.37, 0.4))),
        Transform::from_xyz(0.0, -0.05, 0.0),
    ));
    let wall = materials.add(Color::srgb(0.75, 0.72, 0.65));
    let marker = materials.add(Color::srgb(0.85, 0.2, 0.2));
    for (i, &(x, y, w, d)) in TEST_WALLS.iter().enumerate() {
        let (w, d) = (w as f32, d as f32);
        let center = cell_center(x as f32 + w / 2.0, y as f32 + d / 2.0) + Vec3::Y * 1.5;
        let material = if i + 1 == TEST_WALLS.len() {
            marker.clone()
        } else {
            wall.clone()
        };
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(w, 3.0, d))),
            MeshMaterial3d(material),
            Transform::from_translation(center),
        ));
    }
}

/// The regular UI camera clears the screen; in 3D mode it must draw after the scene
/// camera (order 0) and keep its image.
fn ui_over_scene(mut cameras: Query<&mut Camera, With<IsDefaultUiCamera>>) {
    for mut camera in &mut cameras {
        camera.order = 1;
        camera.clear_color = ClearColorConfig::None;
    }
}

fn report(time: Res<Time<Real>>, diagnostics: Res<DiagnosticsStore>, mut probe: ResMut<Probe>) {
    let now = time.elapsed_secs_f64();
    if probe.started < 0.0 {
        // Skip the first 5 s: window creation, shader compilation and UI startup.
        probe.started = now + 5.0;
        probe.next_report = probe.started + 10.0;
        return;
    }
    if now < probe.started {
        return;
    }
    let ms = time.delta_secs_f64() * 1000.0;
    probe.frames += 1;
    probe.frame_ms_sum += ms;
    probe.worst_ms = probe.worst_ms.max(ms);
    if now >= probe.next_report {
        let fps = diagnostics
            .get(&FrameTimeDiagnosticsPlugin::FPS)
            .and_then(|d| d.smoothed())
            .unwrap_or(0.0);
        let avg = probe.frame_ms_sum / probe.frames as f64;
        println!(
            "PROBE mode={:?} t={:.0}s frames={} avg_ms={:.2} avg_fps={:.0} smoothed_fps={:.0} worst_ms={:.1}",
            probe.mode,
            now - probe.started,
            probe.frames,
            avg,
            1000.0 / avg,
            fps,
            probe.worst_ms
        );
        probe.next_report += 10.0;
    }
}
