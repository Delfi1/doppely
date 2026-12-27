//! Stage 8: the doppelganger nobody plays (D25).
//!
//! Rules decide what it does — pretends to work, carries off somebody's thing — and which way it
//! goes. Its [`Nature`] (stage 8A) doubts, goes wrong and minds other people in between. The network decides how it goes there: where it looks, when
//! it runs and stops. [`Manner`] makes a movement of both. The outcome is an [`Intent`] like that
//! of any player, and the same rules of the server apply to it.
//!
//! It knows what it has seen from its own eyes, and as much of the base as its temper says.

use std::collections::HashMap;

use avian3d::prelude::*;
use doppely::character::{self, Character, Intent, Pose};
use doppely::day::{Stance, WORK_MINUTES};
use doppely::gesture::{Gesture, may_gesture};
use doppely::manner::{AHEAD, Chance, Habits, Manner, Steer, aim, moving, wrap};
use doppely::map::scene::BARRACKS;
use doppely::map::stations::{Grid, StationKind, reaches};
use doppely::map::world::WorldDescription;
use doppely::map::{Cell, CellKind, MapDescription};
use doppely::nature::{Nature, Now, Person};
use doppely::work::{Acts, Hands, Item, ItemKind, TICKS_PER_SECOND};
use leafwing_input_manager::prelude::ActionState;

use super::characters::{Owner, TickSystems};
use super::demo::{self, Action, MEMORY, STEP_TICKS, TURN_SCALE};
use super::learn::{Network, Teacher};
use super::observe::{Own, Sight};
use super::*;

/// Things and people are noticed within this many metres and this far aside of the look.
const NOTICED: f32 = 24.0;
const ASIDE: f32 = 1.4;
/// Somebody this near, or looking this way within an angle, would see a thing being taken.
const WITNESS: (f32, f32) = (4.0, 0.9);
/// Waits this long for them to go, then comes back after as long as the second.
const PATIENCE: f32 = 7.0;
const LATER: f32 = 15.0;
/// Walking this long without getting [`BUDGE`] metres away means being stuck.
const STUCK: f32 = 3.0;
const BUDGE: f32 = 0.4;
/// The network may keep it standing on the way for this long, then not again for as long.
const REST: f32 = 1.5;
/// Looking away from the way by more than this for so long: the rules take over for a while.
const ASTRAY: f32 = 1.9;
const ASTRAY_FOR: f32 = 1.5;
const DISTRUST: f32 = 3.0;
/// A thing that could not be taken is left alone for this long, seconds.
const GIVEN_UP: f32 = 60.0;
/// Near enough for a blow, metres.
const CLOSE: f32 = 1.3;
/// Somebody with the injector this near for so many seconds may make it go elsewhere; either way
/// it does not think of that again for the third one.
const ARMED: f32 = 7.0;
const WARY: f32 = 2.0;
const UNMOVED: f32 = 25.0;
/// Ticks a key is held, and to wait for what comes of it.
const PRESS: u32 = 4;
const OUTCOME: u32 = 20;

pub fn build(app: &mut App) {
    app.init_resource::<Teacher>().add_systems(
        FixedUpdate,
        think
            .in_set(TickSystems::Observe)
            .before(super::record::record),
    );
}

/// What it is about to do at the end of the way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Deed {
    /// Look at the place as if working there, for so many seconds.
    Pretend(Vec3, f32),
    /// Take this thing.
    Take(u16, Vec3),
    /// Put down what the hands hold.
    PutDown,
    /// Stand there for a while; with the device on the arm up.
    Stand(f32, bool),
    /// Hold E at a workplace for up to so many seconds: to spoil what is there, to break it or
    /// to look like repairing it, whatever the server offers.
    Harm(Vec3, f32),
    /// The last day: after somebody, last seen there.
    Hunt(Vec3),
}

impl Deed {
    fn name(&self) -> &'static str {
        match self {
            Self::Pretend(..) => "pretend",
            Self::Take(..) => "take",
            Self::PutDown => "put down",
            Self::Stand(..) => "stand",
            Self::Harm(..) => "harm",
            Self::Hunt(..) => "hunt",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Sighting {
    item: Item,
    /// Not to be tried before this moment.
    after: f32,
}

/// The mind of a body without a player.
#[derive(Component)]
pub struct Brain {
    chance: Chance,
    habits: Habits,
    manner: Manner,
    /// Seconds of its life.
    age: f32,
    ticks: u32,
    deed: Option<Deed>,
    /// Cells to walk through, the next one last.
    route: Vec<Cell>,
    /// Seconds spent on the deed after the way.
    spent: f32,
    /// A key being pressed and for how many ticks.
    key: Option<(Acts, u32)>,
    /// How long it stays down, ticks.
    hold: u32,
    /// Things seen, where they were then.
    seen: HashMap<u16, Sighting>,
    /// Things it carried off once: nobody comes back for the same one.
    carried: Vec<u16>,
    others: Vec<Vec3>,
    people: Vec<Person>,
    nature: Nature,
    /// Where the present deed is done, to come back to after a whim.
    place: Option<Cell>,
    /// Seconds of waiting for a witness to go.
    waited: f32,
    /// What it did in the last tick.
    last: Intent,
    /// No mischief before this age.
    calm_until: f32,
    /// Stage 10: seconds somebody near has been seen with the injector in the hand, and the age
    /// before which that is no news.
    wary: f32,
    unmoved: f32,
    /// Slow until this age, after a blow.
    winded: f32,
    /// Goes home when the clock shows this.
    home_at: u16,
    /// For [`STUCK`].
    anchor: (Vec3, f32),
    style: Style,
}

/// How the network wants it to move.
#[derive(Default)]
struct Style {
    network: Option<Network>,
    version: u64,
    previous: Action,
    memory: [Action; MEMORY],
    /// Look at the start of the step, and the turn planned for it.
    from: Vec2,
    turn: Vec2,
    stand: bool,
    run: bool,
    rested: f32,
    astray: f32,
    /// The rules alone until this age.
    distrusted: f32,
}

impl Brain {
    pub fn new(seed: u64, yaw: f32, pitch: f32) -> Self {
        let mut chance = Chance::new(seed);
        let nature = Nature::new(chance.draw());
        Self {
            habits: Habits::of(&nature.temper, chance.draw()),
            manner: Manner::new(yaw, pitch),
            age: 0.0,
            ticks: 0,
            deed: None,
            route: Vec::new(),
            spent: 0.0,
            key: None,
            hold: PRESS,
            seen: HashMap::new(),
            carried: Vec::new(),
            others: Vec::new(),
            people: Vec::new(),
            nature,
            place: None,
            waited: 0.0,
            last: moving(Vec3::ZERO, Vec2::new(yaw, pitch)),
            calm_until: chance.between(20.0, 45.0),
            home_at: WORK_MINUTES + chance.pick(12) as u16,
            wary: 0.0,
            unmoved: 0.0,
            winded: 0.0,
            anchor: (Vec3::ZERO, 0.0),
            style: Style {
                from: Vec2::new(yaw, pitch),
                ..default()
            },
            chance,
        }
    }

    /// The same person every day of a week, but not the same day.
    pub fn of_day(seed: u64, day: u8, yaw: f32, pitch: f32) -> Self {
        let mut brain = Self::new(seed, yaw, pitch);
        brain.chance = Chance::new(seed ^ (u64::from(day) << 32));
        brain.calm_until = brain.chance.between(20.0, 45.0);
        brain.home_at = WORK_MINUTES + brain.chance.pick(12) as u16;
        brain
    }

    fn begin(&mut self, deed: Deed, route: Vec<Cell>) {
        self.deed = Some(deed);
        self.place = route.first().copied();
        self.route = route;
        self.waited = 0.0;
        self.spent = 0.0;
        self.key = None;
        self.hold = PRESS;
        self.anchor.1 = 0.0;
    }

    /// Presses a key once. True when it is up again and its outcome is known.
    fn press(&mut self, key: Acts) -> bool {
        let (_, ticks) = *self.key.get_or_insert((key, 0));
        self.key = Some((key, ticks + 1));
        ticks > self.hold + OUTCOME
    }

    fn acts(&self) -> Acts {
        match self.key {
            Some((key, ticks)) if ticks <= self.hold => key,
            _ => Acts::default(),
        }
    }
}

/// What it reasons with in one tick.
struct Scene<'a> {
    map: &'a MapDescription,
    world: &'a WorldDescription,
    at: Vec3,
    hands: Hands,
    stance: Stance,
    /// Minute of the day.
    minute: u16,
    /// What the server tells it about the thing under its sight, as it tells a player.
    hint: String,
    /// How far it may go today, see [`doppely::day::power`].
    power: u8,
    /// There is no electricity.
    dark: bool,
}

impl Scene<'_> {
    /// A way to a cell that `goal` accepts, the last cell first.
    fn route(&self, goal: impl Fn(Cell) -> bool) -> Option<Vec<Cell>> {
        let grid = Grid::of(self.map, &self.world);
        let mut route = grid.route(Cell::from_world(self.at)?, goal)?;
        route.reverse();
        Some(route)
    }

    fn to_point(&self, aim: Vec3) -> Option<Vec<Cell>> {
        self.route(|cell| {
            let eye = cell.world_center().with_y(character::EYE_HEIGHT);
            reaches(cell, aim) && self.world.clear(eye, aim)
        })
    }

    fn room(&self, cell: Cell) -> Option<u8> {
        match CellKind::from_code(self.map.cell(cell)) {
            Some(CellKind::Room(id)) => Some(id),
            _ => None,
        }
    }

    /// To some place of the room, not just behind its door.
    fn to_room(&self, room: u8, chance: &mut Chance) -> Option<Vec<Cell>> {
        let grid = Grid::of(self.map, &self.world);
        let cells: Vec<Cell> = Cell::all()
            .filter(|&cell| self.room(cell) == Some(room) && grid.free(cell))
            .collect();
        // Some cells may be shut in by furniture.
        (0..6).find_map(|_| {
            let to = *cells.get(chance.pick(cells.len()))?;
            self.route(|cell| cell == to)
        })
    }

    fn own_room(&self) -> Option<u8> {
        self.room(Cell::from_world(self.at)?)
    }

    /// What its nature has to know.
    fn now<'b>(
        &'b self,
        look: Vec2,
        people: &'b [Person],
        steer: Option<Steer>,
        dt: f32,
    ) -> Now<'b> {
        Now {
            map: self.map,
            world: self.world,
            at: self.at,
            look,
            people,
            steer,
            may_run: self.hands.may_run() && !self.stance.screen,
            free: may_gesture(self.hands, self.stance),
            busy: self.stance.screen,
            late: self.minute >= WORK_MINUTES,
            dt,
        }
    }
}

/// Decides what to do next.
fn plan(brain: &mut Brain, scene: &Scene) {
    let carrying = scene.hands.0.is_some();
    let chance = &mut brain.chance.clone();
    let hunts = scene.power >= 4;
    let home = scene.minute >= brain.home_at && !hunts;
    let next = if carrying {
        // Into another room, not too far: it is taken away after a while.
        let here = scene.own_room();
        (0..8).find_map(|_| {
            let room = scene.map.rooms.get(chance.pick(scene.map.rooms.len()))?.id;
            let route = scene.to_room(room, chance)?;
            (Some(room) != here && route.len() < 70).then_some((Deed::PutDown, route))
        })
    } else if home {
        let far = scene.own_room() != Some(BARRACKS);
        let route = if far || chance.pick(3) == 0 {
            scene.to_room(BARRACKS, chance)
        } else {
            Some(Vec::new())
        };
        let deed = Deed::Stand(chance.between(3.0, 9.0), false);
        route.map(|route| (deed, route))
    } else if hunts && brain.age >= brain.calm_until {
        hunt(brain, scene).or_else(|| {
            // Nobody in sight: looks into one room after another.
            let room = scene.map.rooms.get(chance.pick(scene.map.rooms.len()))?.id;
            Some((Deed::Stand(0.5, false), scene.to_room(room, chance)?))
        })
    } else {
        mischief(brain, scene, chance).or_else(|| routine(scene, chance))
    };
    brain.chance = *chance;
    match next {
        Some((deed, route)) => {
            if !carrying {
                // Lost near the thing it is after: a reason to be there.
                let prowls = matches!(deed, Deed::Take(..));
                let look = brain.manner.look();
                let now = scene.now(look, &[], None, 0.0);
                brain.nature.set_out(&now, &route, prowls);
            }
            brain.begin(deed, route);
        }
        None => brain.begin(Deed::Stand(1.0, false), Vec::new()),
    }
}

/// Somebody's thing it has seen and may take.
fn mischief(brain: &Brain, scene: &Scene, chance: &mut Chance) -> Option<(Deed, Vec<Cell>)> {
    if scene.dark && chance.pick(3) == 0 {
        // Lends a hand, as it seems.
        return harm(scene, chance, StationKind::Generator, 8.0);
    }
    if brain.age < brain.calm_until || chance.pick(5) == 0 {
        return None;
    }
    if scene.power >= 3 && !scene.dark && chance.pick(6) == 0 {
        return harm(scene, chance, StationKind::Generator, 3.6);
    }
    if scene.power >= 2 && chance.pick(3) == 0 {
        let kinds = [
            StationKind::SortingTable,
            StationKind::Analyzer,
            StationKind::MixTable,
            StationKind::SerumRack,
        ];
        let kind = kinds[chance.pick(kinds.len())];
        return harm(scene, chance, kind, 0.0);
    }
    let mut known: Vec<&Sighting> = (brain.seen.values())
        .filter(|seen| seen.after <= brain.age && taken_easily(seen.item.kind, scene.power))
        .filter(|seen| !brain.carried.contains(&seen.item.id))
        .collect();
    known.sort_by_key(|seen| seen.item.id);
    let choice = known.get(chance.pick(known.len()))?;
    let at = center(&choice.item);
    let route = scene.to_point(at)?;
    (route.len() < 60).then_some((Deed::Take(choice.item.id, at), route))
}

/// To a workplace of this kind, to do there what the server allows.
fn harm(
    scene: &Scene,
    chance: &mut Chance,
    kind: StationKind,
    seconds: f32,
) -> Option<(Deed, Vec<Cell>)> {
    let all: Vec<_> = (scene.world.stations.iter())
        .filter(|station| station.kind == kind)
        .collect();
    let spots = all.get(chance.pick(all.len()))?.spots();
    let spot = *spots.get(chance.pick(spots.len()))?;
    Some((Deed::Harm(spot, seconds), scene.to_point(spot)?))
}

/// After the nearest of those it sees.
fn hunt(brain: &Brain, scene: &Scene) -> Option<(Deed, Vec<Cell>)> {
    let prey = *brain.others.first()?;
    let cell = Cell::from_world(prey)?;
    let route = scene
        .route(|to| to == cell)
        .or_else(|| scene.to_point(prey))?;
    Some((Deed::Hunt(prey), route))
}

/// The ordinary day of somebody who only looks busy.
fn routine(scene: &Scene, chance: &mut Chance) -> Option<(Deed, Vec<Cell>)> {
    match chance.pick(10) {
        0 => Some((
            Deed::Stand(chance.between(1.5, 5.0), chance.pick(2) == 0),
            Vec::new(),
        )),
        1 => {
            let room = scene.map.rooms.get(chance.pick(scene.map.rooms.len()))?.id;
            let deed = Deed::Stand(chance.between(1.0, 4.0), chance.pick(3) == 0);
            Some((deed, scene.to_room(room, chance)?))
        }
        _ => {
            let stations = &scene.world.stations;
            (0..4).find_map(|_| {
                let station = stations.get(chance.pick(stations.len()))?;
                let spots = station.spots();
                let spot = *spots.get(chance.pick(spots.len()))?;
                // Nobody is done with a place and begins there anew.
                if spot.xz().distance(scene.at.xz()) < 1.5 {
                    return None;
                }
                let deed = Deed::Pretend(spot, chance.between(3.0, 11.0));
                Some((deed, scene.to_point(spot)?))
            })
        }
    }
}

fn taken_easily(kind: ItemKind, power: u8) -> bool {
    if power == 0 {
        return matches!(kind, ItemKind::Parcel | ItemKind::Canister);
    }
    matches!(
        kind,
        ItemKind::Parcel | ItemKind::Canister | ItemKind::Crate | ItemKind::Vial(_)
    ) || (power >= 2 && matches!(kind, ItemKind::Injector(_)))
}

fn center(item: &Item) -> Vec3 {
    item.at + Vec3::Y * item.kind.size().y / 2.0
}

type Thinker = (
    Entity,
    &'static mut Brain,
    &'static mut ActionState<PlayerAction>,
    &'static Owner,
    (
        &'static Position,
        &'static Rotation,
        &'static LinearVelocity,
    ),
    &'static Hands,
    &'static Stance,
);

type Neighbour = (
    Entity,
    &'static Position,
    &'static Rotation,
    Option<&'static Gesture>,
    &'static Hands,
    &'static Stance,
);

#[allow(clippy::too_many_arguments, reason = "everything a player can see")]
fn think(
    timeline: Res<LocalTimeline>,
    time: Res<Time>,
    map: Res<crate::map::MatchMap>,
    teacher: Res<Teacher>,
    mut work: ResMut<crate::work::Work>,
    mut thinkers: Query<Thinker, With<Character>>,
    neighbours: Query<Neighbour, (With<Character>, Without<Brain>)>,
    items: Query<&Item>,
    sight: Sight,
    report: Local<Report>,
    mut commands: Commands,
) {
    let Some(map) = map.published() else {
        return;
    };
    let tick = timeline.tick().0;
    let dt = time.delta_secs();
    for (entity, mut brain, mut input, owner, pose, hands, stance) in &mut thinkers {
        let brain = &mut *brain;
        let at = pose.0.0;
        if stance.still {
            moving(Vec3::ZERO, brain.manner.look()).write(&mut input);
            continue;
        }
        brain.age += dt;
        brain.ticks += 1;
        let turn = brain.ticks % STEP_TICKS as u32;
        if turn == 0 {
            notice(brain, &map.world, at, &neighbours, &items, &work);
        }
        let hint = work
            .bypass_change_detection()
            .hint(owner.0, at, &Intent::read(&input), tick);
        let scene = Scene {
            map: &map.description,
            world: &map.world,
            at,
            hands: *hands,
            stance: *stance,
            minute: work.minute(),
            hint,
            power: work.power(),
            dark: work.dark(),
        };
        chase(brain, &scene);
        withdraw(brain, &scene, turn == 0);
        if brain.deed.is_none() {
            plan(brain, &scene);
            if report.0
                && let Some(deed) = brain.deed
            {
                println!(
                    "BRAIN {}",
                    serde_json::json!({"tick": tick, "deed": deed.name(), "cells": brain.route.len()})
                );
            }
        }
        let mut steer = Steer::along(&mut brain.route, at);
        // Whoever hunts minds nothing else.
        let hunts = matches!(brain.deed, Some(Deed::Hunt(_)));
        let whim = if hunts {
            None
        } else {
            whim(brain, &scene, steer, dt)
        };
        if let Some(kind) = brain.nature.take_gesture() {
            crate::gesture::show(&mut commands, entity, kind, tick);
        }
        if whim.is_some() {
            steer = None;
        } else if steer.is_none() {
            // Perhaps a new way after a whim.
            steer = Steer::along(&mut brain.route, at);
        }
        let mut wish = match (whim, steer) {
            (Some(wish), _) => wish,
            (None, Some(steer)) => {
                let wish = walk(brain, at, steer, hands.may_run() && !stance.screen, dt);
                let now = scene.now(wish_look(&wish), &brain.people, Some(steer), dt);
                let wish = if hunts {
                    hurry(brain, at, steer, wish)
                } else {
                    brain.nature.give_way(&now, wish)
                };
                if report.0 && brain.deed.is_none() {
                    println!(
                        "BRAIN {}",
                        serde_json::json!({"tick": tick, "stuck": at.to_array()})
                    );
                }
                wish
            }
            (None, None) => match act(brain, &scene, dt) {
                Done::No(wish) => wish,
                Done::Yes(what) => {
                    if report.0 {
                        println!(
                            "BRAIN {}",
                            serde_json::json!({"tick": tick, "done": what, "held": hands.0, "hint": scene.hint})
                        );
                    }
                    brain.deed = None;
                    let look = brain.manner.look();
                    moving(Vec3::ZERO, look)
                }
            },
        };
        wish.acts = brain.acts();
        if turn == 0 {
            // The step begins here, as in the recorded matches: before its input.
            if let Some(news) = teacher.news(&mut brain.style.version) {
                brain.style.network = news;
            }
            let pose = Pose {
                position: *pose.0,
                rotation: *pose.1,
                velocity: *pose.2,
            };
            let to = steer.map_or(Vec2::ZERO, |steer| (steer.ahead - at).xz());
            style(brain, &sight, entity, &pose, *hands, to);
        }
        brain.last = brain.manner.ease(&wish, dt);
        brain.last.write(&mut input);
    }
}

/// Somebody near with the injector: a careful employee would sometimes go elsewhere, and so does
/// it, no sooner and no more often.
fn withdraw(brain: &mut Brain, scene: &Scene, step: bool) {
    let calm = brain.key.is_none() && !matches!(brain.deed, Some(Deed::Hunt(_)));
    if !step || brain.wary < WARY || brain.age < brain.unmoved || !calm {
        return;
    }
    brain.wary = 0.0;
    brain.unmoved = brain.age + UNMOVED;
    let chance = &mut brain.chance;
    if chance.pick(3) > 0 {
        return;
    }
    let here = scene.own_room();
    let away = (0..6).find_map(|_| {
        let room = scene.map.rooms.get(chance.pick(scene.map.rooms.len()))?.id;
        (Some(room) != here)
            .then(|| scene.to_room(room, chance))
            .flatten()
    });
    let seconds = chance.between(2.0, 6.0);
    if let Some(route) = away {
        brain.begin(Deed::Stand(seconds, false), route);
    }
}

/// While somebody is in sight the way is made anew twice a second; close enough, it ends.
fn chase(brain: &mut Brain, scene: &Scene) {
    let Some(Deed::Hunt(last)) = brain.deed else {
        return;
    };
    let near = (brain.others.first()).is_some_and(|prey| flat(*prey, scene.at) < CLOSE);
    if near {
        brain.route.clear();
    } else if brain.ticks.is_multiple_of(30)
        && let Some((Deed::Hunt(now), route)) = hunt(brain, scene)
        && (now.distance(last) > 0.5 || brain.route.is_empty())
    {
        brain.deed = Some(Deed::Hunt(now));
        brain.route = route;
        brain.spent = 0.0;
    }
}

/// Runs, except for the last steps, and looks where it goes.
fn hurry(brain: &Brain, at: Vec3, steer: Steer, wish: Intent) -> Intent {
    // Out of breath after a blow: that is when one may get away.
    if brain.age < brain.winded {
        return moving(
            steer.velocity(character::WALK_SPEED * 0.6),
            wish_look(&wish),
        );
    }
    let to = steer.ahead.with_y(character::EYE_HEIGHT);
    moving(steer.velocity(character::RUN_SPEED), aim(at, to))
}

fn flat(a: Vec3, b: Vec3) -> f32 {
    a.xz().distance(b.xz())
}

/// Whether `--report` is on.
struct Report(bool);

impl Default for Report {
    fn default() -> Self {
        Self(has("--report"))
    }
}

/// Looks around: people, their gestures, things lying about.
fn notice(
    brain: &mut Brain,
    world: &WorldDescription,
    at: Vec3,
    neighbours: &Query<Neighbour, (With<Character>, Without<Brain>)>,
    items: &Query<&Item>,
    work: &crate::work::Work,
) {
    let eye = character::eye(at);
    let look = brain.manner.look().x;
    let visible = |point: Vec3| {
        point.distance(eye) < NOTICED
            && wrap(aim(at, point).x - look).abs() < ASIDE
            && world.clear(eye, point)
    };
    brain.others.clear();
    brain.people.clear();
    let mut armed = false;
    for (entity, position, rotation, gesture, hands, stance) in neighbours {
        if stance.down {
            continue;
        }
        let theirs = character::eye(position.0);
        if !visible(theirs) {
            continue;
        }
        armed |= matches!(hands.0, Some(ItemKind::Injector(_))) && flat(theirs, at) < ARMED;
        brain.others.push(theirs);
        brain.people.push(Person {
            key: entity.to_bits(),
            eyes: theirs,
            look: character::look_angles(rotation.0).into(),
            gesture: gesture.map(|gesture| (gesture.kind, gesture.begun)),
        });
    }
    brain.wary = if armed {
        brain.wary + STEP_TICKS as f32 / TICKS_PER_SECOND as f32
    } else {
        0.0
    };
    brain.others.sort_by(|a, b| {
        let far = |p: &Vec3| p.distance_squared(eye);
        far(a).total_cmp(&far(b))
    });
    // A few things at a time: each costs a look through all the walls.
    let mut near: Vec<&Item> = (items.iter())
        .filter(|item| item.at.distance(at) < NOTICED)
        .collect();
    near.sort_by_key(|item| item.id);
    let (count, part) = (near.len(), brain.ticks as usize / STEP_TICKS);
    for i in 0..count.min(5) {
        let item = near[(part * 5 + i) % count];
        if visible(center(item)) {
            // A refusal holds for the place: moved, the thing may be worth another try.
            let before = brain.seen.get(&item.id);
            let after = before
                .filter(|seen| seen.item.at == item.at)
                .map_or(0.0, |seen| seen.after);
            // Where it lies tells it: a parcel on its shelf is nobody's work any more.
            let after = if work.finished(item.id) {
                f32::INFINITY
            } else {
                after
            };
            brain.seen.insert(item.id, Sighting { item: *item, after });
        }
    }
    // An empty place is seen as well: somebody has taken the thing from there.
    let gone: Vec<u16> = (brain.seen.values())
        .filter(|seen| seen.item.at.distance(at) < NOTICED)
        .filter(|seen| {
            !items
                .iter()
                .any(|i| i.id == seen.item.id && i.at == seen.item.at)
        })
        .filter(|seen| visible(center(&seen.item)))
        .map(|seen| seen.item.id)
        .collect();
    for id in gone {
        brain.seen.remove(&id);
    }
}

/// One tick of the way.
fn walk(brain: &mut Brain, at: Vec3, steer: Steer, may_run: bool, dt: f32) -> Intent {
    let look = brain.manner.look();
    let others = std::mem::take(&mut brain.others);
    let rules = (brain.habits).wish(at, look, Some(steer), &others, may_run, dt);
    brain.others = others;

    // Walks and does not get anywhere: another way, or something else to do.
    if at.distance(brain.anchor.0) > BUDGE {
        brain.anchor = (at, 0.0);
    } else {
        brain.anchor.1 += dt;
        if brain.anchor.1 > STUCK + REST {
            brain.deed = None;
            brain.route.clear();
            brain.anchor.1 = 0.0;
        }
    }

    let style = &mut brain.style;
    let trusted = style.network.is_some() && brain.age >= style.distrusted;
    if !trusted {
        return rules;
    }
    let way = aim(at, steer.ahead.with_y(character::EYE_HEIGHT));
    if wrap(way.x - look.x).abs() > ASTRAY {
        style.astray += dt;
        if style.astray > ASTRAY_FOR {
            style.astray = 0.0;
            style.distrusted = brain.age + DISTRUST;
        }
    } else {
        style.astray = 0.0;
    }
    // Negative while it must not rest again.
    let rests = style.stand && style.rested >= 0.0 && steer.left > 2.0;
    style.rested += dt;
    if style.rested > REST {
        style.rested = -4.0 * REST;
    } else if !rests && style.rested > 0.0 {
        style.rested = 0.0;
    }
    let runs = brain.habits.runs(steer.left) || steer.left > 12.0;
    let speed = if style.run && runs && may_run && steer.left > 3.0 {
        character::RUN_SPEED
    } else {
        character::WALK_SPEED
    };
    let velocity = if rests {
        Vec3::ZERO
    } else {
        steer.velocity(speed)
    };
    // A bit ahead of the plan: the turn itself lags behind the wish.
    let part = (brain.ticks % STEP_TICKS as u32 + 3) as f32 / STEP_TICKS as f32;
    if brain.habits.attends() {
        // The network minds the way; people are for the rules.
        return moving(velocity, wish_look(&rules));
    }
    moving(velocity, style.from + style.turn * part)
}

fn wish_look(wish: &Intent) -> Vec2 {
    Vec2::new(wish.yaw, wish.pitch)
}

/// Its nature first; afterwards the deed goes on where it was, or something else is begun.
fn whim(brain: &mut Brain, scene: &Scene, steer: Option<Steer>, dt: f32) -> Option<Intent> {
    let mut now = scene.now(brain.manner.look(), &brain.people, steer, dt);
    now.busy |= brain.key.is_some();
    if steer.is_none()
        && brain.spent == 0.0
        && let Some(Deed::Pretend(spot, _)) = brain.deed
    {
        brain.nature.arrive(&now, spot);
    }
    let wish = brain.nature.tick(&now);
    if wish.is_some() {
        brain.anchor.1 = 0.0;
        return wish;
    }
    let uneasy = brain.nature.is_uneasy() && scene.hands.0.is_none();
    if !brain.nature.is_back() {
        return None;
    }
    let place = brain.place.filter(|_| !uneasy);
    if let Some(place) = place
        && Some(place) != Cell::from_world(scene.at)
    {
        match scene.route(|cell| cell == place) {
            Some(route) => brain.route = route,
            None => brain.deed = None,
        }
    } else if uneasy {
        brain.deed = None;
        brain.route.clear();
    }
    None
}

/// Whether somebody it sees would see it take a thing.
fn watched(brain: &Brain, at: Vec3) -> bool {
    let eye = character::eye(at);
    brain.people.iter().any(|person| {
        let far = person.eyes.distance(eye);
        let back = aim(person.eyes - Vec3::Y * character::EYE_HEIGHT, eye);
        far < WITNESS.0 || (far < 12.0 && wrap(back.x - person.look.x).abs() < WITNESS.1)
    })
}

enum Done {
    No(Intent),
    Yes(&'static str),
}

/// One tick of the deed itself, standing at its place.
fn act(brain: &mut Brain, scene: &Scene, dt: f32) -> Done {
    let look = brain.manner.look();
    brain.spent += dt;
    let spent = brain.spent;
    let stand = |to: Vec2| Done::No(moving(Vec3::ZERO, to));
    let idle = |brain: &mut Brain| {
        let others = std::mem::take(&mut brain.others);
        let wish = (brain.habits).wish(scene.at, look, None, &others, false, dt);
        brain.others = others;
        wish
    };
    let settled = |to: Vec2| wrap(to.x - look.x).abs() < 0.03 && (to.y - look.y).abs() < 0.03;
    match brain.deed {
        None => Done::Yes("nothing"),
        Some(Deed::Stand(seconds, device)) => {
            // The device goes up first and comes down last.
            if device && scene.stance.screen == (spent >= seconds) {
                if brain.press(Acts::SCREEN) {
                    brain.key = None;
                }
            } else if spent >= seconds && brain.acts() == Acts::default() {
                return Done::Yes("stood");
            }
            if spent > seconds + 3.0 {
                return Done::Yes("stood");
            }
            if device {
                stand(look.with_y(-0.35))
            } else {
                Done::No(idle(brain))
            }
        }
        Some(Deed::Pretend(spot, seconds)) => {
            if spent >= seconds {
                return Done::Yes("pretended");
            }
            // Hands move about: the look follows them a little.
            let sway = Vec2::new((spent * 0.9).sin() * 0.05, (spent * 0.6).cos() * 0.04);
            stand(aim(scene.at, spot) + sway)
        }
        Some(Deed::Take(id, point)) => {
            if scene.hands.0.is_some() {
                brain.seen.remove(&id);
                brain.carried.push(id);
                // Not at once again: everybody would notice.
                brain.calm_until = brain.age + brain.chance.between(35.0, 80.0);
                return Done::Yes("took");
            }
            if !brain.seen.contains_key(&id) && brain.key.is_none() {
                return Done::Yes("gone");
            }
            if brain.key.is_none() && watched(brain, scene.at) {
                // Not in front of everybody: looks about as if for something else.
                brain.spent -= dt;
                brain.waited += dt;
                if brain.waited > PATIENCE {
                    if let Some(seen) = brain.seen.get_mut(&id) {
                        seen.after = brain.age + LATER;
                    }
                    return Done::Yes("watched");
                }
                return Done::No(idle(brain));
            }
            let to = aim(scene.at, point);
            // The device says why not, as it does to a player; nobody stands there for long.
            let ready = scene.hint.starts_with("E:");
            let given_up = spent > 4.0 || (spent > 1.2 && settled(to) && !ready);
            if brain.key.is_some() {
                let key = Acts::INTERACT;
                if brain.press(key) {
                    brain.key = None;
                }
            } else if given_up {
                if let Some(seen) = brain.seen.get_mut(&id) {
                    // "Wait 5 s" passes, everything else stays as it is.
                    let passes = scene.hint.starts_with("Wait");
                    seen.after = brain.age + if passes { GIVEN_UP } else { f32::INFINITY };
                }
                return Done::Yes("gave up");
            } else if settled(to) && spent > 0.5 && ready {
                brain.press(Acts::INTERACT);
            }
            stand(to)
        }
        Some(Deed::Harm(spot, seconds)) => {
            let to = aim(scene.at, spot);
            let key = Acts::INTERACT;
            if brain.key.is_some() {
                if brain.press(key) {
                    brain.key = None;
                    // Nobody does the next thing at once.
                    let calm = brain.chance.between(35.0, 80.0);
                    brain.calm_until = brain.calm_until.max(brain.age + calm);
                    return Done::Yes("harmed");
                }
            } else if spent > 5.0 {
                // Nothing to spoil here; it only looked as if working.
                return Done::Yes("left alone");
            } else if settled(to) && spent > 0.5 {
                let offered = scene.hint.starts_with("E:") || scene.hint.starts_with("Hold E:");
                let helps = scene.dark && seconds > 0.0;
                if offered && (helps || !watched(brain, scene.at)) {
                    brain.hold = PRESS.max((seconds * TICKS_PER_SECOND as f32) as u32);
                    brain.press(key);
                }
            }
            stand(to)
        }
        Some(Deed::Hunt(last)) => {
            let prey = brain.others.first().copied();
            let to = aim(scene.at, prey.unwrap_or(last));
            if brain.key.is_some() {
                if brain.press(Acts::INTERACT) {
                    brain.key = None;
                    brain.winded = brain.age + 5.0;
                    return Done::Yes("struck");
                }
            } else if scene.hint.starts_with("E: strike") {
                brain.press(Acts::INTERACT);
            } else if spent > 1.5 {
                return Done::Yes("lost");
            }
            stand(to)
        }
        Some(Deed::PutDown) => {
            if scene.hands.0.is_none() {
                return Done::Yes("put down");
            }
            if spent > 3.0 {
                // No room for it here.
                return Done::Yes("no room");
            }
            let to = Vec2::new(look.x, -0.7);
            if (brain.key.is_some() || (settled(to) && spent > 0.4)) && brain.press(Acts::DROP) {
                brain.key = None;
            }
            stand(to)
        }
    }
}

/// Asks the network how the next step goes.
fn style(brain: &mut Brain, sight: &Sight, body: Entity, pose: &Pose, hands: Hands, to: Vec2) {
    let look = brain.manner.look();
    let style = &mut brain.style;
    style.memory.rotate_right(1);
    style.memory[0] = style.previous;
    // What was done in the step that ends, as `record` tells it from the keys.
    style.previous = Action::new(&brain.last, style.from);
    let own = Own {
        doppelganger: true,
        previous: style.previous,
        memory: style.memory,
        hands,
    };
    style.from = look;
    let Some(network) = &style.network else {
        return;
    };
    // Whoever is not going anywhere needs no advice how.
    if to == Vec2::ZERO {
        style.stand = false;
        return;
    }
    let mut features = sight.view(body, pose, own).encode();
    demo::goal(to.clamp_length_max(AHEAD), &mut features);
    let guess = network.advise(&features);
    let turn = guess.turn;
    if !turn.is_finite() || !guess.walk[0].is_finite() || !guess.run[1].is_finite() {
        style.distrusted = brain.age + 10.0 * DISTRUST;
        return;
    }
    let limit = Vec2::splat(TURN_SCALE);
    style.turn = turn.clamp(-limit, limit);
    style.stand = guess.walk[0] > 0.5;
    style.run = guess.run[1] > 0.5;
}

/// The day has this many ticks a second everywhere.
const _: () = assert!(TICKS_PER_SECOND == 60);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::MapGenerator;
    use crate::rooms::{MapSettings, parse_rooms_file};
    use doppely::gesture::GestureKind;
    use doppely::nature::{Skill, Temper};

    const DT: f32 = 1.0 / 60.0;

    fn map(seed: u64) -> MapDescription {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/server/rooms.json");
        let settings = MapSettings {
            rooms: parse_rooms_file(&std::fs::read(path).unwrap())
                .unwrap()
                .rooms,
            loaded: true,
        };
        MapGenerator::generate(&settings, seed)
            .unwrap()
            .description(&settings)
    }

    /// What it finished, its way in metres, where it ended and the longest time in one place.
    struct Lived {
        done: Vec<&'static str>,
        way: f32,
        at: Vec3,
        stood: f32,
    }

    /// A shift alone in the base, without bodies and walls (the network tests have those): the hands do what the keys say, things come to the sight as
    /// soon as it is in the same room.
    fn live(map: &MapDescription, seed: u64, from: u16, seconds: u32) -> Lived {
        let world = WorldDescription::build(map).unwrap();
        let spawn = world.spawns.iter().find(|s| s.room == BARRACKS).unwrap();
        let mut at = Pose::spawn(spawn).position.0;
        let mut brain = Brain::new(seed, 0.0, 0.0);
        let mut hands = Hands::default();
        let mut stance = Stance::default();
        let mut down = Acts::default();
        for (id, station) in world.stations.iter().step_by(4).enumerate() {
            let item = Item {
                id: id as u16,
                kind: ItemKind::Parcel,
                at: station.spots()[0],
                yaw: 0.0,
            };
            brain.seen.insert(item.id, Sighting { item, after: 0.0 });
        }
        let mut lived = Lived {
            done: Vec::new(),
            way: 0.0,
            at,
            stood: 0.0,
        };
        let (mut anchor, mut since) = (at, 0);
        for tick in 0..seconds * 60 {
            brain.age += DT;
            brain.ticks += 1;
            let scene = Scene {
                map,
                world: &world,
                at,
                hands,
                stance,
                minute: from + (tick / 60) as u16,
                hint: "E: take the parcel".into(),
                power: 1,
                dark: false,
            };
            if brain.deed.is_none() {
                plan(&mut brain, &scene);
            }
            let mut wish = match Steer::along(&mut brain.route, at) {
                Some(steer) => walk(&mut brain, at, steer, true, DT),
                None => match act(&mut brain, &scene, DT) {
                    Done::No(wish) => wish,
                    Done::Yes(what) => {
                        lived.done.push(what);
                        brain.deed = None;
                        moving(Vec3::ZERO, brain.manner.look())
                    }
                },
            };
            wish.acts = brain.acts();
            let intent = brain.manner.ease(&wish, DT);
            let pressed = |key| intent.acts.has(key) && !down.has(key);
            if pressed(Acts::INTERACT) {
                hands.0 = Some(ItemKind::Parcel);
            }
            if pressed(Acts::DROP) {
                hands.0 = None;
            }
            stance.screen ^= pressed(Acts::SCREEN);
            down = intent.acts;
            at += intent.velocity() * DT;
            lived.way += intent.velocity().length() * DT;
            if at.distance(anchor) > 0.5 {
                (anchor, since) = (at, tick);
            }
            lived.stood = lived.stood.max((tick - since) as f32 / 60.0);
        }
        lived.at = at;
        lived
    }

    /// Over a day it looks busy, carries a thing off and puts it down, and never freezes.
    #[test]
    fn a_day_is_full_of_deeds() {
        let map = map(5);
        for seed in 0..3 {
            let lived = live(&map, seed, 0, 240);
            let count = |what| lived.done.iter().filter(|done| **done == what).count();
            assert!(count("pretended") > 3, "seed {seed}: {:?}", lived.done);
            assert!(
                count("took") >= 1 && count("put down") >= 1,
                "{:?}",
                lived.done
            );
            assert!(count("gave up") == 0, "{:?}", lived.done);
            assert!(lived.way > 150.0 && lived.stood < 20.0, "{}", lived.stood);
        }
    }

    #[test]
    fn the_same_seed_is_the_same_mind() {
        let map = map(5);
        let (one, two) = (live(&map, 7, 0, 60), live(&map, 7, 0, 60));
        assert_eq!((one.done, one.at), (two.done, two.at));
        assert_ne!(live(&map, 8, 0, 60).at, two.at);
    }

    /// When the day ends it is in the barracks, like everybody who minds the fine.
    #[test]
    fn it_goes_home_in_time() {
        let map = map(5);
        for seed in 0..3 {
            let lived = live(&map, seed, WORK_MINUTES - 5, 55);
            let cell = Cell::from_world(lived.at).unwrap();
            let room = CellKind::from_code(map.cell(cell));
            assert_eq!(room, Some(CellKind::Room(BARRACKS)), "seed {seed}");
        }
    }

    /// Somebody with errands to workplaces all over the base, one after another.
    struct Errands {
        walked: f32,
        direct: f32,
        /// Ages of the gestures, and the longest time an errand took beyond its walk.
        shown: Vec<f32>,
        longest: f32,
        at: Vec3,
        knows: usize,
    }

    fn errands(map: &MapDescription, skill: Skill, seed: u64, people: &[Person]) -> Errands {
        let world = WorldDescription::build(map).unwrap();
        let spawn = world.spawns.iter().find(|s| s.room == BARRACKS).unwrap();
        let mut at = Pose::spawn(spawn).position.0;
        let mut nature = Nature::of(Temper::of(skill, seed), seed);
        let mut manner = Manner::new(0.0, 0.0);
        let mut habits = Habits::of(&nature.temper, seed);
        let mut chance = Chance::new(seed);
        let mut told = Errands {
            walked: 0.0,
            direct: 0.0,
            shown: Vec::new(),
            longest: 0.0,
            at,
            knows: 0,
        };
        let mut age = 0.0;
        for _ in 0..12 {
            let spots = world.stations[chance.pick(world.stations.len())].spots();
            let spot = spots[0];
            let way = |at: Vec3| {
                let scene = Scene {
                    map,
                    world: &world,
                    at,
                    hands: Hands::default(),
                    stance: Stance::default(),
                    minute: 0,
                    hint: String::new(),
                    power: 1,
                    dark: false,
                };
                scene.to_point(spot).expect("every place can be reached")
            };
            let mut route = way(at);
            told.direct += route.len() as f32;
            let (begun, direct) = (age, route.len() as f32);
            let mut thought = false;
            loop {
                let mut ahead = route.clone();
                let steer = Steer::along(&mut ahead, at);
                let now = Now {
                    map,
                    world: &world,
                    at,
                    look: manner.look(),
                    people,
                    steer,
                    may_run: true,
                    free: true,
                    busy: false,
                    late: false,
                    dt: DT,
                };
                if !std::mem::replace(&mut thought, true) {
                    nature.set_out(&now, &route, false);
                }
                let whim = nature.tick(&now);
                if nature.take_gesture().is_some() {
                    told.shown.push(age);
                }
                if nature.is_back() {
                    route = way(at);
                    continue;
                }
                let wish = match (whim, Steer::along(&mut route, at)) {
                    (Some(wish), _) => wish,
                    (None, Some(steer)) => {
                        habits.wish(at, manner.look(), Some(steer), &[], true, DT)
                    }
                    (None, None) => break,
                };
                let step = manner.ease(&wish, DT).velocity() * DT;
                at += step;
                told.walked += step.length();
                age += DT;
                assert!(
                    age - begun < 180.0,
                    "{skill:?} {seed}: lost for ever at {at}"
                );
            }
            told.longest = told
                .longest
                .max(age - begun - direct / character::WALK_SPEED);
        }
        told.at = at;
        told.knows = nature.knows();
        told
    }

    /// Stage 8A: ten maps; novices go a fifth further out of their way at least, and find
    /// everything in the end.
    #[test]
    fn novices_go_astray_and_experts_do_not() {
        let mut detour = HashMap::new();
        for seed in 0..10 {
            let map = map(seed);
            for skill in Skill::ALL {
                let told = errands(&map, skill, seed, &[]);
                let sum: &mut (f32, f32) = detour.entry(format!("{skill:?}")).or_default();
                *sum = (sum.0 + told.walked, sum.1 + told.direct);
                assert!(told.longest < 75.0, "{skill:?} {seed}: {}", told.longest);
                assert!(skill != Skill::Novice || told.knows > 4, "{}", told.knows);
            }
        }
        let part = |skill: &str| detour[skill].0 / detour[skill].1;
        let (novice, ordinary, expert) = (part("Novice"), part("Ordinary"), part("Expert"));
        println!("way walked to the shortest: {novice:.2}, {ordinary:.2}, {expert:.2}");
        assert!(novice > expert * 1.2 && novice < expert * 2.2 && ordinary > expert);
    }

    /// Whoever looks for a room at half past eight gives it up: the way home takes the time.
    #[test]
    fn plans_of_the_day_end_in_the_evening() {
        let map = map(4);
        let world = WorldDescription::build(&map).unwrap();
        let spawn = world.spawns.iter().find(|s| s.room == BARRACKS).unwrap();
        let at = Pose::spawn(spawn).position.0;
        let mut astray = 0;
        for seed in 0..40 {
            let mut nature = Nature::of(Temper::of(Skill::Novice, seed), seed);
            let scene = Scene {
                map: &map,
                world: &world,
                at,
                hands: Hands::default(),
                stance: Stance::default(),
                minute: 0,
                hint: String::new(),
                power: 1,
                dark: false,
            };
            let spot = world.stations[seed as usize % world.stations.len()].spots()[0];
            let route = scene.to_point(spot).expect("every place can be reached");
            let mut now = Now {
                map: &map,
                world: &world,
                at,
                look: Vec2::ZERO,
                people: &[],
                steer: None,
                may_run: true,
                free: true,
                busy: false,
                late: false,
                dt: DT,
            };
            nature.set_out(&now, &route, false);
            astray += u32::from(nature.tick(&now).is_some());
            now.late = true;
            assert!(nature.tick(&now).is_none(), "seed {seed}");
        }
        assert!(astray > 10, "{astray}");
    }

    #[test]
    fn errands_repeat_with_their_seed() {
        let map = map(4);
        let (one, two) = (
            errands(&map, Skill::Novice, 9, &[]),
            errands(&map, Skill::Novice, 9, &[]),
        );
        assert_eq!((one.at, one.walked), (two.at, two.walked));
        assert_ne!(errands(&map, Skill::Novice, 10, &[]).at, one.at);
    }

    /// Somebody standing in one place, seen by one who stands opposite for `seconds`.
    fn company(
        seed: u64,
        seconds: f32,
        look: f32,
        gesture: Option<GestureKind>,
    ) -> (Vec<(f32, GestureKind)>, bool, f32) {
        let map = map(5);
        let world = WorldDescription::build(&map).unwrap();
        let spawn = world.spawns.iter().find(|s| s.room == BARRACKS).unwrap();
        let mut at = Pose::spawn(spawn).position.0;
        let from = at;
        let mut nature = Nature::of(Temper::of(Skill::Ordinary, seed), seed);
        let mut manner = Manner::new(0.0, 0.0);
        let people = [Person {
            key: 1,
            eyes: character::eye(at) + Vec3::NEG_Z * 3.0,
            look: Vec2::new(look, 0.0),
            gesture: gesture.map(|kind| (kind, 5)),
        }];
        let (mut shown, mut uneasy, mut turned, mut age) = (Vec::new(), false, 0.0f32, 0.0);
        while age < seconds {
            let now = Now {
                map: &map,
                world: &world,
                at,
                look: manner.look(),
                people: &people,
                steer: None,
                may_run: true,
                free: true,
                busy: false,
                late: false,
                dt: DT,
            };
            let wish = nature.tick(&now);
            shown.extend(nature.take_gesture().map(|kind| (age, kind)));
            uneasy |= nature.is_uneasy();
            let wish = wish.unwrap_or_else(|| moving(Vec3::ZERO, manner.look()));
            at += manner.ease(&wish, DT).velocity() * DT;
            turned = turned.max(manner.look().x.abs());
            age += DT;
        }
        assert!(at.distance(from) < 6.0, "ran away");
        (shown, uneasy, turned)
    }

    #[test]
    fn gestures_of_its_own_accord_are_rare_but_come() {
        let mut most = 0;
        for seed in 0..12 {
            // Whoever stands opposite looks away.
            let (shown, uneasy, _) = company(seed, 400.0, 0.0, None);
            assert!(!uneasy, "nobody was watching");
            for pair in shown.windows(2) {
                assert!(pair[1].0 - pair[0].0 >= 15.0, "{shown:?}");
            }
            most = most.max(shown.len());
        }
        assert!(most >= 4, "{most}");
    }

    #[test]
    fn being_watched_and_asked_is_noticed() {
        use std::f32::consts::PI;
        let uneasy = (0..12)
            .filter(|&seed| company(seed, 60.0, PI, None).1)
            .count();
        assert!((2..12).contains(&uneasy), "{uneasy} of 12");
        // Asked for the number: the back is shown, mostly.
        let ask = Some(GestureKind::YourNumber);
        let turned = (0..12)
            .filter(|&seed| company(seed, 3.5, PI, ask).2 > 2.6)
            .count();
        assert!(turned >= 8, "{turned} of 12");
    }
}
