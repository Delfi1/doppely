//! Stage 5: a scripted employee for the headless client. `work` does all tasks of the own list,
//! `steal` tries to take what belongs to somebody else, `sabotage` is a doppelganger that moves
//! crates and sorted vials about until `stop`. It knows only what a player would: the map, things in sight, the hint
//! and the own [`Worklist`]; keys go the ordinary way.
//!
//! Stage 8: under `natural` it does the same with the movements of a person ([`manner`]), and
//! `wander` walks about without any work. Stage 8A: then it also has a [`Nature`], the same rules
//! as the doppelganger nobody plays.

use avian3d::prelude::{Position, Rotation};
use doppely::character::{self, Intent, Place};
use doppely::day::{Day, Phase as DayPhase, Stance};
use doppely::gesture::{Gesture, GestureRequest, may_gesture};
use doppely::manner::{self, Chance, Habits, Manner, Steer, moving, wrap};
use doppely::map::stations::{Grid, Station, StationKind, reaches, room};
use doppely::map::{Cell, MapDescription, world::WorldDescription};
use doppely::nature::{Nature, Now, Person, Skill, Temper};
use doppely::serum::{ChainStep, LOAD_TICKS, STEPS};
use doppely::suit::Suit;
use doppely::work::*;

use super::characters::{Others, Own, Wish};
use super::work::Tasks;
use super::*;

/// Waiting for an answer to a key, ticks. Longer than a round trip on the bad test link.
const ANSWER: u32 = 45;
/// Turning before a key: the hint has to come back for the new look.
const HINT: u32 = 60;
/// Refusals in a row after which another place to stand is tried.
const STUBBORN: u32 = 2;
/// Natural movement: the look has arrived when it misses by no more than this, radians.
const SETTLED: f32 = 0.002;
/// Others are seen within this many metres and this far aside of the look.
const SEEN: f32 = 14.0;
const ASIDE: f32 = 1.4;
/// Walking this many seconds without getting [`BUDGE`] metres away means being stuck.
const STUCK: f32 = 4.5;
const BUDGE: f32 = 0.4;
/// A living bot: standing this long for no good reason, it leaves what it is at for a walk.
const RESTLESS: f32 = 20.0;
/// And standing this long is written to the log as `Idle:`.
const IDLE: f32 = 30.0;
/// This far from where it stood is no longer standing.
const MOVED_ON: f32 = 0.5;
/// Seconds with nothing to do before a walk.
const BORED: f32 = 3.0;
/// A walk away from something that does not work out lasts this long at most, seconds.
const AWAY: f32 = 25.0;
/// Stuck this many times at one place: something else is chosen.
const SNAGS: u32 = 2;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Order {
    Work,
    Steal,
    Sabotage,
    Wander,
    /// Stage 9: strikes whoever is near.
    Hunt,
    /// Holds E at a generator until it is dark.
    Break,
    /// Stage 10: fetches the injector and fills it, goes after somebody with it, empties a flask.
    Arm,
    Inject,
    Spill,
    /// Only the common work, until the dose is ready.
    Serum,
}

#[derive(Resource, Default)]
pub struct Autopilot {
    order: Option<Order>,
    job: Option<WorkKind>,
    /// Machine in use.
    machine: Option<usize>,
    /// Where the own sample is: several may ask for the same reagent.
    analyzer: Option<usize>,
    goal: Option<Goal>,
    /// Cells still to walk through, the next one last.
    route: Option<Vec<Cell>>,
    tried: Vec<Cell>,
    failures: u32,
    phase: Phase,
    stolen: u32,
    /// Key of the device being pressed, see [`device`].
    key: Acts,
    /// Saboteur: what is in its hands, and how many things it has moved.
    carrying: Option<ItemKind>,
    moved: u32,
    /// Moves like a person; `None` — like a script.
    natural: Option<Natural>,
    /// The goal is a new one: its nature has not thought of the way yet.
    fresh: bool,
    /// Metres walked for the own work, and what they would be without a detour.
    walked: f32,
    direct: f32,
    last: Option<Vec3>,
    /// Every day it finds itself what to do, see [`Autopilot::live_daily`].
    daily: bool,
    /// Ticks since the way after somebody was made.
    chased: u32,
    /// Whom to inject: the number on the back.
    patient: String,
    /// The own tasks of today are done and it has been said.
    done: bool,
    /// How long it has been standing.
    rest: Rest,
    /// Seconds left of a walk away from what did not work out.
    away: f32,
    /// Seconds with nothing to do.
    bored: f32,
    /// Where it got stuck last and how often in a row.
    snags: (Vec3, u32),
    /// What it was last busy with, for the log. Says nothing about the role.
    why: &'static str,
    /// The own list as far as it shows progress.
    seen: Option<Seen>,
}

type Seen = (Vec<Step>, [Option<ItemKind>; SLOTS], u8, Option<ChainStep>);

/// Watches for somebody who stands about.
#[derive(Clone, Copy, Default)]
struct Rest {
    anchor: Vec3,
    /// Seconds at the anchor.
    still: f32,
    /// The same, begun anew by every walk away and by every step of the work.
    patience: f32,
    told: bool,
}

impl Rest {
    /// Whether it is time to move, and the seconds to report, once per pause. `excused`: it has
    /// a reason to stay.
    fn tick(&mut self, at: Vec3, dt: f32, excused: bool) -> (bool, Option<f32>) {
        if excused || at.distance(self.anchor) > MOVED_ON {
            *self = Self {
                anchor: at,
                ..default()
            };
            return (false, None);
        }
        self.still += dt;
        self.patience += dt;
        let restless = self.patience > RESTLESS;
        if restless {
            self.patience = 0.0;
        }
        let report = (self.still > IDLE && !self.told).then_some(self.still);
        self.told |= report.is_some();
        (restless, report)
    }
}

/// Good reasons to stand: the day is over, it lies there, it is at home in the evening or its
/// hands are busy at a workplace.
fn excused(stance: Stance, late: bool, home: bool, working: bool) -> bool {
    stance.still || stance.down || (late && home) || working
}

/// Whether the evening sends it home from this order. A script goes on with what it was told.
fn goes_home(order: Order, natural: bool, daily: bool) -> bool {
    natural && (order == Order::Work || (order == Order::Sabotage && daily))
}

/// The movements of a person, see [`manner`].
struct Natural {
    nature: Nature,
    chance: Chance,
    habits: Habits,
    manner: Manner,
    /// `manner` moves the body now. Otherwise it first has to take over the look of the body.
    adopted: bool,
    walking: bool,
    /// The look has settled on the goal: keys may be pressed.
    aimed: bool,
    /// Where it was and for how many seconds, for [`STUCK`].
    anchor: (Vec3, f32),
    /// Wandering: what to do at the end of the way, and whether it is time to go home.
    stay: Option<Stay>,
    late: bool,
}

/// A stop of somebody who wanders.
#[derive(Clone, Copy)]
struct Stay {
    /// The place to look at; without one it looks around.
    aim: Option<Vec3>,
    /// Seconds left.
    left: f32,
}

impl Stay {
    fn around(left: f32) -> Self {
        Self { aim: None, left }
    }
}

/// What natural movement has to know of this tick.
struct Moment {
    at: Vec3,
    run: bool,
    /// Eyes of the others in sight.
    others: Vec<Vec3>,
    people: Vec<Person>,
    free: bool,
    busy: bool,
    late: bool,
    dt: f32,
}

impl Moment {
    fn of<'a>(&'a self, scene: &Scene<'a>, look: Vec2, steer: Option<Steer>) -> Now<'a> {
        Now {
            map: scene.map,
            world: scene.world,
            at: self.at,
            look,
            people: &self.people,
            steer,
            may_run: self.run,
            free: self.free,
            busy: self.busy,
            late: self.late,
            dt: self.dt,
        }
    }
}

impl Natural {
    fn new(nature: Nature, seed: u64) -> Self {
        let mut chance = Chance::new(seed);
        Self {
            habits: Habits::of(&nature.temper, chance.draw()),
            nature,
            chance,
            manner: Manner::default(),
            adopted: false,
            walking: false,
            aimed: false,
            anchor: (Vec3::ZERO, 0.0),
            stay: None,
            late: false,
        }
    }

    /// The same movement goes on with new plans.
    fn anew(self, nature: Option<Nature>, seed: u64) -> Self {
        Self {
            manner: self.manner,
            adopted: self.adopted,
            ..Self::new(nature.unwrap_or(self.nature), seed)
        }
    }

    /// Habits of the way and of standing do not mix: a look around the room is no look ahead.
    fn pace(&mut self, walking: bool, at: Vec3) {
        if self.walking != walking {
            self.walking = walking;
            self.habits = Habits::of(&self.nature.temper, self.chance.draw());
            self.anchor = (at, 0.0);
        }
    }

    /// True once after walking for too long without getting anywhere.
    fn stuck(&mut self, at: Vec3, dt: f32) -> bool {
        if at.distance(self.anchor.0) > BUDGE {
            self.anchor = (at, 0.0);
        }
        self.anchor.1 += dt;
        let stuck = self.anchor.1 > STUCK;
        if stuck {
            self.anchor.1 = 0.0;
        }
        stuck
    }
}

/// What to point at and which key to use there.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Goal {
    aim: Vec3,
    /// Ticks E is held at most; 0 is a press.
    hold: u32,
    /// Another step at the same place is another goal.
    step: u8,
    /// Press G there instead of E.
    drop: bool,
}

impl Goal {
    fn at(aim: Vec3) -> Self {
        Self {
            aim,
            hold: 0,
            step: 0,
            drop: false,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Phase {
    #[default]
    Look,
    /// Ticks since the look reached the point.
    Hint(u32),
    Press(u32),
    Wait(u32),
}

impl Autopilot {
    pub fn begin(&mut self, words: &str) -> bool {
        let order = match words {
            "work" => Some(Order::Work),
            "steal" => Some(Order::Steal),
            "sabotage" => Some(Order::Sabotage),
            "wander" => Some(Order::Wander),
            "hunt" => Some(Order::Hunt),
            "break-power" => Some(Order::Break),
            "arm" => Some(Order::Arm),
            "serum" => Some(Order::Serum),
            "spill" => Some(Order::Spill),
            _ => return false,
        };
        self.start(order);
        if order == Some(Order::Wander) && self.natural.is_none() {
            self.behave(rand::random());
        }
        true
    }

    /// Goes after the one with this number and injects the serum.
    pub fn inject(&mut self, serial: &str) {
        self.start(Some(Order::Inject));
        self.patient = serial.into();
    }

    /// From now on it moves like a person, each seed in its own way.
    pub fn behave(&mut self, seed: u64) {
        self.live(Nature::new(seed), seed);
    }

    /// The same for somebody who knows so much of the base.
    pub fn behave_as(&mut self, skill: Skill, seed: u64) {
        self.live(Nature::of(Temper::of(skill, seed), seed), seed);
    }

    fn live(&mut self, nature: Nature, seed: u64) {
        self.natural = Some(match self.natural.take() {
            Some(natural) => natural.anew(Some(nature), seed),
            None => Natural::new(nature, seed),
        });
    }

    /// Another match: another person in another base.
    pub fn forget(&mut self) {
        self.daily = false;
        self.stop();
        self.done = false;
        if self.natural.is_some() {
            self.behave(rand::random());
        }
    }

    /// The same person, with nothing left of yesterday.
    pub fn next_day(&mut self) {
        self.stop();
        self.done = false;
        if let Some(natural) = &mut self.natural {
            natural.adopted = false;
        }
    }

    /// From now on it works on every day of the week, or does what the doppelganger may.
    pub fn live_daily(&mut self) {
        self.daily = true;
    }

    fn todays(&self, role: Option<Role>, day: u8) -> Option<Order> {
        let power = doppely::day::power(day);
        match role? {
            Role::Employee if day == doppely::day::DAYS => Some(Order::Wander),
            Role::Employee => Some(Order::Work),
            Role::Doppelganger if power >= Some(4) => Some(Order::Hunt),
            Role::Doppelganger if power >= Some(1) => Some(Order::Sabotage),
            Role::Doppelganger => Some(Order::Wander),
            Role::Observer => None,
        }
    }

    /// Forgets the order, but not how to move.
    pub fn stop(&mut self) {
        self.start(None);
    }

    /// Something else moves the body now: wandering ends, work does not.
    pub fn interrupt(&mut self) {
        if self.order == Some(Order::Wander) {
            self.stop();
        }
        if self.order.is_none()
            && let Some(natural) = &mut self.natural
        {
            natural.adopted = false;
        }
    }

    fn start(&mut self, order: Option<Order>) {
        let natural = self.natural.take().map(|mut natural| {
            let seed = natural.chance.draw();
            natural.nature.calm();
            natural.anew(None, seed)
        });
        *self = Self {
            order,
            natural,
            daily: self.daily,
            done: self.done,
            rest: self.rest,
            snags: self.snags,
            ..default()
        };
    }

    /// Starts over with the same goal from another cell.
    fn elsewhere(&mut self) {
        self.route = None;
        self.failures = 0;
        self.phase = Phase::Look;
    }

    /// Natural movement begins with the look the body has.
    fn take_over(&mut self, yaw: f32, pitch: f32) {
        if let Some(natural) = &mut self.natural
            && !natural.adopted
        {
            natural.manner = Manner::new(yaw, pitch);
            natural.adopted = true;
        }
    }

    /// Next step along the route, `None` at its end.
    fn go(&mut self, scene: &Scene, now: &Moment) -> Option<Intent> {
        if self.natural.is_none() {
            return walk(self, now.at, now.run, now.dt);
        }
        let natural = self.natural.as_mut()?;
        let steer = Steer::along(self.route.as_mut()?, now.at);
        natural.pace(steer.is_some(), now.at);
        let steer = steer?;
        natural.aimed = false;
        if natural.stuck(now.at, now.dt) {
            // A new way from here, to the same cell if there is a goal.
            self.route = None;
            self.tried.pop();
            self.why = "stuck";
            if snag(&mut self.snags, now.at) {
                self.away = AWAY;
                natural.stay = None;
            }
        }
        let look = natural.manner.look();
        let habits = &mut natural.habits;
        let wish = habits.wish(now.at, look, Some(steer), &now.others, now.run, now.dt);
        Some(
            natural
                .nature
                .give_way(&now.of(scene, look, Some(steer)), wish),
        )
    }

    /// Its nature first. A wish means that the errand has to wait.
    fn whim(&mut self, scene: &Scene, now: &Moment) -> Option<Intent> {
        let natural = self.natural.as_mut()?;
        let look = natural.manner.look();
        // A copy: the way itself is walked in `go`.
        let steer = (self.route.clone()).and_then(|mut route| Steer::along(&mut route, now.at));
        let here = now.of(scene, look, steer);
        if self.route.is_some() && steer.is_none() && !now.busy {
            let spot = match (&self.goal, &natural.stay) {
                (Some(goal), _) => Some(goal.aim),
                (None, stay) => stay.and_then(|stay| stay.aim),
            };
            if let Some(spot) = spot {
                natural.nature.arrive(&here, spot);
            }
        }
        let wish = natural.nature.tick(&here);
        if wish.is_some() {
            natural.anchor = (now.at, 0.0);
            natural.aimed = false;
        } else if natural.nature.is_back() {
            // From here to the same place.
            self.route = None;
            self.tried.pop();
            self.phase = Phase::Look;
        }
        wish
    }

    /// Lets its nature think of the new way.
    fn set_out(&mut self, scene: &Scene, now: &Moment) {
        if let (Some(natural), Some(route)) = (&mut self.natural, &self.route) {
            let look = natural.manner.look();
            natural
                .nature
                .set_out(&now.of(scene, look, None), route, false);
        }
    }

    /// Somebody with nothing to do looks around; a script does not.
    fn idle(&mut self, now: &Moment) -> Option<Intent> {
        let natural = self.natural.as_mut()?;
        natural.pace(false, now.at);
        natural.aimed = false;
        let look = natural.manner.look();
        let habits = &mut natural.habits;
        Some(habits.wish(now.at, look, None, &now.others, false, now.dt))
    }

    /// True once there has been nothing to do for [`BORED`] seconds.
    fn unoccupied(&mut self, dt: f32) -> bool {
        self.bored += dt;
        self.bored > BORED
    }

    /// Leaves what it is at for a walk.
    fn walk_away(&mut self) {
        self.away = AWAY;
        self.route = None;
        self.goal = None;
        self.tried.clear();
        self.phase = Phase::Look;
        if let Some(natural) = &mut self.natural {
            natural.nature.calm();
            natural.stay = None;
        }
    }

    /// The look has to settle on every goal anew.
    fn look_away(&mut self) {
        if let Some(natural) = &mut self.natural {
            natural.aimed = false;
        }
    }

    /// Whether keys may be pressed by somebody who wants to look there. A script does at once.
    fn settled(&mut self, to: Vec2) -> bool {
        let Some(natural) = &mut self.natural else {
            return true;
        };
        let look = natural.manner.look();
        let miss = Vec2::new(wrap(to.x - look.x), to.y - look.y);
        if !natural.aimed && miss.abs().max_element() < SETTLED {
            natural.aimed = true;
            self.phase = Phase::Look;
        }
        natural.aimed
    }

    /// What is really sent of a wish.
    fn send(&mut self, wish: Intent, dt: f32) -> Intent {
        match &mut self.natural {
            Some(natural) => natural.manner.ease(&wish, dt),
            None => wish,
        }
    }

    /// Without an order: comes to a stand as a person does and leaves the body alone then.
    fn halt(&mut self, dt: f32) -> Option<Intent> {
        let natural = self.natural.as_mut().filter(|natural| natural.adopted)?;
        let look = natural.manner.look();
        let next = natural.manner.ease(&moving(Vec3::ZERO, look), dt);
        let turned = natural.manner.look() - look;
        natural.adopted = next.walk.length() > 1e-3 || turned.abs().max_element() > 1e-4;
        Some(next)
    }
}

/// Counts getting stuck at one place; true when it is time to give the goal up.
fn snag(snags: &mut (Vec3, u32), at: Vec3) -> bool {
    let again = snags.1 > 0 && at.distance(snags.0) < 1.0;
    *snags = (at, if again { snags.1 + 1 } else { 1 });
    let enough = snags.1 >= SNAGS;
    if enough {
        snags.1 = 0;
    }
    enough
}

pub struct AutopilotPlugin;

impl Plugin for AutopilotPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Autopilot>()
            .add_systems(
                FixedPreUpdate,
                drive
                    .in_set(characters::WishSystems)
                    .before(characters::write),
            )
            .add_systems(Update, (report, report_day));
    }
}

/// `WORK {points, items, tasks, notice, result}` whenever the own list changes, without the hint.
fn report(
    tasks: Res<Tasks>,
    member: Res<Membership>,
    days: Query<Ref<Day>>,
    mut last: Local<String>,
) {
    // On the last day nobody has any.
    let none = (days.iter()).any(|day| day.number == doppely::day::DAYS);
    let empty = tasks.tasks.is_empty() && !none && member.role != Some(Role::Doppelganger);
    let changed = tasks.is_changed() || days.iter().any(|day| day.is_added());
    if !changed || empty {
        return;
    }
    let line = serde_json::json!({
        "points": tasks.points(),
        "items": tasks.items,
        "tasks": tasks.tasks,
        "slots": tasks.slots,
        "notice": tasks.notice,
        "chain": tasks.chain,
        "result": tasks.result,
    })
    .to_string();
    if *last != line {
        println!("WORK {line}");
        *last = line;
    }
}

/// `DAY {minute, points, quota, result}` whenever anything but the time changes.
fn report_day(days: Query<&Day, Changed<Day>>, mut last: Local<Option<(DayPhase, Day)>>) {
    for day in &days {
        let now = (DayPhase::of(day.minute), Day { minute: 0, ..*day });
        if last.replace(now) != Some(now) {
            println!("DAY {}", serde_json::json!(day));
        }
    }
}

/// Keys of the device: up, a press for every finished task, down again. `None` when there is
/// nothing to do with it.
fn device(pilot: &mut Autopilot, tasks: &Tasks, up: bool) -> Option<Acts> {
    let busy = pilot.key != Acts::default();
    let waiting = tasks.tasks.iter().any(|t| t.state == WorkState::Done);
    if !busy && !waiting && !up {
        return None;
    }
    pilot.phase = match pilot.phase {
        Phase::Press(n) if busy && n < 3 => Phase::Press(n + 1),
        Phase::Press(_) if busy => Phase::Wait(0),
        Phase::Wait(n) if busy && n < ANSWER => Phase::Wait(n + 1),
        _ if busy => {
            // Answered: the next look at the list decides what is next.
            pilot.key = Acts::default();
            pilot.goal = None;
            return Some(Acts::default());
        }
        _ => {
            let confirms = up && waiting;
            pilot.key = if confirms {
                Acts::INTERACT
            } else {
                Acts::SCREEN
            };
            Phase::Press(0)
        }
    };
    let down = matches!(pilot.phase, Phase::Press(_));
    Some(if down { pilot.key } else { Acts::default() })
}

type Other = (
    Entity,
    &'static Position,
    &'static Rotation,
    Option<&'static Gesture>,
    &'static Suit,
    &'static Stance,
);

#[allow(clippy::too_many_arguments, reason = "everything a player can see")]
fn drive(
    mut pilot: ResMut<Autopilot>,
    mut wish: ResMut<Wish>,
    tasks: Res<Tasks>,
    assembly: Res<Assembly>,
    body: Query<(&Position, &Rotation, &Hands, &Stance), Own>,
    others: Query<Other, Others>,
    items: Query<&Item>,
    desks: Query<&Desk>,
    days: Query<&Day>,
    member: Res<Membership>,
    time: Res<Time>,
    mut gestures: Query<&mut MessageSender<GestureRequest>, With<Client>>,
) {
    let pilot = &mut *pilot;
    let dt = time.delta_secs();
    let (Ok((at, rotation, hands, stance)), Some(map)) = (body.single(), assembly.ready()) else {
        if let Some(natural) = &mut pilot.natural {
            natural.adopted = false;
        }
        return;
    };
    if pilot.daily
        && pilot.order.is_none()
        && !stance.still
        && let Some(day) = days.iter().next()
    {
        let order = pilot.todays(member.role, day.number);
        if order == Some(Order::Wander) && pilot.natural.is_none() {
            pilot.behave(rand::random());
        }
        pilot.start(order);
    }
    let Some(order) = pilot.order else {
        if let Some(next) = pilot.halt(dt) {
            wish.0 = next;
        }
        return;
    };
    if order == Order::Inject && tasks.notice.1.starts_with("It is done") {
        println!("INJECTED");
        pilot.stop();
        return;
    }
    let (yaw, pitch) = character::look_angles(rotation.0);
    pilot.take_over(yaw, pitch);
    let mut now = Moment {
        at: at.0,
        run: hands.may_run(),
        others: Vec::new(),
        people: Vec::new(),
        free: may_gesture(*hands, *stance),
        busy: stance.screen || pilot.key != Acts::default() || pilot.phase != Phase::Look,
        late: (days.iter()).any(|day| DayPhase::of(day.minute) != DayPhase::Work),
        dt,
    };
    if let Some(last) = pilot.last.replace(at.0)
        && pilot.away <= 0.0
        && pilot.bored <= BORED
    {
        pilot.walked += last.distance(at.0);
    }
    let mut next = Intent::new(Vec2::ZERO, wish.0.yaw, wish.0.pitch, false);
    if let Some(natural) = &pilot.natural {
        let look = natural.manner.look();
        next = moving(Vec3::ZERO, look);
        now.run &= !stance.screen;
        let eye = character::eye(at.0);
        now.people = (others.iter())
            .filter(|(.., stance)| !stance.down)
            .map(|(entity, at, rotation, gesture, ..)| Person {
                key: entity.to_bits(),
                eyes: character::eye(at.0),
                look: character::look_angles(rotation.0).into(),
                gesture: gesture.map(|gesture| (gesture.kind, gesture.begun)),
            })
            .filter(|person| {
                person.eyes.distance(eye) < SEEN
                    && wrap(manner::aim(at.0, person.eyes).x - look.x).abs() < ASIDE
                    && map.world.clear(eye, person.eyes)
            })
            .collect();
        now.others = now.people.iter().map(|person| person.eyes).collect();
    }
    // Somebody who lives like a person never just stands about, whatever the role.
    // An order of a test (`serum`, `arm`, `inject` and the like) is left alone.
    let live = pilot.natural.is_some()
        && (matches!(order, Order::Work | Order::Wander)
            || (pilot.daily && matches!(order, Order::Sabotage | Order::Hunt)));
    if live {
        let seen: Seen = (
            tasks.tasks.iter().map(|task| task.step).collect(),
            tasks.slots,
            tasks.selected,
            tasks.chain.map(|chain| chain.step),
        );
        if pilot.seen.as_ref() != Some(&seen) {
            // Something got done, or there is something new: back to it.
            pilot.seen = Some(seen);
            pilot.rest.patience = 0.0;
            pilot.away = 0.0;
        }
        let place = Place::of(&map.description, at.0);
        let home = place == Place::Room(room::BARRACKS);
        let excused = excused(*stance, now.late, home, tasks.progress.is_some());
        let (restless, report) = pilot.rest.tick(at.0, dt, excused);
        if let Some(seconds) = report {
            let room = match place {
                Place::Room(id) | Place::Door(id) => id.to_string(),
                Place::Corridor => "corridor".into(),
                _ => "outside".into(),
            };
            println!("Idle: {seconds:.0} s room={room} reason={}", pilot.why);
        }
        if restless {
            pilot.walk_away();
        }
    }
    // The day is over: only the head still moves.
    if stance.still
        && let Some(idle) = pilot.idle(&now)
    {
        wish.0 = pilot.send(idle, dt);
        return;
    }
    let scene = Scene {
        map: &map.description,
        world: &map.world,
        tasks: &tasks,
        items: items.iter().copied().collect(),
        desks: desks.iter().copied().collect(),
        dark: days.iter().any(|day| day.repair.is_some()),
    };
    if live && pilot.away > 0.0 && !matches!(pilot.phase, Phase::Press(_)) {
        pilot.away -= dt;
        next = scene.stroll(pilot, &now).unwrap_or(next);
        if (pilot.natural.as_ref()).is_some_and(|natural| natural.stay.is_none()) {
            pilot.away = 0.0;
        }
        if pilot.away <= 0.0 {
            pilot.route = None;
        }
        wish.0 = pilot.send(next, dt);
        return;
    }
    if matches!(order, Order::Hunt | Order::Inject) {
        let prey: Vec<Vec3> = (others.iter())
            .filter(|(.., suit, stance)| {
                !stance.down && (order == Order::Hunt || suit.serial == pilot.patient)
            })
            .map(|(_, at, ..)| at.0)
            .collect();
        if !prey.is_empty() {
            if std::mem::take(&mut pilot.bored) > BORED {
                pilot.route = None;
            }
            pilot.why = "at a goal";
        } else {
            pilot.why = "nothing to do";
            if live && pilot.unoccupied(dt) {
                next = scene.stroll(pilot, &now).unwrap_or(next);
                wish.0 = pilot.send(next, dt);
                return;
            }
        }
        let next = scene.hunt(pilot, &prey, &now, next);
        wish.0 = pilot.send(next, dt);
        return;
    }
    if matches!(order, Order::Work | Order::Wander) {
        let whim = pilot.whim(&scene, &now);
        let natural = pilot.natural.as_mut();
        if let Some(kind) = natural.and_then(|natural| natural.nature.take_gesture())
            && let Ok(mut sender) = gestures.single_mut()
        {
            sender.send::<LobbyChannel>(GestureRequest(kind));
        }
        if let Some(whim) = whim {
            pilot.why = "whim";
            wish.0 = pilot.send(whim, dt);
            return;
        }
    }
    // Waiting for an answer or for a machine somebody else has is no reason to stay.
    let pressing = stance.screen || matches!(pilot.phase, Phase::Press(_));
    if now.late && !pressing && goes_home(order, pilot.natural.is_some(), pilot.daily) {
        // Half past eight: whoever minds the fine leaves the rest of the work and goes home.
        pilot.start(Some(Order::Wander));
        wish.0 = pilot.send(next, dt);
        return;
    }
    if order == Order::Work
        && let Some(keys) = device(pilot, &tasks, stance.screen)
    {
        if pilot.natural.is_some() {
            // Down at the arm with the device.
            next.pitch = -0.35;
        }
        wish.0 = pilot.send(next.with_acts(keys), dt);
        return;
    }
    let finished = tasks.tasks.iter().all(|t| t.state == WorkState::Confirmed);
    // Whoever has done the own work helps with the serum.
    let common = (finished || order == Order::Serum) && scene.common().is_some();
    if order == Order::Wander && common && pilot.daily && !now.late {
        pilot.start(Some(Order::Work));
        wish.0 = pilot.send(next, dt);
        return;
    }
    if order == Order::Work && finished && !common {
        if !tasks.tasks.is_empty() && !pilot.done {
            pilot.done = true;
            println!("WAY {:.0} {:.0}", pilot.walked, pilot.direct);
            println!("WORK DONE");
            let then = pilot.natural.is_some().then_some(Order::Wander);
            pilot.start(then);
        } else if pilot.done && pilot.natural.is_some() {
            pilot.start(Some(Order::Wander));
        } else {
            pilot.why = "nothing to do";
            if live && pilot.unoccupied(dt) {
                next = scene.stroll(pilot, &now).unwrap_or(next);
            } else if let Some(idle) = pilot.idle(&now) {
                next = idle;
            }
        }
        wish.0 = pilot.send(next, dt);
        return;
    }
    let goal = match order {
        Order::Wander => {
            pilot.why = "a stop of a walk";
            next = scene.wander(pilot, &now, now.late).unwrap_or(next);
            wish.0 = pilot.send(next, dt);
            return;
        }
        Order::Work | Order::Serum if common => scene.together(pilot),
        Order::Serum => {
            let step = tasks.chain.map(|chain| chain.step);
            if matches!(step, Some(ChainStep::Injector { .. } | ChainStep::Draw)) {
                println!("DOSE");
                pilot.stop();
            }
            Ok(None)
        }
        Order::Work => scene.goal(pilot),
        Order::Hunt | Order::Inject => Ok(None),
        Order::Arm
            if tasks.slots.get(tasks.selected as usize).copied().flatten()
                == Some(ItemKind::Injector(true)) =>
        {
            println!("ARMED");
            pilot.stop();
            Ok(None)
        }
        Order::Arm => scene.arm(),
        Order::Spill if tasks.notice.1.starts_with("Spoiled") => {
            println!("SPILLED");
            pilot.stop();
            Ok(None)
        }
        Order::Spill => Ok(Some(Goal::at(
            scene.first(StationKind::SerumRack).spots()[0],
        ))),
        Order::Break if scene.dark => {
            println!("BROKEN");
            pilot.stop();
            Ok(None)
        }
        Order::Break => Ok(Some(scene.generator(BREAK_TICKS))),
        Order::Steal => scene.foreign(pilot),
        Order::Sabotage => {
            if let (Some(kind), None) = (pilot.carrying, hands.0) {
                println!("MOVED {kind:?}");
                pilot.moved += 1;
            }
            pilot.carrying = hands.0;
            Ok(scene.mischief(pilot, hands.0))
        }
    };
    match goal {
        Err(slot) => {
            // Another thing has to be in the hands: a short press, then a pause.
            pilot.look_away();
            pilot.phase = match pilot.phase {
                Phase::Press(n) if n < 3 => Phase::Press(n + 1),
                Phase::Press(_) => Phase::Wait(0),
                Phase::Wait(n) if n < ANSWER => Phase::Wait(n + 1),
                _ => Phase::Press(0),
            };
            if matches!(pilot.phase, Phase::Press(_)) {
                next.acts = Acts::SLOT[slot];
            }
        }
        Ok(None) => {
            pilot.why = "nothing to do";
            next = if live && pilot.unoccupied(dt) {
                scene.stroll(pilot, &now).unwrap_or(next)
            } else {
                pilot.idle(&now).unwrap_or(next)
            };
        }
        Ok(Some(goal)) => {
            pilot.bored = 0.0;
            pilot.why = "at a goal";
            if let Some(natural) = &mut pilot.natural {
                natural.stay = None;
            }
            if pilot.goal != Some(goal) {
                pilot.look_away();
                pilot.goal = Some(goal);
                pilot.fresh = true;
                pilot.route = None;
                pilot.tried.clear();
                pilot.failures = 0;
                pilot.phase = Phase::Look;
            }
            if pilot.route.is_none() {
                pilot.route = scene.route(at.0, goal.aim, &pilot.tried);
                match &pilot.route {
                    Some(route) => {
                        let (end, steps) = (route[0], route.len() - 1);
                        pilot.tried.push(end);
                        if std::mem::take(&mut pilot.fresh) {
                            pilot.direct += steps as f32;
                            pilot.set_out(&scene, &now);
                        }
                    }
                    None => {
                        println!("WORK STUCK at {} for {goal:?}", at.0);
                        pilot.tried.clear();
                        pilot.why = "no route";
                        if live {
                            // Another try after a walk.
                            pilot.walk_away();
                        }
                    }
                }
                pilot.phase = Phase::Look;
            }
            if let Some(intent) = pilot.go(&scene, &now) {
                next = intent;
            } else if pilot.route.is_some() {
                let look = manner::aim(at.0, goal.aim);
                next = Intent::new(Vec2::ZERO, look.x, look.y, false);
                if pilot.settled(look) {
                    next.acts = match steadied(&tasks) {
                        Some(keys) if common => keys,
                        _ => press(pilot, &tasks, goal, order),
                    };
                }
                let inserts = |t: &TaskLine| matches!(t.step, Step::InsertSample { .. });
                if next.acts.has(Acts::INTERACT)
                    && pilot.job == Some(WorkKind::Research)
                    && tasks.tasks.iter().any(inserts)
                {
                    pilot.analyzer = pilot.machine;
                }
            }
        }
    }
    wish.0 = pilot.send(next, dt);
}

/// Keys that keep the needle of the serum rack on its mark, once it moves.
fn steadied(tasks: &Tasks) -> Option<Acts> {
    let steady = tasks.chain?.step == ChainStep::Steady;
    let (needle, mark) = tasks.progress.zip(tasks.mark).filter(|_| steady)?;
    Some(Acts::default().with(Acts::INTERACT, needle < mark))
}

/// Cells of a route are a metre apart; nobody on it is further from the next one.
const ASTRAY: f32 = 1.7;

/// Next step of a script along the route, `None` at its end.
fn walk(pilot: &mut Autopilot, at: Vec3, run: bool, dt: f32) -> Option<Intent> {
    let route = pilot.route.as_mut()?;
    while let Some(goal) = route.last().map(|cell| cell.world_center()) {
        let far = (goal - at).with_y(0.0).length();
        if far > ASTRAY {
            // The server has put the body back: a wall may be in between now. A new way from here.
            pilot.route = None;
            pilot.tried.pop();
            return None;
        }
        if far > 0.05 {
            return Some(character::walk_to(at, goal, run, dt));
        }
        route.pop();
    }
    None
}

/// Keys at the goal: waits for the hint, presses, waits for the outcome. A changed goal starts
/// this anew, so getting to the end of a wait means nothing happened.
fn press(pilot: &mut Autopilot, tasks: &Tasks, goal: Goal, order: Order) -> Acts {
    let ready = tasks.hint.starts_with("E:") || tasks.hint.starts_with("Hold E") || goal.drop;
    // A doppelganger waits out the pause between two things.
    let waiting = tasks.hint.starts_with("Wait ");
    let limit = if goal.hold > 0 { goal.hold + ANSWER } else { 3 };
    // The flask is full enough.
    let full = tasks.mark.is_some_and(|mark| tasks.progress >= Some(mark));
    pilot.phase = match pilot.phase {
        Phase::Look => Phase::Hint(0),
        Phase::Hint(n) if waiting && n >= HINT => Phase::Look,
        // Something of the thief's own is in line with it.
        Phase::Hint(n) if ready && n > ANSWER / 2 && order == Order::Steal => {
            pilot.stolen += 1;
            pilot.goal = None;
            return Acts::default();
        }
        // The hint may still be about the last look for a moment.
        Phase::Hint(n) if ready && n > ANSWER / 2 => Phase::Press(0),
        Phase::Hint(n) if n < HINT => Phase::Hint(n + 1),
        Phase::Hint(_) if order == Order::Steal => Phase::Press(0),
        Phase::Hint(_) if order == Order::Sabotage => {
            // Finished work, moved too often: the next one.
            pilot.stolen += 1;
            pilot.goal = None;
            return Acts::default();
        }
        Phase::Hint(_) => {
            println!("WORK REFUSED {:?} at {}", tasks.hint, goal.aim);
            pilot.elsewhere();
            return Acts::default();
        }
        Phase::Press(n) if n < limit && !full => Phase::Press(n + 1),
        Phase::Press(_) => Phase::Wait(0),
        Phase::Wait(n) if n < ANSWER => Phase::Wait(n + 1),
        Phase::Wait(_) if order == Order::Steal => {
            println!("STOLEN {:?} {:?}", tasks.hint, tasks.notice.1);
            pilot.stolen += 1;
            pilot.goal = None;
            return Acts::default();
        }
        Phase::Wait(_) => {
            pilot.failures += 1;
            if pilot.failures >= STUBBORN {
                pilot.elsewhere();
            }
            Phase::Look
        }
    };
    if matches!(pilot.phase, Phase::Press(_)) {
        if goal.drop {
            Acts::DROP
        } else {
            Acts::INTERACT
        }
    } else {
        Acts::default()
    }
}

struct Scene<'a> {
    map: &'a MapDescription,
    world: &'a WorldDescription,
    tasks: &'a Tasks,
    items: Vec<Item>,
    desks: Vec<Desk>,
    /// There is no electricity.
    dark: bool,
}

impl Scene<'_> {
    /// Where to go and what to point at for the next step; `Err` names the slot to select first.
    fn goal(&self, pilot: &mut Autopilot) -> Result<Option<Goal>, usize> {
        if self.dark {
            // Everybody lends a hand. A sample in the machine keeps.
            pilot.machine = None;
            return Ok(Some(self.generator(REPAIR_TICKS)));
        }
        let mine = pilot.job;
        let waits = |task: &TaskLine| {
            let place = match task.step {
                Step::Tune { .. } => StationKind::Console,
                Step::Mix { .. } => StationKind::MixTable,
                step => return matches!(step, Step::Analysing { .. }),
            };
            // One at a time.
            mine != Some(task.kind) && self.free(place).is_none()
        };
        let open = |task: &&TaskLine| task.state.open();
        // One task at a time; while a sample is analysed another one goes on.
        let lines = || self.tasks.tasks.iter().filter(open);
        let current = lines().find(|task| Some(task.kind) == pilot.job && !waits(task));
        let Some(task) = current.or_else(|| lines().find(|task| !waits(task))) else {
            return Ok(None);
        };
        pilot.job = Some(task.kind);
        let point = |aim: Vec3| Ok(Some(Goal::at(aim)));
        match task.step {
            Step::TakeParcel { .. } => self.own(ItemKind::Parcel),
            Step::TakeCrate { .. } => self.own(ItemKind::Crate),
            Step::TakeFuel { .. } => self.own(ItemKind::Canister),
            Step::PutParcel { room } => {
                self.hold(|kind| kind == ItemKind::Parcel)?;
                point(self.station(StationKind::Shelf, room).spots()[1])
            }
            Step::PutCrate { room } => point(self.station(StationKind::DropZone, room).spots()[0]),
            Step::Refuel => {
                self.hold(|kind| kind == ItemKind::Canister)?;
                self.pick(pilot, StationKind::Generator);
                Ok(pilot.machine.map(|s| Goal {
                    hold: REFUEL_TICKS,
                    ..Goal::at(self.world.stations[s].spots()[0])
                }))
            }
            Step::Switches { order, on } => {
                if on == 0 {
                    self.pick(pilot, StationKind::Panel);
                }
                Ok((pilot.machine).map(|s| {
                    Goal::at(self.world.stations[s].spots()[order[on as usize % 4] as usize])
                }))
            }
            Step::Sort { left, .. } => {
                let vial = self
                    .tasks
                    .slots
                    .iter()
                    .flatten()
                    .find_map(|kind| match kind {
                        ItemKind::Vial(sign) => Some(*sign),
                        _ => None,
                    });
                match vial {
                    Some(sign) => {
                        self.hold(|kind| kind == ItemKind::Vial(sign))?;
                        let trays = self.first(StationKind::SortingTable).spots();
                        point(trays[order_of(sign)])
                    }
                    None if left > 0 => point(self.first(StationKind::MedicineShelf).spots()[1]),
                    // One is on a floor or in a wrong tray.
                    None => Ok(self.misplaced().map(|item| Goal::at(center(item)))),
                }
            }
            Step::TakeSample { .. } => point(self.first(StationKind::LabTable).spots()[0]),
            Step::InsertSample { .. } => {
                self.hold(|kind| kind == ItemKind::Sample)?;
                self.pick(pilot, StationKind::Analyzer);
                Ok((pilot.machine).map(|s| Goal::at(self.world.stations[s].spots()[0])))
            }
            Step::Observe => Ok(Some(Goal {
                hold: READ_TICKS,
                ..Goal::at(self.first(StationKind::Capsule).spots()[0])
            })),
            Step::Tune { at, mark } => {
                let buttons = self.first(StationKind::Console).spots();
                Ok(Some(Goal {
                    step: at,
                    ..Goal::at(buttons[usize::from(mark > at)])
                }))
            }
            Step::Mix { done } => {
                let next = done.iter().position(|done| !done).unwrap_or(0);
                Ok(Some(Goal {
                    hold: POUR_TICKS,
                    ..Goal::at(self.first(StationKind::MixTable).spots()[next])
                }))
            }
            Step::Analysing { .. } | Step::Done => Ok(None),
            Step::GiveReagent { sign, .. } => {
                let reagent = |kind| kind == ItemKind::Reagent(sign);
                if !self.tasks.slots.iter().flatten().any(|&kind| reagent(kind)) {
                    let table = self.first(StationKind::LabTable).spots();
                    return point(table[1 + order_of(sign)]);
                }
                self.hold(reagent)?;
                // After the evening it does not remember its machine: the one that asks.
                let asks = || {
                    (self.desks.iter())
                        .filter(|desk| desk.shows == Shows::Wants(sign))
                        .map(|desk| usize::from(desk.station))
                        .find(|&s| self.world.stations[s].kind == StationKind::Analyzer)
                };
                Ok((pilot.analyzer.or_else(asks))
                    .map(|s| Goal::at(self.world.stations[s].spots()[1])))
            }
        }
    }

    /// The next step of the serum, if there is anything to do for it or to wait for.
    fn common(&self) -> Option<ChainStep> {
        let step = self.tasks.chain?.step;
        let nothing = matches!(
            step,
            ChainStep::Goal
                | ChainStep::Tomorrow
                | ChainStep::Late
                | ChainStep::Spin
                | ChainStep::Injector { .. }
                | ChainStep::Loaded { .. }
                | ChainStep::Draw
                | ChainStep::Inject
                | ChainStep::Spent
        );
        (!nothing).then_some(step)
    }

    fn together(&self, pilot: &mut Autopilot) -> Result<Option<Goal>, usize> {
        if self.dark {
            return Ok(Some(self.generator(REPAIR_TICKS)));
        }
        let Some(step) = self.common() else {
            return Ok(None);
        };
        let rack = Goal::at(self.first(StationKind::SerumRack).spots()[0]);
        Ok(Some(match step {
            ChainStep::TakeProbe => Goal::at(self.first(StationKind::Capsule).spots()[0]),
            ChainStep::BringProbe => {
                self.hold(|kind| kind == ItemKind::Probe)?;
                rack
            }
            ChainStep::Analyse => {
                self.hold(|kind| kind == ItemKind::Probe)?;
                self.pick(pilot, StationKind::Analyzer);
                let Some(s) = pilot.machine else {
                    return Ok(None);
                };
                Goal::at(self.world.stations[s].spots()[0])
            }
            ChainStep::Reagent { sign, desk } => {
                let reagent = |kind| kind == ItemKind::Reagent(sign);
                if self.tasks.slots.iter().flatten().any(|&kind| reagent(kind)) {
                    self.hold(reagent)?;
                    Goal::at(self.world.stations[usize::from(desk)].spots()[1])
                } else {
                    let table = self.first(StationKind::LabTable).spots();
                    Goal::at(table[1 + order_of(sign)])
                }
            }
            ChainStep::Fill => Goal {
                hold: POUR_TICKS,
                ..rack
            },
            ChainStep::Load => Goal {
                hold: u32::from(STEPS) * LOAD_TICKS,
                ..Goal::at(self.first(StationKind::Centrifuge).spots()[0])
            },
            ChainStep::TakeFlask => rack,
            ChainStep::Steady => Goal { step: 1, ..rack },
            _ => return Ok(None),
        }))
    }

    /// The injector, wherever it lies, and then to the centrifuge.
    fn arm(&self) -> Result<Option<Goal>, usize> {
        let injector = |kind| matches!(kind, ItemKind::Injector(_));
        if self
            .tasks
            .slots
            .iter()
            .flatten()
            .any(|&kind| injector(kind))
        {
            self.hold(injector)?;
            let spots = self.first(StationKind::Centrifuge).spots();
            return Ok(Some(Goal::at(spots[0])));
        }
        let lies = self.items.iter().find(|item| injector(item.kind));
        Ok(lies.map(|item| Goal::at(center(item))))
    }

    fn generator(&self, ticks: u32) -> Goal {
        Goal {
            hold: ticks,
            ..Goal::at(self.first(StationKind::Generator).spots()[0])
        }
    }

    /// Runs after the nearest one and presses E as soon as the device offers the blow.
    fn hunt(&self, pilot: &mut Autopilot, prey: &[Vec3], now: &Moment, still: Intent) -> Intent {
        let far = |at: &Vec3| at.xz().distance(now.at.xz());
        let Some(&prey) = prey.iter().min_by(|a, b| far(a).total_cmp(&far(b))) else {
            return still;
        };
        pilot.chased += 1;
        let eye = character::eye(now.at);
        let clear = self.world.clear(eye, character::eye(prey));
        if far(&prey) < 1.2 && clear {
            pilot.route = None;
            let look = manner::aim(now.at, character::eye(prey));
            let struck = self.tasks.hint.starts_with("E: strike") && pilot.chased % 20 < 3;
            // Held until it is done, begun anew when they got away.
            let injects = self.tasks.hint.starts_with("Hold E: inject")
                && (self.tasks.progress.is_some() || pilot.chased % 40 > 3);
            let acts = if struck || injects {
                Acts::INTERACT
            } else {
                Acts::default()
            };
            return Intent::new(Vec2::ZERO, look.x, look.y, false).with_acts(acts);
        }
        if pilot.route.is_none() || pilot.chased.is_multiple_of(30) {
            let grid = Grid::of(self.map, self.world);
            let route = Cell::from_world(prey).zip(Cell::from_world(now.at));
            pilot.route = route
                .and_then(|(to, from)| {
                    (grid.route(from, |cell| cell == to)).or_else(|| {
                        self.route(now.at, character::eye(prey), &[])
                            .map(|mut way| {
                                way.reverse();
                                way
                            })
                    })
                })
                .map(|mut route| {
                    route.reverse();
                    route
                });
        }
        pilot.go(self, now).unwrap_or(still)
    }

    /// A thing of somebody else's task.
    fn foreign(&self, pilot: &Autopilot) -> Result<Option<Goal>, usize> {
        let mut items: Vec<&Item> = (self.items.iter())
            .filter(|item| !self.tasks.items.contains(&item.id))
            .collect();
        items.sort_by_key(|item| item.id);
        Ok((items.get(pilot.stolen as usize)).map(|item| Goal::at(center(item))))
    }

    /// An own vial that lies anywhere but in the tray of its colour.
    fn misplaced(&self) -> Option<&Item> {
        let trays = self.first(StationKind::SortingTable).spots();
        (self.items.iter()).find(|item| {
            let ItemKind::Vial(sign) = item.kind else {
                return false;
            };
            let away = (item.at - trays[order_of(sign)]).with_y(0.0).length();
            self.tasks.items.contains(&item.id) && (away > 0.3 || item.at.y < 0.5)
        })
    }

    /// The doppelganger: a crate to the laboratory, a sorted vial into another tray, by turns.
    fn mischief(&self, pilot: &Autopilot, held: Option<ItemKind>) -> Option<Goal> {
        let some = |fits: &dyn Fn(&Item) -> bool| {
            let mut found: Vec<_> = self.items.iter().filter(|item| fits(item)).collect();
            found.sort_by_key(|item| item.id);
            let at = pilot.stolen as usize % found.len().max(1);
            found.get(at).map(|item| Goal::at(center(item)))
        };
        let crates = || some(&|item| item.kind == ItemKind::Crate);
        let vials = || some(&|item| matches!(item.kind, ItemKind::Vial(_)) && item.at.y > 0.5);
        match (pilot.moved % 2, held) {
            (0, None) => crates(),
            (_, None) => vials(),
            (_, Some(ItemKind::Vial(sign))) => {
                let trays = self.first(StationKind::SortingTable).spots();
                Some(Goal::at(trays[(order_of(sign) + 1) % 3]))
            }
            (_, Some(_)) => Some(Goal {
                drop: true,
                ..Goal::at(self.first(StationKind::LabTable).spots()[0])
            }),
        }
    }

    /// A walk while there is nothing else to do; whatever comes up ends it at once.
    fn stroll(&self, pilot: &mut Autopilot, now: &Moment) -> Option<Intent> {
        pilot.goal = None;
        pilot.phase = Phase::Look;
        self.wander(pilot, now, now.late)
    }

    /// Goes from place to place without any work, and home when it is `late`.
    fn wander(&self, pilot: &mut Autopilot, now: &Moment, late: bool) -> Option<Intent> {
        let natural = pilot.natural.as_mut()?;
        if natural.late != late {
            natural.late = late;
            natural.stay = None;
        }
        if natural.stay.is_none() || pilot.route.is_none() {
            let visit = self.visit(&mut natural.chance, now.at, late);
            // Nowhere to go: another thought in a moment.
            let (route, stay) = visit.unwrap_or((Vec::new(), Stay::around(1.0)));
            natural.stay = Some(stay);
            pilot.route = Some(route);
            pilot.set_out(self, now);
        }
        if let Some(intent) = pilot.go(self, now) {
            return Some(intent);
        }
        let natural = pilot.natural.as_mut()?;
        let mut stay = natural.stay?;
        stay.left -= now.dt;
        natural.stay = (stay.left > 0.0).then_some(stay);
        let Some(spot) = stay.aim else {
            return pilot.idle(now);
        };
        // The look follows the hands a little.
        let sway = Vec2::new(
            (stay.left * 0.9).sin() * 0.05,
            (stay.left * 0.6).cos() * 0.04,
        );
        Some(moving(Vec3::ZERO, manner::aim(now.at, spot) + sway))
    }

    /// The next place of somebody who wanders: the way, the last cell first, and the stop there.
    fn visit(&self, chance: &mut Chance, at: Vec3, late: bool) -> Option<(Vec<Cell>, Stay)> {
        if late {
            let stay = Stay::around(chance.between(3.0, 9.0));
            let home = Place::of(self.map, at) == Place::Room(room::BARRACKS);
            if home && chance.pick(3) > 0 {
                return Some((Vec::new(), stay));
            }
            return Some((self.to_room(room::BARRACKS, chance, at)?, stay));
        }
        if chance.pick(4) == 0 {
            let room = self.map.rooms.get(chance.pick(self.map.rooms.len()))?.id;
            let stay = Stay::around(chance.between(1.5, 5.0));
            return Some((self.to_room(room, chance, at)?, stay));
        }
        let stations = &self.world.stations;
        (0..4).find_map(|_| {
            let spots = stations.get(chance.pick(stations.len()))?.spots();
            let spot = *spots.get(chance.pick(spots.len()))?;
            let stay = Stay {
                aim: Some(spot),
                left: chance.between(3.0, 11.0),
            };
            Some((self.route(at, spot, &[])?, stay))
        })
    }

    /// Way to some place of the room, the last cell first.
    fn to_room(&self, room: u8, chance: &mut Chance, at: Vec3) -> Option<Vec<Cell>> {
        let grid = Grid::of(self.map, self.world);
        let from = Cell::from_world(at)?;
        let inside = |cell: Cell| Place::of(self.map, cell.world_center()) == Place::Room(room);
        let cells: Vec<Cell> = Cell::all()
            .filter(|&cell| inside(cell) && grid.free(cell))
            .collect();
        // Furniture may shut some of them in.
        (0..6).find_map(|_| {
            let to = *cells.get(chance.pick(cells.len()))?;
            let mut route = grid.route(from, |cell| cell == to)?;
            route.reverse();
            Some(route)
        })
    }

    fn own(&self, kind: ItemKind) -> Result<Option<Goal>, usize> {
        let item = (self.items.iter())
            .find(|item| item.kind == kind && self.tasks.items.contains(&item.id));
        Ok(item.map(|item| Goal::at(center(item))))
    }

    /// The thing has to be the selected one.
    fn hold(&self, fits: impl Fn(ItemKind) -> bool) -> Result<(), usize> {
        let fits = |slot: usize| self.tasks.slots[slot].is_some_and(&fits);
        if fits(self.tasks.selected as usize) {
            return Ok(());
        }
        (0..SLOTS).find(|&slot| fits(slot)).map_or(Ok(()), Err)
    }

    fn first(&self, kind: StationKind) -> &Station {
        (self.world.stations.iter())
            .find(|s| s.kind == kind)
            .expect("every map has it")
    }

    fn station(&self, kind: StationKind, room: u8) -> &Station {
        (self.world.stations.iter())
            .find(|s| s.kind == kind && s.room == room)
            .expect("the task names it")
    }

    /// Chooses a machine nobody works on. Once the key is down the choice stays: the machine
    /// shows itself busy a little before the own list tells with whom.
    fn pick(&self, pilot: &mut Autopilot, kind: StationKind) {
        let chosen = (pilot.machine).is_some_and(|s| self.world.stations[s].kind == kind);
        if !chosen || matches!(pilot.phase, Phase::Look | Phase::Hint(_)) {
            pilot.machine = self.free(kind);
        }
    }

    fn free(&self, kind: StationKind) -> Option<usize> {
        let mut free: Vec<usize> = (self.desks.iter())
            .filter(|desk| desk.shows == Shows::Idle)
            .map(|desk| desk.station as usize)
            .filter(|&s| self.world.stations[s].kind == kind)
            .collect();
        free.sort();
        free.first().copied()
    }

    /// Way to a cell the point can be reached from, the last cell first.
    fn route(&self, at: Vec3, aim: Vec3, tried: &[Cell]) -> Option<Vec<Cell>> {
        let grid = Grid::of(self.map, self.world);
        let from = Cell::from_world(at)?;
        let mut route = grid.route(from, |cell| {
            reaches(cell, aim) && !tried.contains(&cell) && self.clear(cell, aim)
        })?;
        route.reverse();
        Some(route)
    }

    /// No wall between somebody in the cell and the point.
    fn clear(&self, cell: Cell, aim: Vec3) -> bool {
        self.world
            .clear(cell.world_center().with_y(character::EYE_HEIGHT), aim)
    }
}

fn center(item: &Item) -> Vec3 {
    item.at + Vec3::Y * item.kind.size().y / 2.0
}

fn order_of(sign: Sign) -> usize {
    Sign::ALL.iter().position(|&s| s == sign).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// Around a corner to the workplace and the look onto a thing there, never turning faster
    /// than a person.
    #[test]
    fn natural_movement_arrives_and_settles_within_its_limits() {
        let mut cells: Vec<Cell> = (0..8).map(|i| Cell::new(10 + i, 20).unwrap()).collect();
        cells.extend((1..8).map(|i| Cell::new(17, 20 + i).unwrap()));
        let end = cells[cells.len() - 1].world_center();
        let thing = end + Vec3::new(0.9, 1.1, -0.4);
        // Nobody is met on the way: the map is not looked at.
        let map = MapDescription {
            algorithm: 0,
            seed: 0,
            settings_fingerprint: 0,
            grid: Vec::new(),
            rooms: Vec::new(),
            doors: Vec::new(),
            zones: Vec::new(),
            barriers: Vec::new(),
            mock_doors: Vec::new(),
        };
        let (world, tasks) = (WorldDescription::default(), Tasks::default());
        let scene = Scene {
            map: &map,
            world: &world,
            tasks: &tasks,
            items: Vec::new(),
            desks: Vec::new(),
            dark: false,
        };
        for seed in 0..20 {
            let mut pilot = Autopilot {
                route: Some(cells.iter().rev().copied().collect()),
                natural: Some(Natural::new(Nature::new(seed), seed)),
                ..default()
            };
            let mut look = Vec2::new(1.0, 0.0);
            pilot.take_over(look.x, look.y);
            let mut now = Moment {
                at: cells[0].world_center() + Vec3::Y * character::CENTER_HEIGHT,
                run: true,
                others: Vec::new(),
                people: Vec::new(),
                free: true,
                busy: false,
                late: false,
                dt: DT,
            };
            let mut settled = false;
            for _ in 0..1500 {
                let wish = pilot.go(&scene, &now).unwrap_or_else(|| {
                    let to = manner::aim(now.at, thing);
                    settled |= pilot.settled(to);
                    moving(Vec3::ZERO, to)
                });
                let next = pilot.send(wish, DT);
                let turn = Vec2::new(wrap(next.yaw - look.x), next.pitch - look.y);
                let most = manner::TURN_SPEED * DT * 1.01;
                assert!(turn.abs().max_element() < most, "seed {seed}: {turn}");
                look = Vec2::new(next.yaw, next.pitch);
                now.at += next.velocity() * DT;
            }
            let off = now.at.with_y(0.0).distance(end);
            assert!(settled && off < 0.2, "seed {seed}: {off} m off");
            let miss = manner::aim(now.at, thing) - look;
            assert!(miss.abs().max_element() < SETTLED, "seed {seed}: {miss}");
        }
    }

    #[test]
    fn a_script_put_back_looks_for_a_new_way() {
        let cell = |y| Cell::new(20, y).unwrap();
        let mut pilot = Autopilot::default();
        let at = cell(20).world_center() + Vec3::Y * character::CENTER_HEIGHT;
        pilot.route = Some(vec![cell(22), cell(21)]);
        assert!(walk(&mut pilot, at, true, DT).is_some() && pilot.route.is_some());
        pilot.route = Some(vec![cell(23), cell(22)]);
        assert!(walk(&mut pilot, at, true, DT).is_none() && pilot.route.is_none());
    }

    #[test]
    fn scripts_press_at_once_and_send_what_they_wish() {
        let mut pilot = Autopilot::default();
        assert!(pilot.begin("work") && pilot.natural.is_none());
        assert!(pilot.settled(Vec2::new(2.0, 0.5)));
        let wish = Intent::new(Vec2::Y, 2.0, 0.5, true).with_acts(Acts::INTERACT);
        assert_eq!(pilot.send(wish, DT), wish);
        pilot.stop();
        assert!(pilot.order.is_none() && pilot.halt(DT).is_none());
    }

    #[test]
    fn natural_movement_outlives_orders_and_wandering_does_not() {
        let mut pilot = Autopilot::default();
        assert!(pilot.begin("wander") && pilot.natural.is_some());
        pilot.interrupt();
        assert!(pilot.order.is_none() && pilot.natural.is_some());
        assert!(pilot.begin("work"));
        pilot.interrupt();
        assert_eq!(pilot.order, Some(Order::Work));
        // Stopped at a run it slows down and then leaves the body to others.
        pilot.take_over(0.5, 0.0);
        let run = moving(Vec3::X * character::RUN_SPEED, Vec2::new(0.5, 0.0));
        for _ in 0..60 {
            pilot.send(run, DT);
        }
        pilot.stop();
        let ticks = (0..120).take_while(|_| pilot.halt(DT).is_some()).count();
        assert!((10..60).contains(&ticks), "{ticks}");
    }

    /// Runs the watch at one place and tells when it wanted to move and what it reported.
    fn stand(rest: &mut Rest, at: Vec3, seconds: u32, excused: bool) -> (Vec<u32>, Vec<u32>) {
        let (mut moves, mut reports) = (Vec::new(), Vec::new());
        for second in 1..=seconds {
            let (restless, report) = rest.tick(at, 1.0, excused);
            moves.extend(restless.then_some(second));
            reports.extend(report.map(|still| still as u32));
        }
        (moves, reports)
    }

    #[test]
    fn standing_about_ends_in_a_walk_and_is_told_once() {
        let at = Vec3::new(3.0, 1.0, 3.0);
        let mut rest = Rest::default();
        rest.tick(at, 1.0, false);
        let (moves, reports) = stand(&mut rest, at, 100, false);
        assert_eq!(moves, [21, 42, 63, 84]);
        assert_eq!(reports, [31]);
        // A step aside is not leaving; half a metre further is, and a new pause is told again.
        rest.tick(at + Vec3::X * 0.3, 1.0, false);
        assert!(rest.still > 100.0);
        rest.tick(at + Vec3::X, 1.0, false);
        assert!(rest.still == 0.0 && !rest.told);
        assert_eq!(stand(&mut rest, at + Vec3::X, 40, false).1, [31]);
        // With a reason to stay nobody is sent away, however long.
        assert_eq!(stand(&mut rest, at + Vec3::X, 900, true), (vec![], vec![]));
    }

    #[test]
    fn only_evening_home_and_busy_hands_excuse_standing() {
        let awake = Stance::default();
        assert!(!excused(awake, false, true, false));
        assert!(!excused(awake, true, false, false));
        assert!(excused(awake, true, true, false));
        assert!(excused(awake, false, false, true));
        assert!(excused(
            Stance {
                still: true,
                ..awake
            },
            false,
            false,
            false
        ));
        assert!(excused(
            Stance {
                down: true,
                ..awake
            },
            false,
            false,
            false
        ));
    }

    #[test]
    fn the_evening_sends_everybody_of_the_daily_life_home() {
        assert!(goes_home(Order::Work, true, true) && goes_home(Order::Sabotage, true, true));
        assert!(goes_home(Order::Work, true, false));
        assert!(!goes_home(Order::Sabotage, true, false) && !goes_home(Order::Work, false, true));
        assert!(!goes_home(Order::Serum, true, true));
    }

    #[test]
    fn stuck_again_at_one_place_gives_the_goal_up() {
        let at = Vec3::new(1.0, 0.0, 1.0);
        let mut snags = (Vec3::ZERO, 0);
        assert!(!snag(&mut snags, at));
        assert!(!snag(&mut snags, at + Vec3::X * 5.0));
        assert!(snag(&mut snags, at + Vec3::X * 5.2));
        assert!(!snag(&mut snags, at + Vec3::X * 5.2));
    }

    #[test]
    fn a_walk_away_drops_the_goal_and_new_orders_keep_the_watch() {
        let mut pilot = Autopilot::default();
        assert!(pilot.begin("wander"));
        pilot.goal = Some(Goal::at(Vec3::ONE));
        pilot.route = Some(Vec::new());
        pilot.walk_away();
        assert!(pilot.goal.is_none() && pilot.route.is_none() && pilot.away > 0.0);
        pilot.rest.still = 12.0;
        assert!(pilot.begin("work"));
        assert!(pilot.away == 0.0 && pilot.rest.still == 12.0);
        assert!(!pilot.unoccupied(2.0) && pilot.unoccupied(2.0));
    }
}
