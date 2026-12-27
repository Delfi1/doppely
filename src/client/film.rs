//! `--film DIR`: the window client plays by itself (see [`super::autopilot`]) and saves what it
//! shows every two seconds, so that the picture can be checked without a person. The window stays
//! hidden and leaves the mouse and keyboard alone.
//!
//! Debug builds know `--watch` too: the camera goes round the other players instead, one after
//! another, so that their looks can be checked. `--tour` puts it into the main corridor, over the
//! base and before every cut corner, `--stations` before the workplaces of the serum. `--torn` tears the suits of all others. `--hands canister|vial|crate|parcel|injector` looks closely and often at
//! another player and draws that thing in the hands of all of them. `--gesture NAMES|all` draws
//! them showing gestures, seen from the front, the side and far away; `--wheel` opens the menu of
//! gestures; `--deeds` draws others at work, one deed after another; `--rooms` goes through the
//! rooms; `--backs` goes behind the
//! others, near and far, for their numbers and colours.

use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use std::io::Write;
use std::path::PathBuf;

use super::play::Avatar;
use super::scene::{SceneSource, WorldCamera};
use super::work::Tasks;
use super::*;
use doppely::character::Character;
use doppely::gesture::{Gesture, GestureKind};
use doppely::map::MAP_HALF_M;
use doppely::work::{Hands, ItemKind, Sign};

const PERIOD: f32 = 2.0;

#[derive(Resource)]
pub struct Film {
    folder: PathBuf,
    timer: Timer,
    shots: u32,
    playing: bool,
    /// Pictures of the lobby as well.
    lobby: bool,
}

/// `--host`: the window came first and presses the buttons of a host, one after another: the
/// other mode, the start, and after the day the way back.
#[cfg(debug_assertions)]
fn host(
    member: Res<Membership>,
    time: Res<Time<Real>>,
    mut last: Local<(f32, usize)>,
    mut commands: Commands,
) {
    const PRESSES: [(&str, f32); 3] = [("model", 20.0), ("start", 8.0), ("again", 8.0)];
    let ready = member.id.is_some() && (last.1 < 2 || member.over);
    let Some(&(action, wait)) = PRESSES.get(last.1).filter(|_| ready) else {
        last.0 = 0.0;
        return;
    };
    last.0 += time.delta_secs();
    if last.0 > wait {
        *last = (0.0, last.1 + 1);
        commands.trigger(LobbyAction {
            action: action.into(),
        });
    }
}

pub fn folder() -> Option<PathBuf> {
    (std::env::args_os().skip_while(|arg| arg != "--film"))
        .nth(1)
        .map(PathBuf::from)
}

pub fn add(app: &mut App, folder: PathBuf) {
    app.insert_resource(Film {
        folder,
        timer: Timer::from_seconds(PERIOD, TimerMode::Repeating),
        shots: 0,
        playing: false,
        lobby: false,
    })
    .add_plugins(autopilot::AutopilotPlugin)
    // After the camera is placed: a picture shows the view of its own number.
    .add_systems(Last, shoot);
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--watch") {
        app.add_systems(
            PostUpdate,
            watch
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--torn") {
        app.add_systems(
            Update,
            |mut bodies: Query<&mut doppely::day::Stance, With<Interpolated>>| {
                for mut stance in &mut bodies {
                    if !stance.torn {
                        stance.torn = true;
                    }
                }
            },
        );
    }
    let shown = std::env::args().skip_while(|arg| arg != "--hands").nth(1);
    if let (true, Some(shown)) = (cfg!(debug_assertions), shown) {
        let kind = match shown.as_str() {
            "canister" => ItemKind::Canister,
            "crate" => ItemKind::Crate,
            "parcel" => ItemKind::Parcel,
            "injector" => ItemKind::Injector(true),
            _ => ItemKind::Vial(Sign::Red),
        };
        app.add_systems(
            Update,
            move |mut bodies: Query<&mut Hands, With<Interpolated>>| {
                for mut hands in &mut bodies {
                    hands.set_if_neq(Hands(Some(kind)));
                }
            },
        );
        app.world_mut().resource_mut::<Film>().timer =
            Timer::from_seconds(0.2, TimerMode::Repeating);
        app.add_systems(
            PostUpdate,
            hands
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--rooms") {
        app.add_systems(
            PostUpdate,
            rooms
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--deeds") {
        app.world_mut().resource_mut::<Film>().timer =
            Timer::from_seconds(0.15, TimerMode::Repeating);
        app.add_systems(Update, deeds).add_systems(
            PostUpdate,
            hands
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    let named = std::env::args().skip_while(|arg| arg != "--gesture").nth(1);
    if let (true, Some(named)) = (cfg!(debug_assertions), named) {
        let mut kinds: Vec<_> = named
            .split(',')
            .filter_map(GestureKind::from_code)
            .collect();
        if kinds.is_empty() {
            kinds = GestureKind::ALL.to_vec();
        }
        app.add_systems(
            Update,
            move |film: Res<Film>,
                  bodies: Query<
                (Entity, Option<&Gesture>),
                (With<Interpolated>, With<Character>),
            >,
                  mut commands: Commands| {
                // A new showing for every view, so that both pictures fall into it.
                let view = film.shots / 2;
                let wanted = Gesture {
                    kind: kinds[(view / 3) as usize % kinds.len()],
                    begun: view + 1,
                };
                for (body, shown) in &bodies {
                    if shown != Some(&wanted) {
                        commands.entity(body).insert(wanted);
                    }
                }
            },
        );
        let mut film = app.world_mut().resource_mut::<Film>();
        film.timer = Timer::from_seconds(0.7, TimerMode::Repeating);
        // The window does no work of its own: nothing gets in front of the camera.
        film.playing = true;
        app.add_systems(
            PostUpdate,
            gestures
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--wheel") {
        app.world_mut().resource_mut::<Film>().playing = true;
        app.add_systems(PreUpdate, wheel.after(bevy::input::InputSystems));
    }
    #[cfg(debug_assertions)]
    if std::env::args_os().any(|arg| arg == "--host") {
        app.world_mut().resource_mut::<Film>().lobby = true;
        app.add_systems(Update, host);
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--backs") {
        app.add_systems(
            PostUpdate,
            backs
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--stations") {
        app.add_systems(
            PostUpdate,
            stations
                .after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
    if cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--tour") {
        app.add_systems(
            PostUpdate,
            tour.after(super::play::pose_avatars)
                .before(super::work::hold),
        );
    }
}

/// Every room from two of its corners.
fn rooms(
    film: Res<Film>,
    source: Res<SceneSource>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    use doppely::map::world::{Level, Owner, world_point};
    let (Ok(mut camera), Some(world)) = (camera.single_mut(), &source.world) else {
        return;
    };
    let mut places: Vec<(Owner, Vec3, Vec3)> = Vec::new();
    for slab in world.slabs.iter().filter(|s| s.level == Level::Floor) {
        let (a, b) = (
            world_point(slab.x0 as i64, 0, slab.y0 as i64),
            world_point(slab.x1 as i64, 0, slab.y1 as i64),
        );
        match places.iter_mut().find(|(owner, ..)| *owner == slab.owner) {
            Some((Owner::Room(_), min, max)) => (*min, *max) = (min.min(a), max.max(b)),
            Some(_) => {}
            None => places.push((slab.owner, a, b)),
        }
    }
    let shot = film.shots as usize;
    let (_, min, max) = places[shot / 2 % places.len()];
    let corner = if shot.is_multiple_of(2) { 0.1 } else { 0.9 };
    let at = |part: f32, y: f32| min.lerp(max, part).with_y(y);
    *camera =
        Transform::from_translation(at(corner, 2.2)).looking_at(at(1.0 - corner, 0.6), Vec3::Y);
}

/// Everything others do with a clip of its own, 2.4 seconds each.
fn deeds(
    time: Res<Time>,
    mut bodies: Query<&mut doppely::day::Stance, With<Interpolated>>,
    mut last: Local<usize>,
) {
    use doppely::day::Doing;
    let step = (time.elapsed_secs() / 2.4) as usize;
    let begins = std::mem::replace(&mut *last, step) != step;
    for mut stance in &mut bodies {
        if begins {
            match step % 5 {
                0 => stance.blows += 1,
                1 => stance.presses += 1,
                2 => stance.grabs += 1,
                _ => {}
            }
        }
        stance.doing = match step % 5 {
            3 => Doing::Inject,
            4 => Doing::Work,
            _ => Doing::Nothing,
        };
    }
}

/// Four shots of everybody: from the front, the side, the back and slanted.
fn watch(
    film: Res<Film>,
    avatars: Query<(&Avatar, &Transform), Without<WorldCamera>>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    let mut others: Vec<_> = avatars.iter().collect();
    others.sort_by_key(|(avatar, _)| avatar.of);
    let shot = film.shots as usize;
    let (Ok(mut camera), false) = (camera.single_mut(), others.is_empty()) else {
        return;
    };
    let body = others[shot / 4 % others.len()].1;
    let around = [0.0, 1.6, std::f32::consts::PI, 0.7][shot % 4];
    let from = Quat::from_rotation_y(around) * Vec3::new(0.0, 0.3, -2.6);
    let middle = body.translation + Vec3::Y * 0.1;
    *camera =
        Transform::from_translation(middle + body.rotation * from).looking_at(middle, Vec3::Y);
}

/// From the right, the front, the left and the back; two seconds each.
fn hands(
    film: Res<Film>,
    avatars: Query<(&Avatar, &Transform), Without<WorldCamera>>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    let body = avatars.iter().min_by_key(|(avatar, _)| avatar.of);
    let (Ok(mut camera), Some((_, body))) = (camera.single_mut(), body) else {
        return;
    };
    let around = [-1.57, -0.2, 1.57, -2.6][film.shots as usize / 10 % 4];
    let from = Quat::from_rotation_y(around) * Vec3::new(0.0, 0.1, -1.9);
    let middle = body.translation;
    *camera =
        Transform::from_translation(middle + body.rotation * from).looking_at(middle, Vec3::Y);
}

/// Where the camera may stand `away` metres from a body without a wall in between: `around` to
/// the front, or as near to that side as the room allows.
fn viewpoint(source: &SceneSource, body: &Transform, around: f32, away: f32) -> (Vec3, Vec3) {
    let middle = body.translation + Vec3::Y * 0.2;
    let at = |turn: f32| {
        middle + body.rotation * (Quat::from_rotation_y(turn) * Vec3::new(0.0, 0.35, -away))
    };
    // The whole body in view, not only its middle.
    let parts = [Vec3::ZERO, Vec3::Y * 0.7, Vec3::X * 0.5, Vec3::X * -0.5];
    let clear = |turn: &f32| {
        (source.world.as_ref()).is_some_and(|world| {
            (parts.iter()).all(|&part| world.clear(middle + body.rotation * part, at(*turn)))
        })
    };
    let turns = (0..16).map(|i| {
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        around + side * ((i + 1) / 2) as f32 * 0.4
    });
    (at(turns.into_iter().find(clear).unwrap_or(around)), middle)
}

/// Holds Q and moves the mouse: to a sign, to a digit, then lets go.
fn wheel(
    film: Res<Film>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<bevy::input::mouse::AccumulatedMouseMotion>,
) {
    mouse.delta = match film.shots % 3 {
        0 => Vec2::new(12.0, -4.0),
        1 => Vec2::ZERO,
        _ => {
            keys.release(KeyCode::KeyQ);
            return;
        }
    };
    keys.press(KeyCode::KeyQ);
}

/// Two shots each from the front, the side and far away.
fn gestures(
    film: Res<Film>,
    source: Res<SceneSource>,
    avatars: Query<(&Avatar, &Transform), Without<WorldCamera>>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    let body = avatars.iter().min_by_key(|(avatar, _)| avatar.of);
    let (Ok(mut camera), Some((_, body))) = (camera.single_mut(), body) else {
        return;
    };
    let (around, away) = [(0.0, 1.6), (-1.57, 2.1), (-0.3, 5.0)][film.shots as usize / 2 % 3];
    let (eye, middle) = viewpoint(&source, body, around, away);
    *camera = Transform::from_translation(eye).looking_at(middle, Vec3::Y);
}

/// Behind one body after another: from 2 m and from 5 m.
fn backs(
    film: Res<Film>,
    source: Res<SceneSource>,
    mut avatars: Query<(&Avatar, &mut Transform), Without<WorldCamera>>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    let shot = film.shots as usize;
    let mut others: Vec<_> = avatars.iter().map(|(avatar, _)| avatar.of).collect();
    others.sort();
    let (Ok(mut camera), false) = (camera.single_mut(), others.is_empty()) else {
        return;
    };
    let chosen = others[shot / 2 % others.len()];
    let away = [2.0, 5.0][shot % 2];
    for (avatar, mut body) in &mut avatars {
        if avatar.of != chosen {
            // Out of the picture.
            body.translation.y -= 10.0;
            continue;
        }
        // Everybody stands with the back to a wall: the camera looks along the room instead and
        // the body is drawn turned away from it.
        let (eye, middle) = viewpoint(&source, &body, 1.57, away);
        *camera = Transform::from_translation(eye).looking_at(middle + Vec3::Y * 0.2, Vec3::Y);
        let at = body.translation;
        body.look_at(at * 2.0 - eye.with_y(at.y), Vec3::Y);
    }
}

/// The workplaces of the serum one after another, from the front and slanted.
fn stations(
    film: Res<Film>,
    source: Res<SceneSource>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    use doppely::map::stations::StationKind::*;
    let (Ok(mut camera), Some(world)) = (camera.single_mut(), source.world.as_ref()) else {
        return;
    };
    let shot = film.shots as usize;
    let kind = [SerumRack, Centrifuge, InjectorStand, Capsule][shot / 2 % 4];
    let Some(station) = world.stations.iter().find(|s| s.kind == kind) else {
        return;
    };
    let (aside, away) = [(0.0, 2.9), (1.1, 2.4)][shot % 2];
    let eye = station.point(aside, away, 1.65);
    *camera = Transform::from_translation(eye).looking_at(station.point(0.0, 0.5, 1.1), Vec3::Y);
}

/// One place per shot: the main corridor from both ends, the base from above, then every cut
/// corner from both arms of its turn.
fn tour(
    film: Res<Film>,
    source: Res<SceneSource>,
    mut camera: Query<&mut Transform, With<WorldCamera>>,
) {
    let (Ok(mut camera), Some(world)) = (camera.single_mut(), source.world.as_ref()) else {
        return;
    };
    let place = |x: f32, y: f32| Vec3::new(x - MAP_HALF_M, 1.6, y - MAP_HALF_M);
    let middle = place(16.5, 31.0);
    let mut places = vec![
        (place(23.0, 32.5), middle - Vec3::X * 12.0),
        (place(5.0, 31.0), middle),
        (Vec3::new(0.0, 60.0, 25.0), Vec3::ZERO),
    ];
    for chamfer in &world.chamfers {
        let [x, y] = chamfer.inward.map(f32::from);
        let at = |a: f32, b: f32| {
            place(
                chamfer.x as f32 / 1000.0 + a * x,
                chamfer.y as f32 / 1000.0 + b * y,
            )
        };
        places.extend([(at(5.5, 1.8), at(1.0, 1.0)), (at(1.8, 5.5), at(1.0, 1.0))]);
    }
    let (eye, target) = places[film.shots as usize % places.len()];
    *camera = Transform::from_translation(eye).looking_at(target, Vec3::Y);
}

fn shoot(
    mut film: ResMut<Film>,
    mut pilot: ResMut<autopilot::Autopilot>,
    tasks: Res<Tasks>,
    member: Res<Membership>,
    time: Res<Time<Real>>,
    mut round: Local<u32>,
    mut commands: Commands,
) {
    if !film.playing && !tasks.tasks.is_empty() {
        film.playing = true;
        pilot.live_daily();
    }
    if *round != member.round {
        *round = member.round;
        pilot.next_day();
    }
    if (film.lobby || member.role.is_some()) && film.timer.tick(time.delta()).just_finished() {
        let path = film.folder.join(format!("{:04}.ppm", film.shots));
        film.shots += 1;
        commands.spawn(Screenshot::primary_window()).observe(
            move |shot: On<ScreenshotCaptured>| {
                if let Err(error) = save(&shot.image, &path) {
                    error!("No picture {path:?}: {error}");
                }
            },
        );
    }
}

/// PPM: the game is built without encoders of picture files.
fn save(image: &Image, path: &std::path::Path) -> std::io::Result<()> {
    let picture = image.clone().try_into_dynamic();
    let picture = picture.map_err(std::io::Error::other)?.to_rgb8();
    let mut file = std::fs::File::create(path)?;
    writeln!(file, "P6 {} {} 255", picture.width(), picture.height())?;
    file.write_all(picture.as_raw())
}
