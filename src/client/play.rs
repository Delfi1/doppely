//! Stage 4: control of the window client during a match.
//!
//! - An employee sees through the eyes of the own body: mouse, WASD, Shift to run.
//! - The observer (D02) has no body on days 1–2 and gets a free camera that exists only in
//!   this process; nothing about it is sent (D05).
//! - Others are drawn with the [`employee`] model, told apart only by the number on the back
//!   and the colour on the shoulders (stage 7): no names. F notes a number ([`super::suit`]).
//!   Without the model they are capsules with a bar where they look.
//! - Q held opens the menu of gestures (stage 7, [`super::wheel`]).
//! - A click captures the mouse, Esc or losing focus frees it. The inspection mode (F3)
//!   takes the camera over and frees the mouse.

use avian3d::prelude::*;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use doppely::character::{self, Character, EYE_HEIGHT, HEIGHT, Intent, RADIUS};
use doppely::day::Stance;
use doppely::fall::{FALL, Fall};
use doppely::map::MAP_HALF_M;
use doppely::work::Acts;

use super::characters::{Own, Wish};
use super::employee::{self, Employee};
use super::scene::{ShownScene, WorldCamera};
use super::suit::{self, Noted};
use super::wheel::{self, Wheel};
use super::*;

/// Radians per pixel of mouse travel.
const SENSITIVITY: f32 = 0.0022;
const VIEW_ANGLE: f32 = 70.0 * std::f32::consts::PI / 180.0;
const GHOST_SPEED: f32 = 6.0;
const GHOST_FAST: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum View {
    /// Lobby, loading, inspection: the scene's own viewpoints.
    #[default]
    Scene,
    Body,
    Ghost,
}

#[derive(Resource, Default)]
pub struct Play {
    pub view: View,
    pub captured: bool,
    /// The observer's camera.
    eye: Vec3,
    yaw: f32,
    pitch: f32,
}

/// For the UI: "" outside a match, "free" or "captured" mouse in it.
#[react_event(name = "play.state")]
pub struct PlayState {
    pub mouse: String,
}

pub struct PlayPlugin;

impl Plugin for PlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Play>()
            .init_resource::<Wheel>()
            .init_resource::<Noted>()
            .add_systems(
                Update,
                (
                    choose_view,
                    capture,
                    wheel::turn,
                    steer.run_if(not(resource_exists::<film::Film>)),
                    suit::note,
                )
                    .chain()
                    .after(super::scene::inspect)
                    .before(super::scene::place_camera),
            )
            .add_systems(
                PostUpdate,
                (look_through, dress.run_if(employee::settled), pose_avatars)
                    .chain()
                    // The pose drawn this frame: between ticks and with corrections smoothed.
                    .after(RollbackSystems::VisualCorrection)
                    .before(TransformSystems::Propagate),
            );
    }
}

fn choose_view(
    member: Res<Membership>,
    mut shown: ResMut<ShownScene>,
    bodies: Query<(), Own>,
    mut play: ResMut<Play>,
    mut wish: ResMut<Wish>,
    mut camera: Query<(&mut Projection, &Transform), With<WorldCamera>>,
) {
    let view = match member.role {
        _ if shown.key.is_none() || shown.inspect => View::Scene,
        // Between two days there is no body for a moment: the picture stays.
        Some(Role::Employee | Role::Doppelganger)
            if !bodies.is_empty() || play.view == View::Body =>
        {
            View::Body
        }
        Some(Role::Observer) => View::Ghost,
        _ => View::Scene,
    };
    // Out of the match, whichever system noticed it first: the next one starts afresh.
    if view == View::Scene && play.view == View::Scene && member.role.is_none() {
        if play.eye != Vec3::ZERO {
            *play = Play::default();
        }
        return;
    }
    if view == play.view {
        return;
    }
    // The match has just begun: control at once, without a click. Not after the inspection.
    if play.view == View::Scene && play.eye == Vec3::ZERO {
        play.captured = true;
        if let Some(start) = shown.views.iter().find(|v| v.name == "Barracks") {
            play.eye = start.eye;
            let way = (start.target - start.eye).normalize_or(Vec3::NEG_Z);
            play.yaw = f32::atan2(-way.x, -way.z);
            play.pitch = way.y.asin();
        }
    }
    // Struck down: looks on from where the body was.
    if (play.view, view) == (View::Body, View::Ghost)
        && let Ok((_, at)) = camera.single()
    {
        (play.eye, play.yaw, play.pitch) = (at.translation, wish.0.yaw, wish.0.pitch);
        wish.0.walk = Vec2::ZERO;
        wish.0.acts = Acts::default();
    }
    play.view = view;
    if view == View::Scene {
        wish.0.walk = Vec2::ZERO;
        wish.0.acts = Acts::default();
        if member.role.is_none() {
            *play = Play::default();
        }
        // Back to the scene's viewpoint.
        shown.set_changed();
    }
    for (mut projection, _) in &mut camera {
        *projection = match view {
            View::Scene => Projection::default(),
            _ => Projection::Perspective(PerspectiveProjection {
                fov: VIEW_ANGLE,
                ..default()
            }),
        };
    }
}

fn capture(
    own: Query<&Stance, Own>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    ui: Query<&ReactInteraction>,
    mut play: ResMut<Play>,
    mut window: Query<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
    events: ReactEvents,
    mut sent: Local<String>,
    film: Option<Res<film::Film>>,
    state: Query<&ServerState>,
    mut paused: Local<bool>,
) {
    let Ok((window, mut cursor)) = window.single_mut() else {
        return;
    };
    let playing = play.view != View::Scene;
    let over_ui = ui.iter().any(|i| *i != ReactInteraction::None);
    let played = playing && film.is_some();
    // The results need the mouse: there is nothing left to walk for.
    let over = state.iter().any(|state| *state == ServerState::Ended);
    // The next day begins like the first one: control at once.
    let morning = std::mem::replace(&mut *paused, over) && !over;
    let mid = play.view == View::Body && own.iter().any(|s| s.screen);
    let captured = playing
        && window.focused
        && (mid || !keys.just_pressed(KeyCode::Escape))
        && (play.captured || morning || (buttons.just_pressed(MouseButton::Left) && !over_ui));
    let captured = captured && !played && !over;
    if play.captured != captured {
        play.captured = captured;
    }
    let (grab, visible) = if captured && !mid {
        (CursorGrabMode::Locked, false)
    } else {
        (CursorGrabMode::None, true)
    };
    if cursor.grab_mode != grab || cursor.visible != visible {
        cursor.grab_mode = grab;
        cursor.visible = visible;
    }
    let mouse = match (playing, captured || played) {
        (false, _) => "",
        (true, false) => "free",
        (true, true) => "captured",
    };
    if *sent != mouse {
        *sent = mouse.into();
        events.send(&PlayState {
            mouse: mouse.into(),
        });
    }
}

/// Mouse travel turned into a new look.
fn turned(yaw: f32, pitch: f32, travel: Vec2) -> (f32, f32) {
    let look = Intent::new(
        Vec2::ZERO,
        yaw - travel.x * SENSITIVITY,
        pitch - travel.y * SENSITIVITY,
        false,
    );
    (look.yaw, look.pitch)
}

/// E — use, G — put down, Tab — the screen on the arm, 1–3 — slot.
fn acts(keys: &ButtonInput<KeyCode>) -> Acts {
    let slots = [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3];
    (Acts::SLOT.into_iter().zip(slots))
        .chain([
            (Acts::INTERACT, KeyCode::KeyE),
            (Acts::DROP, KeyCode::KeyG),
            (Acts::SCREEN, KeyCode::Tab),
        ])
        .fold(Acts::default(), |acts, (act, key)| {
            // A tap shorter than a frame is already released here.
            acts.with(act, keys.pressed(key) || keys.just_pressed(key))
        })
}

fn steer(
    fixed: Res<Time<Fixed>>,
    mut tab: Local<Option<std::time::Duration>>,
    own: Query<&Stance, Own>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<AccumulatedMouseMotion>,
    time: Res<Time>,
    wheel: Res<Wheel>,
    mut play: ResMut<Play>,
    mut wish: ResMut<Wish>,
) {
    if !play.captured {
        *tab = None;
        if play.view == View::Body {
            wish.0.walk = Vec2::ZERO;
            wish.0.acts = Acts::default();
        }
        return;
    }
    let axis = |plus, minus| f32::from(keys.pressed(plus)) - f32::from(keys.pressed(minus));
    let walk = Vec2::new(
        axis(KeyCode::KeyD, KeyCode::KeyA),
        axis(KeyCode::KeyW, KeyCode::KeyS),
    );
    let run = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    match play.view {
        View::Scene => {}
        View::Body => {
            // The open menu of gestures takes the mouse.
            let travel = if wheel.open || own.iter().any(|s| s.screen) {
                Vec2::ZERO
            } else {
                mouse.delta
            };
            let (yaw, pitch) = turned(wish.0.yaw, wish.0.pitch, travel);
            // Keep a tap until the next fixed input sample, even above 400 FPS.
            if keys.just_pressed(KeyCode::Tab) {
                *tab = Some(fixed.elapsed());
            }
            let mut action = acts(&keys);
            if *tab == Some(fixed.elapsed()) {
                action = action.with(Acts::SCREEN, true);
            }
            wish.0 = Intent::new(walk, yaw, pitch, run).with_acts(action);
        }
        View::Ghost => {
            let (yaw, pitch) = turned(play.yaw, play.pitch, mouse.delta);
            (play.yaw, play.pitch) = (yaw, pitch);
            let way = character::look_rotation(yaw, pitch) * Vec3::new(walk.x, 0.0, -walk.y);
            let speed = if run { GHOST_FAST } else { GHOST_SPEED };
            let eye = play.eye + way.clamp_length_max(1.0) * speed * time.delta_secs();
            let edge = MAP_HALF_M + 8.0;
            play.eye = eye.clamp(Vec3::new(-edge, 0.3, -edge), Vec3::new(edge, 40.0, edge));
        }
    }
}

pub fn look_through(
    play: Res<Play>,
    wish: Res<Wish>,
    time: Res<Time>,
    body: Query<&Position, Own>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
    shown: Res<ShownScene>,
    mut fixed: Local<Option<Option<usize>>>,
) {
    // Diagnostic only: a common static room/corridor camera across independent A/B matches.
    let index = *fixed.get_or_insert_with(|| {
        if !doppely::perf::enabled() {
            return None;
        }
        std::env::args()
            .skip_while(|a| a != "--perf-fixed-view")
            .nth(1)?
            .parse()
            .ok()
    });
    if play.view == View::Body
        && let Some(v) = index.and_then(|i| shown.views.get(i))
    {
        for mut camera in &mut camera {
            *camera = Transform::from_translation(v.eye).looking_at(v.target, Vec3::Y);
        }
        return;
    }
    let (eye, yaw, pitch) = match play.view {
        View::Scene => return,
        View::Ghost => (play.eye, play.yaw, play.pitch),
        View::Body => match body.single() {
            // The look is the player's newest one, not the last tick's.
            Ok(position) => (character::eye(position.0), wish.0.yaw, wish.0.pitch),
            Err(_) => return,
        },
    };
    for mut camera in &mut camera {
        *camera =
            Transform::from_translation(eye).with_rotation(character::look_rotation(yaw, pitch));
        if play.view == View::Body {
            super::air::sway(time.elapsed_secs_wrapped(), &mut camera);
        }
    }
}

/// The drawn stand-in of one interpolated body.
#[derive(Component)]
pub struct Avatar {
    pub of: Entity,
    /// Of a capsule; `employee` turns the head of the model.
    head: Option<Entity>,
    /// Hit by the serum: how it falls and for how many seconds already.
    pub fall: Option<(Fall, f32)>,
}

/// Half of the capsule's depth: it lies on the floor, not in it.
const THICK: f32 = 0.16;

/// Whom one sees from outside: everybody else, and the own body once it is dead.
type Seen<'w, 's> = Query<
    'w,
    's,
    (Entity, Option<&'static Stance>, Has<Predicted>),
    (With<Character>, With<Position>, With<Rotation>),
>;

/// Capsule and bar meshes, their two colours; made once.
type Looks = (Handle<Mesh>, Handle<Mesh>, [Handle<StandardMaterial>; 2]);

/// One avatar per other body; it goes away together with the body.
pub fn dress(
    bodies: Seen,
    avatars: Query<(Entity, &Avatar)>,
    employee: Option<Res<Employee>>,
    mut looks: Local<Option<Looks>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    for (entity, avatar) in &avatars {
        if !bodies.contains(avatar.of) {
            commands.entity(entity).despawn();
        }
    }
    for (body, stance, own) in &bodies {
        let down = stance.is_some_and(|stance| stance.down);
        if own && !down || avatars.iter().any(|(_, avatar)| avatar.of == body) {
            continue;
        }
        let avatar = commands
            .spawn((
                Avatar {
                    of: body,
                    head: None,
                    fall: None,
                },
                Visibility::default(),
            ))
            .insert(Transform::default())
            .id();
        if (employee.as_ref()).is_some_and(|employee| employee.dress(avatar, &mut commands)) {
            continue;
        }
        let (capsule, bar, [skin, dark]) = looks.get_or_insert_with(|| {
            (
                meshes.add(Capsule3d::new(RADIUS, HEIGHT - 2.0 * RADIUS)),
                meshes.add(Cuboid::new(0.34, 0.1, 0.3)),
                [Color::srgb(0.85, 0.5, 0.2), Color::srgb(0.08, 0.08, 0.1)].map(|color| {
                    materials.add(StandardMaterial {
                        base_color: color,
                        perceptual_roughness: 0.8,
                        ..default()
                    })
                }),
            )
        });
        let head = commands
            .spawn((Transform::default(), Visibility::default()))
            .with_child((
                Mesh3d(bar.clone()),
                MeshMaterial3d(dark.clone()),
                Transform::from_xyz(0.0, 0.0, -RADIUS),
            ))
            .id();
        let head_of = Avatar {
            of: body,
            head: Some(head),
            fall: None,
        };
        commands
            .entity(avatar)
            .insert((
                head_of,
                Mesh3d(capsule.clone()),
                MeshMaterial3d(skin.clone()),
            ))
            .add_child(head);
    }
}

/// The body stays upright and turns, the bar of a capsule at eye height also nods.
pub fn pose_avatars(
    bodies: Query<(&Position, &Rotation, Option<&Stance>), With<Character>>,
    mut avatars: Query<(Entity, &mut Avatar)>,
    mut transforms: Query<&mut Transform>,
    source: Option<Res<super::scene::SceneSource>>,
    time: Res<Time>,
) {
    for (entity, mut avatar) in &mut avatars {
        let Ok((position, rotation, stance)) = bodies.get(avatar.of) else {
            continue;
        };
        let (yaw, pitch) = character::look_angles(rotation.0);
        if let Ok(mut body) = transforms.get_mut(entity) {
            // Standing on the floor, without the gap the movement needs.
            body.translation = position.0.with_y(HEIGHT / 2.0);
            body.rotation = Quat::from_rotation_y(yaw);
            if stance.is_some_and(|stance| stance.down) {
                let world = source.as_ref().and_then(|source| source.world.as_ref());
                let (fall, age) = avatar.fall.unwrap_or_else(|| {
                    let fall = world.map(|world| Fall::choose(world, position.0, yaw));
                    (fall.unwrap_or_default(), 0.0)
                });
                let age = (age + time.delta_secs()).min(FALL);
                avatar.fall = Some((fall, age));
                let (turn, aside) = fall.at(age);
                body.translation += aside;
                if avatar.head.is_none() {
                    // The clip does the rest.
                    body.rotation *= Quat::from_rotation_y(turn);
                } else {
                    // About the heels, faster and faster.
                    let part = (age / FALL).powi(2);
                    let heels = body.translation - Vec3::Y * HEIGHT / 2.0;
                    let turn = Quat::from_rotation_y(fall.way());
                    body.rotation *= turn
                        * Quat::from_rotation_x(part * std::f32::consts::FRAC_PI_2)
                        * turn.inverse();
                    body.translation =
                        heels + body.rotation * Vec3::Y * HEIGHT / 2.0 + Vec3::Y * part * THICK;
                }
            }
        }
        if let Some(Ok(mut head)) = avatar.head.map(|head| transforms.get_mut(head)) {
            head.translation = Vec3::Y * (EYE_HEIGHT - HEIGHT / 2.0);
            head.rotation = Quat::from_rotation_x(pitch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::character::Character;

    #[test]
    fn mouse_turns_right_and_up_within_limits() {
        let (yaw, pitch) = turned(0.0, 0.0, Vec2::new(100.0, -100.0));
        assert!(yaw < 0.0 && pitch > 0.0);
        let forward = character::look_rotation(yaw, pitch) * Vec3::NEG_Z;
        assert!(forward.x > 0.0 && forward.y > 0.0, "{forward}");
        let (_, pitch) = turned(0.0, 0.0, Vec2::new(0.0, 1e6));
        assert_eq!(pitch, -character::PITCH_LIMIT);
    }

    /// The second match in the same window starts like the first: mouse captured, camera placed.
    #[test]
    fn leaving_a_match_forgets_its_view() {
        let mut app = App::new();
        app.init_resource::<Membership>()
            .init_resource::<ShownScene>()
            .init_resource::<Play>()
            .init_resource::<Wish>()
            .add_systems(Update, choose_view);
        let assign = |app: &mut App, role| {
            app.world_mut().resource_mut::<Membership>().role = role;
            app.update();
        };
        let start = |app: &mut App, x: f32| {
            let mut shown = app.world_mut().resource_mut::<ShownScene>();
            shown.key = Some((1, [1; 32]));
            shown.views = vec![doppely::map::scene::Viewpoint {
                name: "Barracks",
                eye: Vec3::new(x, 1.6, 0.0),
                target: Vec3::ZERO,
                inside: true,
            }];
        };
        for x in [3.0, 9.0] {
            start(&mut app, x);
            assign(&mut app, Some(Role::Observer));
            let play = app.world().resource::<Play>();
            assert!(play.captured && play.view == View::Ghost);
            assert_eq!(play.eye.x, x);
            // The map goes a frame before the role does.
            app.world_mut().resource_mut::<ShownScene>().key = None;
            app.update();
            assign(&mut app, None);
            assert_eq!(app.world().resource::<Play>().eye, Vec3::ZERO);
        }
    }

    #[test]
    fn others_get_one_upright_avatar_each() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
        ))
        .init_asset::<StandardMaterial>()
        .add_systems(Update, (dress, pose_avatars).chain());
        let rotation = character::look_rotation(1.0, -0.5);
        let body = app
            .world_mut()
            .spawn((
                Character,
                Interpolated,
                Position(Vec3::new(3.0, character::CENTER_HEIGHT, 4.0)),
                Rotation(rotation),
            ))
            .id();
        // The own body is never drawn.
        app.world_mut().spawn((
            Character,
            Predicted,
            Position::default(),
            Rotation::default(),
        ));
        for _ in 0..3 {
            app.update();
        }
        let world = app.world_mut();
        let (transform, avatar) = world
            .query::<(&Transform, &Avatar)>()
            .single(world)
            .unwrap();
        let (transform, head) = (*transform, avatar.head.unwrap());
        assert!((transform.rotation * Vec3::Y - Vec3::Y).length() < 1e-5);
        assert!((transform.translation - Vec3::new(3.0, HEIGHT / 2.0, 4.0)).length() < 1e-5);
        let head = *world.get::<Transform>(head).unwrap();
        assert!((transform.rotation * head.rotation).angle_between(rotation) < 1e-3);
        // The body leaves: capsule, head and bar go with it.
        world.despawn(body);
        app.update();
        app.update();
        let world = app.world_mut();
        assert_eq!(world.query::<&Avatar>().iter(world).count(), 0);
        assert_eq!(world.query::<&Mesh3d>().iter(world).count(), 0);
    }
}
