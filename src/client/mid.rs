//! The private display exists only in the local foreground pass.
use super::{
    characters::Own,
    play::{Play, View},
    *,
};
use bevy::{camera::visibility::RenderLayers, window::PrimaryWindow};
use bevy_react::surface::{SurfacePointer, SurfacePointerRay, SurfaceSpec, Surfaces};
use doppely::day::Stance;

const TARGET: &str = "mid.local";
pub(crate) const LAYER: usize = 21;
const FOREGROUND_FOV: f32 = std::f32::consts::FRAC_PI_4;

/// A small, full employee near the top left, facing the viewer rather than the camera
/// looking from inside the suit. All measurements are in foreground camera space.
pub(crate) fn gesture_preview_transform(aspect: f32) -> Transform {
    let aspect = aspect.max(0.35);
    let distance = 2.2;
    let half_height = distance * (FOREGROUND_FOV / 2.0).tan();
    let scale = 0.30 * (aspect / (4.0 / 3.0)).min(1.0);
    Transform::from_xyz(-half_height * aspect * 0.74, half_height * 0.50, -distance)
        .with_rotation(Quat::from_rotation_y(std::f32::consts::PI - 0.26))
        .with_scale(Vec3::splat(scale))
}
#[derive(Component)]
struct MidCamera;
#[derive(Component)]
struct Arm;

pub struct MidPlugin;
impl Plugin for MidPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup)
            .add_systems(Update, raise.after(scene::place_camera));
    }
}

fn paint(color: Color) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        unlit: true,
        ..default()
    }
}
fn setup(
    mut commands: Commands,
    mut surfaces: ResMut<Surfaces>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let image = surfaces.create(
        &mut images,
        TARGET,
        SurfaceSpec {
            size: UVec2::new(1024, 640),
            clear_color: Color::NONE,
            ..default()
        },
    );
    let layer = RenderLayers::layer(LAYER);
    commands.spawn((
        MidCamera,
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: FOREGROUND_FOV,
            ..default()
        }),
        Camera {
            order: 1,
            clear_color: ClearColorConfig::None,
            is_active: false,
            ..default()
        },
        bevy::core_pipeline::tonemapping::Tonemapping::None,
        bevy::core_pipeline::tonemapping::DebandDither::Disabled,
        layer.clone(),
    ));
    let root = commands
        .spawn((Arm, Transform::default(), Visibility::Hidden))
        .id();
    let screen = materials.add(StandardMaterial {
        base_color_texture: Some(image),
        alpha_mode: AlphaMode::Blend,
        ..paint(Color::WHITE)
    });
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(0.94, 0.5875))),
        MeshMaterial3d(screen),
        Transform::from_xyz(0., 0.38, 0.).with_rotation(Quat::from_euler(
            EulerRot::YXZ,
            0.105,
            0.03,
            0.033,
        )),
        SurfacePointer::new(TARGET),
        layer.clone(),
        ChildOf(root),
    ));
    // A separate low-poly sleeve, cuff and glove. All measurements in wrist space.
    let mut block = |size: [f32; 3], at: [f32; 3], rgb: [u8; 3], tilt: f32| {
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::from_size(Vec3::from_array(size)))),
            MeshMaterial3d(materials.add(paint(Color::srgb_u8(rgb[0], rgb[1], rgb[2])))),
            Transform::from_translation(Vec3::from_array(at))
                .with_rotation(Quat::from_rotation_z(tilt)),
            layer.clone(),
            ChildOf(root),
        ));
    };
    block(
        [0.72, 0.145, 0.156],
        [-0.37, -0.117, 0.],
        [27, 64, 61],
        0.185,
    );
    for j in 0..5 {
        let x = -0.16 - j as f32 * 0.074;
        block(
            [0.026, 0.148, 0.16],
            [x, -0.048 + x * 0.187, 0.],
            [18, 46, 46],
            0.185,
        );
    }
    block([0.19, 0.127, 0.136], [0.12, -0.049, 0.], [23, 31, 34], 0.05);
    for j in 0..4 {
        block(
            [0.086, 0.025, 0.097],
            [0.225, -0.004 - j as f32 * 0.03, 0.],
            [34, 45, 46],
            -0.09,
        );
    }
    block([0.15, 0.152, 0.17], [0., -0.054, 0.], [12, 21, 24], 0.);
    block([0.117, 0.088, 0.02], [0., -0.023, 0.091], [54, 74, 73], 0.);
    block([0.106, 0.075, 0.021], [0., -0.023, 0.093], [5, 26, 17], 0.);
    block(
        [0.083, 0.009, 0.025],
        [0., 0.002, 0.093],
        [103, 255, 158],
        0.,
    );
    for n in 0..3 {
        block(
            [0.014, 0.004, 0.025],
            [-0.029 + n as f32 * 0.021, -0.029, 0.093],
            [36, 195, 103],
            0.,
        );
    }
    let light = materials.add(StandardMaterial {
        alpha_mode: AlphaMode::Add,
        ..paint(Color::srgba(0.15, 1., 0.46, 0.23))
    });
    for n in -10..=10 {
        let dx = n as f32 * 0.045;
        let delta = Vec3::new(dx * 0.92, 0.084 + dx * 0.033, -0.095 - dx * 0.105);
        let start = Vec3::new(dx * 0.08, 0.005, 0.095);
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(0.0014, delta.length(), 0.0014))),
            MeshMaterial3d(light.clone()),
            Transform::from_translation(start + delta * 0.5)
                .with_rotation(Quat::from_rotation_arc(Vec3::Y, delta.normalize())),
            layer.clone(),
            ChildOf(root),
        ));
    }
}

fn raise(
    time: Res<Time>,
    play: Res<Play>,
    own: Query<(&Stance, Option<&doppely::gesture::Gesture>), Own>,
    window: Query<&Window, With<PrimaryWindow>>,
    mut phase: Local<f32>,
    mut camera: Query<(&mut Camera, &GlobalTransform), With<MidCamera>>,
    mut arm: Query<(&mut Transform, &mut Visibility), With<Arm>>,
    mut ray: ResMut<SurfacePointerRay>,
    film: Option<Res<film::Film>>,
    wheel: Option<Res<super::wheel::Wheel>>,
    employee: Option<Res<super::employee::Employee>>,
    graphics: Option<Res<super::graphics::GraphicsSettings>>,
) {
    let (Ok((mut camera, global)), Ok((mut transform, mut visibility)), Ok(window)) =
        (camera.single_mut(), arm.single_mut(), window.single())
    else {
        return;
    };
    let diagnostic = play.view == View::Spectator;
    let eligible =
        (play.view == View::Body && (play.captured || film.is_some()) && !own.is_empty())
            || (diagnostic && play.captured);
    let open = eligible
        && if diagnostic {
            play.debug_mid
        } else {
            own.iter().any(|(s, _)| s.screen && !s.down)
        };
    *phase = if eligible {
        (*phase + time.delta_secs() * if open { 4.6 } else { -6.25 }).clamp(0., 1.)
    } else {
        0.
    };
    let active = *phase > 0.;
    let gesturing = employee.as_ref().is_some_and(|model| model.drawn())
        && own.iter().any(|(s, g)| {
            super::play::gesture_preview_allowed(
                graphics.as_ref().is_none_or(|s| s.gesture_preview),
                &play,
                wheel.as_ref().is_some_and(|w| w.open),
                film.is_some(),
                Some(s),
                g,
            )
        });
    camera.is_active = active || gesturing;
    *visibility = if active {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    *ray = SurfacePointerRay::Ray(if open && *phase > 0.95 && window.focused {
        window
            .cursor_position()
            .and_then(|p| camera.viewport_to_world(global, p).ok())
    } else {
        None
    });
    if !active {
        return;
    }
    let t = *phase * *phase * (3. - 2. * *phase);
    let scale = (window.width() / window.height().max(1.) / 1.53).clamp(0.35, 1.);
    let sway = (time.elapsed_secs() * 2.2).sin() * 0.003;
    *transform = Transform::from_xyz(
        -0.15 * (1. - t),
        (-0.323 + sway) * scale - 0.91 * (1. - t),
        -1.11,
    )
    .with_scale(Vec3::splat(scale))
    .with_rotation(Quat::from_rotation_z((1. - t) * 0.43 + sway));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_faces_the_viewer_and_fits_common_aspects() {
        for aspect in [0.75, 1.0, 4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0] {
            let at = gesture_preview_transform(aspect);
            assert!((at.rotation * Vec3::NEG_Z).z > 0.9);
            let half = (-at.translation.z) * (FOREGROUND_FOV / 2.0).tan();
            assert!(at.translation.x / (half * aspect) < -0.70);
            assert!(at.translation.y / half > 0.45);
            // Bound the nominal 0.8 x 1.1 model extents about its center,
            // including the reduced scale on narrow displays.
            assert!(at.translation.x.abs() + 0.8 * at.scale.x < half * aspect);
            assert!(at.translation.y.abs() + 1.1 * at.scale.y < half);
            assert!(at.scale.x <= 0.30 && at.translation.z < -1.5);
        }
    }
}
