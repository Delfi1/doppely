//! Stages 5 and 6: the tasks and the day of the running match. [`shift`] holds the rules; this module feeds it with
//! what the bodies do and shows the outcome:
//! - to everybody, as replicated entities: things lying about, machines, what hands hold, the
//!   clock and what the team has reached ([`Day`]);
//! - to each employee alone, as a message: their own [`Worklist`] (D05, D08).

mod shift;

pub use shift::Morning;

use std::collections::{HashMap, HashSet};

use avian3d::prelude::Position;
use doppely::character::{Character, Intent};
use doppely::day::{self, Clock, Day, Phase, Stance, TeamResult};
use doppely::map::stations::{Station, StationKind};
use doppely::map::world::WorldDescription;
use doppely::serum::{Ending, Facts, Outcome, Unmasked};
use doppely::suit::Suit;
use doppely::work::{Acts, Desk, Hands, Item, ItemKind, Worklist};
use leafwing_input_manager::prelude::ActionState;

use super::characters::{Owner, TickSystems};
use super::lobby::MatchThing;
use super::*;
use shift::{Person, Serum, Shift};

use super::lobby::Leaving;

/// Ticks between two looks at what is under everybody's sight: ten a second, as for the NPC.
const LOOK_TICKS: u32 = 6;

pub struct WorkPlugin;

impl Plugin for WorkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Work>()
            .add_systems(
                FixedUpdate,
                (act, take_out, show_day, show, tell)
                    .chain()
                    .in_set(TickSystems::Act),
            )
            .add_systems(Update, spectator_tasks.after(super::lobby::update))
            .add_observer(left);
    }
}

/// Tasks of the running match, if there is one.
#[derive(Resource, Default)]
pub struct Work {
    shift: Option<Shift>,
    /// What every employee was told last.
    told: HashMap<u32, Worklist>,
    clock: Clock,
    result: Option<TeamResult>,
    /// Day of the week.
    number: u8,
    /// Ticks since the results came.
    rested: u32,
    /// No day follows this one.
    last: bool,
    week: Week,
    /// Struck down in this tick,
    outs: Vec<u32>,
    /// and hit by the serum: their bodies stay.
    downs: Vec<u32>,
    /// The suit of today's doppelganger. Told only with the [`Ending`].
    mask: Option<Unmasked>,
    outcome: Option<Outcome>,
}

/// What outlives a day.
#[derive(Default)]
struct Week {
    /// Nothing outlives this one: a match of a single day.
    single: bool,
    /// Development only: no fine ends the week.
    endless: bool,
    /// Of the days before.
    fine: u16,
    funds: HashMap<u32, u16>,
    /// The next day begins without electricity.
    dark: bool,
    serum: Serum,
    /// Players who only look on until the end of the match.
    lost: HashSet<u32>,
}

impl Work {
    pub fn new_week(single: bool, endless: bool) -> Self {
        Self {
            week: Week {
                single,
                endless,
                ..default()
            },
            ..default()
        }
    }

    /// Forgets the day, keeps the week.
    pub fn clear(&mut self) {
        let mut week = std::mem::take(&mut self.week);
        week.fine += self.result.map_or(0, |result| result.fine);
        if let Some(serum) = self.shift.as_ref().and_then(Shift::serum) {
            week.serum = serum;
        }
        *self = Self { week, ..default() };
    }

    /// This player is out until the end of the match.
    pub fn lost(&self, id: u32) -> bool {
        self.week.lost.contains(&id)
    }

    /// Hands out tasks and gives the doppelganger hands, but no tasks.
    pub fn begin(
        &mut self,
        commands: &mut Commands,
        world: &WorldDescription,
        day: u8,
        employees: &[u32],
        doppelganger: Option<u32>,
        rng: &mut impl rand::Rng,
    ) {
        let morning = Morning {
            day,
            employees,
            doppelganger,
            dark: std::mem::take(&mut self.week.dark),
            funds: Some(&self.week.funds),
            serum: (!self.week.single).then_some(self.week.serum),
        };
        self.shift = Some(Shift::begin_day(world, &morning, rng.random()));
        self.number = day;
        commands.spawn((
            MatchThing,
            self.day(),
            Replicate::to_clients(NetworkTarget::All),
        ));
        for station in &world.stations {
            if let Some(kind) = seen_as(station.kind) {
                commands.spawn((MatchThing, kind, Position(middle(station))));
            }
        }
    }

    fn day(&self) -> Day {
        let (points, quota) = (self.shift.as_ref()).map_or((0, 0), |s| (s.points(), s.quota()));
        // Whoever leaves the results on the screen changes nothing in them.
        let reached = self.result.map(|result| (result.points, result.quota));
        let (points, quota) = reached.unwrap_or((points, quota));
        let left = u32::from(day::BREAK_SECONDS)
            .saturating_sub(self.rested / doppely::work::TICKS_PER_SECOND);
        Day {
            number: self.number,
            minute: self.clock.minute(),
            points,
            quota,
            fine: self.week.fine,
            repair: self.shift.as_ref().and_then(Shift::darkness),
            result: self.result,
            next: (self.result.is_some() && !self.last).then_some(left as u8),
            truce: self.shift.as_ref().and_then(Shift::truce),
            mistaken: self.result.is_some() && self.shift.as_ref().is_some_and(Shift::mistaken),
            ending: self.outcome.map(|outcome| Ending {
                outcome,
                doppelganger: self.mask,
            }),
        }
    }

    /// How far the doppelganger may go today.
    pub fn power(&self) -> u8 {
        day::power(self.number).unwrap_or_default()
    }

    pub fn dark(&self) -> bool {
        (self.shift.as_ref()).is_some_and(|shift| shift.darkness().is_some())
    }

    /// The results are known and no day follows.
    pub fn last(&self) -> bool {
        self.over() && self.last
    }

    /// Time for the next day.
    pub fn rested(&self) -> bool {
        self.over()
            && !self.last
            && self.rested >= u32::from(day::BREAK_SECONDS) * doppely::work::TICKS_PER_SECOND
    }

    /// Development only: ends the day at once, without any fine.
    pub fn skip_day(&mut self) {
        if let Some(shift) = &mut self.shift
            && self.result.is_none()
        {
            shift.end(&[]);
            self.result = Some(TeamResult::new(0, 0, 0, 0));
            if shift.cured() {
                (self.last, self.outcome) = (true, Some(Outcome::Victory));
            }
        }
    }

    /// The results of the day, kept for the days after it.
    fn evening(&mut self, people: &[Person]) {
        let Some(shift) = &mut self.shift else {
            return;
        };
        self.week.dark = shift.left_off() || shift.darkness().is_some();
        let team = shift.end(people);
        self.week.funds.extend(shift.funds());
        let fine = self.week.fine + team.fine;
        if !self.week.single {
            self.outcome = Outcome::of(Facts {
                day: self.number,
                evening: true,
                cured: shift.cured(),
                employees: !shift.deserted(),
                fine: if self.week.endless { 0 } else { fine },
            });
        }
        self.last = self.week.single || self.outcome.is_some();
        info!(
            "Day {} is over: {} points of {}, {} late, fine {}, {fine} in all",
            self.number, team.points, team.quota, team.late, team.fine
        );
        if let Some(outcome) = self.outcome {
            info!("The match is over: {outcome:?}");
        }
        self.result = Some(team);
    }

    pub fn minute(&self) -> u16 {
        self.clock.minute()
    }

    /// Whether the thing lies where it was to be brought, which everybody can see.
    pub fn finished(&self, id: u16) -> bool {
        self.shift.as_ref().is_some_and(|shift| shift.finished(id))
    }

    /// What the server would tell this player about the thing under their sight.
    pub fn hint(&mut self, id: u32, at: Vec3, intent: &Intent, tick: u32) -> String {
        let Some(shift) = &mut self.shift else {
            return String::new();
        };
        let person = Person {
            id,
            at,
            yaw: intent.yaw,
            pitch: intent.pitch,
            acts: intent.acts,
        };
        if tick.is_multiple_of(LOOK_TICKS) {
            shift.look(&person, tick);
        }
        shift.worklist(id).map(|list| list.hint).unwrap_or_default()
    }

    /// The day is over and its results are known.
    pub fn over(&self) -> bool {
        self.result.is_some()
    }

    /// This player holds fuel into a generator.
    pub fn refuelling(&self, id: u32) -> bool {
        self.shift
            .as_ref()
            .is_some_and(|shift| shift.refuelling(id))
    }

    /// Development only, see [`Clock::skip_to`].
    pub fn skip_to(&mut self, minute: u16) -> bool {
        self.shift.is_some() && self.clock.skip_to(minute)
    }
}

/// What the NPC takes a workplace for.
fn seen_as(kind: StationKind) -> Option<GameObject> {
    use StationKind::*;
    Some(match kind {
        Shelf | FuelShelf | MedicineShelf => GameObject::Shelf,
        SortingTable => GameObject::SortingTable,
        Generator => GameObject::Generator,
        Panel => GameObject::Panel,
        Analyzer => GameObject::LabStation,
        LabTable => GameObject::LabTable,
        DropZone => GameObject::DropZone,
        // The crate on it is what matters. The network was never shown the rest.
        CrateSpot | Capsule | Console | MixTable | SerumRack | Centrifuge | InjectorStand | _ => {
            return None;
        }
    })
}

fn middle(station: &Station) -> Vec3 {
    let [_, depth, height] = station.kind.size().map(|mm| mm as f32 / 1000.0);
    station.point(0.0, depth / 2.0, (height / 2.0).max(0.1))
}

fn object(kind: ItemKind) -> Option<GameObject> {
    Some(match kind {
        ItemKind::Parcel => GameObject::Parcel,
        ItemKind::Crate => GameObject::Crate,
        ItemKind::Canister => GameObject::FuelCan,
        ItemKind::Vial(_) => GameObject::Vial,
        ItemKind::Sample => GameObject::Sample,
        ItemKind::Reagent(_) => GameObject::Reagent,
        // Never shown to the network either.
        ItemKind::Probe | ItemKind::Injector(_) => return None,
    })
}

type Body = (
    &'static Owner,
    &'static Position,
    &'static ActionState<PlayerAction>,
);

fn person((owner, position, input): (&Owner, &Position, &ActionState<PlayerAction>)) -> Person {
    let intent = Intent::read(input);
    Person {
        id: owner.0,
        at: position.0,
        yaw: intent.yaw,
        pitch: intent.pitch,
        acts: intent.acts,
    }
}

/// The keys of this tick, at the places where the bodies stand after it.
fn act(
    timeline: Res<LocalTimeline>,
    mut work: ResMut<Work>,
    mut bodies: Query<(Body, &mut Hands, &mut Stance), With<Character>>,
    suits: Query<(&Owner, &Suit, Has<ControlledBy>), With<Character>>,
    mut freeze_clock: Local<Option<bool>>,
) {
    // A local development session can inspect gestures/tasks without day deadlines.
    // Normal matches retain exactly the same clock, including on a non-local server.
    let frozen = *freeze_clock.get_or_insert_with(|| {
        let args: Vec<_> = std::env::args_os().collect();
        ["--dev", "--loopback", "--freeze-clock"]
            .iter()
            .all(|flag| args.iter().any(|arg| arg == *flag))
    });
    let work = work.bypass_change_detection();
    let Some(shift) = &mut work.shift else {
        return;
    };
    let mut people: Vec<_> = bodies.iter().map(|(body, ..)| person(body)).collect();
    // The order of entities says nothing, but it must not change from run to run either.
    people.sort_by_key(|person| person.id);
    shift.tick(&people, timeline.tick().0);
    // The tick before 21:00 is the last one that counts.
    if !frozen {
        work.clock.advance();
    }
    work.outs.extend(shift.take_out());
    work.downs.extend(shift.take_downs());
    if work.mask.is_none()
        && let Some(id) = shift.doppelganger()
    {
        work.mask = (suits.iter())
            .find(|(owner, ..)| owner.0 == id)
            .map(|(_, suit, played)| Unmasked::new(suit, !played));
    }
    for ((owner, ..), mut hands, mut stance) in &mut bodies {
        hands.set_if_neq(shift.hands(owner.0));
        stance.set_if_neq(shift.stance(owner.0));
    }
    if work.result.is_some() {
        work.rested += 1;
        return;
    }
    // Whoever is struck down leaves in this very tick, the rest of it is seen in the next one.
    let ended = Outcome::of(Facts {
        day: work.number,
        evening: false,
        cured: shift.cured(),
        employees: !shift.deserted(),
        fine: 0,
    });
    let settled = work.outs.is_empty() && work.downs.is_empty();
    if (!work.week.single && settled && ended.is_some()) || work.clock.phase() == Phase::Over {
        work.evening(&people);
        // Nobody moves any more.
        if let Some(shift) = &work.shift {
            for ((owner, ..), _, mut stance) in &mut bodies {
                stance.set_if_neq(shift.stance(owner.0));
            }
        }
    }
}

/// The bodies of those struck down go, of those hit by the serum they stay until the evening;
/// the players of both look on with a free camera. Nothing here may depend on the role.
fn take_out(
    mut work: ResMut<Work>,
    bodies: Query<(Entity, &Owner, Option<&ControlledBy>)>,
    mut links: Query<Leaving, With<ClientOf>>,
    mut commands: Commands,
) {
    if work.outs.is_empty() && work.downs.is_empty() {
        return;
    }
    let work = work.bypass_change_detection();
    let outs = std::mem::take(&mut work.outs);
    let downs = std::mem::take(&mut work.downs);
    let all =
        (outs.into_iter().map(|id| (id, false))).chain(downs.into_iter().map(|id| (id, true)));
    for (id, stays) in all {
        work.week.lost.insert(id);
        let Some((body, _, owner)) = bodies.iter().find(|(_, owner, _)| owner.0 == id) else {
            continue;
        };
        let list = work.shift.as_ref().and_then(|shift| shift.farewell(id));
        if let Some(result) = list.as_ref().and_then(|list| list.result) {
            work.week.funds.insert(id, result.total);
        }
        if let Some((mut roles, mut lists)) =
            owner.and_then(|owner| links.get_mut(owner.owner).ok())
        {
            roles.send::<LobbyChannel>(LobbyReply::Assigned(Role::Observer));
            if let Some(list) = list {
                lists.send::<LobbyChannel>(list);
            }
        }
        if stays {
            // Nobody moves it any more, and the AI takes it for no person.
            commands
                .entity(body)
                .remove::<(npc::brain::Brain, GameObject)>();
        } else {
            commands.entity(body).despawn();
        }
    }
}

/// The clock moves once a second; that is all it costs.
fn show_day(work: Res<Work>, mut days: Query<&mut Day>, report: Local<Report>) {
    for mut shown in &mut days {
        if shown.set_if_neq(work.day()) && report.0 {
            let line = serde_json::json!({
                "day": shown.number,
                "time": day::clock(shown.minute),
                "points": shown.points,
                "quota": shown.quota,
                "fine": shown.fine,
                "repair": shown.repair,
                "result": shown.result,
                "next": shown.next,
                "truce": shown.truce,
                "mistaken": shown.mistaken,
                "ending": shown.ending.map(|ending| serde_json::json!({
                    "outcome": ending.outcome,
                    "serial": ending.doppelganger.map(|mask| mask.serial()),
                    "ai": ending.doppelganger.map(|mask| mask.ai),
                })),
            });
            println!("DAY {line}");
        }
    }
}

/// The entity the NPC sees in place of an [`Item`]. Kept apart: a replicated `Position` would
/// send every coordinate twice.
#[derive(Component)]
struct Seen(Entity);

/// Keeps the entities everybody sees the same as the things in sight.
fn show(
    work: Res<Work>,
    mut items: Query<(Entity, &mut Item, &Seen)>,
    mut seen: Query<&mut Position, With<GameObject>>,
    mut desks: Query<&mut Desk>,
    mut commands: Commands,
) {
    let Some(shift) = &work.shift else {
        return;
    };
    let mut lying: HashMap<u16, Item> = shift.items().map(|item| (item.id, item)).collect();
    for (entity, mut item, twin) in &mut items {
        match lying.remove(&item.id) {
            Some(now) if now.kind == item.kind => {
                if item.set_if_neq(now)
                    && let Ok(mut position) = seen.get_mut(twin.0)
                {
                    position.0 = center(&now);
                }
            }
            other => {
                // The number went to another thing.
                lying.extend(other.map(|item| (item.id, item)));
                commands.entity(entity).despawn();
                commands.entity(twin.0).despawn();
            }
        }
    }
    for item in lying.into_values() {
        let mut twin = commands.spawn((MatchThing, Position(center(&item))));
        if let Some(object) = object(item.kind) {
            twin.insert(object);
        }
        let twin = twin.id();
        commands.spawn((
            MatchThing,
            item,
            Seen(twin),
            Replicate::to_clients(NetworkTarget::All),
        ));
    }
    let mut missing: Vec<Desk> = shift.desks().collect();
    for mut desk in &mut desks {
        if let Some(i) = missing.iter().position(|now| now.station == desk.station) {
            desk.set_if_neq(missing.swap_remove(i));
        }
    }
    for desk in missing {
        commands.spawn((MatchThing, desk, Replicate::to_clients(NetworkTarget::All)));
    }
}

fn center(item: &Item) -> Vec3 {
    item.at + Vec3::Y * item.kind.size().y / 2.0
}

type Employee = (Body, &'static ControlledBy);

/// Sends every employee their own list when it changes: at once after a key, otherwise up to ten
/// times a second. Nobody else gets it, the host and the observer included.
fn tell(
    timeline: Res<LocalTimeline>,
    mut work: ResMut<Work>,
    bodies: Query<Employee, With<Character>>,
    mut links: Query<&mut MessageSender<Worklist>, With<ClientOf>>,
    mut reported: Local<HashMap<u32, (u16, usize)>>,
    mut down: Local<HashMap<u32, Acts>>,
    report: Local<Report>,
) {
    let Work { shift, told, .. } = &mut *work;
    let Some(shift) = shift else {
        // The next match tells everything anew.
        reported.clear();
        down.clear();
        return;
    };
    let tick = timeline.tick().0;
    for (body, owner) in &bodies {
        let person = person(body);
        let before = down.insert(person.id, person.acts).unwrap_or_default();
        let turn = tick.wrapping_add(person.id).is_multiple_of(LOOK_TICKS);
        if !turn && person.acts == before {
            continue;
        }
        shift.look(&person, tick);
        let Some(list) = shift.worklist(person.id) else {
            continue;
        };
        if told.get(&person.id) == Some(&list) {
            continue;
        }
        if report.0 {
            let done = list.points();
            let lying = list.items.len();
            if reported.insert(person.id, (done, lying)) != Some((done, lying)) {
                println!(
                    "WORK {}",
                    serde_json::json!({"tick": tick, "id": person.id, "points": done, "items": list.items})
                );
            }
        }
        if let Ok(mut link) = links.get_mut(owner.owner) {
            link.send::<LobbyChannel>(list.clone());
            told.insert(person.id, list);
        }
    }
}

/// Read-only diagnostic query: never affects the shift, never sends ordinary Worklist messages.
fn spectator_tasks(
    session: Res<super::lobby::Session>,
    console: Res<super::lobby::Console>,
    work: Res<Work>,
    bodies: Query<(&Owner, &Position, Option<&Suit>), With<Character>>,
    mut links: Query<
        (
            Entity,
            &mut MessageReceiver<SpectatorRequest>,
            &mut MessageSender<SpectatorReply>,
        ),
        (With<ClientOf>, With<Connected>),
    >,
) {
    for (entity, mut rx, mut tx) in &mut links {
        let Some(request) = rx.receive().last() else {
            continue;
        };
        let Some(host) = session.spectator_host(console.dev, entity) else {
            continue;
        };
        let eye = Vec3::from_array(request.eye);
        let id = spectator_nearest(
            host,
            eye,
            request.target,
            bodies
                .iter()
                .map(|(owner, position, _)| (owner.0, doppely::character::eye(position.0))),
        );
        let target = id.and_then(|id| {
            let (_, _, suit) = bodies.iter().find(|(owner, _, _)| owner.0 == id)?;
            let shift = work.shift.as_ref()?;
            Some(SpectatorTarget {
                id,
                suit: suit.map_or(String::new(), |s| s.serial.clone()),
                tasks: shift.worklist(id).map_or_else(Vec::new, |list| list.tasks),
            })
        });
        tx.send::<LobbyChannel>(SpectatorReply {
            sequence: request.sequence,
            target,
        });
    }
}

/// A fresh inspection selects the nearest other body within 3 m, not the host.
/// A refresh keeps the same target even if the bot walks away.
fn spectator_nearest(
    host: u32,
    eye: Vec3,
    target: Option<u32>,
    bodies: impl Iterator<Item = (u32, Vec3)>,
) -> Option<u32> {
    if !eye.is_finite() {
        return None;
    }
    bodies
        .filter(|(id, at)| *id != host && at.is_finite())
        .filter_map(|(id, at)| {
            let distance = at.distance_squared(eye);
            if target.map_or(distance <= 9., |wanted| id == wanted) {
                Some((id, distance))
            } else {
                None
            }
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
        .map(|(id, _)| id)
}

#[cfg(test)]
mod spectator_tests {
    use super::*;
    #[test]
    fn nearest_selects_other_and_refreshes_same_target() {
        let bodies = [
            (1, Vec3::ZERO),
            (2, Vec3::X * 2.),
            (3, Vec3::X),
            (4, Vec3::X * 10.),
        ];
        assert_eq!(
            spectator_nearest(1, Vec3::ZERO, None, bodies.into_iter()),
            Some(3)
        );
        assert_eq!(
            spectator_nearest(1, Vec3::ZERO, Some(2), bodies.into_iter()),
            Some(2)
        );
        assert_eq!(
            spectator_nearest(1, Vec3::ZERO, Some(1), bodies.into_iter()),
            None
        );
        assert_eq!(
            spectator_nearest(1, Vec3::Y * 20., None, bodies.into_iter()),
            None
        );
        assert_eq!(
            spectator_nearest(1, Vec3::splat(f32::NAN), None, bodies.into_iter()),
            None
        );
    }
}

/// Whether `--report` is on: these lines name players, the ordinary log never does.
struct Report(bool);

impl Default for Report {
    fn default() -> Self {
        Self(std::env::args_os().any(|arg| arg == "--report"))
    }
}

fn left(trigger: On<Remove<Owner>>, bodies: Query<(&Owner, &Position)>, mut work: ResMut<Work>) {
    let Ok((owner, position)) = bodies.get(trigger.entity) else {
        return;
    };
    if let Some(shift) = &mut work.shift {
        shift.leave(owner.0, position.0);
    }
    work.told.remove(&owner.0);
}
