//! Stage 8A: what makes characters without a player differ from each other and from workers of a
//! machine (D26, D27).
//!
//! [`Temper`] is how much somebody knows and what they are like. [`Nature`] lives by it: it
//! remembers rooms, doubts, takes a wrong turn, looks at people, follows them and shows gestures.
//! Whoever has a nature goes on with their own errand until [`Nature::tick`] returns a wish; when
//! it is over ([`Nature::is_back`]) the errand needs a new way from wherever they are now.
//!
//! The scripted clients and the doppelganger of the server live by the same rules, so a temper
//! says nothing about a role. Nothing of it is replicated or logged.

use std::collections::{BTreeSet, HashMap, VecDeque};

use bevy::prelude::*;

use crate::character::{self, Intent, Place, WALK_SPEED};
use crate::gesture::GestureKind;
use crate::manner::{Chance, Habits, Steer, aim, moving, wrap};
use crate::map::stations::{Grid, room};
use crate::map::world::WorldDescription;
use crate::map::{Cell, MapDescription};

/// The sign of a room is read this near by whoever looks at it, not by passing.
const READ: f32 = 4.0;
const ASIDE: f32 = 0.45;
/// Gestures are answered this near, when shown this much towards somebody.
const HAILED: f32 = 10.0;
const TOWARDS: f32 = 0.7;
/// Seconds between two gestures of one's own accord, and before an answer to one.
const TALKATIVE: f32 = 15.0;
const ANSWERS: f32 = 4.0;
/// Looking for a room ends after so many mistakes or seconds: then the way is asked for, so to say.
const MISTAKES: usize = 2;
const SEARCH: f32 = 40.0;
/// Steps a mistake may cost, there and back.
const DETOUR: std::ops::RangeInclusive<u32> = 6..=30;
/// What a real novice does not mind.
const FAR: u32 = 12;
/// Somebody looking within this angle of one's eyes is watching.
const WATCHING: f32 = 0.22;
/// Walking this long without getting on ends whatever it was for.
const STUCK: f32 = 2.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Skill {
    Novice,
    Ordinary,
    Expert,
}

impl Skill {
    pub const ALL: [Self; 3] = [Self::Novice, Self::Ordinary, Self::Expert];

    /// The name in commands of the test programs.
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "novice" => Some(Self::Novice),
            "ordinary" => Some(Self::Ordinary),
            "expert" => Some(Self::Expert),
            _ => None,
        }
    }

    /// One of three values.
    fn of<T>(self, novice: T, ordinary: T, expert: T) -> T {
        match self {
            Self::Novice => novice,
            Self::Ordinary => ordinary,
            Self::Expert => expert,
        }
    }
}

/// Stays the same for a match.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Temper {
    pub skill: Skill,
    /// Runs when at least this far from the end of the way, metres.
    pub hurry: f32,
    /// From 0 to 1.
    pub social: f32,
    pub careful: f32,
    /// Stops on the way so many times as often as others.
    pub restless: f32,
}

impl Temper {
    pub fn new(seed: u64) -> Self {
        let skill = Skill::ALL[Chance::new(seed ^ 0x5eed).pick(3)];
        Self::of(skill, seed)
    }

    pub fn of(skill: Skill, seed: u64) -> Self {
        let mut chance = Chance::new(seed);
        let runner = chance.pick(3) > 0;
        Self {
            skill,
            hurry: if runner {
                chance.between(6.0, 14.0)
            } else {
                chance.between(16.0, 32.0)
            },
            social: chance.between(0.15, 1.0),
            careful: chance.between(0.0, 1.0),
            restless: chance.between(0.6, 1.8) * skill.of(1.4, 1.0, 0.7),
        }
    }
}

/// Somebody in sight.
#[derive(Clone, Copy, Debug)]
pub struct Person {
    /// The same for the same body.
    pub key: u64,
    pub eyes: Vec3,
    /// Yaw and pitch.
    pub look: Vec2,
    /// What they show and since when.
    pub gesture: Option<(GestureKind, u32)>,
}

/// What a nature has to know of this tick.
pub struct Now<'a> {
    pub map: &'a MapDescription,
    pub world: &'a WorldDescription,
    pub at: Vec3,
    pub look: Vec2,
    pub people: &'a [Person],
    /// Of the errand, `None` at its end.
    pub steer: Option<Steer>,
    pub may_run: bool,
    /// The hands may show something.
    pub free: bool,
    /// In the middle of something: no whims now.
    pub busy: bool,
    /// Time to go home: answers only.
    pub late: bool,
    pub dt: f32,
}

impl Now<'_> {
    fn route(&self, from: Vec3, goal: impl Fn(Cell) -> bool) -> Option<Vec<Cell>> {
        let grid = Grid::of(self.map, self.world);
        let mut route = grid.route(Cell::from_world(from)?, goal)?;
        route.reverse();
        Some(route)
    }

    fn person(&self, key: u64) -> Option<&Person> {
        self.people.iter().find(|person| person.key == key)
    }

    fn nearest(&self) -> Option<&Person> {
        let far = |person: &Person| person.eyes.distance(character::eye(self.at));
        (self.people.iter()).min_by(|a, b| far(a).total_cmp(&far(b)))
    }
}

/// What to do at the end of the way of a [`Step`].
#[derive(Clone, Copy, Debug)]
enum Whim {
    /// Look around: this is not it.
    Around,
    /// Look to both sides of this yaw: which way?
    Doubt(f32),
    /// Look at a place, or away from somebody.
    At(Vec3),
    /// Look at somebody last seen there.
    Person(u64, Vec3),
    /// Go after them.
    Follow(u64, Vec3),
}

#[derive(Debug)]
struct Step {
    /// The last cell first.
    route: Vec<Cell>,
    whim: Whim,
    seconds: f32,
    show: Option<GestureKind>,
    /// Belongs to looking for a room.
    search: bool,
}

impl Step {
    fn here(whim: Whim, seconds: f32) -> Self {
        Self {
            route: Vec::new(),
            whim,
            seconds,
            show: None,
            search: false,
        }
    }

    fn showing(mut self, kind: Option<GestureKind>) -> Self {
        self.show = kind;
        self
    }
}

/// See the module.
pub struct Nature {
    pub temper: Temper,
    chance: Chance,
    habits: Habits,
    /// Rooms it has been to or read the sign of.
    known: BTreeSet<u8>,
    age: f32,
    ticks: u32,
    steps: VecDeque<Step>,
    /// Seconds at the end of the way of the present step.
    spent: f32,
    /// Where it was on a way of its own and for how long.
    anchor: (Vec3, f32),
    /// Seconds until the way after somebody is looked for again.
    reroute: f32,
    active: bool,
    /// Half past eight has come.
    evening: bool,
    back: bool,
    uneasy: bool,
    search_until: f32,
    /// Gestures already answered or passed over, by person.
    hailed: HashMap<u64, u32>,
    /// An answer thought of, and seconds until it is given.
    answer: Option<(f32, Person, GestureKind)>,
    show: Option<GestureKind>,
    /// Ages of the last gesture and of the next doubt, fumbling, company and suspicion.
    shown: f32,
    doubt: f32,
    fumble: f32,
    company: f32,
    wary: f32,
    /// Seconds of being watched.
    watched: f32,
}

impl Nature {
    pub fn new(seed: u64) -> Self {
        Self::of(Temper::new(seed), seed)
    }

    pub fn of(temper: Temper, seed: u64) -> Self {
        let mut chance = Chance::new(seed ^ 0xa11);
        let mut known = BTreeSet::from([room::BARRACKS, room::LABORATORY]);
        if temper.skill != Skill::Novice {
            known.extend([
                room::STORAGE,
                room::MEDICAL,
                room::WAREHOUSE,
                room::GENERATOR,
            ]);
        }
        if temper.skill == Skill::Expert {
            known.extend(room::EXIT..=room::RECREATION);
        }
        Self {
            temper,
            habits: Habits::of(&temper, chance.draw()),
            known,
            age: 0.0,
            ticks: 0,
            steps: VecDeque::new(),
            spent: 0.0,
            anchor: (Vec3::ZERO, 0.0),
            reroute: 0.0,
            active: false,
            evening: false,
            back: false,
            uneasy: false,
            search_until: 0.0,
            hailed: HashMap::new(),
            answer: None,
            show: None,
            shown: -TALKATIVE,
            doubt: chance.between(3.0, 12.0),
            fumble: 0.0,
            company: chance.between(6.0, 20.0),
            wary: 10.0,
            watched: 0.0,
            chance,
        }
    }

    /// How many rooms it could name.
    pub fn knows(&self) -> usize {
        self.known.len()
    }

    /// A gesture to show at once.
    pub fn take_gesture(&mut self) -> Option<GestureKind> {
        self.show.take()
    }

    /// True once after a whim: the errand goes on from wherever the body is.
    pub fn is_back(&mut self) -> bool {
        std::mem::take(&mut self.back)
    }

    /// True once when somebody has been watching for too long: better do something else.
    pub fn is_uneasy(&mut self) -> bool {
        std::mem::take(&mut self.uneasy)
    }

    /// Drops what it was about to do of its own accord.
    pub fn calm(&mut self) {
        self.steps.clear();
        self.answer = None;
        self.active = false;
    }

    /// Before an errand along `route` (the last cell first). Whoever does not know the room looks
    /// for it; others go wrong at times. `prowl` is for somebody who wants to be seen lost there.
    pub fn set_out(&mut self, now: &Now, route: &[Cell], prowl: bool) {
        let Some(&end) = route.first() else {
            return;
        };
        let place = |at: Vec3| match Place::of(now.map, at) {
            Place::Room(id) | Place::Door(id) => Some(id),
            _ => None,
        };
        let goal = place(end.world_center());
        if now.late || route.len() < 9 || goal == place(now.at) {
            return;
        }
        let skill = self.temper.skill;
        let known = goal.is_none_or(|id| self.known.contains(&id));
        let odds = if prowl {
            0.7
        } else if known {
            skill.of(0.35, 0.1, 0.0)
        } else {
            skill.of(0.9, 0.5, 0.0)
        };
        let most = if known {
            1
        } else {
            skill.of(MISTAKES, 1, 0).max(1)
        };
        self.steps.retain(|step| !step.search);
        self.search_until = self.age + SEARCH;
        let grid = Grid::of(now.map, now.world);
        let home = grid.distances(end);
        let mut from = now.at;
        for _ in 0..most {
            if !self.happens(odds) {
                break;
            }
            let Some((cell, look)) = self.mistake(now, &grid, &home, from, goal) else {
                break;
            };
            let Some(route) = now.route(from, |other| other == cell) else {
                break;
            };
            from = cell.world_center();
            // A look at the sign or into the dead end, then around: not here.
            let seconds = self.chance.between(0.7, 1.6);
            self.push(Step {
                route,
                search: true,
                ..Step::here(Whim::At(look), seconds)
            });
            let seconds = self.chance.between(0.8, 2.2);
            self.push(Step {
                search: true,
                ..Step::here(Whim::Around, seconds)
            });
        }
    }

    /// A place to go to by mistake, and where one looks there.
    fn mistake(
        &mut self,
        now: &Now,
        grid: &Grid,
        home: &[Option<u32>],
        from: Vec3,
        goal: Option<u8>,
    ) -> Option<(Cell, Vec3)> {
        let start = Cell::from_world(from)?;
        let there = grid.distances(start);
        let straight = home[start.generator_index()]?;
        let costs = |cell: Cell| {
            let i = cell.generator_index();
            let cost = (there[i]? + home[i]?).checked_sub(straight)?;
            (there[i]? > 3 && DETOUR.contains(&cost)).then_some(cost)
        };
        // Doors of other rooms, those with an unread sign first.
        let mut doors: Vec<(bool, u32, Cell, Vec3)> = (now.map.doors.iter())
            .filter(|door| Some(door.room) != goal)
            .filter_map(|door| {
                let rect = now.map.rooms.iter().find(|r| r.id == door.room)?.rect;
                let cells = door.inside_cells(rect)?;
                let inside = *cells.get(cells.len() / 2)?;
                let outside = inside.neighbor(door.side)?;
                let cost = costs(outside)?;
                let sign = inside.world_center().with_y(character::EYE_HEIGHT);
                let read = self.known.contains(&door.room);
                Some((read, cost, outside, sign))
            })
            .collect();
        if self.temper.skill == Skill::Novice && doors.iter().any(|&(_, cost, ..)| cost >= FAR) {
            // Others notice sooner that this cannot be it.
            doors.retain(|&(_, cost, ..)| cost >= FAR);
        }
        doors.sort_by_key(|&(read, cost, cell, _)| (read, cost, cell.generator_index()));
        if !doors.is_empty() {
            let (.., cell, sign) = doors[self.chance.pick(doors.len().min(5))];
            return Some((cell, sign));
        }
        // Some steps along the wrong corridor.
        let cells: Vec<Cell> = Cell::all()
            .filter(|&cell| Place::of(now.map, cell.world_center()) == Place::Corridor)
            .filter(|&cell| costs(cell).is_some_and(|cost| cost <= 16))
            .collect();
        let cell = *cells.get(self.chance.pick(cells.len()))?;
        let at = cell.world_center().with_y(character::EYE_HEIGHT);
        let way = (at - character::eye(from)).normalize_or_zero();
        Some((cell, at + way * 4.0))
    }

    /// At the end of the way of an errand, before the hands do anything at `spot`: how does this
    /// work, and is it the right one? True if there is something to think about first.
    pub fn arrive(&mut self, now: &Now, spot: Vec3) -> bool {
        if self.age < self.fumble || now.late {
            return false;
        }
        self.fumble = self.age + self.chance.between(14.0, 30.0);
        let skill = self.temper.skill;
        if !self.happens(skill.of(0.75, 0.3, 0.06) * self.green()) {
            return false;
        }
        let mut others: Vec<Vec3> = (now.world.stations.iter())
            .flat_map(|station| station.spots())
            .filter(|other| (1.2..7.0).contains(&other.distance(spot)))
            .filter(|&other| now.world.clear(character::eye(now.at), other))
            .collect();
        others.sort_by(|a, b| a.distance(spot).total_cmp(&b.distance(spot)));
        if let Some(&other) = others.get(self.chance.pick(others.len())) {
            let wrong = skill == Skill::Novice && self.chance.pick(2) == 0;
            let route = wrong.then(|| {
                now.route(now.at, |cell| {
                    crate::map::stations::reaches(cell, other)
                        && (now.world)
                            .clear(cell.world_center().with_y(character::EYE_HEIGHT), other)
                })
            });
            let seconds = self.chance.between(0.8, 2.2);
            self.push(Step {
                route: route.flatten().unwrap_or_default(),
                ..Step::here(Whim::At(other), seconds)
            });
        }
        let seconds = self.chance.between(0.6, 1.8);
        self.push(Step::here(Whim::At(spot), seconds));
        true
    }

    /// Changes the velocity of somebody walking: people in the way are passed on the right.
    pub fn give_way(&self, now: &Now, wish: Intent) -> Intent {
        let velocity = wish.velocity();
        let speed = velocity.length();
        if speed < 0.5 || now.steer.is_some_and(|steer| steer.left < 1.5) {
            return wish;
        }
        let way = velocity / speed;
        let eye = character::eye(now.at);
        let blocked = now.people.iter().any(|person| {
            let to = (person.eyes - eye).with_y(0.0);
            let ahead = to.dot(way);
            (0.1..1.9).contains(&ahead) && (to - way * ahead).length() < 0.8
        });
        if !blocked {
            return wish;
        }
        let right = way.cross(Vec3::Y);
        let open = |aside: Vec3| {
            now.world.clear(eye, eye + aside * 0.95 + way * 0.4)
                && Place::of(now.map, now.at + aside * 0.95) != Place::Outside
        };
        let velocity = if open(right) {
            (way * 0.7 + right * 0.7) * speed.min(WALK_SPEED)
        } else if open(-right) {
            (way * 0.7 - right * 0.7) * speed.min(WALK_SPEED)
        } else {
            way * speed * 0.35
        };
        moving(velocity, Vec2::new(wish.yaw, wish.pitch)).with_acts(wish.acts)
    }

    /// One tick of its life. A wish means that the body follows a whim now.
    pub fn tick(&mut self, now: &Now) -> Option<Intent> {
        self.age += now.dt;
        self.ticks += 1;
        if self.ticks.is_multiple_of(10) {
            self.learn(now);
        }
        self.hear(now);
        self.feel_watched(now);
        if now.busy {
            return None;
        }
        if self.evening != now.late {
            self.evening = now.late;
            if now.late {
                // What was planned by day would take the time of the way home.
                self.steps.clear();
            }
        }
        if self.age > self.search_until {
            self.steps.retain(|step| !step.search);
        }
        self.respond(now);
        if self.steps.is_empty() && !now.late {
            self.think(now);
        }
        while let Some(step) = self.steps.pop_front() {
            if !self.active {
                self.active = true;
                self.begin(now.at);
            }
            let (step, wish) = self.follow(now, step);
            if let Some(wish) = wish {
                self.steps.push_front(step);
                return Some(wish);
            }
            self.begin(now.at);
        }
        if self.active {
            self.active = false;
            self.back = true;
        }
        None
    }

    fn begin(&mut self, at: Vec3) {
        self.spent = 0.0;
        self.reroute = 0.0;
        self.anchor = (at, 0.0);
        self.habits = Habits::of(&self.temper, self.chance.draw());
    }

    fn push(&mut self, step: Step) {
        self.steps.push_back(step);
    }

    /// Something else comes first.
    fn at_once(&mut self, step: Step) {
        // Steps planned before began elsewhere.
        self.steps.clear();
        self.active = true;
        self.spent = 0.0;
        self.anchor.1 = 0.0;
        self.push(step);
    }

    fn happens(&mut self, odds: f32) -> bool {
        self.chance.between(0.0, 1.0) < odds
    }

    /// How new it still is here: from 1 down to 0.4 for whoever has seen all the rooms.
    fn green(&self) -> f32 {
        1.0 - 0.05 * self.known.len().min(12) as f32
    }

    fn learn(&mut self, now: &Now) {
        if let Place::Room(id) | Place::Door(id) = Place::of(now.map, now.at) {
            self.known.insert(id);
        }
        let eye = character::eye(now.at);
        for door in &now.world.doors {
            let sign = crate::map::world::world_point(door.x as i64, 1600, door.y as i64);
            if !self.known.contains(&door.room)
                && sign.distance(eye) < READ
                && wrap(aim(now.at, sign).x - now.look.x).abs() < ASIDE
            {
                self.known.insert(door.room);
            }
        }
    }

    /// Notices gestures meant for it.
    fn hear(&mut self, now: &Now) {
        let eye = character::eye(now.at);
        for person in now.people {
            let Some((kind, begun)) = person.gesture else {
                continue;
            };
            let back = aim(person.eyes - Vec3::Y * character::EYE_HEIGHT, eye);
            let towards = wrap(back.x - person.look.x).abs() < TOWARDS;
            if person.eyes.distance(eye) > HAILED
                || !towards
                || self.hailed.insert(person.key, begun) == Some(begun)
            {
                continue;
            }
            if self.answer.is_none() && self.chance.pick(8) > 0 {
                let wait = self.chance.between(0.35, 1.0);
                self.answer = Some((wait, *person, kind));
            }
        }
    }

    /// Answers a gesture after a moment of thought.
    fn respond(&mut self, now: &Now) {
        let Some((wait, person, kind)) = self.answer else {
            return;
        };
        if wait > 0.0 {
            self.answer = Some((wait - now.dt, person, kind));
            return;
        }
        self.answer = None;
        let person = now.person(person.key).copied().unwrap_or(person);
        let quiet = self.age - self.shown > ANSWERS;
        let nod = (now.free && quiet && self.chance.pick(2) == 0).then_some(GestureKind::ThumbUp);
        let face = Whim::Person(person.key, person.eyes);
        let step = match kind {
            GestureKind::YourNumber => {
                // The back to them, for as long as it takes to read it.
                let away = character::eye(now.at) * 2.0 - person.eyes;
                Step::here(Whim::At(away), self.chance.between(2.5, 4.0))
            }
            GestureKind::Stop => Step::here(face, self.chance.between(2.0, 3.5)),
            GestureKind::ComeHere | GestureKind::Help => {
                let near = |cell: Cell| {
                    let far = cell.world_center().distance(person.eyes.with_y(0.0));
                    (0.9..2.0).contains(&far)
                };
                let Some(route) = now.route(now.at, near) else {
                    return;
                };
                Step {
                    route,
                    ..Step::here(face, self.chance.between(1.5, 3.0)).showing(nod)
                }
            }
            GestureKind::Point => {
                let (yaw, eyes) = (person.look.x, person.eyes);
                let there = eyes + Quat::from_rotation_y(yaw) * Vec3::NEG_Z * 8.0;
                Step::here(Whim::At(there), self.chance.between(0.9, 1.8))
            }
            // A thumb for a thumb, but not for ever.
            GestureKind::ThumbUp if self.age - self.shown < 8.0 => return,
            _ if nod.is_none() => return,
            _ => Step::here(face, self.chance.between(0.9, 1.6)).showing(nod),
        };
        self.at_once(step);
    }

    fn feel_watched(&mut self, now: &Now) {
        let eye = character::eye(now.at);
        let watcher = now.people.iter().find(|person| {
            let to = eye - person.eyes;
            let look = Quat::from_rotation_y(person.look.x) * Vec3::NEG_Z;
            to.length() < HAILED && look.angle_between(to.with_y(0.0)) < WATCHING
        });
        let Some(watcher) = watcher else {
            self.watched = (self.watched - now.dt * 0.5).max(0.0);
            return;
        };
        self.watched += now.dt;
        let patience = 9.0 - 5.0 * self.temper.careful;
        if self.watched < patience || self.age < self.wary || now.busy || now.late {
            return;
        }
        self.watched = 0.0;
        self.wary = self.age + self.chance.between(20.0, 45.0);
        if self.chance.pick(4) > 0 {
            let whim = Whim::Person(watcher.key, watcher.eyes);
            let seconds = self.chance.between(0.8, 2.0);
            self.at_once(Step::here(whim, seconds));
            self.uneasy = self.happens(self.temper.careful);
        }
    }

    /// What comes to mind without any reason from outside.
    fn think(&mut self, now: &Now) {
        let skill = self.temper.skill;
        if self.age > self.doubt
            && let Some(steer) = now.steer
            && steer.bends
            && steer.left > 5.0
        {
            self.doubt = self.age + self.chance.between(8.0, 20.0);
            if self.happens(skill.of(0.8, 0.3, 0.08) * self.green()) {
                let ahead = aim(now.at, steer.ahead).x;
                let seconds = self.chance.between(0.8, 1.9);
                self.push(Step::here(Whim::Doubt(ahead), seconds));
                return;
            }
        }
        if self.age < self.company {
            return;
        }
        let eye = character::eye(now.at);
        let Some(&person) = (now.nearest()).filter(|p| (1.0..9.0).contains(&p.eyes.distance(eye)))
        else {
            return;
        };
        let pause = self.chance.between(18.0, 45.0);
        self.company = self.age + pause / (0.5 + self.temper.social);
        let face = Whim::Person(person.key, person.eyes);
        let speaks = now.free && self.age - self.shown > TALKATIVE;
        let watch = Step::here(face, self.chance.between(1.2, 3.5));
        let roll = self.chance.between(0.0, 1.0);
        let (follows, watches) = skill.of((0.35, 0.6), (0.12, 0.4), (0.04, 0.2));
        if roll < follows {
            let seconds = self.chance.between(4.0, 10.0);
            self.push(Step::here(Whim::Follow(person.key, person.eyes), seconds));
        } else if roll < watches || !speaks {
            self.push(watch);
        } else {
            let kind = match self.chance.pick(6) {
                0 if self.temper.careful > 0.5 => GestureKind::YourNumber,
                1 => skill.of(
                    GestureKind::Help,
                    GestureKind::ComeHere,
                    GestureKind::ComeHere,
                ),
                2 | 3 if skill != Skill::Novice && now.steer.is_some() => {
                    // Shows the way it goes itself.
                    self.push(Step::here(face, 0.6));
                    let ahead = now.steer.map_or(eye, |steer| steer.ahead);
                    let way = (ahead - now.at).with_y(0.0).normalize_or_zero();
                    let point = Step::here(Whim::At(eye + way * 8.0), 2.0);
                    self.push(point.showing(Some(GestureKind::Point)));
                    return;
                }
                4 if skill == Skill::Expert => GestureKind::GoAhead,
                _ => GestureKind::ThumbUp,
            };
            let waits = match kind {
                GestureKind::ThumbUp | GestureKind::GoAhead => 1.4,
                _ => self.chance.between(3.0, 4.5),
            };
            self.push(Step::here(face, waits).showing(Some(kind)));
        }
    }

    /// One tick of a step; no wish when it is over.
    fn follow(&mut self, now: &Now, mut step: Step) -> (Step, Option<Intent>) {
        if let Whim::Follow(key, last) = &mut step.whim {
            self.reroute -= now.dt;
            self.spent += now.dt;
            let seen = now.person(*key).map(|person| person.eyes);
            *last = seen.unwrap_or(*last);
            let far = last.distance(character::eye(now.at));
            if self.spent > step.seconds || (seen.is_none() && far < 2.5) || far > 14.0 {
                return (step, None);
            }
            if far < 2.2 {
                step.route.clear();
            } else if self.reroute <= 0.0 {
                self.reroute = 0.7;
                let floor = last.with_y(0.0);
                let near = |cell: Cell| cell.world_center().distance(floor) < 1.9;
                step.route = now.route(now.at, near).unwrap_or_default();
            }
        }
        let others: Vec<Vec3> = now.people.iter().map(|person| person.eyes).collect();
        if let Some(steer) = Steer::along(&mut step.route, now.at) {
            if now.at.distance(self.anchor.0) > 0.4 {
                self.anchor = (now.at, 0.0);
            }
            self.anchor.1 += now.dt;
            if self.anchor.1 > STUCK {
                return (step, None);
            }
            let habits = &mut self.habits;
            let wish = habits.wish(now.at, now.look, Some(steer), &others, now.may_run, now.dt);
            let now = Now {
                steer: Some(steer),
                ..*now
            };
            return (step, Some(self.give_way(&now, wish)));
        }
        if !matches!(step.whim, Whim::Follow(..)) {
            self.spent += now.dt;
        }
        if self.spent > step.seconds {
            return (step, None);
        }
        let stand = |look: Vec2| Some(moving(Vec3::ZERO, look));
        let wish = match &mut step.whim {
            Whim::Around => {
                let habits = &mut self.habits;
                Some(habits.wish(now.at, now.look, None, &others, false, now.dt))
            }
            Whim::Doubt(yaw) => {
                let side = if self.spent < step.seconds * 0.5 {
                    0.9
                } else {
                    -0.9
                };
                stand(Vec2::new(*yaw + side, -0.05))
            }
            Whim::At(point) => stand(aim(now.at, *point)),
            Whim::Person(key, last) | Whim::Follow(key, last) => {
                if let Some(person) = now.person(*key) {
                    *last = person.eyes;
                }
                stand(aim(now.at, *last))
            }
        };
        // Once the look is there.
        if self.spent > 0.45
            && let Some(kind) = step.show.take()
            && now.free
        {
            self.shown = self.age;
            self.show = Some(kind);
        }
        (step, wish)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempers_repeat_and_all_skills_occur() {
        let tempers: Vec<Temper> = (0..300).map(Temper::new).collect();
        for skill in Skill::ALL {
            let count = tempers.iter().filter(|t| t.skill == skill).count();
            assert!((70..130).contains(&count), "{skill:?}: {count}");
        }
        assert_eq!(tempers[7], Temper::new(7));
        assert_eq!(Skill::from_code("expert"), Some(Skill::Expert));
        assert_eq!(Skill::from_code("genius"), None);
    }

    #[test]
    fn a_novice_knows_two_rooms_and_an_expert_all() {
        let knows = |skill| Nature::of(Temper::of(skill, 1), 1).knows();
        assert_eq!(knows(Skill::Novice), 2);
        assert_eq!(knows(Skill::Ordinary), 6);
        assert_eq!(knows(Skill::Expert), 12);
    }
}
