//! What is between the eye and the walls: slow dust, rays under the lamps, a little chromatic
//! aberration towards the edges of the picture and the breath of who looks. Tried and tuned by
//! the owner in the look test (`render_probe::look`), the strengths come from there.

use std::f32::consts::TAU;

use bevy::camera::visibility::NoFrustumCulling;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::post_process::effect_stack::{ChromaticAberration, Vignette};

use bevy::render::view::{ColorGrading, ColorGradingGlobal, ColorGradingSection};

use super::light::Lamp;
use super::scene::{SceneSource, WorldCamera};
use super::*;

/// The dust is a box of this size around the camera: what leaves it comes in opposite.
const DUST: Vec3 = Vec3::new(9.0, 2.8, 9.0);
const DUST_COUNT: usize = 320;
/// Chosen by the owner on 2026-12-17.
const ABERRATION: f32 = 0.010;
const VIGNETTE: f32 = 0.35;

pub struct AirPlugin;

impl Plugin for AirPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DustField>()
            .add_systems(Startup, spawn_dust)
            .add_systems(Update, (refresh_dust_lights, float_dust).chain());
    }
}

/// Of the camera of the world; the interface has its own and stays sharp.
pub fn lens() -> impl Bundle {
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
        super::contact::ContactShadows::default(),
        contrast(),
    )
}

/// Deeper shadows and clear light, with a little more colour.
fn contrast() -> ColorGrading {
    let part = |contrast, gain| ColorGradingSection {
        contrast,
        gain,
        ..default()
    };
    ColorGrading {
        global: ColorGradingGlobal {
            post_saturation: 1.1,
            ..default()
        },
        shadows: part(1.12, 1.0),
        midtones: part(1.2, 1.05),
        highlights: part(1.15, 1.15),
    }
}

/// Barely noticeable breathing. Only the picture moves, never what the server hears of the look.
pub fn sway(time: f32, transform: &mut Transform) {
    let wave = |size: f32, speed: f32, from: f32| size * (time * speed + from).sin();
    let pitch = wave(0.0035, 0.61, 0.0) + wave(0.0015, 1.37, 2.0);
    let yaw = wave(0.0045, 0.43, 1.0) + wave(0.0012, 1.11, 4.0);
    let roll = wave(0.0025, 0.29, 3.0);
    transform.rotate_local(Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll));
    transform.translation.y += wave(0.008, 0.83, 0.5);
}

#[derive(Component)]
struct Dust {
    at: Vec3,
    drift: Vec3,
    phase: f32,
}

/// The same value in 0..1 for the same speck and channel.
fn noise(i: usize, channel: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ channel.wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 16)).wrapping_mul(0x7FEB_352D);
    x = (x ^ (x >> 15)).wrapping_mul(0x846C_A68B);
    (x ^ (x >> 16)) as f32 / u32::MAX as f32
}

const DUST_LEVELS: usize = 8;
#[derive(Resource)]
struct DustLooks([Handle<StandardMaterial>; DUST_LEVELS]);
#[derive(Resource, Default)]
struct DustField {
    generation: Option<(u32, doppely::map::wire::MapDigest)>,
    lights: Option<super::light::DustLights>,
}
fn refresh_dust_lights(source: Res<SceneSource>, mut field: ResMut<DustField>) {
    if source.key == field.generation {
        return;
    }
    field.generation = source.key;
    field.lights = source.world.as_ref().map(super::light::DustLights::new);
}
fn spawn_dust(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Sphere::new(0.0035).mesh().uv(6, 4));
    // It only ever adds light: a speck never darkens what is behind it.
    let palette = std::array::from_fn::<_, DUST_LEVELS, _>(|i| {
        materials.add(StandardMaterial {
            base_color: Color::srgba(0.5, 0.47, 0.4, (i + 1) as f32 / DUST_LEVELS as f32),
            unlit: true,
            fog_enabled: false,
            alpha_mode: AlphaMode::Add,
            ..default()
        })
    });
    let material = palette[DUST_LEVELS - 1].clone();
    commands.insert_resource(DustLooks(palette));
    for i in 0..DUST_COUNT {
        let drift = Vec3::new(noise(i, 4), noise(i, 5), noise(i, 6)) - 0.5;
        commands.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_scale(Vec3::splat(0.6 + noise(i, 7) * 1.2)),
            Visibility::Hidden,
            Dust {
                at: DUST * Vec3::new(noise(i, 1), noise(i, 2), noise(i, 3)),
                drift: drift * Vec3::new(0.05, 0.02, 0.05),
                phase: noise(i, 8) * TAU,
            },
        ));
    }
}

fn float_dust(
    time: Res<Time>,
    cameras: Query<&Transform, (With<WorldCamera>, Without<Dust>)>,
    mut dust: Query<(
        &mut Dust,
        &mut Transform,
        &mut Visibility,
        &mut MeshMaterial3d<StandardMaterial>,
    )>,
    light: Res<DustField>,
    looks: Res<DustLooks>,
    days: Query<&doppely::day::Day>,
    mut reference: Local<Option<bool>>,
    mut log_at: Local<f32>,
) {
    let eye = (cameras.iter().next())
        .map(|at| at.translation)
        .filter(|eye| eye.y < 3.0);
    let (t, step) = (time.elapsed_secs(), time.delta_secs());
    let reference = *reference.get_or_insert_with(|| {
        doppely::perf::enabled() && std::env::args_os().any(|a| a == "--perf-dust-reference")
    });
    let powered = days.iter().all(|day| day.repair.is_none());
    let mut lit = 0usize;
    for (mut speck, mut place, mut seen, mut material) in &mut dust {
        let Some(eye) = eye else {
            seen.set_if_neq(Visibility::Hidden);
            continue;
        };
        let swirl = Vec3::new(
            (t * 0.31 + speck.phase).sin(),
            (t * 0.23 + speck.phase * 1.7).sin() * 0.5,
            (t * 0.27 + speck.phase * 0.6).cos(),
        ) * 0.025;
        speck.at = (speck.at + (speck.drift + swirl) * step).rem_euclid(DUST);
        // It hangs in the room and does not move along with the eye.
        let corner = Vec3::new(eye.x - DUST.x / 2.0, 0.05, eye.z - DUST.z / 2.0);
        let mut at = corner + (speck.at - corner).rem_euclid(DUST);
        at.y = 0.05 + speck.at.y;
        let intensity = if reference {
            1.0
        } else if powered {
            light.lights.as_ref().map_or(0.0, |field| field.at(at))
        } else {
            0.0
        };
        if intensity < 0.04 {
            seen.set_if_neq(Visibility::Hidden);
            continue;
        }
        lit += 1;
        let tier = ((intensity * DUST_LEVELS as f32).ceil() as usize).clamp(1, DUST_LEVELS) - 1;
        if material.0 != looks.0[tier] {
            material.0 = looks.0[tier].clone();
        }
        seen.set_if_neq(Visibility::Inherited);
        place.translation = at;
    }
    if doppely::perf::enabled() && t - *log_at >= 10.0 {
        *log_at = t;
        println!("DUST_DIAG illuminated={lit} total={DUST_COUNT} powered={powered}");
    }
}

/// Thin shells inside each other: together they fade towards their sides.
const SHELLS: usize = 7;
/// Light one shell adds right under the lamp.
const RAY: f32 = 0.013;

/// The rays under all lamps that shine, one mesh for the whole base.
pub fn rays(lamps: &[Lamp]) -> Mesh {
    let mut positions = Vec::<[f32; 3]>::new();
    let mut colors = Vec::<[f32; 4]>::new();
    let mut indices = Vec::<u32>::new();
    for lamp in lamps.iter().filter(|lamp| !lamp.dead) {
        for shell in 0..SHELLS {
            let part = (shell + 1) as f32 / SHELLS as f32;
            // Half of the tubes, and how far the light has spread near the floor.
            let ring = |down: f32| {
                let long = 0.58 * (0.55 + 0.45 * part) + 0.62 * part * down;
                let wide = 0.13 * part + 0.75 * part * down;
                let (x, z) = if lamp.along_x {
                    (long, wide)
                } else {
                    (wide, long)
                };
                [(-x, -z), (x, -z), (x, z), (-x, z)]
                    .map(|(x, z)| Vec3::new(lamp.at.x + x, 2.88 - 2.5 * down, lamp.at.z + z))
            };
            for (down, light) in [(0.0, 1.0f32), (0.35, 0.5), (0.7, 0.16), (1.0, 0.0)] {
                let base = positions.len() as u32;
                let c = lamp.color * RAY * light;
                for corner in ring(down) {
                    positions.push(corner.to_array());
                    colors.push([c.x, c.y, c.z, 1.0]);
                }
                if down < 1.0 {
                    for i in 0..4u32 {
                        let (a, b) = (base + i, base + (i + 1) % 4);
                        indices.extend([a, b, b + 4, a, b + 4, a + 4]);
                    }
                }
            }
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(indices))
}

pub fn ray_look() -> (StandardMaterial, NoFrustumCulling) {
    let look = StandardMaterial {
        base_color: Color::WHITE,
        unlit: true,
        fog_enabled: false,
        alpha_mode: AlphaMode::Add,
        double_sided: true,
        cull_mode: None,
        ..default()
    };
    (look, NoFrustumCulling)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_come_only_from_lamps_that_shine() {
        let lamp = |x: f32, dead| Lamp {
            at: Vec3::new(x, 2.86, 0.0),
            color: Vec3::ONE,
            along_x: true,
            dead,
        };
        let one = rays(&[lamp(0.0, false), lamp(20.0, true)]);
        assert_eq!(one.count_vertices(), SHELLS * 16);
        let places = one.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        assert!(places.as_float3().unwrap().iter().all(|p| p[0] < 2.0));
    }

    #[test]
    fn breathing_stays_small() {
        for i in 0..600 {
            let mut at = Transform::IDENTITY;
            sway(i as f32 * 0.1, &mut at);
            assert!(at.rotation.angle_between(Quat::IDENTITY) < 0.012);
            assert!(at.translation.length() < 0.01);
        }
    }
}
