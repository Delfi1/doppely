//! Stages 5 and 6: workplaces, things, the own tasks and the day on a client.
//!
//! [`TasksPlugin`] keeps what the server told this player alone; it runs with and without a
//! window. [`WorkViewPlugin`] shows it in the window: workplaces and things with their
//! [`models`], simple coloured shapes where there is none, names of rooms over their doors,
//! hints and the task list.
//! Nothing here decides anything: keys go to the server as input, the answers come back.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use doppely::day::{self, Day, Phase, Stance};
use doppely::map::DoorKind;
use doppely::map::passage::WALL_THICKNESS_MM;
use doppely::map::scene::Look;
use doppely::map::stations::{Station, StationKind, room};
use doppely::map::world::{DoorAnchor, world_point};
use doppely::suit::Suit;
use doppely::work::*;

use super::characters::Own;
use super::employee::{self, Employee};
use super::models::{self, Models, Piece};
use super::play::{Avatar, Play, View};
use super::scene::{SceneItem, SceneSource, WorldCamera};
use super::suit::Noted;
use super::*;

/// The last [`Worklist`] received; empty for the observer and outside a match.
#[derive(Resource, Default, Deref)]
pub struct Tasks(pub Worklist);

pub struct TasksPlugin;

impl Plugin for TasksPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tasks>()
            .add_systems(Update, receive.after(replies));
    }
}

fn receive(
    mut links: Query<&mut MessageReceiver<Worklist>, ActiveClient>,
    member: Res<Membership>,
    mut tasks: ResMut<Tasks>,
    mut round: Local<u32>,
    mut early: Local<Option<Worklist>>,
) {
    if member.id.is_none() && **tasks != Worklist::default() {
        *tasks = Tasks::default();
    }
    if *round != member.round {
        *round = member.round;
        // Nothing of the last match stays; the first list of the next one may be here already.
        tasks.0 = early.take().unwrap_or_default();
    }
    for mut link in &mut links {
        if let Some(list) = link.receive().last() {
            if member.early() {
                *early = Some(list);
            } else {
                tasks.0 = list;
            }
        }
    }
}

/// Hint, inventory and what the raised screen shows, for the UI.
#[react_event(name = "work.state")]
#[derive(Clone, Default, PartialEq)]
pub struct WorkState {
    pub hint: String,
    /// Per cent of the action E is held for, -1 without one.
    pub progress: i32,
    /// The line of the flask on the same scale, -1 without one.
    pub mark: i32,
    /// Stage 10: what the common work needs next, "" without any, and the flasks filled.
    pub chain: String,
    pub flasks: u32,
    /// Stage 9: the own suit is torn.
    pub torn: bool,
    /// What just happened; empty after a few seconds.
    pub notice: String,
    /// Names of the things in the three slots, empty ones are "".
    pub slots: Vec<String>,
    pub selected: u32,
    /// Where the crate in both hands goes, empty without one: the screen is down then.
    pub crate_step: String,
    /// The arm with the device is up (Tab).
    pub screen: bool,
    /// Confirmed points and how many are wanted of everybody.
    pub points: u32,
    pub quota: u32,
    pub tasks: Vec<TaskView>,
    /// After 21:00, of this player alone.
    pub result: Option<OwnView>,
    /// Stage 7: the number on the own back and the one noted with F, "" without one.
    pub number: String,
    pub noted: String,
}

#[derive(Clone, PartialEq, serde::Serialize, ts_rs::TS)]
pub struct OwnView {
    pub points: u32,
    pub met: bool,
    pub in_time: bool,
    pub funds: u32,
    /// Funds of the whole week.
    pub total: u32,
}

/// The day as everybody knows it.
#[react_event(name = "day.state")]
#[derive(Clone, Default, PartialEq)]
pub struct DayState {
    /// Of the week, 0 outside a match.
    pub day: u32,
    /// `HH:MM`, empty outside a match.
    pub time: String,
    /// Seconds to 21:00 during the last half hour, -1 before and after it.
    pub left: i32,
    pub points: u32,
    pub quota: u32,
    /// Fine of the days before.
    pub fine: u32,
    /// Per cent of the repair without electricity, -1 with it.
    pub repair: i32,
    /// Seconds until the next day, -1 while one is running and after the last one.
    pub next: i32,
    /// Stage 10: seconds until the doppelganger may strike, -1 when it may.
    pub truce: i32,
    /// The serum hit an employee today; known in the evening.
    pub mistaken: bool,
    pub result: Option<TeamView>,
    /// How the match ended.
    pub ending: Option<EndView>,
}

#[derive(Clone, PartialEq, serde::Serialize, ts_rs::TS)]
pub struct EndView {
    pub title: String,
    pub reason: String,
    pub won: bool,
    /// Who the doppelganger was.
    pub doppelganger: String,
}

#[derive(Clone, PartialEq, serde::Serialize, ts_rs::TS)]
pub struct TeamView {
    pub points: u32,
    pub quota: u32,
    pub short: u32,
    pub late: u32,
    /// Compulsory tasks of the first day nobody confirmed.
    pub missed: u32,
    pub fine: u32,
    /// Of the whole week, and whether that is the end of the base.
    pub total: u32,
    pub fatal: bool,
}

#[derive(Clone, PartialEq, serde::Serialize, ts_rs::TS)]
pub struct TaskView {
    pub title: String,
    pub points: u32,
    /// "assigned", "progress", "done" (not confirmed yet) or "confirmed".
    pub state: String,
    pub step: String,
}

pub struct WorkViewPlugin;

impl Plugin for WorkViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Props>()
            .add_systems(
                Update,
                (furnish, dress_items, mark_own, dress_desks)
                    .chain()
                    .run_if(models::settled)
                    .after(super::scene::sync_scene),
            )
            .add_systems(Update, (tell_ui.after(receive), tell_day))
            .add_systems(
                PostUpdate,
                (
                    fill_hands.run_if(models::settled),
                    hold.after(employee::pose),
                )
                    .chain()
                    .after(super::play::pose_avatars)
                    .before(TransformSystems::Propagate),
            );
    }
}

/// How long a notice stays on screen, seconds.
const NOTICE: f32 = 4.0;

fn tell_ui(
    tasks: Res<Tasks>,
    own: Query<(&Hands, &Stance, Option<&Suit>), Own>,
    noted: Res<Noted>,
    time: Res<Time>,
    events: ReactEvents,
    mut notice: Local<(u32, f32)>,
    mut sent: Local<WorkState>,
) {
    if own.is_empty() {
        *notice = default();
    }
    if notice.0 != tasks.notice.0 {
        *notice = (tasks.notice.0, NOTICE);
    }
    notice.1 -= time.delta_secs();
    let now = WorkState {
        hint: if noted.progress.is_some() || tasks.hint.is_empty() {
            noted.hint.clone()
        } else {
            tasks.hint.clone()
        },
        progress: noted.progress.or(tasks.progress).map_or(-1, i32::from),
        mark: if noted.progress.is_some() {
            -1
        } else {
            tasks.mark.map_or(-1, i32::from)
        },
        torn: own.iter().any(|(_, stance, _)| stance.torn),
        chain: (tasks.chain).map_or(String::new(), |chain| chain.step.text()),
        flasks: tasks.chain.map_or(0, |chain| chain.done.into()),
        notice: if notice.1 > 0.0 {
            tasks.notice.1.clone()
        } else {
            String::new()
        },
        slots: (tasks.slots.iter())
            .map(|slot| slot.map(ItemKind::text).unwrap_or_default())
            .collect(),
        selected: tasks.selected.into(),
        crate_step: if own.iter().any(|(hands, ..)| !hands.may_run()) {
            (tasks.tasks.iter())
                .find(|task| matches!(task.step, Step::PutCrate { .. }))
                .map_or("Both hands hold the crate".into(), |task| task.step.text())
        } else {
            String::new()
        },
        screen: own.iter().any(|(_, stance, _)| stance.screen),
        number: (own.iter())
            .find_map(|(.., suit)| suit.map(|suit| suit.serial.clone()))
            .unwrap_or_default(),
        noted: noted.saved.clone(),
        points: tasks.points().into(),
        quota: tasks.quota.into(),
        tasks: (tasks.tasks.iter())
            .map(|task| TaskView {
                title: task.kind.title().into(),
                points: task.kind.points().into(),
                state: match task.state {
                    doppely::work::WorkState::Assigned => "assigned",
                    doppely::work::WorkState::InProgress => "progress",
                    doppely::work::WorkState::Done => "done",
                    doppely::work::WorkState::Confirmed => "confirmed",
                }
                .into(),
                step: task.step.text(),
            })
            .collect(),
        result: tasks.result.map(|result| OwnView {
            points: result.points.into(),
            met: result.met,
            in_time: result.in_time,
            funds: result.funds.into(),
            total: result.total.into(),
        }),
    };
    if *sent != now {
        events.send(&now);
        *sent = now;
    }
}

fn tell_day(days: Query<&Day>, events: ReactEvents, mut sent: Local<DayState>) {
    let now = days.iter().next().map_or_else(
        || DayState {
            left: -1,
            repair: -1,
            next: -1,
            truce: -1,
            ..default()
        },
        |day| DayState {
            day: day.number.into(),
            fine: day.fine.into(),
            repair: day.repair.map_or(-1, i32::from),
            next: day.next.map_or(-1, i32::from),
            truce: day.truce.map_or(-1, i32::from),
            mistaken: day.mistaken,
            ending: day.ending.map(ending),
            time: day::clock(day.minute),
            left: match Phase::of(day.minute) {
                // A minute of the game is a second.
                Phase::Return if day.result.is_none() => i32::from(day::DAY_MINUTES - day.minute),
                _ => -1,
            },
            points: day.points.into(),
            quota: day.quota.into(),
            result: day.result.map(|team| TeamView {
                points: team.points.into(),
                quota: team.quota.into(),
                short: team.short.into(),
                late: team.late.into(),
                missed: team.missed.into(),
                fine: team.fine.into(),
                total: (day.fine + team.fine).into(),
                fatal: day.fine + team.fine >= day::FATAL_FINE,
            }),
        },
    );
    if *sent != now {
        events.send(&now);
        *sent = now;
    }
}

fn ending(ending: doppely::serum::Ending) -> EndView {
    let who = ending.doppelganger.map(|mask| {
        let suit = Suit {
            serial: mask.serial(),
            colour: mask.colour,
        };
        let by = if mask.ai { ", nobody played it" } else { "" };
        format!("{}{by}", suit.serial)
    });
    EndView {
        title: ending.outcome.title().into(),
        reason: ending.outcome.reason().into(),
        won: ending.outcome.won(),
        doppelganger: who.unwrap_or_else(|| "somebody who has left the game".into()),
    }
}

// ---- Shapes ------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Form {
    Cube,
    /// Standing column with the outline of the sign: the shape tells what the colour does.
    Column(Sign),
    /// The same as a plate that faces whoever works there.
    Plate(Sign),
}

/// A piece of a thing: middle and size in the frame of its owner (-Z is the front).
struct Part {
    form: Form,
    color: Srgba,
    glow: bool,
    at: Vec3,
    size: Vec3,
}

fn part(form: Form, color: Srgba, at: [f32; 3], size: [f32; 3]) -> Part {
    Part {
        form,
        color,
        glow: false,
        at: at.into(),
        size: size.into(),
    }
}

fn glowing(form: Form, color: Srgba, at: [f32; 3], size: [f32; 3]) -> Part {
    Part {
        glow: true,
        ..part(form, color, at, size)
    }
}

const fn rgb(r: f32, g: f32, b: f32) -> Srgba {
    Srgba::new(r, g, b, 1.0)
}

const WOOD: Srgba = rgb(0.55, 0.38, 0.2);
const CARD: Srgba = rgb(0.75, 0.58, 0.36);
const TAPE: Srgba = rgb(0.93, 0.9, 0.8);
const METAL: Srgba = rgb(0.45, 0.5, 0.58);
const DARK: Srgba = rgb(0.1, 0.11, 0.13);
const WHITE: Srgba = rgb(0.92, 0.93, 0.95);
const GREEN: Srgba = rgb(0.2, 0.9, 0.35);
const RED: Srgba = rgb(0.8, 0.2, 0.15);
const OFF: Srgba = rgb(0.25, 0.26, 0.28);
const SERUM: Srgba = rgb(0.35, 1.0, 0.55);

/// Meshes and materials shared by everything here, made once.
#[derive(Resource, Default)]
pub struct Props {
    meshes: HashMap<Form, Handle<Mesh>>,
    materials: HashMap<([u8; 4], bool), Handle<StandardMaterial>>,
    labels: HashMap<String, (Handle<Mesh>, Handle<StandardMaterial>)>,
    /// Materials of models in the colours of the game.
    painted: HashMap<(AssetId<StandardMaterial>, [u8; 4]), Handle<StandardMaterial>>,
}

/// How a piece of a model is worn.
#[derive(Clone, Copy)]
enum Wear {
    AsMade,
    /// Its own texture in this colour.
    Tinted(Srgba),
    /// Shines in this colour.
    Lit(Srgba),
    /// Its own texture, as bright in a dark corner as anywhere.
    Bright,
    /// Upside down: a lever that is off.
    Turned,
    /// Around its own axis: a hand of a dial, radians.
    Spun(f32),
}

#[derive(bevy::ecs::system::SystemParam)]
struct Workshop<'w, 's> {
    models: Res<'w, Models>,
    props: ResMut<'w, Props>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    images: ResMut<'w, Assets<Image>>,
    commands: Commands<'w, 's>,
}

impl Workshop<'_, '_> {
    fn build(&mut self, parent: Entity, parts: impl IntoIterator<Item = Part>) {
        for part in parts {
            let mesh = (self.props.meshes.entry(part.form))
                .or_insert_with(|| self.meshes.add(mesh_of(part.form)))
                .clone();
            let key = (part.color.to_u8_array(), part.glow);
            let material = (self.props.materials.entry(key))
                .or_insert_with(|| {
                    self.materials.add(StandardMaterial {
                        base_color: part.color.into(),
                        unlit: part.glow,
                        perceptual_roughness: 0.8,
                        alpha_mode: if part.color.alpha < 1.0 {
                            AlphaMode::Blend
                        } else {
                            AlphaMode::Opaque
                        },
                        ..default()
                    })
                })
                .clone();
            let child = (
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(part.at).with_scale(part.size),
                ChildOf(parent),
            );
            self.commands.spawn(child);
        }
    }

    /// Spawns the pieces of a model that `wear` wants; false without the model. Its front
    /// is +Z, that of everything here -Z.
    fn model(
        &mut self,
        parent: Entity,
        name: Option<&str>,
        at: Vec3,
        wear: impl Fn(&Piece) -> Option<Wear>,
    ) -> bool {
        let Some(pieces) = name.and_then(|name| self.models.get(name)) else {
            return false;
        };
        let place = Transform::from_translation(at)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::PI));
        for piece in pieces {
            let Some(wear) = wear(piece) else {
                continue;
            };
            let mut at = piece.at;
            let material = match wear {
                Wear::AsMade => piece.material.clone(),
                Wear::Turned => {
                    at.rotate_local_z(std::f32::consts::PI);
                    piece.material.clone()
                }
                Wear::Spun(by) => {
                    at.rotate_local_z(by);
                    piece.material.clone()
                }
                Wear::Tinted(_) | Wear::Lit(_) | Wear::Bright => {
                    let color = match wear {
                        Wear::Tinted(color) | Wear::Lit(color) => color,
                        _ => Srgba::WHITE,
                    };
                    let key = (piece.material.id(), color.to_u8_array());
                    (self.props.painted.entry(key))
                        .or_insert_with(|| {
                            let made = self.materials.get(&piece.material).cloned();
                            self.materials.add(match wear {
                                Wear::Lit(_) => StandardMaterial {
                                    base_color: color.into(),
                                    unlit: true,
                                    ..default()
                                },
                                _ => StandardMaterial {
                                    base_color: color.into(),
                                    unlit: matches!(wear, Wear::Bright),
                                    ..made.unwrap_or_default()
                                },
                            })
                        })
                        .clone()
                }
            };
            self.commands.spawn((
                Mesh3d(piece.mesh.clone()),
                MeshMaterial3d(material),
                place * at,
                ChildOf(parent),
            ));
        }
        true
    }

    /// A thing as it lies or is carried.
    fn thing(&mut self, parent: Entity, kind: ItemKind, at: Vec3) {
        let sign = match kind {
            ItemKind::Vial(sign) => Some(sign),
            _ => None,
        };
        let wear = |piece: &Piece| match kind {
            ItemKind::Injector(full) if piece.node == "dose" => full.then_some(Wear::Lit(SERUM)),
            _ => signed(piece, sign),
        };
        if !self.model(parent, models::of_item(kind), at, wear) {
            let parts = item_parts(kind).into_iter();
            self.build(
                parent,
                parts.map(|part| Part {
                    at: part.at + at,
                    ..part
                }),
            );
        }
    }

    /// Everything of a workplace that never changes; what does is drawn by [`dress_desks`].
    /// What lies on a table with its model, or all of it without.
    fn workplace_things(&mut self, root: Entity, kind: StationKind, made: bool) {
        let height = kind.size()[2] as f32 / 1000.0;
        self.build(
            root,
            if made {
                lab_things(height)
            } else {
                station_parts(kind)
            },
        );
    }

    fn workplace(&mut self, root: Entity, kind: StationKind) {
        let [_, depth, height] = kind.size().map(|mm| mm as f32 / 1000.0);
        let middle = Vec3::new(0.0, 0.0, -depth / 2.0);
        let fixed = |piece: &Piece| (!moves(piece)).then_some(Wear::AsMade);
        // A table without the trays would not say where to put what.
        let whole = kind != StationKind::SortingTable || self.models.get(models::BIN).is_some();
        let name = models::of_station(kind).filter(|_| whole);
        if !self.model(root, name, middle, fixed) {
            self.build(root, station_parts(kind));
            return;
        }
        match kind {
            StationKind::Capsule => {
                // The capsule back meets the armored observation glass. A sealed transfer hatch
                // on either face explains how the specimen enters the observation cell.
                let steel = rgb(0.20, 0.25, 0.26);
                let dark = rgb(0.09, 0.13, 0.14);
                self.build(
                    root,
                    [
                        part(Form::Cube, dark, [0.0, 1.15, 0.14], [0.94, 1.88, 0.10]),
                        part(Form::Cube, steel, [-0.51, 1.15, 0.14], [0.10, 2.08, 0.22]),
                        part(Form::Cube, steel, [0.51, 1.15, 0.14], [0.10, 2.08, 0.22]),
                        part(Form::Cube, steel, [0.0, 2.16, 0.14], [1.12, 0.12, 0.22]),
                        part(Form::Cube, steel, [0.0, 0.15, 0.14], [1.12, 0.10, 0.22]),
                        part(
                            Form::Cube,
                            steel,
                            [0.0, 0.12, -depth - 0.09],
                            [0.16, 0.14, 0.20],
                        ),
                        part(
                            Form::Cube,
                            dark,
                            [0.0, 0.012, -depth - 0.40],
                            [0.38, 0.014, 0.38],
                        ),
                    ],
                );
                self.model(
                    root,
                    Some("flo_drain"),
                    Vec3::new(0.0, 0.02, -depth - 0.40),
                    |_| Some(Wear::AsMade),
                );
            }
            StationKind::SortingTable => {
                for (sign, x) in Sign::ALL.into_iter().zip([0.6, 0.0, -0.6]) {
                    let at = middle + Vec3::new(x, height, 0.0);
                    self.model(root, Some(models::BIN), at, |p| signed(p, Some(sign)));
                }
            }
            StationKind::MedicineShelf => {
                for i in 0..15 {
                    let at = Vec3::new(
                        (i % 5) as f32 * 0.2 - 0.4,
                        [0.8, 1.1, 1.4][i / 5],
                        -0.26 - 0.04 * (i % 2) as f32,
                    );
                    self.thing(root, ItemKind::Vial(Sign::ALL[i * 5 % 3]), at);
                }
            }
            _ => {}
        }
    }

    /// A sign with `text`, `height` metres high, at a place of the parent's frame, facing -Z.
    fn label(&mut self, parent: Entity, text: &str, at: Vec3, height: f32) {
        let (mesh, material) = (self.props.labels.entry(text.into()))
            .or_insert_with(|| {
                let image = lettering(text);
                let size = image.size_f32();
                (
                    self.meshes
                        .add(Rectangle::new(size.x / size.y, 1.0).mesh().build()),
                    self.materials.add(StandardMaterial {
                        base_color_texture: Some(self.images.add(image)),
                        unlit: true,
                        ..default()
                    }),
                )
            })
            .clone();
        self.commands.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(at)
                .with_rotation(Quat::from_rotation_y(std::f32::consts::PI))
                .with_scale(Vec3::splat(height)),
            ChildOf(parent),
        ));
    }
}

/// Coloured by the game, with the one mark out of three that goes with the colour.
fn signed(piece: &Piece, sign: Option<Sign>) -> Option<Wear> {
    let mark = match sign {
        Some(Sign::Red) => "mark_circle",
        Some(Sign::Yellow) => "mark_triangle",
        Some(Sign::Blue) => "mark_square",
        None => "",
    };
    match sign {
        _ if piece.node.starts_with("mark_") && piece.node != mark => None,
        Some(sign) if piece.paint == "tint" => Some(Wear::Tinted(sign.color().to_srgba())),
        _ => Some(Wear::AsMade),
    }
}

fn always_on(piece: &Piece) -> Option<Wear> {
    Some(match piece.paint.as_str() {
        "lamp" => Wear::Lit(rgb(0.95, 0.9, 0.62)),
        "screen" => Wear::Lit(rgb(0.2, 0.5, 0.42)),
        "gauge" => Wear::Lit(rgb(0.62, 0.72, 0.56)),
        _ => Wear::AsMade,
    })
}

/// Pieces that show what a machine does.
fn moves(piece: &Piece) -> bool {
    let moving = [
        "lever_", "whole_", "broken_", "hand", "mark", "flask_", "dose",
    ];
    // Marks of trays and vials are something else.
    moving.iter().any(|start| piece.node.starts_with(start)) && !piece.node.starts_with("mark_")
        || matches!(piece.paint.as_str(), "lamp" | "gauge")
}

/// How far a hand of the dial is turned at this place: 30 degrees each, the middle is up.
fn dialled(place: u8) -> f32 {
    (f32::from(DIAL / 2) - f32::from(place)) * std::f32::consts::FRAC_PI_6
}

/// What [`moves`] on a machine in this state.
fn shown_by(piece: &Piece, shows: Shows) -> Option<Wear> {
    if !moves(piece) {
        return None;
    }
    if let Some(number) = piece.node.strip_prefix("flask_") {
        let full = match shows {
            Shows::Flasks(full) | Shows::Loading(full) => full,
            Shows::Spinning => doppely::serum::STEPS,
            _ => 0,
        };
        let number: u8 = number.parse().unwrap_or(u8::MAX);
        return (number <= full).then_some(Wear::Lit(SERUM));
    }
    if piece.node == "dose" {
        return (shows == Shows::Ready).then_some(Wear::Lit(SERUM));
    }
    let half = if shows == Shows::Broken {
        "broken_"
    } else {
        "whole_"
    };
    if piece.node.starts_with("whole_") || piece.node.starts_with("broken_") {
        return piece.node.starts_with(half).then_some(Wear::AsMade);
    }
    if piece.node == "hand" || piece.node == "mark" {
        return match shows {
            Shows::Dial { at, mark } => Some(Wear::Spun(dialled(if piece.node == "hand" {
                at
            } else {
                mark
            }))),
            // Nobody is at it: nothing to aim for.
            _ => (piece.node == "hand").then_some(Wear::AsMade),
        };
    }
    if shows == Shows::Broken {
        return Some(Wear::Lit(RED));
    }
    let lever = (piece.node.rsplit('_').next())
        .and_then(|number| number.parse::<u8>().ok())
        .map(|number| number - 1);
    let on = match (lever, shows) {
        (Some(lever), Shows::Levers(bits)) => bits >> lever & 1 == 1,
        (Some(_), _) => false,
        (None, Shows::Flasks(full)) => full == doppely::serum::STEPS,
        (None, Shows::Loading(_)) => false,
        (None, shows) => shows != Shows::Idle,
    };
    Some(match (piece.node.starts_with("lever_"), lever, on) {
        (true, _, true) => Wear::AsMade,
        (true, _, false) => Wear::Turned,
        (false, _, true) => Wear::Lit(GREEN),
        (false, Some(_), false) => Wear::Lit(RED),
        (false, None, false) => Wear::Lit(OFF),
    })
}

/// Every form fills a unit cube around the origin.
fn mesh_of(form: Form) -> Mesh {
    let outline = |sign: Sign| -> Mesh {
        match sign {
            Sign::Red => Extrusion::new(Circle::new(0.5), 1.0).into(),
            Sign::Yellow => Extrusion::new(
                Triangle2d::new(
                    Vec2::new(0.0, 0.5),
                    Vec2::new(-0.5, -0.5),
                    Vec2::new(0.5, -0.5),
                ),
                1.0,
            )
            .into(),
            Sign::Blue => Cuboid::from_length(1.0).into(),
        }
    };
    match form {
        Form::Cube => Cuboid::from_length(1.0).into(),
        Form::Column(sign) => {
            outline(sign).rotated_by(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2))
        }
        Form::Plate(sign) => outline(sign),
    }
}

/// 5 × 7 letters, one byte a row, the leftmost dot in bit 4.
fn letter(c: char) -> [u8; 7] {
    match c {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        '#' => [10, 10, 31, 10, 31, 10, 10],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'W' => [17, 17, 17, 21, 21, 27, 17],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        _ => [0; 7],
    }
}

/// White letters on a dark plate with a margin of two dots.
pub fn lettering(text: &str) -> Image {
    let (width, height) = (text.chars().count() * 6 + 3, 11);
    let mut dots = vec![[24u8, 27, 33, 255]; width * height];
    for (i, c) in text.chars().enumerate() {
        for (y, row) in letter(c).into_iter().enumerate() {
            for x in (0..5).filter(|x| row >> (4 - x) & 1 == 1) {
                dots[(y + 2) * width + i * 6 + 2 + x] = [240, 240, 235, 255];
            }
        }
    }
    let size = Extent3d {
        width: width as u32,
        height: height as u32,
        depth_or_array_layers: 1,
    };
    let mut image = Image::new(
        size,
        TextureDimension::D2,
        dots.concat(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::nearest();
    image
}

// ---- Workplaces and things ---------------------------------------------------------------------

/// Middle of the underside is the origin.
fn item_parts(kind: ItemKind) -> Vec<Part> {
    use Form::*;
    let size = kind.size();
    let body = |form, color| part(form, color, [0.0, size.y / 2.0, 0.0], size.to_array());
    match kind {
        ItemKind::Parcel => vec![
            body(Cube, CARD),
            part(Cube, TAPE, [0.0, 0.076, 0.0], [0.05, 0.152, 0.204]),
        ],
        ItemKind::Crate => vec![
            body(Cube, WOOD),
            part(Cube, CARD, [0.0, 0.3, 0.0], [0.82, 0.08, 0.62]),
            part(Cube, CARD, [0.0, 0.56, 0.0], [0.82, 0.06, 0.62]),
            part(Cube, CARD, [0.0, 0.04, 0.0], [0.82, 0.06, 0.62]),
        ],
        ItemKind::Canister => vec![
            part(Cube, RED, [0.0, 0.17, 0.0], [0.3, 0.34, 0.15]),
            part(Cube, DARK, [-0.09, 0.37, 0.0], [0.06, 0.06, 0.06]),
            part(Cube, RED, [0.04, 0.385, 0.0], [0.16, 0.03, 0.04]),
        ],
        ItemKind::Vial(sign) => vec![
            part(
                Column(sign),
                sign.color().to_srgba(),
                [0.0, 0.045, 0.0],
                [0.06, 0.09, 0.06],
            ),
            part(
                Column(Sign::Red),
                WHITE,
                [0.0, 0.105, 0.0],
                [0.03, 0.03, 0.03],
            ),
        ],
        ItemKind::Sample => vec![
            part(
                Column(Sign::Red),
                rgb(0.55, 0.85, 0.75),
                [0.0, 0.06, 0.0],
                [0.045, 0.12, 0.045],
            ),
            part(
                Column(Sign::Red),
                DARK,
                [0.0, 0.135, 0.0],
                [0.05, 0.03, 0.05],
            ),
        ],
        ItemKind::Reagent(sign) => vec![
            part(
                Column(sign),
                sign.color().to_srgba(),
                [0.0, 0.07, 0.0],
                [0.08, 0.14, 0.08],
            ),
            part(Cube, WHITE, [0.0, 0.16, 0.0], [0.035, 0.04, 0.035]),
        ],
        ItemKind::Probe => vec![
            part(
                Column(Sign::Red),
                rgb(0.35, 0.1, 0.4),
                [0.0, 0.065, 0.0],
                [0.06, 0.13, 0.06],
            ),
            part(
                Column(Sign::Red),
                rgb(0.9, 0.45, 0.1),
                [0.0, 0.145, 0.0],
                [0.07, 0.03, 0.07],
            ),
        ],
        ItemKind::Injector(full) => vec![
            part(Cube, METAL, [0.02, 0.09, 0.0], [0.2, 0.05, 0.05]),
            part(
                Cube,
                if full { SERUM } else { DARK },
                [0.0, 0.118, 0.0],
                [0.06, 0.004, 0.05],
            ),
            part(Cube, DARK, [0.05, 0.035, 0.0], [0.04, 0.07, 0.04]),
        ],
    }
}

/// Parts of a workplace that never change, in its own frame, for want of a model. The block
/// itself is drawn by the scene if there never is one.
/// The samples and reagents to be taken from the table of the laboratory.
fn lab_things(height: f32) -> Vec<Part> {
    let mut parts = vec![part(
        Form::Cube,
        DARK,
        [0.6, height + 0.03, -0.5],
        [0.36, 0.06, 0.12],
    )];
    for i in 0..5 {
        let x = 0.6 + (i as f32 - 2.0) * 0.07;
        parts.extend(item_parts(ItemKind::Sample).into_iter().map(|part| Part {
            at: part.at + Vec3::new(x, height + 0.02, -0.5),
            ..part
        }));
    }
    for (sign, x) in Sign::ALL.into_iter().zip([-0.1, -0.4, -0.7]) {
        parts.extend(
            (item_parts(ItemKind::Reagent(sign)).into_iter()).map(|part| Part {
                at: part.at + Vec3::new(x, height, -0.5),
                ..part
            }),
        );
    }
    parts
}

fn station_parts(kind: StationKind) -> Vec<Part> {
    use StationKind::*;
    let [width, depth, height] = kind.size().map(|mm| mm as f32 / 1000.0);
    let block = part(
        Form::Cube,
        Look::Furniture(kind).color().to_srgba(),
        [0.0, height / 2.0, -depth / 2.0],
        [width, height, depth],
    );
    match kind {
        Shelf | FuelShelf | MedicineShelf => {
            let color = match kind {
                FuelShelf => rgb(0.6, 0.42, 0.25),
                MedicineShelf => rgb(0.75, 0.85, 0.85),
                _ => METAL,
            };
            let mut parts = vec![part(
                Form::Cube,
                color,
                [0.0, height / 2.0, -0.015],
                [width, height, 0.03],
            )];
            for side in [-1.0, 1.0] {
                let x = side * (width / 2.0 - 0.02);
                parts.push(part(
                    Form::Cube,
                    color,
                    [x, height / 2.0, -depth / 2.0],
                    [0.04, height, depth],
                ));
            }
            for top in [0.4, 0.95, 1.5, height] {
                parts.push(part(
                    Form::Cube,
                    color,
                    [0.0, top - 0.015, -depth / 2.0],
                    [width, 0.03, depth],
                ));
            }
            if kind == MedicineShelf {
                for i in 0..21 {
                    let sign = Sign::ALL[i * 5 % 3];
                    let x = (i % 7) as f32 * 0.15 - 0.45;
                    let y = [0.4, 0.95, 1.5][i / 7];
                    parts.push(part(
                        Form::Column(sign),
                        sign.color().to_srgba(),
                        [x, y + 0.05, -0.28],
                        [0.06, 0.1, 0.06],
                    ));
                }
            }
            parts
        }
        // Trays: a dark bottom with the sign on it.
        SortingTable => (Sign::ALL.into_iter().zip([0.6, 0.0, -0.6]))
            .flat_map(|(sign, x)| {
                [
                    part(
                        Form::Cube,
                        DARK,
                        [x, height + 0.005, -0.35],
                        [0.5, 0.01, 0.4],
                    ),
                    part(
                        Form::Column(sign),
                        sign.color().to_srgba(),
                        [x, height + 0.012, -0.6],
                        [0.12, 0.012, 0.12],
                    ),
                ]
            })
            .chain([block])
            .collect(),
        Panel => vec![
            block,
            part(Form::Cube, DARK, [0.0, 1.15, -0.301], [0.84, 0.5, 0.01]),
        ],
        Analyzer => vec![
            // Table in front of the cabinet, as the two holders stand on it.
            part(Form::Cube, DARK, [0.4, 0.96, -0.805], [0.2, 0.12, 0.02]),
            part(Form::Cube, WHITE, [-0.35, 0.96, -0.805], [0.2, 0.12, 0.02]),
            part(Form::Cube, DARK, [0.0, 1.35, -0.805], [0.6, 0.35, 0.02]),
        ],
        LabTable => lab_things(height),
        Generator => vec![
            block,
            part(Form::Cube, DARK, [0.0, 0.8, -1.205], [1.6, 0.9, 0.01]),
            part(Form::Cube, RED, [0.6, 1.1, -1.22], [0.16, 0.16, 0.04]),
        ],
        DropZone | Capsule | MixTable | Console | SerumRack | Centrifuge | InjectorStand => {
            vec![block]
        }
        // Furniture without its model is only an obstacle.
        _ => Vec::new(),
    }
}

/// What a machine shows now.
fn desk_parts(kind: StationKind, shows: Shows) -> Vec<Part> {
    match kind {
        StationKind::Generator => {
            let color = match shows {
                Shows::Idle => OFF,
                Shows::Broken => RED,
                _ => GREEN,
            };
            vec![glowing(
                Form::Cube,
                color,
                [-0.6, 1.1, -1.22],
                [0.12, 0.12, 0.04],
            )]
        }
        StationKind::Panel => {
            let on = match shows {
                Shows::Levers(bits) => bits,
                _ => 0,
            };
            (0..4)
                .flat_map(|lever| {
                    let x = 0.3 - 0.2 * lever as f32;
                    let up = on >> lever & 1 == 1;
                    let (y, color) = if up { (1.14, GREEN) } else { (1.06, RED) };
                    [
                        part(Form::Cube, METAL, [x, 1.1, -0.31], [0.07, 0.2, 0.02]),
                        glowing(Form::Cube, color, [x, y, -0.33], [0.05, 0.08, 0.05]),
                    ]
                })
                .collect()
        }
        StationKind::Capsule | StationKind::MixTable => Vec::new(),
        StationKind::SerumRack | StationKind::Centrifuge => {
            let (full, height) = match shows {
                Shows::Flasks(full) => (full, 1.52),
                Shows::Loading(full) => (full, 1.12),
                Shows::Spinning => (doppely::serum::STEPS, 1.12),
                Shows::Ready => (1, 1.12),
                _ => (0, 1.12),
            };
            (0..full)
                .map(|i| {
                    let x = 0.33 - 0.22 * f32::from(i);
                    glowing(Form::Cube, SERUM, [x, height, -0.2], [0.1, 0.06, 0.1])
                })
                .collect()
        }
        StationKind::Console => {
            let hand = |place: u8, color| {
                let x = 0.05 * (f32::from(DIAL / 2) - f32::from(place));
                glowing(Form::Cube, color, [x, 1.22, -0.71], [0.03, 0.12, 0.01])
            };
            match shows {
                Shows::Dial { at, mark } => vec![hand(at, WHITE), hand(mark, RED)],
                _ => Vec::new(),
            }
        }
        _ => match shows {
            Shows::Idle => vec![glowing(
                Form::Cube,
                OFF,
                [0.0, 1.35, -0.82],
                [0.5, 0.25, 0.01],
            )],
            Shows::Wants(sign) => vec![
                glowing(Form::Cube, WHITE, [0.0, 1.35, -0.82], [0.5, 0.28, 0.01]),
                glowing(
                    Form::Plate(sign),
                    sign.color().to_srgba(),
                    [0.0, 1.35, -0.83],
                    [0.2, 0.2, 0.02],
                ),
            ],
            _ => (0..3)
                .map(|i| {
                    let x = 0.15 - 0.15 * i as f32;
                    glowing(
                        Form::Cube,
                        rgb(0.3, 0.8, 0.95),
                        [x, 1.35, -0.82],
                        [0.08, 0.08, 0.01],
                    )
                })
                .collect(),
        },
    }
}

fn frame(station: &Station) -> Transform {
    Transform::from_translation(station.point(0.0, 0.0, 0.0))
        .with_rotation(Quat::from_rotation_y(station.yaw()))
}

/// Everything fixed, once per scene: it goes away together with the other [`SceneItem`]s.
/// Where the name of the room behind `door` is hung. In front of a door with another one a step
/// away nobody could read it: there it is over that other door, in the room one comes from.
fn first_door<'a>(door: &'a DoorAnchor, doors: &'a [DoorAnchor]) -> &'a DoorAnchor {
    let out = door.side.world_normal();
    let place = |door: &DoorAnchor| world_point(door.x as i64, 0, door.y as i64);
    (doors.iter())
        .filter(|other| other.kind == DoorKind::Regular)
        .filter(|other| other.side == door.side.opposite())
        .find(|other| {
            let way = place(other) - place(door);
            let ahead = way.dot(out);
            (0.5..1.5).contains(&ahead) && (way - out * ahead).length() < 0.5
        })
        .unwrap_or(door)
}

fn furnish(source: Res<SceneSource>, mut done: Local<Option<u32>>, mut shop: Workshop) {
    let generation = source.key.map(|key| key.0);
    if *done == generation {
        return;
    }
    *done = generation;
    let (Some(generation), Some(world)) = (generation, &source.world) else {
        return;
    };
    let tag = SceneItem { generation };
    let furniture = world.stations.len();
    for (i, station) in world.standing().enumerate() {
        let root = (shop.commands)
            .spawn((frame(station), Visibility::default(), tag))
            .id();
        let shows = matches!(station.kind, StationKind::Analyzer | StationKind::LabTable);
        if i >= furniture || shows {
            // Nothing on it ever changes: its lamps and screens are simply on.
            let [_, depth, _] = station.kind.size().map(|mm| mm as f32 / 1000.0);
            let middle = Vec3::new(0.0, 0.0, -depth / 2.0);
            let made = shop.model(root, models::of_station(station.kind), middle, always_on);
            if !made || station.kind == StationKind::LabTable {
                shop.workplace_things(root, station.kind, made);
            }
            continue;
        }
        shop.workplace(root, station.kind);
        if station.kind == StationKind::Panel {
            // The model has a plate for them, above its lamps.
            let made = models::of_station(station.kind).and_then(|name| shop.models.get(name));
            let (up, out) = if made.is_some() {
                (1.58, -0.296)
            } else {
                (1.3, -0.31)
            };
            for lever in 0..4 {
                let at = Vec3::new(0.3 - 0.2 * lever as f32, up, out);
                shop.label(root, &(lever + 1).to_string(), at, 0.1);
            }
        }
    }
    for door in world.doors.iter().filter(|d| d.kind == DoorKind::Regular) {
        let out = door.side.world_normal();
        let wall = WALL_THICKNESS_MM as f32 / 2000.0 + 0.01;
        let over = door.height as i64 + 250;
        let seen = first_door(door, &world.doors);
        let at = world_point(seen.x as i64, over, seen.y as i64) + out * wall;
        let made = models::of_sign(door.room).filter(|name| shop.models.get(name).is_some());
        // The finished signs are 0.6 m wide: too small to read across a room.
        let frame = Transform::from_translation(at)
            .with_rotation(Quat::from_rotation_y(f32::atan2(-out.x, -out.z)))
            .with_scale(Vec3::splat(made.map_or(1.0, |_| 1.7)));
        let root = shop
            .commands
            .spawn((frame, Visibility::default(), tag))
            .id();
        let back = Vec3::Z * 0.005;
        if !shop.model(root, made, back, |_| Some(Wear::Bright)) {
            shop.label(root, room::name(door.room), Vec3::ZERO, 0.22);
        }
    }
}

/// Received things get their looks; they leave with the entity.
fn dress_items(items: Query<(Entity, &Item, Has<Transform>), Changed<Item>>, mut shop: Workshop) {
    for (entity, item, dressed) in &items {
        let place =
            Transform::from_translation(item.at).with_rotation(Quat::from_rotation_y(item.yaw));
        shop.commands.entity(entity).insert(place);
        if !dressed {
            shop.commands.entity(entity).insert(Visibility::default());
            shop.thing(entity, item.kind, Vec3::ZERO);
        }
    }
}

/// Floats over a thing of the own tasks. Only this player's window knows which they are.
#[derive(Component)]
struct OwnMark;

fn mark_own(
    tasks: Res<Tasks>,
    items: Query<(Entity, &Item)>,
    fresh: Query<(), Added<Item>>,
    marks: Query<(Entity, &ChildOf), With<OwnMark>>,
    mut shop: Workshop,
) {
    if !tasks.is_changed() && fresh.is_empty() {
        return;
    }
    let marked: HashMap<Entity, Entity> = marks.iter().map(|(m, parent)| (parent.0, m)).collect();
    for (entity, item) in &items {
        let own = tasks.items.contains(&item.id);
        match marked.get(&entity) {
            None if own => {
                let above = item.kind.size().y + 0.12;
                let mark = (shop.commands)
                    .spawn((
                        OwnMark,
                        Transform::from_xyz(0.0, above, 0.0).with_rotation(Quat::from_euler(
                            EulerRot::XYZ,
                            0.78,
                            0.0,
                            0.78,
                        )),
                        Visibility::default(),
                        ChildOf(entity),
                    ))
                    .id();
                shop.build(mark, [glowing(Form::Cube, GREEN, [0.0; 3], [0.07; 3])]);
            }
            Some(&mark) if !own => shop.commands.entity(mark).despawn(),
            _ => {}
        }
    }
}

fn dress_desks(
    desks: Query<(Entity, Ref<Desk>, Has<Transform>)>,
    source: Res<SceneSource>,
    mut shop: Workshop,
) {
    let Some(world) = &source.world else {
        return;
    };
    for (entity, desk, dressed) in &desks {
        if dressed && !desk.is_changed() {
            continue;
        }
        let Some(station) = world.stations.get(desk.station as usize) else {
            continue;
        };
        (shop.commands.entity(entity))
            .despawn_children()
            .insert((frame(station), Visibility::default()));
        let middle = Vec3::Z * (station.kind.size()[1] as f32 / -2000.0);
        let look = |piece: &Piece| shown_by(piece, desk.shows);
        // The analyser has a dark glass, the picture on it is drawn here.
        let own = (station.kind != StationKind::Analyzer).then_some(());
        let name = own.and_then(|()| models::of_station(station.kind));
        if !shop.model(entity, name, middle, look) {
            shop.build(entity, desk_parts(station.kind, desk.shows));
        }
    }
}

// ---- Hands -------------------------------------------------------------------------------------

/// What somebody holds: in front of the avatar of `of`, or of the camera for the own body.
#[derive(Component)]
pub struct Held {
    of: Entity,
    what: What,
    own: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Thing(ItemKind),
    /// The raised screen of somebody else: that they look at it, never what it says. The own
    /// one is drawn by the UI.
    Screen,
}

fn screen_parts(arm: bool) -> Vec<Part> {
    let glass = Srgba::new(0.02, 0.65, 0.21, 0.32);
    let mut parts = vec![glowing(Form::Cube, glass, [0.0; 3], [0.4, 0.26, 0.004])];
    if arm {
        // The one it belongs to; the model has its own.
        parts.push(part(
            Form::Cube,
            DARK,
            [-0.1, -0.2, 0.12],
            [0.08, 0.08, 0.34],
        ));
    }
    let edge = rgb(0.28, 1.0, 0.5);
    parts.push(part(
        Form::Cube,
        DARK,
        [0.0, -0.19, 0.005],
        [0.106, 0.043, 0.065],
    ));
    parts.push(glowing(
        Form::Cube,
        edge,
        [0., -0.165, 0.005],
        [0.076, 0.006, 0.028],
    ));
    for side in [-1.0, 1.0] {
        parts.push(glowing(
            Form::Cube,
            edge,
            [0.0, side * 0.13, 0.0],
            [0.41, 0.008, 0.008],
        ));
        parts.push(glowing(
            Form::Cube,
            edge,
            [side * 0.2, 0.0, 0.0],
            [0.008, 0.26, 0.008],
        ));
    }
    parts
}

fn fill_hands(
    bodies: Query<(Entity, &Hands, Option<&Stance>, Has<Predicted>)>,
    shown: Query<(Entity, &Held)>,
    employee: Res<Employee>,
    mut shop: Workshop,
) {
    let wanted = |hands: &Hands, stance: Option<&Stance>, own: bool| {
        let screen = !own && stance.is_some_and(|stance| stance.screen);
        [hands.0.map(What::Thing), screen.then_some(What::Screen)]
    };
    for (entity, held) in &shown {
        let still = (bodies.get(held.of)).is_ok_and(|(_, hands, stance, own)| {
            wanted(hands, stance, own).contains(&Some(held.what))
        });
        if !still {
            shop.commands.entity(entity).despawn();
        }
    }
    for (body, hands, stance, own) in &bodies {
        for what in wanted(hands, stance, own).into_iter().flatten() {
            if shown.iter().any(|(_, h)| h.of == body && h.what == what) {
                continue;
            }
            let held = Held {
                of: body,
                what,
                own,
            };
            let root = (shop.commands)
                .spawn((held, Transform::default(), Visibility::Hidden))
                .id();
            match what {
                What::Thing(kind) => shop.thing(root, kind, Vec3::ZERO),
                What::Screen => shop.build(root, screen_parts(!employee.drawn())),
            }
        }
    }
}

/// Where the thing is held: to the right, up and forward of the eyes or of the middle of the body.
fn grip(what: What, own: bool) -> Transform {
    let What::Thing(kind) = what else {
        return Transform::from_translation(employee::SCREEN);
    };
    if !own {
        return employee::grip(kind);
    }
    Transform::from_translation(match kind {
        ItemKind::Crate => Vec3::new(0.0, -1.12, -0.95),
        ItemKind::Parcel => Vec3::new(0.34, -0.5, -0.8),
        ItemKind::Canister => Vec3::new(0.35, -0.6, -0.7),
        // Its needle away from the eyes.
        ItemKind::Injector(_) => {
            return Transform::from_xyz(0.2, -0.3, -0.5)
                .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        }
        _ => Vec3::new(0.22, -0.28, -0.5),
    })
}

pub fn hold(
    play: Res<Play>,
    camera: Query<&Transform, (With<WorldCamera>, Without<Held>)>,
    mut avatars: Query<(Entity, &Avatar, &Transform, &mut Visibility), Without<Held>>,
    figures: Query<&employee::Figure>,
    mut held: Query<(&Held, &mut Transform, &mut Visibility)>,
) {
    let eye = camera.single().ok().filter(|_| play.view == View::Body);
    // Bodies pass through each other: whoever stands around the own eyes would cover the view.
    let inside = |place: &Transform| {
        eye.is_some_and(|eye| (eye.translation - place.translation).xz().length() < 0.5)
    };
    for (_, avatar, place, mut visible) in &mut avatars {
        if avatar.gesture_preview {
            continue;
        }
        visible.set_if_neq(if inside(place) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
    for (held, mut place, mut visible) in &mut held {
        let at = if held.own {
            eye.map(|eye| *eye * grip(held.what, true))
        } else {
            (avatars.iter())
                .find(|(_, avatar, place, _)| {
                    !avatar.gesture_preview && avatar.of == held.of && !inside(place)
                })
                .map(|(entity, _, place, _)| {
                    // Capsules have no hands to hold it.
                    let figure = figures.iter().find(|figure| figure.avatar == entity);
                    let at = figure.map_or(grip(held.what, false), |figure| match held.what {
                        What::Thing(_) => figure.load,
                        What::Screen => figure.screen,
                    });
                    *place * at
                })
        };
        let now = if let Some(at) = at {
            *place = at;
            if held.own {
                // Its front to whoever holds it.
                place.rotate_local_y(std::f32::consts::PI);
            }
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        visible.set_if_neq(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::map::Side;

    #[test]
    fn names_hang_over_the_first_of_two_doors() {
        let door = |room, side, x, y| DoorAnchor {
            room,
            side,
            kind: DoorKind::Regular,
            x,
            y,
            width: 2200,
            height: 2200,
        };
        // The laboratory, a step, its storage; a room of the corridor further away.
        let doors = [
            door(room::LABORATORY, Side::MaxX, 39_000, 31_500),
            door(room::STORAGE, Side::MinX, 40_000, 31_500),
            door(room::MEDICAL, Side::MinX, 42_000, 31_500),
        ];
        assert_eq!(first_door(&doors[1], &doors).room, room::LABORATORY);
        assert_eq!(first_door(&doors[0], &doors).room, room::STORAGE);
        assert_eq!(first_door(&doors[2], &doors).room, room::MEDICAL);
    }

    #[test]
    fn machines_of_the_week_show_their_state() {
        let piece = |node: &str| Piece {
            node: node.into(),
            paint: "atlas".into(),
            at: default(),
            mesh: default(),
            material: default(),
        };
        let seen = |node, shows| shown_by(&piece(node), shows).is_some();
        assert!(seen("whole_glass", Shows::Whole) && !seen("whole_glass", Shows::Broken));
        assert!(seen("broken_glass", Shows::Broken) && !seen("broken_glass", Shows::Whole));
        assert!(seen("hand", Shows::Idle) && !seen("mark", Shows::Idle));
        assert!(seen("mark", Shows::Dial { at: 1, mark: 2 }));
        // To the right is clockwise for whoever stands in front.
        assert!(dialled(0) > 0.0 && dialled(DIAL / 2) == 0.0 && dialled(DIAL - 1) < 0.0);
    }

    #[test]
    fn every_room_name_can_be_written() {
        for id in room::EXIT..=room::RECREATION {
            let name = room::name(id);
            assert!(!name.is_empty());
            for c in name.chars().filter(|c| *c != ' ') {
                assert_ne!(letter(c), [0; 7], "{c} in {name}");
            }
            let image = lettering(name);
            assert_eq!(image.width() as usize, name.len() * 6 + 3);
        }
    }

    #[test]
    fn forms_fill_a_unit_cube() {
        let forms = Sign::ALL.map(Form::Column).into_iter();
        for form in forms.chain(Sign::ALL.map(Form::Plate)).chain([Form::Cube]) {
            let mesh = mesh_of(form);
            let points = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
            let points = points.as_float3().unwrap();
            let reach = |i: usize| {
                points.iter().map(|p| p[i]).fold(f32::MIN, f32::max)
                    - points.iter().map(|p| p[i]).fold(f32::MAX, f32::min)
            };
            for i in 0..3 {
                assert!((reach(i) - 1.0).abs() < 0.01, "{form:?}: {}", reach(i));
            }
        }
    }
}
