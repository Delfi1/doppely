//! A small, isolated 3D containment room behind the connection screen and lobby.
//! It has no network, simulation or gameplay entities. F3 still opens map inspection.
use super::{
    Membership,
    models::{Models, settled},
    scene::{SceneItem, ShownScene, WorldCamera},
    surface::{self, Covering, Finish},
};
use bevy::camera::visibility::{RenderLayers, VisibilitySystems};
use bevy::render::view::Tonemapping;
use doppely::*;

const LAYER: usize = 23;
const CAP: Vec3 = Vec3::new(-2.45, 0.0, -1.65);
const EYES: Vec3 = Vec3::new(2.85, 1.90, -2.35);

#[derive(Component)]
struct MenuCamera;
#[derive(Component)]
struct MenuLight;
#[derive(Component)]
struct MenuEyes;
#[derive(Component)]
struct EmergencyStrip;

#[derive(Resource, Default)]
struct MenuModels(bool);

pub struct MenuPlugin;
impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MenuModels>()
            .add_systems(Startup, setup)
            .add_systems(Update, (build_models.run_if(settled), animate_menu))
            .add_systems(
                PostUpdate,
                choose_camera.before(VisibilitySystems::VisibilityPropagate),
            );
    }
}

fn layer() -> RenderLayers {
    RenderLayers::layer(LAYER)
}

fn paint(color: Color) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        perceptual_roughness: 0.85,
        ..default()
    }
}

/// Whole glass and the filled, intact capsule interior are deliberately excluded.
fn capsule_piece(name: &str) -> bool {
    !name.starts_with("whole_")
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    commands.spawn((
        MenuCamera,
        Camera3d::default(),
        Camera {
            order: 0,
            clear_color: ClearColorConfig::Custom(Color::BLACK),
            ..default()
        },
        Projection::Perspective(PerspectiveProjection {
            fov: 42.0_f32.to_radians(),
            ..default()
        }),
        Transform::from_xyz(0.0, 1.7, 5.85).looking_at(Vec3::new(0.0, 1.45, -1.0), Vec3::Y),
        AmbientLight {
            color: Color::srgb(0.65, 0.13, 0.08),
            brightness: 12.0,
            ..default()
        },
        Tonemapping::Reinhard,
        layer(),
    ));
    // Same wall and floor finishes as the real containment room, lit only in this diorama.
    let mut textured = |covering| {
        let mut mat = surface::material(Finish::Covered(covering), &mut images);
        mat.unlit = false;
        mat.perceptual_roughness = 0.88;
        materials.add(mat)
    };
    let floor = textured(Covering::FloorContainment);
    let walls = textured(Covering::WallContainment);
    let ceiling = textured(Covering::Ceiling);
    let steel = materials.add(paint(Color::srgb(0.22, 0.25, 0.27)));
    let dark = materials.add(paint(Color::srgb(0.075, 0.086, 0.090)));
    let black = materials.add(StandardMaterial {
        base_color: Color::BLACK,
        unlit: true,
        ..default()
    });
    let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    // Tile large areas in two-metre panels, keeping the textures at their normal scale.
    let mut block = |at: Vec3, size: Vec3, mat: &Handle<StandardMaterial>| {
        commands.spawn((
            Mesh3d(cube.clone()),
            MeshMaterial3d(mat.clone()),
            Transform::from_translation(at).with_scale(size),
            layer(),
        ));
    };
    for x in -2..=2 {
        for z in -1..=3 {
            block(
                Vec3::new(x as f32 * 2.0, -0.10, z as f32 * 2.0),
                Vec3::new(2.0, 0.2, 2.0),
                &floor,
            );
            block(
                Vec3::new(x as f32 * 2.0, 3.42, z as f32 * 2.0),
                Vec3::new(2.0, 0.2, 2.0),
                &ceiling,
            );
        }
        for y in 0..2 {
            block(
                Vec3::new(x as f32 * 2.0, 0.85 + y as f32 * 1.7, -3.08),
                Vec3::new(2.0, 1.7, 0.16),
                &walls,
            );
        }
    }
    for z in -1..=3 {
        for x in [-5.0, 5.0] {
            block(
                Vec3::new(x, 1.7, z as f32 * 2.0),
                Vec3::new(0.16, 3.4, 2.0),
                &walls,
            );
        }
    }
    // Armored observation window behind the capsule; dark recess remains completely black.
    block(
        Vec3::new(-2.5, 1.52, -2.94),
        Vec3::new(2.8, 2.50, 0.12),
        &dark,
    );
    for x in [-3.88, -1.12] {
        block(
            Vec3::new(x, 1.52, -2.83),
            Vec3::new(0.11, 2.62, 0.18),
            &steel,
        );
    }
    for y in [0.27, 2.77] {
        block(
            Vec3::new(-2.5, y, -2.83),
            Vec3::new(2.86, 0.11, 0.18),
            &steel,
        );
    }
    block(
        Vec3::new(2.95, 1.7, -2.84),
        Vec3::new(3.0, 3.4, 0.12),
        &black,
    );
    block(
        Vec3::new(1.40, 1.7, -2.63),
        Vec3::new(0.24, 3.4, 0.54),
        &dark,
    );
    block(
        Vec3::new(-2.45, 3.14, -0.65),
        Vec3::new(1.35, 0.12, 0.27),
        &steel,
    );
    // Hood and a dim emergency strip; the camera-facing eyes get NO actual light source.
    let strip = materials.add(StandardMaterial {
        base_color: Color::srgb(0.70, 0.045, 0.016),
        unlit: true,
        ..default()
    });
    drop(block);
    commands.spawn((
        EmergencyStrip,
        Mesh3d(cube.clone()),
        MeshMaterial3d(strip),
        Transform::from_xyz(-2.45, 3.065, -0.65).with_scale(Vec3::new(1.15, 0.015, 0.15)),
        layer(),
    ));
    commands.spawn((
        MenuLight,
        SpotLight {
            color: Color::srgb(1.0, 0.115, 0.055),
            intensity: SPOT_POWER,
            range: 6.0,
            inner_angle: 0.27,
            outer_angle: 0.72,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(-2.45, 3.03, -0.65).looking_at(CAP + Vec3::new(0.0, 0.9, 0.0), Vec3::Y),
        layer(),
    ));
    // A very weak grazing light catches the glass and floor on the left, never the recess.
    commands.spawn((
        MenuLight,
        PointLight {
            color: Color::srgb(0.96, 0.15, 0.08),
            intensity: FILL_POWER,
            range: 3.1,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(-3.5, 1.45, 0.0),
        layer(),
    ));
    // A real torus has a hole: elongated vertical yellow rings, not filled eye discs.
    let ring = meshes.add(Torus::new(0.050, 0.076));
    let eye = materials.add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.91, 0.015),
        emissive: LinearRgba::rgb(4.0, 3.1, 0.015),
        unlit: true,
        ..default()
    });
    let glow = materials.add(StandardMaterial {
        base_color: Color::srgba(1.0, 0.80, 0.01, 0.13),
        unlit: true,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    let head = commands
        .spawn((MenuEyes, eye_pose(0.0), Visibility::Inherited))
        .id();
    for x in [-0.145, 0.145] {
        let at = Vec3::new(x, 0.0, 0.0);
        let turn = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        // Torus lies in XZ; after rotation its long axis is vertical on screen.
        commands.spawn((
            Mesh3d(ring.clone()),
            MeshMaterial3d(glow.clone()),
            Transform::from_translation(at - Vec3::Z * 0.035)
                .with_rotation(turn)
                .with_scale(Vec3::new(1.12, 0.50, 1.90)),
            layer(),
            ChildOf(head),
        ));
        commands.spawn((
            Mesh3d(ring.clone()),
            MeshMaterial3d(eye.clone()),
            Transform::from_translation(at)
                .with_rotation(turn)
                .with_scale(Vec3::new(0.82, 0.42, 1.46)),
            layer(),
            ChildOf(head),
        ));
    }
}

// Long quiet intervals separate groups. A group is usually one low-power outage,
// occasionally two or three irregular dips, like a brief electrical fault.
// Each pulse includes a genuine low-power hold, not merely an instantaneous minimum.
const FLICKERS: [(f32, f32, f32); 13] = [
    (6.2, 0.80, 0.05),
    (12.8, 0.52, 0.17),
    (0.31, 0.64, 0.035),
    (8.4, 0.90, 0.035),
    (15.1, 0.48, 0.12),
    (0.36, 0.49, 0.04),
    (0.29, 0.63, 0.06),
    (9.7, 0.71, 0.18),
    (13.5, 0.55, 0.04),
    (0.40, 0.69, 0.08),
    (7.6, 0.83, 0.08),
    (11.4, 0.78, 0.16),
    (8.9, 0.86, 0.06),
];
const SPOT_POWER: f32 = 56000.0;
const FILL_POWER: f32 = 7000.0;

fn emergency_power(seconds: f32) -> f32 {
    let cycle: f32 = FLICKERS.iter().map(|(rest, dip, _)| rest + dip).sum();
    let mut t = seconds.rem_euclid(cycle);
    for (rest, dip, floor) in FLICKERS {
        if t < rest {
            return 1.0;
        }
        t -= rest;
        if t < dip {
            // First 20% fade down, 53% at minimum, last 27% recover.
            let p = t / dip;
            let phase = (p / 0.20).min((1.0 - p) / 0.27).min(1.0);
            let ease = phase * phase * (3.0 - 2.0 * phase);
            return 1.0 - (1.0 - floor) * ease;
        }
        t -= dip;
    }
    1.0
}

// A quiet visual Easter egg, scheduled on time actually spent looking at the menu.
// International timing, Russian Morse alphabet: "Я ТЕБЯ ВИЖУ".
const MORSE_UNIT: f32 = 0.42;
const MORSE_WORDS: [&[&str]; 3] = [
    &[".-.-"],
    &["-", ".", "-...", ".-.-"],
    &[".--", "..", "...-", "..-"],
];
fn morse_pattern() -> Vec<bool> {
    let mut pattern = vec![false; 7]; // a clear dark lead-in
    for (wi, word) in MORSE_WORDS.iter().enumerate() {
        if wi > 0 {
            pattern.extend([false; 7]);
        }
        for (li, letter) in word.iter().enumerate() {
            if li > 0 {
                pattern.extend([false; 3]);
            }
            for (mi, mark) in letter.bytes().enumerate() {
                if mi > 0 {
                    pattern.push(false);
                }
                pattern.extend(std::iter::repeat_n(true, if mark == b'.' { 1 } else { 3 }));
            }
        }
    }
    pattern.extend([false; 7]);
    pattern
}

fn rare_wait(sample: f32) -> f32 {
    // At least 30, at most 90 minutes of title/lobby time, selected anew each time.
    1800.0 + sample.clamp(0.0, 1.0) * 3600.0
}

struct MorseEvent {
    remaining: f32,
    playing: Option<f32>,
    pattern: Vec<bool>,
}
impl Default for MorseEvent {
    fn default() -> Self {
        // Explicit local performance/QA invocation only; ordinary launches are never accelerated.
        let demo =
            doppely::perf::enabled() && std::env::args_os().any(|a| a == "--perf-menu-morse");
        Self::new(if demo {
            3.0
        } else {
            rare_wait(rand::random::<f32>())
        })
    }
}
impl MorseEvent {
    fn new(wait: f32) -> Self {
        Self {
            remaining: wait,
            playing: None,
            pattern: morse_pattern(),
        }
    }

    fn reset(&mut self, next: f32) {
        self.playing = None;
        self.remaining = next;
    }

    fn advance(&mut self, dt: f32, visible: bool) -> Option<f32> {
        if !visible {
            // Countdown is paused; don't resume half of a sentence after a match.
            if self.playing.is_some() {
                self.reset(rare_wait(rand::random::<f32>()));
            }
            return None;
        }
        let t = if let Some(t) = self.playing {
            t + dt
        } else {
            self.remaining -= dt;
            if self.remaining > 0.0 {
                return None;
            }
            if doppely::perf::enabled() {
                println!("MENU MORSE begin units={}", self.pattern.len());
            }
            -self.remaining
        };
        let unit = (t / MORSE_UNIT).floor() as usize;
        if let Some(&on) = self.pattern.get(unit) {
            self.playing = Some(t);
            // The dark phase leaves just the faint background; eyes never flicker.
            Some(if on { 1.0 } else { 0.015 })
        } else {
            self.reset(rare_wait(rand::random::<f32>()));
            if doppely::perf::enabled() {
                println!("MENU MORSE end");
            }
            None
        }
    }
}

fn eye_pose(t: f32) -> Transform {
    let breath = (t * std::f32::consts::TAU / 4.9).sin();
    // Two different slow periods keep the swaying from reading as a looping metronome.
    let sway = (t * 0.57).sin();
    let drift = (t * 0.31 + 0.65).sin();
    Transform::from_translation(
        EYES + Vec3::new(
            0.071 * sway + 0.026 * drift,
            0.047 * breath + 0.020 * (t * 0.43).sin(),
            0.037 * breath,
        ),
    )
    .with_rotation(Quat::from_euler(
        EulerRot::ZYX,
        0.085 * sway + 0.025 * drift,
        0.105 * drift,
        0.032 * breath,
    ))
}

fn animate_menu(
    time: Res<Time>,
    membership: Res<Membership>,
    shown: Res<ShownScene>,
    mut elapsed: Local<f32>,
    mut eyes: Query<&mut Transform, With<MenuEyes>>,
    mut spot: Query<&mut SpotLight, With<MenuLight>>,
    mut fill: Query<&mut PointLight, With<MenuLight>>,
    strips: Query<&MeshMaterial3d<StandardMaterial>, With<EmergencyStrip>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut previous: Local<Option<f32>>,
    mut morse: Local<MorseEvent>,
) {
    let visible = menu_visible(membership.role, shown.inspect, shown.key.is_some());
    let signal = morse.advance(time.delta_secs(), visible);
    if !visible {
        return;
    }
    *elapsed = (*elapsed + time.delta_secs()).rem_euclid(86400.0);
    for mut transform in &mut eyes {
        *transform = eye_pose(*elapsed);
    }
    let factor = signal.unwrap_or_else(|| emergency_power(*elapsed));
    if previous.is_some_and(|p| (p - factor).abs() < 0.001) {
        return;
    }
    // Diagnostic output only on the two edges of each dimming event.
    if doppely::perf::enabled() && previous.is_some_and(|p| (p < 0.995) != (factor < 0.995)) {
        println!("MENU LIGHT t={:.2} power={:.3}", *elapsed, factor);
    }
    *previous = Some(factor);
    for mut lamp in &mut spot {
        lamp.intensity = SPOT_POWER * factor;
    }
    for mut lamp in &mut fill {
        lamp.intensity = FILL_POWER * factor;
    }
    for strip in &strips {
        if let Some(mut mat) = materials.get_mut(&strip.0) {
            let v = factor.sqrt();
            mat.base_color = Color::srgb(0.70 * v, 0.045 * v, 0.016 * v);
        }
    }
}

fn build_models(
    mut commands: Commands,
    models: Res<Models>,
    mut built: ResMut<MenuModels>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if built.0 {
        return;
    }
    built.0 = true;
    if let Some(pieces) = models.get("prp_capsule") {
        for p in pieces.iter().filter(|p| capsule_piece(&p.node)) {
            let mut t = p.at;
            t.translation += CAP;
            let material = if p.node == "lamp" {
                materials.add(StandardMaterial {
                    base_color: Color::srgb(0.44, 0.028, 0.012),
                    unlit: true,
                    ..default()
                })
            } else if p.node == "gauge" {
                materials.add(StandardMaterial {
                    base_color: Color::srgb(0.10, 0.13, 0.14),
                    unlit: true,
                    ..default()
                })
            } else {
                p.material.clone()
            };
            commands.spawn((Mesh3d(p.mesh.clone()), MeshMaterial3d(material), t, layer()));
        }
    }
    if let Some(pieces) = models.get("flo_drain") {
        for p in pieces {
            let mut t = p.at;
            t.translation += CAP + Vec3::new(0.0, 0.015, 1.12);
            commands.spawn((
                Mesh3d(p.mesh.clone()),
                MeshMaterial3d(p.material.clone()),
                t,
                layer(),
            ));
        }
    }
}

fn menu_visible(role: Option<Role>, inspection: bool, map_ready: bool) -> bool {
    !map_ready || (role.is_none() && !inspection)
}

fn choose_camera(
    membership: Res<Membership>,
    shown: Res<ShownScene>,
    // Directional lighting can affect another camera's shading even without overlapping
    // shadow layers. Disable all lights belonging to the inactive scene, not their intensities.
    mut world_lights: Query<
        &mut Visibility,
        (
            With<SceneItem>,
            Without<MenuLight>,
            Or<(With<DirectionalLight>, With<PointLight>, With<SpotLight>)>,
        ),
    >,
    mut menu_lights: Query<&mut Visibility, (With<MenuLight>, Without<SceneItem>)>,
    mut menu: Query<
        &mut Camera,
        (
            With<MenuCamera>,
            Without<WorldCamera>,
            Without<IsDefaultUiCamera>,
        ),
    >,
    mut world: Query<
        &mut Camera,
        (
            With<WorldCamera>,
            Without<MenuCamera>,
            Without<IsDefaultUiCamera>,
        ),
    >,
    mut ui: Query<
        &mut Camera,
        (
            With<IsDefaultUiCamera>,
            Without<MenuCamera>,
            Without<WorldCamera>,
        ),
    >,
) {
    let visible = menu_visible(membership.role, shown.inspect, shown.key.is_some());
    let light_visibility = |on| {
        if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    };
    for mut light in &mut world_lights {
        light.set_if_neq(light_visibility(!visible));
    }
    for mut light in &mut menu_lights {
        light.set_if_neq(light_visibility(visible));
    }
    for mut c in &mut menu {
        if c.is_active != visible {
            c.is_active = visible;
        }
    }
    for mut c in &mut world {
        if c.is_active == visible {
            c.is_active = !visible;
        }
    }
    for mut c in &mut ui {
        if c.order != 2 {
            c.order = 2;
        }
        if !matches!(c.clear_color, ClearColorConfig::None) {
            c.clear_color = ClearColorConfig::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_and_lobby_use_diorama_but_play_and_inspection_use_map() {
        assert!(menu_visible(None, false, false));
        assert!(menu_visible(None, false, true));
        assert!(!menu_visible(None, true, true));
        assert!(!menu_visible(Some(Role::Employee), false, true));
        assert!(!menu_visible(Some(Role::Observer), false, true));
        assert!(menu_visible(Some(Role::Employee), false, false));
    }
    #[test]
    fn flicker_has_long_pauses_and_occasional_double_and_triple_outages() {
        let mut start = 0.0;
        let mut groups = Vec::new();
        let mut count = 0;
        for (rest, dip, floor) in FLICKERS {
            if rest >= 6.0 {
                if count > 0 {
                    groups.push(count);
                }
                count = 1;
                assert!(rest <= 16.0);
            } else {
                count += 1;
                assert!((0.28..=0.45).contains(&rest));
            }
            assert!((0.45..=0.95).contains(&dip));
            assert_eq!(emergency_power(start + rest / 2.0), 1.0);
            for p in [0.24, 0.42, 0.64, 0.72] {
                assert!((emergency_power(start + rest + dip * p) - floor).abs() < 0.001);
            }
            assert!((emergency_power(start + rest + dip) - 1.0).abs() < 0.001);
            start += rest + dip;
        }
        groups.push(count);
        assert!(groups.contains(&1) && groups.contains(&2) && groups.contains(&3));
        assert!(groups.iter().all(|n| *n <= 3));
        assert!(
            groups.iter().filter(|n| **n == 1).count() > groups.iter().filter(|n| **n > 1).count()
        );
        assert!((emergency_power(start + 1.0) - 1.0).abs() < 0.001);
    }
    #[test]
    fn russian_morse_lamp_encodes_exact_sentence_and_standard_gaps() {
        // Decode the actual light program, not just its source spelling.
        let bits = morse_pattern();
        let mut runs = Vec::new();
        for bit in bits {
            match runs.last_mut() {
                Some((last, count)) if *last == bit => *count += 1,
                _ => runs.push((bit, 1usize)),
            }
        }
        assert_eq!(runs.first(), Some(&(false, 7)));
        assert_eq!(runs.last(), Some(&(false, 7)));
        let mut decoded = String::new();
        for &(on, len) in &runs[1..runs.len() - 1] {
            match (on, len) {
                (true, 1) => decoded.push('.'),
                (true, 3) => decoded.push('-'),
                (false, 1) => (),
                (false, 3) => decoded.push(' '),
                (false, 7) => decoded.push_str(" / "),
                _ => panic!("invalid Morse run: {on} {len}"),
            }
        }
        assert_eq!(decoded, ".-.- / - . -... .-.- / .-- .. ...- ..-");
        assert!(MORSE_UNIT >= 0.4);
    }
    #[test]
    fn morse_is_rare_pauses_outside_menu_and_resumes_normal_flicker() {
        assert_eq!(rare_wait(0.0), 1800.0);
        assert_eq!(rare_wait(1.0), 5400.0);
        let mut signal = MorseEvent::new(1800.0);
        assert_eq!(signal.advance(7200.0, false), None);
        assert_eq!(signal.advance(1799.0, true), None);
        assert_eq!(signal.advance(1.0, true), Some(0.015));
        assert_eq!(signal.advance(7.5 * MORSE_UNIT, true), Some(1.0));
        assert_eq!(signal.advance(100.0, true), None);
        assert!(signal.remaining >= 1800.0 && signal.remaining <= 5400.0);
        assert_eq!(signal.advance(60.0, true), None);
        let mut interrupted = MorseEvent::new(0.0);
        assert_eq!(interrupted.advance(0.0, true), Some(0.015));
        assert_eq!(interrupted.advance(1.0, false), None);
        assert!(interrupted.playing.is_none());
        assert!(interrupted.remaining >= 1800.0);
    }
    #[test]
    fn eyes_sway_together_without_leaving_the_corner() {
        let first = eye_pose(0.0);
        let mut distance: f32 = 0.0;
        for i in 0..1200 {
            let pose = eye_pose(i as f32 * 0.05);
            assert!((pose.translation - EYES).length() < 0.15);
            assert!(pose.translation.y > 1.80);
            // Rigid head transform preserves the distance between rings.
            let l = pose.transform_point(Vec3::new(-0.145, 0.0, 0.0));
            let r = pose.transform_point(Vec3::new(0.145, 0.0, 0.0));
            assert!((l.distance(r) - 0.29).abs() < 0.001);
            distance = distance.max(pose.translation.distance(first.translation));
        }
        assert!(distance > 0.10);
    }

    #[test]
    fn broken_capsule_excludes_intact_glass_and_body() {
        assert!(!capsule_piece("whole_glass"));
        assert!(!capsule_piece("whole_body"));
        assert!(capsule_piece("broken_glass"));
        assert!(capsule_piece("broken_hose"));
        assert!(capsule_piece("prp_capsule"));
    }
}
