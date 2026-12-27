//! Look test for `--render-probe models`, after the style reference: chromatic aberration,
//! a light vignette, a barely noticeable camera sway and slow dust in the air.
//!
//! Keys: C aberration on/off, [ and ] its strength, V vignette, B camera sway, P dust.

use bevy::post_process::effect_stack::{ChromaticAberration, Vignette};
use doppely::*;
use std::f32::consts::TAU;

/// Dust fills the room and the corridor of the models scene.
const DUST_MIN: Vec3 = Vec3::new(-4.0, 0.05, -7.0);
const DUST_MAX: Vec3 = Vec3::new(4.0, 3.0, 4.0);
const DUST_COUNT: usize = 240;

/// Chosen by the owner in the probe on 2026-12-17.
const ABERRATION: f32 = 0.010;
const VIGNETTE: f32 = 0.35;

#[derive(Resource)]
pub struct Look {
    aberration: bool,
    strength: f32,
    vignette: bool,
    sway: bool,
    dust: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            aberration: true,
            strength: ABERRATION,
            vignette: true,
            sway: true,
            dust: true,
        }
    }
}

impl Look {
    fn report(&self) {
        println!(
            "PROBE look: aberration={} strength={:.3} vignette={} sway={} dust={}",
            self.aberration, self.strength, self.vignette, self.sway, self.dust
        );
    }
}

#[derive(Component)]
struct Dust {
    drift: Vec3,
    phase: f32,
}

/// Components for the 3D camera.
pub fn camera_effects() -> impl Bundle {
    (
        ChromaticAberration {
            intensity: ABERRATION,
            ..default()
        },
        Vignette {
            intensity: VIGNETTE,
            radius: 0.9,
            smoothness: 2.5,
            ..default()
        },
    )
}

pub fn add(app: &mut App) {
    let look = Look::default();
    look.report();
    app.insert_resource(look)
        .add_systems(Startup, spawn_dust)
        .add_systems(Update, (look_keys, apply_effects, float_dust));
}

/// Deterministic pseudo-random value in 0..1 for particle `i`, channel `k`.
fn noise(i: usize, k: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ k.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x as f32 / u32::MAX as f32
}

fn spawn_dust(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Sphere::new(0.004).mesh().uv(6, 4));
    // Unlit and additive: a faint warm speck that never darkens what is behind it.
    let material = materials.add(StandardMaterial {
        base_color: Color::srgba(0.55, 0.5, 0.42, 1.0),
        unlit: true,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    for i in 0..DUST_COUNT {
        let t = Vec3::new(noise(i, 1), noise(i, 2), noise(i, 3));
        let at = DUST_MIN + (DUST_MAX - DUST_MIN) * t;
        let drift =
            (Vec3::new(noise(i, 4), noise(i, 5), noise(i, 6)) - 0.5) * Vec3::new(0.05, 0.02, 0.05);
        commands.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(at).with_scale(Vec3::splat(0.6 + noise(i, 7) * 1.2)),
            Dust {
                drift,
                phase: noise(i, 8) * TAU,
            },
        ));
    }
}

fn look_keys(keys: Res<ButtonInput<KeyCode>>, mut look: ResMut<Look>) {
    let before = (
        look.aberration,
        look.strength,
        look.vignette,
        look.sway,
        look.dust,
    );
    if keys.just_pressed(KeyCode::KeyC) {
        look.aberration = !look.aberration;
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        look.strength = (look.strength - 0.005).max(0.0);
    }
    if keys.just_pressed(KeyCode::BracketRight) {
        look.strength = (look.strength + 0.005).min(0.1);
    }
    if keys.just_pressed(KeyCode::KeyV) {
        look.vignette = !look.vignette;
    }
    if keys.just_pressed(KeyCode::KeyB) {
        look.sway = !look.sway;
    }
    if keys.just_pressed(KeyCode::KeyP) {
        look.dust = !look.dust;
    }
    if before
        != (
            look.aberration,
            look.strength,
            look.vignette,
            look.sway,
            look.dust,
        )
    {
        look.report();
    }
}

fn apply_effects(
    look: Res<Look>,
    mut cameras: Query<(&mut ChromaticAberration, &mut Vignette)>,
    mut dust: Query<&mut Visibility, With<Dust>>,
) {
    if !look.is_changed() {
        return;
    }
    for (mut aberration, mut vignette) in &mut cameras {
        aberration.intensity = if look.aberration { look.strength } else { 0.0 };
        vignette.intensity = if look.vignette { VIGNETTE } else { 0.0 };
    }
    let visibility = if look.dust {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut v in &mut dust {
        *v = visibility;
    }
}

/// Barely noticeable breathing of the camera; call after the camera transform is set.
pub fn sway(look: &Look, time: f32, transform: &mut Transform) {
    if !look.sway {
        return;
    }
    let w = |a: f32, f: f32, p: f32| a * (time * f + p).sin();
    let pitch = w(0.0035, 0.61, 0.0) + w(0.0015, 1.37, 2.0);
    let yaw = w(0.0045, 0.43, 1.0) + w(0.0012, 1.11, 4.0);
    let roll = w(0.0025, 0.29, 3.0);
    transform.rotate_local(Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll));
    transform.translation.y += w(0.008, 0.83, 0.5);
}

fn float_dust(time: Res<Time>, look: Res<Look>, mut dust: Query<(&Dust, &mut Transform)>) {
    if !look.dust {
        return;
    }
    let (t, dt) = (time.elapsed_secs(), time.delta_secs());
    let size = DUST_MAX - DUST_MIN;
    for (d, mut transform) in &mut dust {
        let swirl = Vec3::new(
            (t * 0.31 + d.phase).sin(),
            (t * 0.23 + d.phase * 1.7).sin() * 0.5,
            (t * 0.27 + d.phase * 0.6).cos(),
        ) * 0.025;
        let p = transform.translation + (d.drift + swirl) * dt;
        // Wrap around the box so the amount of dust stays the same.
        transform.translation = DUST_MIN + (p - DUST_MIN).rem_euclid(size);
    }
}
