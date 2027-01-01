//! Rules of the tasks: who may take, put and use what, and what comes of it; since stage 6
//! also the screen on the arm, where a finished task is confirmed, and the points of the day.
//!
//! [`Shift`] is plain data without Bevy systems. Once a tick it is told where everybody stands,
//! looks and which keys are down ([`Person`]); everything else is decided here:
//! - the thing under the sight is found on the server: within [`REACH`] and with no wall between;
//! - an item or a step belongs to one employee's task, nobody else can do it (D08);
//! - people are served one after another, so of two presses in the same tick one wins and the
//!   other is refused without any effect;
//! - since stage 7 a doppelganger may move other people's things about, never for good: see
//!   [`Shift::sabotage`]; since stage 9 the day says how far it may go ([`Rights`]), and
//!   everything it spoils can be done again;
//! - without electricity some workplaces rest until the generators are repaired;
//! - since stage 10 all of them make the serum together: see [`serum`].

use doppely::character;
use doppely::day::{self, Doing, ESCAPE_DAY, OwnResult, Stance, TeamResult};
use doppely::map::stations::{Station, StationKind, room};
use doppely::map::world::{Level, Owner, WorldDescription, world_point};
use doppely::work::*;
use rand::seq::{IndexedRandom, SliceRandom};
use rand::{Rng, SeedableRng, rngs::StdRng};

use super::*;

mod serum;

pub use serum::Serum;
use serum::{Bench, TEAM};

/// Around a thing this much counts as aiming at it, metres.
const AIM: f32 = 0.04;
/// Parcels and canisters on one shelf: three boards of three.
const SHELF_PLACES: usize = 9;
/// Vials a tray shows; more lie on top of each other.
const TRAY_PLACES: usize = 20;
/// Why a workplace rests.
const NO_POWER: &str = "No electricity: the generators have to be repaired";
/// How far aside of the look somebody may stand to be struck, radians.
const BLOW_ASIDE: f32 = 0.8;

/// One body at one tick.
#[derive(Clone, Copy, Debug)]
pub struct Person {
    pub id: u32,
    /// Centre of the body, as in `Position`.
    pub at: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub acts: Acts,
}

/// What somebody may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rights {
    /// Only the things of the own tasks.
    Employee,
    /// Doppelganger: no tasks or quota. How far it may go, see [`day::power`].
    Doppelganger(u8),
}

impl Rights {
    fn employee(self) -> bool {
        self == Self::Employee
    }

    /// Whether this is a doppelganger allowed that much.
    fn may(self, power: u8) -> bool {
        matches!(self, Self::Doppelganger(own) if own >= power)
    }
}

/// How a day begins.
#[derive(Clone, Copy, Debug, Default)]
pub struct Morning<'a> {
    /// Of the week, from 1.
    pub day: u8,
    pub employees: &'a [u32],
    pub doppelganger: Option<u32>,
    /// There is no electricity.
    pub dark: bool,
    /// Funds of the days before.
    pub funds: Option<&'a HashMap<u32, u16>>,
    /// How far the serum is; `None` in a match of one day.
    pub serum: Option<Serum>,
}

struct Worker {
    id: u32,
    rights: Rights,
    jobs: Vec<Job>,
    /// Items by slot; the crate is never here.
    slots: [Option<u16>; SLOTS],
    selected: usize,
    /// Crate in both arms.
    arms: Option<u16>,
    before: Acts,
    /// What E is held for and the tick it began.
    hold: Option<(Deed, u32)>,
    notice: (u32, String),
    hint: String,
    progress: Option<u8>,
    /// The arm with the device is up.
    screen: bool,
    /// Doppelganger: the thing carried and since which tick,
    carry: Option<(u16, u32)>,
    /// when the last one left the hands,
    put: Option<u32>,
    /// and every thing taken so far, once per taking.
    moved: Vec<u16>,
    /// How often it spoiled somebody's work,
    spoils: usize,
    /// when it struck last and how often in all.
    struck: Option<u32>,
    blows: u8,
    /// Short uses of a workplace, and things taken off the floor or put on it.
    presses: u8,
    grabs: u8,
    /// Struck once; struck twice.
    torn: bool,
    out: bool,
    /// Hit by the serum; the body stays until the evening.
    dead: bool,
    /// Ticks spent on the present repair, and repairs brought to an end.
    helped: u32,
    repairs: u16,
    /// Funds of the days before.
    funds: u16,
    /// Tasks confirmed after the own quota had been reached.
    extra: u16,
    result: Option<OwnResult>,
}

struct Job {
    state: WorkState,
    work: Work,
}

enum Work {
    /// Stations and the place on the shelf kept for the parcel.
    Deliver {
        item: u16,
        from: usize,
        to: usize,
        place: Vec3,
    },
    Haul {
        item: u16,
        from: usize,
        to: usize,
    },
    Refuel {
        item: u16,
    },
    Switches {
        order: [u8; 4],
        on: u8,
        panel: Option<usize>,
    },
    /// Vials still on the shelf.
    Sort {
        left: Vec<Sign>,
    },
    Research {
        round: u8,
        phase: Phase,
    },
    Observe,
    /// Places of the dial.
    Tune {
        at: u8,
        mark: u8,
    },
    Mix([Flask; FLASKS]),
}

/// Per cent of the flask.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Flask {
    level: f32,
    line: u8,
    done: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Sample,
    Analysing,
    Reagent(Sign),
}

impl Work {
    fn kind(&self) -> WorkKind {
        match self {
            Self::Deliver { .. } => WorkKind::Deliver,
            Self::Haul { .. } => WorkKind::Haul,
            Self::Refuel { .. } | Self::Switches { .. } => WorkKind::Generator,
            Self::Sort { .. } => WorkKind::Sort,
            Self::Research { .. } => WorkKind::Research,
            Self::Observe => WorkKind::Observe,
            Self::Tune { .. } => WorkKind::Tune,
            Self::Mix(_) => WorkKind::Mix,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Thing {
    id: u16,
    kind: ItemKind,
    /// Employee whose task it belongs to.
    owner: u32,
    place: Place,
    /// Where it had to get to: it stays there.
    fixed: bool,
    /// Room of the floor it was last picked up from.
    seen: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Shelf {
        at: Vec3,
        yaw: f32,
    },
    Floor {
        at: Vec3,
        yaw: f32,
    },
    Tray {
        sign: Sign,
        at: Vec3,
    },
    /// In somebody's slot or arms: in the hands or out of sight.
    Carried,
}

impl Thing {
    /// On the floor or a low shelf.
    fn low(&self) -> bool {
        self.item().is_some_and(|item| item.at.y < 0.4)
    }

    fn item(&self) -> Option<Item> {
        let (at, yaw) = match self.place {
            Place::Shelf { at, yaw } | Place::Floor { at, yaw } => (at, yaw),
            Place::Tray { at, .. } => (at, 0.0),
            Place::Carried => return None,
        };
        Some(Item {
            id: self.id,
            kind: self.kind,
            at,
            yaw,
        })
    }
}

/// A generator, panel, analyser, radio or table with flasks. One person at a time. The capsule
/// is among them only to be shown.
struct Machine {
    station: usize,
    user: Option<u32>,
    shows: Shows,
    since: u32,
}

/// What can be under the sight.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Thing(u16),
    Tray(Sign),
    /// Station and lever from the left.
    Lever(usize, u8),
    Rack,
    Bottle(Sign),
    /// Station and whether it is the right one of the two.
    Button(usize, bool),
    /// Station and the number of the flask from the left.
    Flask(usize, usize),
    Station(usize),
}

/// What pressing E would do.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Deed {
    Take(u16),
    Deliver,
    SetDown,
    TakeVial,
    PutVial(Sign),
    Refuel(usize),
    Switch(usize, u8),
    Insert(usize),
    Give(usize, Sign),
    TakeSample,
    TakeReagent(Sign),
    Read(usize),
    Turn(usize, bool),
    Pour(usize, usize),
    Repair(usize),
    /// The doppelganger: vials off the table, a sample in an analyser, a flask, the generators.
    Sweep,
    Smash(usize),
    Spoil,
    Break(usize),
    /// The common work on the serum: from the capsule or the rack,
    TakeProbe,
    PutProbe,
    Fill(usize),
    /// E moves the needle while the rack is under the sight.
    Steady(usize),
    /// flasks into the centrifuge, the dose into the injector.
    Load(usize),
    Draw,
    Spill,
    /// The player with this number.
    Inject(u32),
}

impl Deed {
    /// E has to be held for it.
    fn long(self) -> bool {
        matches!(
            self,
            Self::Refuel(_)
                | Self::Read(_)
                | Self::Pour(..)
                | Self::Repair(_)
                | Self::Break(_)
                | Self::Inject(_)
        ) || self.at_serum()
    }

    /// Held at the serum rack or the centrifuge.
    fn at_serum(self) -> bool {
        matches!(self, Self::Fill(_) | Self::Steady(_) | Self::Load(_))
    }
}

type Refused = String;

pub struct Shift {
    stations: Vec<Station>,
    /// Things are not put into it.
    furniture: Vec<Station>,
    walls: Vec<(Vec3, Vec3)>,
    /// Floor of the rooms.
    floors: Vec<(u8, Vec3, Vec3)>,
    workers: Vec<Worker>,
    things: Vec<Thing>,
    machines: Vec<Machine>,
    /// Numbers for new things in a random order: one after another they would tell whose they are.
    numbers: Vec<u16>,
    rng: StdRng,
    /// Confirmed points of those who left, and what of the quota stays with them.
    gone: (u16, u16),
    day: u8,
    /// Work done on the repair while there is no electricity, ticks.
    dark: Option<u32>,
    /// The generators were broken on purpose today.
    broken: bool,
    /// Where everybody was at the last tick, for the reach of a blow.
    people: Vec<Person>,
    /// Struck down since the last [`Self::take_out`].
    outs: Vec<u32>,
    /// Hit by the serum since the last [`Self::take_downs`].
    downs: Vec<u32>,
    /// An employee it hit has left the game.
    serum: Option<Serum>,
    bench: Bench,
    /// Ticks since the morning.
    age: u32,
    over: bool,
}

impl Shift {
    /// The fourth day.
    #[cfg(test)]
    pub fn new(world: &WorldDescription, employees: &[u32], seed: u64) -> Self {
        let morning = Morning {
            day: day::SINGLE_DAY,
            employees,
            ..default()
        };
        Self::begin_day(world, &morning, seed)
    }

    /// Hands every employee the tasks of the day, each in a random order and variant.
    pub fn begin_day(world: &WorldDescription, morning: &Morning, seed: u64) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut numbers: Vec<u16> = (0..10_000).collect();
        numbers.shuffle(&mut rng);
        let machines = world.stations.iter().enumerate().filter(|(_, s)| {
            use StationKind::*;
            matches!(
                s.kind,
                Generator
                    | Panel
                    | Analyzer
                    | Console
                    | MixTable
                    | Capsule
                    | SerumRack
                    | Centrifuge
            )
        });
        let mut shift = Self {
            machines: machines
                .map(|(station, _)| Machine {
                    station,
                    user: None,
                    shows: Shows::Idle,
                    since: 0,
                })
                .collect(),
            stations: world.stations.clone(),
            furniture: world.furniture.clone(),
            floors: (world.slabs.iter())
                .filter_map(|s| match (s.level, s.owner) {
                    (Level::Floor, Owner::Room(id)) => Some((
                        id,
                        world_point(s.x0 as i64, 0, s.y0 as i64),
                        world_point(s.x1 as i64, 0, s.y1 as i64),
                    )),
                    _ => None,
                })
                .collect(),
            walls: world
                .pieces
                .iter()
                .map(|p| {
                    let r = p.footprint();
                    (
                        world_point(r.x0, p.bottom as i64, r.y0),
                        world_point(r.x1, p.top as i64, r.y1),
                    )
                })
                .collect(),
            workers: Vec::new(),
            things: Vec::new(),
            numbers,
            rng,
            gone: (0, 0),
            day: morning.day,
            dark: None,
            broken: false,
            people: Vec::new(),
            outs: Vec::new(),
            downs: Vec::new(),
            serum: None,
            bench: Bench::default(),
            age: 0,
            over: false,
        };
        for machine in &mut shift.machines {
            machine.shows = machine.idle(&shift.stations, morning.day);
        }
        if morning.dark {
            shift.black_out();
        }
        let mut people = morning.employees.to_vec();
        people.shuffle(&mut shift.rng);
        let mut shelves: Vec<(usize, Vec<Vec3>)> = shift
            .all(StationKind::Shelf)
            .into_iter()
            .map(|s| (s, shift.shelf_places(s)))
            .collect();
        let mut fuel = shift
            .all(StationKind::FuelShelf)
            .first()
            .map(|&s| (s, shift.shelf_places(s)));
        let mut crates = shift.all(StationKind::CrateSpot);
        let mut zones = shift.all(StationKind::DropZone);
        for list in [&mut crates, &mut zones] {
            list.shuffle(&mut shift.rng);
        }
        for id in people {
            let mut jobs = Vec::new();
            let haul = !crates.is_empty() && !zones.is_empty();
            let desired = match morning.day {
                1 => 3,
                2..=6 => 5,
                _ => 0,
            };
            let mut candidates = assignment(morning.day, haul, &mut shift.rng);
            // Reserve real resources only when a job is created. If a limited physical
            // parcel/crate cannot be placed, fill the slot with another eligible kind.
            let mut substitutes = match morning.day {
                1 => vec![WorkKind::Tune, WorkKind::Sort],
                2 => vec![
                    WorkKind::Deliver,
                    WorkKind::Haul,
                    WorkKind::Generator,
                    WorkKind::Sort,
                    WorkKind::Tune,
                    WorkKind::Observe,
                ],
                3..=6 => vec![
                    WorkKind::Deliver,
                    WorkKind::Haul,
                    WorkKind::Generator,
                    WorkKind::Sort,
                    WorkKind::Tune,
                    WorkKind::Research,
                    WorkKind::Mix,
                ],
                _ => Vec::new(),
            };
            substitutes.shuffle(&mut shift.rng);
            for kind in substitutes {
                if !candidates.contains(&kind) {
                    candidates.push(kind);
                }
            }
            for kind in candidates {
                if jobs.len() >= desired {
                    break;
                }
                jobs.extend(match kind {
                    WorkKind::Deliver => shift.plan_parcel(id, &mut shelves),
                    WorkKind::Haul => (crates.pop().zip(zones.pop())).map(|(from, to)| {
                        let s = shift.stations[from];
                        let place = Place::Floor {
                            at: s.spots()[0],
                            yaw: s.yaw(),
                        };
                        let item = shift.create(ItemKind::Crate, id, place);
                        Work::Haul { item, from, to }
                    }),
                    WorkKind::Generator => {
                        // On the first day they have to be switched on.
                        let refuel = morning.day > 1 && shift.rng.random::<bool>();
                        Some(shift.plan_generator(id, fuel.as_mut().filter(|_| refuel)))
                    }
                    WorkKind::Sort => {
                        let mut left = Sign::ALL.repeat(VIALS_PER_SIGN);
                        left.shuffle(&mut shift.rng);
                        Some(Work::Sort { left })
                    }
                    WorkKind::Research => Some(Work::Research {
                        round: 1,
                        phase: Phase::Sample,
                    }),
                    WorkKind::Observe => Some(Work::Observe),
                    WorkKind::Tune => {
                        let at = shift.rng.random_range(0..DIAL);
                        let far: Vec<u8> = (0..DIAL).filter(|m| m.abs_diff(at) >= 3).collect();
                        let mark = *far.choose(&mut shift.rng).unwrap_or(&0);
                        Some(Work::Tune { at, mark })
                    }
                    WorkKind::Mix => Some(Work::Mix(std::array::from_fn(|_| Flask {
                        level: 0.0,
                        line: shift.rng.random_range(55..=85),
                        done: false,
                    }))),
                });
            }
            jobs.shuffle(&mut shift.rng);
            let funds = morning.funds.and_then(|funds| funds.get(&id));
            shift.add(id, Rights::Employee, jobs);
            if let Some(worker) = shift.workers.last_mut() {
                worker.funds = funds.copied().unwrap_or_default();
            }
        }
        if let (Some(id), Some(power)) = (morning.doppelganger, day::power(morning.day)) {
            shift.add(id, Rights::Doppelganger(power), Vec::new());
        }
        if let Some(serum) = morning.serum {
            shift.open_serum(serum);
        }
        shift
    }

    fn plan_generator(&mut self, id: u32, fuel: Option<&mut (usize, Vec<Vec3>)>) -> Work {
        if let Some((station, places)) = fuel
            && !places.is_empty()
        {
            let at = places.swap_remove(self.rng.random_range(0..places.len()));
            let yaw = self.stations[*station].yaw();
            let item = self.create(ItemKind::Canister, id, Place::Shelf { at, yaw });
            return Work::Refuel { item };
        }
        let mut order = [0, 1, 2, 3];
        order.shuffle(&mut self.rng);
        Work::Switches {
            order,
            on: 0,
            panel: None,
        }
    }

    fn add(&mut self, id: u32, rights: Rights, works: Vec<Work>) {
        self.workers.push(Worker {
            id,
            rights,
            jobs: works
                .into_iter()
                .map(|work| Job {
                    state: WorkState::Assigned,
                    work,
                })
                .collect(),
            slots: [None; SLOTS],
            selected: 0,
            arms: None,
            before: Acts::default(),
            hold: None,
            notice: default(),
            hint: String::new(),
            progress: None,
            screen: false,
            carry: None,
            put: None,
            moved: Vec::new(),
            spoils: 0,
            struck: None,
            blows: 0,
            presses: 0,
            grabs: 0,
            torn: false,
            out: false,
            dead: false,
            helped: 0,
            repairs: 0,
            funds: 0,
            extra: 0,
            result: None,
        });
    }

    fn plan_parcel(&mut self, id: u32, shelves: &mut [(usize, Vec<Vec3>)]) -> Option<Work> {
        let mut pair: Vec<usize> = (0..shelves.len())
            .filter(|&i| !shelves[i].1.is_empty())
            .collect();
        pair.shuffle(&mut self.rng);
        let [a, b, ..] = pair[..] else {
            return None;
        };
        let [(from, start), (to, place)] = [a, b].map(|i| {
            let (station, places) = &mut shelves[i];
            let place = places.swap_remove(self.rng.random_range(0..places.len()));
            (*station, place)
        });
        let yaw = self.stations[from].yaw();
        let item = self.create(ItemKind::Parcel, id, Place::Shelf { at: start, yaw });
        Some(Work::Deliver {
            item,
            from,
            to,
            place,
        })
    }

    fn all(&self, kind: StationKind) -> Vec<usize> {
        (0..self.stations.len())
            .filter(|&i| self.stations[i].kind == kind)
            .collect()
    }

    fn shelf_places(&self, station: usize) -> Vec<Vec3> {
        (0..SHELF_PLACES)
            .map(|i| {
                let right = (i % 3) as f32 * 0.38 - 0.38;
                let up = [0.4, 0.95, 1.5][i / 3];
                self.stations[station].point(right, 0.28, up)
            })
            .collect()
    }

    fn create(&mut self, kind: ItemKind, owner: u32, place: Place) -> u16 {
        let id = self.numbers.pop().unwrap_or_default();
        self.things.push(Thing {
            id,
            kind,
            owner,
            place,
            fixed: false,
            seen: None,
        });
        id
    }

    /// The number is free again, but comes last.
    fn destroy(&mut self, id: u16) {
        self.things.retain(|thing| thing.id != id);
        self.numbers.insert(0, id);
        for worker in &mut self.workers {
            worker.slots.iter_mut().for_each(|slot| {
                slot.take_if(|held| *held == id);
            });
            worker.arms.take_if(|held| *held == id);
        }
    }

    pub fn finished(&self, id: u16) -> bool {
        self.thing(id).is_some_and(|thing| thing.fixed)
    }

    fn thing(&self, id: u16) -> Option<&Thing> {
        self.things.iter().find(|thing| thing.id == id)
    }

    fn place(&mut self, id: u16, place: Place) {
        if let Some(thing) = self.things.iter_mut().find(|thing| thing.id == id) {
            thing.place = place;
        }
    }

    /// The player is gone: so are their tasks and things, and the machine they used is free.
    pub fn leave(&mut self, id: u32, at: Vec3) {
        let Some(index) = self.workers.iter().position(|worker| worker.id == id) else {
            return;
        };
        if self.workers[index].dead {
            // Hit by the serum: everything stays as it is until the evening. That their things
            // vanish would tell that they had some, as only employees do.
            return;
        }
        // The points stay with the team, and nobody else has to make up for the missing ones.
        let points = self.workers[index].points();
        let quota = self.workers[index].quota(self.day);
        if self.workers[index].rights.employee() {
            self.gone.0 += points;
            self.gone.1 += points.min(quota);
        }
        let gone = self.workers.remove(index);
        let floor = at.with_y(0.0);
        for item in gone.slots.into_iter().flatten().chain(gone.arms) {
            self.place(
                item,
                Place::Floor {
                    at: floor,
                    yaw: 0.0,
                },
            );
        }
        let own: Vec<u16> = (self.things.iter())
            .filter(|thing| thing.owner == id)
            .map(|thing| thing.id)
            .collect();
        for item in own {
            self.destroy(item);
        }
        for m in 0..self.machines.len() {
            if self.machines[m].user == Some(id) {
                self.release(m);
            }
        }
    }

    /// The machine is free and shows nothing of the last user.
    fn release(&mut self, m: usize) {
        self.machines[m].user = None;
        self.machines[m].shows = self.machines[m].idle(&self.stations, self.day);
        if self.dark.is_some() && self.kind_of(m) == StationKind::Generator {
            self.machines[m].shows = Shows::Broken;
        }
        self.show_serum();
    }

    fn kind_of(&self, m: usize) -> StationKind {
        self.stations[self.machines[m].station].kind
    }

    /// The generators stand still until somebody repairs them.
    fn black_out(&mut self) {
        self.dark = Some(0);
        for m in 0..self.machines.len() {
            if self.kind_of(m) == StationKind::Generator {
                self.release(m);
            }
        }
        for worker in &mut self.workers {
            worker.helped = 0;
        }
    }

    /// One tick. People are served in a turning order: nobody is always the first.
    pub fn tick(&mut self, people: &[Person], tick: u32) {
        if self.over {
            return;
        }
        self.age += 1;
        self.run_machines(people, tick);
        self.run_serum();
        self.people.clear();
        self.people.extend_from_slice(people);
        for i in 0..people.len() {
            let person = &people[(i + tick as usize) % people.len()];
            if let Some(index) = self.workers.iter().position(|w| w.id == person.id) {
                self.act(index, person, tick);
                self.sabotage(index, person, tick);
            }
        }
    }

    fn act(&mut self, w: usize, person: &Person, tick: u32) {
        if self.workers[w].lost() {
            return;
        }
        // A doppelganger has to carry the injector where everybody sees it.
        let shown = !self.workers[w].rights.employee() && self.holds(w, self.bench.injector);
        let worker = &mut self.workers[w];
        let pressed = person.acts.since(worker.before);
        worker.before = person.acts;
        if pressed.has(Acts::SCREEN) && worker.hold.is_none() {
            if worker.arms.is_some() {
                self.tell(w, "Your hands are full: G puts the crate down".into());
                return;
            }
            worker.screen = !worker.screen;
        }
        if worker.screen {
            // Things wait until the arm is down again.
            if pressed.has(Acts::INTERACT) {
                self.confirm(w);
            }
            return;
        }
        if worker.arms.is_none() && worker.hold.is_none() && !shown {
            for (slot, key) in Acts::SLOT.into_iter().enumerate() {
                if pressed.has(key) {
                    worker.selected = slot;
                }
            }
        }
        if let Some((deed, since)) = worker.hold {
            self.go_on(w, deed, since, person, tick);
        } else if pressed.has(Acts::DROP) {
            self.drop(w, person);
        } else if pressed.has(Acts::INTERACT)
            && let Some(victim) = self.victim(w, person)
        {
            self.strike(w, victim, tick);
        } else if pressed.has(Acts::INTERACT)
            && let Some(patient) = self.patient(w, person)
        {
            let id = self.workers[patient].id;
            self.workers[w].hold = Some((Deed::Inject(id), tick));
            self.tell(patient, "Somebody is injecting you: get away!".into());
        } else if pressed.has(Acts::INTERACT) {
            match self.sight(w, person, tick) {
                Some(Ok(deed)) => self.perform(w, deed, tick),
                Some(Err(why)) => self.tell(w, why),
                None => {}
            }
        }
    }

    /// A doppelganger keeps nothing: what was taken is put down after a while.
    fn sabotage(&mut self, w: usize, person: &Person, tick: u32) {
        let Some((item, since)) = self.workers[w].carry else {
            return;
        };
        if self.holds(w, item) {
            if tick.wrapping_sub(since) < CARRY_TICKS {
                return;
            }
            if let Some(kind) = self.thing(item).map(|thing| thing.kind) {
                self.put_down(w, item, person);
                self.tell(w, format!("Time is up: you put the {} down", kind.text()));
            }
        }
        let worker = &mut self.workers[w];
        (worker.carry, worker.put) = (None, Some(tick));
    }

    /// Whoever stands at a machine keeps it, with limits.
    fn run_machines(&mut self, people: &[Person], tick: u32) {
        for m in 0..self.machines.len() {
            let Machine {
                station,
                user,
                shows,
                since,
            } = self.machines[m];
            if user.is_none() {
                continue;
            }
            if self.dark.is_some() && self.electric(station) {
                // Time stands still there.
                self.machines[m].since = since.wrapping_add(1);
                continue;
            }
            if user == Some(TEAM) {
                self.run_analysis(m, tick);
                continue;
            }
            let Some(w) = (self.workers.iter()).position(|worker| Some(worker.id) == user) else {
                continue;
            };
            let waited = tick.wrapping_sub(since);
            match (self.stations[station].kind, shows) {
                (kind @ (StationKind::Panel | StationKind::Console), _) => {
                    let panel = self.stations[station].point(0.0, 0.0, 0.0);
                    let near = people
                        .iter()
                        .any(|p| p.id == self.workers[w].id && flat(p.at, panel) <= PANEL_LEAVE);
                    if !near || waited >= PANEL_IDLE_TICKS {
                        self.release(m);
                        if kind == StationKind::Panel
                            && let Some(Work::Switches { on, panel, .. }) =
                                self.work(w, WorkKind::Generator)
                        {
                            (*on, *panel) = (0, None);
                            let why = if near {
                                "Too slow"
                            } else {
                                "You left the panel"
                            };
                            self.tell(w, format!("{why}: the switches went back"));
                        }
                    }
                }
                (StationKind::Analyzer, Shows::Busy) if waited >= ANALYSIS_TICKS => {
                    let sign = *Sign::ALL.choose(&mut self.rng).expect("three signs");
                    self.machines[m].shows = Shows::Wants(sign);
                    self.machines[m].since = tick;
                    if let Some(Work::Research { phase, .. }) = self.work(w, WorkKind::Research) {
                        *phase = Phase::Reagent(sign);
                    }
                    self.tell(w, format!("Analysis finished: {} reagent", sign.text()));
                }
                (StationKind::Analyzer, Shows::Wants(_)) if waited >= ABANDONED_TICKS => {
                    self.end_round(w, m);
                    self.tell(
                        w,
                        "The sample is spoiled: nobody came. Take a new one".into(),
                    );
                }
                _ => {}
            }
        }
    }

    fn work(&mut self, w: usize, kind: WorkKind) -> Option<&mut Work> {
        self.workers[w]
            .jobs
            .iter_mut()
            .find(|job| job.state.open() && job.work.kind() == kind)
            .map(|job| &mut job.work)
    }

    fn open_work(&self, w: usize, kind: WorkKind) -> Option<&Work> {
        self.workers[w]
            .jobs
            .iter()
            .find(|job| job.state.open() && job.work.kind() == kind)
            .map(|job| &job.work)
    }

    /// Whatever the hands hold: the crate or the thing of the selected slot.
    fn held(&self, w: usize) -> Option<&Thing> {
        let worker = &self.workers[w];
        let id = worker.arms.or(worker.slots[worker.selected])?;
        self.thing(id)
    }

    /// Own things of these kinds, wherever they are.
    fn own(&self, w: usize, fits: impl Fn(ItemKind) -> bool) -> impl Iterator<Item = &Thing> {
        let id = self.workers[w].id;
        (self.things.iter()).filter(move |thing| thing.owner == id && fits(thing.kind))
    }

    /// In one of the slots or in the arms of this worker.
    fn holds(&self, w: usize, item: u16) -> bool {
        let worker = &self.workers[w];
        worker.arms == Some(item) || worker.slots.contains(&Some(item))
    }

    fn carries_sample(&self, w: usize) -> bool {
        self.own(w, |kind| kind == ItemKind::Sample)
            .any(|thing| self.holds(w, thing.id))
    }

    // ---- What is under the sight -------------------------------------------------------------

    /// The best aimed thing E works on; if there is none, why the best aimed one does not.
    fn sight(&self, w: usize, person: &Person, tick: u32) -> Option<Result<Deed, Refused>> {
        let (mut first, mut furniture) = (None, None);
        for target in self.aimed(person) {
            let answer = self.check(w, target, tick);
            if answer.is_ok() {
                return Some(answer);
            }
            if self.holds_things(w, target) {
                furniture.get_or_insert(answer);
            } else {
                first.get_or_insert(answer);
            }
        }
        first.or(furniture)
    }

    /// Furniture around smaller things: its name matters only where nothing else is aimed at.
    fn holds_things(&self, w: usize, target: Target) -> bool {
        use StationKind::*;
        let Target::Station(s) = target else {
            return false;
        };
        match self.stations[s].kind {
            // Whoever brings a parcel has to hear which shelf it is for.
            Shelf => self.held(w).is_none_or(|t| t.kind != ItemKind::Parcel),
            FuelShelf | SortingTable | LabTable | Panel | CrateSpot | Console | MixTable
            | InjectorStand => true,
            _ => false,
        }
    }

    /// Everything the view ray meets within reach and not behind a wall. Small things come first,
    /// by how close to their middle the sight is: at a flat angle the ray also grazes the tray or
    /// lever next to the one that is meant. Then furniture, nearest first.
    fn aimed(&self, person: &Person) -> Vec<Target> {
        let eye = character::eye(person.at);
        let way = character::look_rotation(person.yaw, person.pitch) * Vec3::NEG_Z;
        let mut hits: Vec<(bool, f32, Target)> = self
            .targets()
            .into_iter()
            .filter_map(|(target, middle, half)| {
                let pad = Vec3::splat(AIM);
                let t = ray_box(eye, way, middle - half - pad, middle + half + pad)?;
                let point = eye + way * t;
                let clear = flat(person.at, point) <= REACH
                    && !self.walls.iter().any(|&(min, max)| {
                        ray_box(eye, way, min, max).is_some_and(|wall| wall < t)
                    });
                let furniture = matches!(target, Target::Station(_));
                let miss = way.angle_between(middle - eye);
                clear.then_some((furniture, if furniture { t } else { miss }, target))
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        hits.into_iter().map(|(.., target)| target).collect()
    }

    /// Boxes of everything: centre and half size.
    fn targets(&self) -> Vec<(Target, Vec3, Vec3)> {
        let mut out = Vec::new();
        for thing in &self.things {
            if let Some(item) = thing.item() {
                let size = thing.kind.size();
                let side = size.x.max(size.z) / 2.0;
                let half = Vec3::new(side, size.y / 2.0, side);
                out.push((Target::Thing(thing.id), item.at + Vec3::Y * half.y, half));
            }
        }
        for (i, s) in self.stations.iter().enumerate() {
            let turned = s.direction().x != 0.0;
            let half = |x: f32, y: f32, z: f32| {
                if turned {
                    Vec3::new(z, y, x)
                } else {
                    Vec3::new(x, y, z)
                }
            };
            let spots = s.spots();
            match s.kind {
                StationKind::SortingTable => {
                    for (sign, &at) in Sign::ALL.into_iter().zip(&spots) {
                        out.push((Target::Tray(sign), at, half(0.23, 0.08, 0.18)));
                    }
                }
                StationKind::Panel => {
                    for (lever, &at) in spots.iter().enumerate() {
                        let target = Target::Lever(i, lever as u8);
                        out.push((target, at, half(0.05, 0.1, 0.05)));
                    }
                }
                StationKind::LabTable => {
                    out.push((Target::Rack, spots[0], half(0.2, 0.08, 0.08)));
                    for (sign, &at) in Sign::ALL.into_iter().zip(&spots[1..]) {
                        out.push((Target::Bottle(sign), at, half(0.06, 0.1, 0.06)));
                    }
                }
                StationKind::Console => {
                    for (n, &at) in spots.iter().enumerate() {
                        out.push((Target::Button(i, n == 1), at, half(0.1, 0.08, 0.08)));
                    }
                }
                StationKind::MixTable => {
                    for (n, &at) in spots.iter().enumerate() {
                        out.push((Target::Flask(i, n), at, half(0.1, 0.12, 0.1)));
                    }
                }
                _ => {}
            }
            let [width, depth, height] = s.kind.size().map(|mm| mm as f32 / 1000.0);
            let middle = s.point(0.0, depth / 2.0, height / 2.0);
            let half = half(width / 2.0, height / 2.0, depth / 2.0);
            out.push((Target::Station(i), middle, half));
        }
        out
    }

    /// What E would do with the target, or why not. Changes nothing.
    fn check(&self, w: usize, target: Target, tick: u32) -> Result<Deed, Refused> {
        if self.workers[w].arms.is_some() {
            return match target {
                Target::Station(s) if self.stations[s].kind == StationKind::DropZone => {
                    match self.open_work(w, WorkKind::Haul) {
                        Some(&Work::Haul { to, .. }) if to == s => Ok(Deed::SetDown),
                        Some(&Work::Haul { to, .. }) => {
                            Err(format!("The crate belongs in {}", self.room(to)))
                        }
                        _ => Err("Not your place".into()),
                    }
                }
                _ => Err("Your hands are full: G puts the crate down".into()),
            };
        }
        let held = self.held(w).map(|thing| thing.kind);
        match target {
            Target::Thing(id) => self.check_thing(w, id, held, tick),
            Target::Tray(sign) => match held {
                // In its own tray it would count for its owner.
                Some(ItemKind::Vial(own)) if own == sign && !self.workers[w].rights.employee() => {
                    Err("Not into the tray of its colour".into())
                }
                Some(ItemKind::Vial(_)) => Ok(Deed::PutVial(sign)),
                _ => Err(format!("Tray: {}", sign.text())),
            },
            Target::Lever(s, lever) => {
                self.powered()?;
                let (order, on, panel) = match self.open_work(w, WorkKind::Generator) {
                    Some(&Work::Switches { order, on, panel }) => (order, on, panel),
                    Some(_) => {
                        return Err("Electrical panel: your task is to refuel a generator".into());
                    }
                    None => return Err(self.idle(w, WorkKind::Generator, "Electrical panel")),
                };
                let m = self.machine(s)?;
                self.free_for(w, m)?;
                if panel == Some(m) && order[..on as usize].contains(&lever) {
                    return Err("Already switched".into());
                }
                Ok(Deed::Switch(m, lever))
            }
            Target::Rack => match self.open_work(w, WorkKind::Research) {
                None => Err(self.idle(w, WorkKind::Research, "Samples")),
                Some(Work::Research {
                    phase: Phase::Sample,
                    ..
                }) => {
                    // One left somewhere is replaced, see `Deed::TakeSample`.
                    if self.carries_sample(w) {
                        return Err("You already took a sample".into());
                    }
                    self.free_slot(w).map(|_| Deed::TakeSample)
                }
                Some(_) => Err("Finish the analysis first".into()),
            },
            Target::Bottle(sign) => match self.open_work(w, WorkKind::Research) {
                // One for the serum may be taken by any employee.
                own if matches!(
                    own,
                    Some(Work::Research {
                        phase: Phase::Reagent(_),
                        ..
                    })
                ) || (self.workers[w].rights.employee() && self.team_wants()) =>
                {
                    // A reagent already taken goes back.
                    let mut own = self.own(w, |kind| matches!(kind, ItemKind::Reagent(_)));
                    if !own.any(|thing| self.holds(w, thing.id)) {
                        self.free_slot(w)?;
                    }
                    Ok(Deed::TakeReagent(sign))
                }
                Some(_) => Err(format!("Reagent, {}: no analysis needs it", sign.text())),
                None => {
                    let name = format!("Reagent, {}", sign.text());
                    Err(self.idle(w, WorkKind::Research, &name))
                }
            },
            Target::Button(s, right) => {
                self.powered()?;
                let Some(&Work::Tune { at, .. }) = self.open_work(w, WorkKind::Tune) else {
                    return Err(self.idle(w, WorkKind::Tune, "Radio"));
                };
                let m = self.machine(s)?;
                self.free_for(w, m)?;
                if at == if right { DIAL - 1 } else { 0 } {
                    return Err("The dial does not go further".into());
                }
                Ok(Deed::Turn(m, right))
            }
            Target::Flask(s, n) => {
                if self.workers[w].rights.may(2) {
                    let begun = |w: usize| {
                        matches!(self.open_work(w, WorkKind::Mix), Some(Work::Mix(flasks))
                            if flasks.iter().any(|flask| flask.level > 0.0))
                    };
                    if !(0..self.workers.len()).any(begun) {
                        return Err("Flasks: nobody has filled them yet".into());
                    }
                    return self.may_spoil(w, tick).map(|()| Deed::Spoil);
                }
                let Some(Work::Mix(flasks)) = self.open_work(w, WorkKind::Mix) else {
                    return Err(self.idle(w, WorkKind::Mix, "Flasks"));
                };
                if flasks[n].done {
                    return Err("This flask is ready".into());
                }
                let m = self.machine(s)?;
                self.free_for(w, m).map(|()| Deed::Pour(m, n))
            }
            Target::Station(s) => self.check_station(w, s, held, tick),
        }
    }

    /// Workplaces that rest without electricity.
    fn electric(&self, station: usize) -> bool {
        use StationKind::*;
        matches!(self.stations[station].kind, Panel | Analyzer | Console)
    }

    fn powered(&self) -> Result<(), Refused> {
        self.dark.map_or(Ok(()), |_| Err(NO_POWER.into()))
    }

    /// The limits on spoiling somebody's work.
    fn may_spoil(&self, w: usize, tick: u32) -> Result<(), Refused> {
        self.may_begin(w, tick)?;
        if self.workers[w].spoils >= SPOILS {
            return Err("You have spoiled enough for today".into());
        }
        Ok(())
    }

    fn check_thing(
        &self,
        w: usize,
        id: u16,
        held: Option<ItemKind>,
        tick: u32,
    ) -> Result<Deed, Refused> {
        let thing = *self.thing(id).ok_or("Nothing here")?;
        let name = thing.kind.text();
        let doppelganger = !self.workers[w].rights.employee();
        if !doppelganger && ![self.workers[w].id, TEAM].contains(&thing.owner) {
            return Err(format!("Not yours: {name}"));
        }
        if thing.fixed {
            return Err(if doppelganger {
                "Finished work cannot be undone".into()
            } else {
                format!("Already in its place: {name}")
            });
        }
        if matches!(
            (thing.place, held),
            (Place::Tray { .. }, Some(ItemKind::Vial(_)))
        ) {
            // Whoever holds a vial wants the tray under the one that lies there.
            return Err(format!("In the tray: {name}"));
        }
        if doppelganger {
            let small = matches!(
                thing.kind,
                ItemKind::Parcel | ItemKind::Canister | ItemKind::Injector(_)
            );
            let shelved = matches!(thing.place, Place::Shelf { .. });
            if !(self.workers[w].rights.may(1) || small && shelved) {
                return Err("Today you can only take small things off the shelves".into());
            }
            self.may_move(w, id, tick)?;
        }
        if thing.kind != ItemKind::Crate {
            self.free_slot(w)?;
        }
        Ok(Deed::Take(id))
    }

    /// The limits on a doppelganger taking somebody else's thing.
    fn may_move(&self, w: usize, id: u16, tick: u32) -> Result<(), Refused> {
        self.may_begin(w, tick)?;
        let moved = &self.workers[w].moved;
        if moved.iter().filter(|&&moved| moved == id).count() >= MOVES {
            return Err("You have moved this one enough".into());
        }
        Ok(())
    }

    /// Empty hands, and a pause after the last mischief.
    fn may_begin(&self, w: usize, tick: u32) -> Result<(), Refused> {
        let worker = &self.workers[w];
        if worker.arms.is_some() || worker.slots.iter().any(Option::is_some) {
            return Err("You can carry only one thing".into());
        }
        if let Some(put) = worker.put {
            let left = REST_TICKS.saturating_sub(tick.wrapping_sub(put));
            if left > 0 {
                return Err(format!("Wait {} s", left.div_ceil(TICKS_PER_SECOND)));
            }
        }
        Ok(())
    }

    fn check_station(
        &self,
        w: usize,
        s: usize,
        held: Option<ItemKind>,
        tick: u32,
    ) -> Result<Deed, Refused> {
        use StationKind::*;
        let rights = self.workers[w].rights;
        match self.stations[s].kind {
            Capsule if self.open_work(w, WorkKind::Observe).is_some() => Ok(Deed::Read(s)),
            Capsule => self.check_probe(w).unwrap_or_else(|| {
                Err(if self.day >= ESCAPE_DAY {
                    "The capsule is broken, it is empty".into()
                } else {
                    self.idle(w, WorkKind::Observe, "Capsule")
                })
            }),
            SerumRack => self.check_rack(w, s, held, tick),
            Centrifuge => self.check_centrifuge(w, s, held),
            InjectorStand => Err("The place of the injector".into()),
            Console => Err("Radio: the buttons turn the dial".into()),
            MixTable => Err("Flasks".into()),
            // Everybody may lend a hand; a doppelganger only seems to.
            Generator if self.dark.is_some() => Ok(Deed::Repair(s)),
            Generator if rights.may(3) => {
                self.may_begin(w, tick)?;
                if self.broken {
                    return Err("The generators have been broken today".into());
                }
                Ok(Deed::Break(s))
            }
            SortingTable if rights.may(2) => {
                let lying = |thing: &Thing| matches!(thing.place, Place::Tray { .. });
                if !self.things.iter().any(lying) {
                    return Err("Sorting table: the trays are empty".into());
                }
                self.may_spoil(w, tick).map(|()| Deed::Sweep)
            }
            Analyzer if rights.may(2) => {
                self.powered()?;
                let m = self.machine(s)?;
                if self.machines[m].user.is_none() {
                    return Err("Analyser: nobody's sample is in it".into());
                }
                self.may_spoil(w, tick).map(|()| Deed::Smash(m))
            }
            Shelf => match (held, self.open_work(w, WorkKind::Deliver)) {
                (Some(ItemKind::Parcel), Some(&Work::Deliver { to, .. })) if to == s => {
                    Ok(Deed::Deliver)
                }
                (Some(ItemKind::Parcel), Some(&Work::Deliver { to, .. })) => {
                    Err(format!("The parcel belongs in {}", self.room(to)))
                }
                _ => Err("Shelf".into()),
            },
            FuelShelf => Err("Fuel".into()),
            MedicineShelf => match self.open_work(w, WorkKind::Sort) {
                Some(Work::Sort { left }) if !left.is_empty() => {
                    self.free_slot(w).map(|_| Deed::TakeVial)
                }
                Some(_) => Err("You took all your vials".into()),
                None => Err(self.idle(w, WorkKind::Sort, "Medicine")),
            },
            SortingTable => Err("Sorting table".into()),
            Generator => {
                let m = self.machine(s)?;
                match (held, self.open_work(w, WorkKind::Generator)) {
                    (Some(ItemKind::Canister), Some(Work::Refuel { .. })) => {
                        self.free_for(w, m).map(|_| Deed::Refuel(m))
                    }
                    (_, Some(Work::Refuel { .. })) => Err("Generator: fuel needed".into()),
                    (_, Some(_)) => Err("Generator: your task is the electrical panel".into()),
                    _ => Err(self.idle(w, WorkKind::Generator, "Generator")),
                }
            }
            Panel => Err("Electrical panel".into()),
            Analyzer => {
                self.powered()?;
                let m = self.machine(s)?;
                match (self.machines[m].user, self.machines[m].shows, held) {
                    (Some(TEAM), Shows::Wants(_), Some(ItemKind::Reagent(sign)))
                        if rights.employee() =>
                    {
                        return Ok(Deed::Give(m, sign));
                    }
                    (Some(TEAM), Shows::Wants(sign), _) => {
                        return Err(format!("Serum: {} reagent needed", sign.text()));
                    }
                    (Some(TEAM), ..) => {
                        let passed = tick.wrapping_sub(self.machines[m].since);
                        let left = ANALYSIS_TICKS.saturating_sub(passed);
                        let left = left.div_ceil(TICKS_PER_SECOND);
                        return Err(format!("Serum: analysing, {left} s"));
                    }
                    (None, _, Some(ItemKind::Probe)) if rights.employee() => {
                        return match self.next_step()? {
                            1 => Ok(Deed::Insert(m)),
                            _ => Err("The probe goes into the serum rack first".into()),
                        };
                    }
                    _ => {}
                }
                let Some(&Work::Research { phase, .. }) = self.open_work(w, WorkKind::Research)
                else {
                    return Err(self.idle(w, WorkKind::Research, "Analyser"));
                };
                self.free_for(w, m)?;
                let mine = self.machines[m].user.is_some();
                match (self.machines[m].shows, held) {
                    (Shows::Idle, Some(ItemKind::Sample)) if phase == Phase::Sample => {
                        Ok(Deed::Insert(m))
                    }
                    (Shows::Idle, _) if phase == Phase::Sample => {
                        Err("Analyser: sample needed".into())
                    }
                    (Shows::Busy, _) => {
                        let passed = tick.wrapping_sub(self.machines[m].since);
                        let left = ANALYSIS_TICKS.saturating_sub(passed);
                        Err(format!("Analysing: {} s", left.div_ceil(TICKS_PER_SECOND)))
                    }
                    (Shows::Wants(_), Some(ItemKind::Reagent(sign))) if mine => {
                        Ok(Deed::Give(m, sign))
                    }
                    (Shows::Wants(sign), _) => {
                        Err(format!("Analyser: {} reagent needed", sign.text()))
                    }
                    _ => Err("Analyser: your sample is in another one".into()),
                }
            }
            LabTable => Err("Laboratory table".into()),
            CrateSpot => Err("Crates".into()),
            DropZone => Err(format!("Place for a crate, {}", self.room(s))),
            _ => Err("Furniture".into()),
        }
    }

    /// Why a workplace is of no use without an open task.
    fn idle(&self, w: usize, kind: WorkKind, name: &str) -> Refused {
        let had = (self.workers[w].jobs.iter()).any(|job| job.work.kind() == kind);
        let why = if had {
            "your task is done"
        } else {
            "not your task"
        };
        format!("{name}: {why}")
    }

    fn room(&self, station: usize) -> &'static str {
        room::name(self.stations[station].room)
    }

    fn machine(&self, station: usize) -> Result<usize, Refused> {
        self.machines
            .iter()
            .position(|machine| machine.station == station)
            .ok_or_else(|| "It does not work".into())
    }

    fn free_for(&self, w: usize, machine: usize) -> Result<(), Refused> {
        match self.machines[machine].user {
            Some(user) if user != self.workers[w].id => Err("Somebody is using it".into()),
            _ => Ok(()),
        }
    }

    /// The selected slot when it is empty, otherwise the first empty one.
    fn free_slot(&self, w: usize) -> Result<usize, Refused> {
        let worker = &self.workers[w];
        std::iter::once(worker.selected)
            .chain(0..SLOTS)
            .find(|&slot| worker.slots[slot].is_none())
            .ok_or_else(|| "Your inventory is full".into())
    }

    // ---- What comes of it --------------------------------------------------------------------

    fn perform(&mut self, w: usize, deed: Deed, tick: u32) {
        let id = self.workers[w].id;
        // Below the knees nobody reaches without bending down.
        let low = match deed {
            Deed::Take(item) => self.thing(item).is_some_and(|thing| thing.low()),
            Deed::SetDown => true,
            _ => false,
        };
        let worker = &mut self.workers[w];
        if deed.long() {
            worker.hold = Some((deed, tick));
        } else if low {
            worker.grabs = worker.grabs.wrapping_add(1);
        } else {
            worker.presses = worker.presses.wrapping_add(1);
        }
        match deed {
            Deed::Read(_) => self.begin(w, WorkKind::Observe),
            Deed::Repair(_) | Deed::Break(_) | Deed::Inject(_) => {}
            Deed::TakeProbe
            | Deed::PutProbe
            | Deed::Fill(_)
            | Deed::Steady(_)
            | Deed::Load(_)
            | Deed::Draw
            | Deed::Spill => self.perform_serum(w, deed, tick),
            Deed::Pour(m, _) => {
                self.machines[m].user = Some(id);
                self.machines[m].shows = Shows::Busy;
                self.begin(w, WorkKind::Mix);
            }
            Deed::Turn(m, right) => self.turn(w, m, right, tick),
            Deed::Sweep | Deed::Smash(_) | Deed::Spoil => self.spoil(w, deed, tick),
            Deed::Take(item) => {
                self.take(w, item);
                let worker = &mut self.workers[w];
                if !worker.rights.employee() {
                    worker.carry = Some((item, tick));
                    worker.moved.push(item);
                }
            }
            Deed::Deliver => {
                if let Some(&Work::Deliver {
                    item, to, place, ..
                }) = self.open_work(w, WorkKind::Deliver)
                {
                    let yaw = self.stations[to].yaw();
                    self.settle(w, item, Place::Shelf { at: place, yaw });
                    self.finish(w, WorkKind::Deliver);
                }
            }
            Deed::SetDown => {
                if let Some(&Work::Haul { item, to, .. }) = self.open_work(w, WorkKind::Haul) {
                    let s = self.stations[to];
                    let place = Place::Floor {
                        at: s.spots()[0],
                        yaw: s.yaw(),
                    };
                    self.settle(w, item, place);
                    self.finish(w, WorkKind::Haul);
                }
            }
            Deed::TakeVial => {
                if let Some(Work::Sort { left }) = self.work(w, WorkKind::Sort)
                    && let Some(sign) = left.pop()
                {
                    let item = self.create(ItemKind::Vial(sign), id, Place::Carried);
                    self.take(w, item);
                }
            }
            Deed::PutVial(tray) => self.put_vial(w, tray),
            Deed::Refuel(m) => {
                self.machines[m].user = Some(id);
                self.machines[m].shows = Shows::Busy;
                self.begin(w, WorkKind::Generator);
            }
            Deed::Switch(m, lever) => self.switch(w, m, lever, tick),
            Deed::Insert(m) => {
                let probe = self.held(w).map(|thing| thing.kind) == Some(ItemKind::Probe);
                if let Some(item) = self.held(w).map(|thing| thing.id) {
                    self.destroy(item);
                }
                self.machines[m] = Machine {
                    station: self.machines[m].station,
                    user: Some(if probe { TEAM } else { id }),
                    shows: Shows::Busy,
                    since: tick,
                };
                if !probe
                    && let Some(Work::Research { phase, .. }) = self.work(w, WorkKind::Research)
                {
                    *phase = Phase::Analysing;
                }
            }
            Deed::Give(m, sign) if self.machines[m].user == Some(TEAM) => {
                self.give_team(w, m, sign);
            }
            Deed::Give(m, sign) => {
                let right = self.machines[m].shows == Shows::Wants(sign);
                self.end_round(w, m);
                if !right {
                    self.tell(
                        w,
                        "Wrong reagent: the sample is spoiled. Take a new one".into(),
                    );
                } else if let Some(Work::Research { round, .. }) = self.work(w, WorkKind::Research)
                {
                    *round += 1;
                    if *round > RESEARCH_ROUNDS {
                        self.finish(w, WorkKind::Research);
                    } else {
                        self.tell(w, "Right reagent. Take the next sample".into());
                    }
                }
            }
            Deed::TakeSample => {
                self.discard(w, |kind| kind == ItemKind::Sample);
                let item = self.create(ItemKind::Sample, id, Place::Carried);
                self.take(w, item);
            }
            Deed::TakeReagent(sign) => {
                self.discard(w, |kind| matches!(kind, ItemKind::Reagent(_)));
                let item = self.create(ItemKind::Reagent(sign), id, Place::Carried);
                self.take(w, item);
            }
        }
    }

    /// Into the hands: the crate into both arms, the rest into a slot that gets selected.
    fn take(&mut self, w: usize, item: u16) {
        let Some(thing) = self.thing(item) else {
            return;
        };
        let kind = thing.kind;
        let seen = match thing.place {
            Place::Floor { at, .. } => Some(self.room_at(at)),
            _ => None,
        };
        if kind == ItemKind::Crate {
            self.workers[w].arms = Some(item);
        } else if let Ok(slot) = self.free_slot(w) {
            self.workers[w].slots[slot] = Some(item);
            self.workers[w].selected = slot;
        } else {
            return;
        }
        if let Some(thing) = self.things.iter_mut().find(|thing| thing.id == item) {
            thing.seen = seen;
        }
        self.place(item, Place::Carried);
        let task = match kind {
            ItemKind::Parcel => WorkKind::Deliver,
            ItemKind::Crate => WorkKind::Haul,
            ItemKind::Canister => WorkKind::Generator,
            ItemKind::Vial(_) => WorkKind::Sort,
            ItemKind::Sample => WorkKind::Research,
            // A reagent may also be for the serum, which is nobody's own task.
            ItemKind::Reagent(_) | ItemKind::Probe | ItemKind::Injector(_) => return,
        };
        self.begin(w, task);
    }

    /// Out of the hands for good.
    fn settle(&mut self, w: usize, item: u16, place: Place) {
        self.let_go(w, item);
        self.place(item, place);
        if let Some(thing) = self.things.iter_mut().find(|thing| thing.id == item) {
            thing.fixed = true;
        }
    }

    fn let_go(&mut self, w: usize, item: u16) {
        let worker = &mut self.workers[w];
        worker.arms.take_if(|held| *held == item);
        for slot in &mut worker.slots {
            slot.take_if(|held| *held == item);
        }
    }

    fn put_vial(&mut self, w: usize, tray: Sign) {
        let Some(&Thing { id, kind, .. }) = self.held(w) else {
            return;
        };
        let Some(&table) = self.all(StationKind::SortingTable).first() else {
            return;
        };
        let middle = Sign::ALL.iter().position(|&sign| sign == tray).unwrap_or(0) as f32;
        let place = |i: usize| {
            let (column, row) = ((i % 5) as f32 - 2.0, (i / 5 % 4) as f32 - 1.5);
            self.stations[table].point(middle * 0.6 - 0.6 + column * 0.08, 0.35 + row * 0.08, 0.92)
        };
        let taken = |at: Vec3| {
            self.things.iter().any(
                |t| matches!(t.place, Place::Tray { at: other, .. } if other.distance(at) < 0.01),
            )
        };
        let at = (0..TRAY_PLACES)
            .map(place)
            .find(|&at| !taken(at))
            .unwrap_or_else(|| place(0));
        self.let_go(w, id);
        self.place(id, Place::Tray { sign: tray, at });
        // Nothing of the doppelganger's own is ever being sorted.
        if !self.workers[w].rights.employee() {
            return;
        }
        if kind != ItemKind::Vial(tray) {
            self.tell(
                w,
                "Wrong tray: this vial does not count. Take it back".into(),
            );
        } else if self.sorted(w) == VIALS_PER_SIGN * Sign::ALL.len() {
            let own: Vec<u16> = self
                .own(w, |kind| matches!(kind, ItemKind::Vial(_)))
                .map(|thing| thing.id)
                .collect();
            for item in own {
                self.destroy(item);
            }
            self.finish(w, WorkKind::Sort);
        }
    }

    /// Own vials lying in the right trays.
    fn sorted(&self, w: usize) -> usize {
        self.own(w, |kind| matches!(kind, ItemKind::Vial(_)))
            .filter(|thing| match thing.place {
                Place::Tray { sign, .. } => thing.kind == ItemKind::Vial(sign),
                _ => false,
            })
            .count()
    }

    fn switch(&mut self, w: usize, m: usize, lever: u8, tick: u32) {
        let Some(&Work::Switches { order, on, panel }) = self.open_work(w, WorkKind::Generator)
        else {
            return;
        };
        // Switches of another panel do not count together.
        let (on, other) = match panel {
            Some(other) if other != m => (0, Some(other)),
            _ => (on, None),
        };
        if let Some(other) = other {
            self.release(other);
        }
        let right = order[on as usize] == lever;
        let now = if right { on + 1 } else { 0 };
        if let Some(Work::Switches { on, panel, .. }) = self.work(w, WorkKind::Generator) {
            (*on, *panel) = (now, right.then_some(m));
        }
        self.begin(w, WorkKind::Generator);
        if !right {
            self.release(m);
            self.tell(w, "Wrong switch: all of them went back".into());
        } else if now as usize == order.len() {
            self.release(m);
            self.finish(w, WorkKind::Generator);
        } else {
            let levers = order[..now as usize].iter();
            self.machines[m].user = Some(self.workers[w].id);
            self.machines[m].since = tick;
            self.machines[m].shows = Shows::Levers(levers.fold(0, |bits, lever| bits | 1 << lever));
        }
    }

    /// E is held: the same thing has to stay under the sight.
    fn go_on(&mut self, w: usize, deed: Deed, since: u32, person: &Person, tick: u32) {
        let passed = tick.wrapping_sub(since);
        let pressed = person.acts.has(Acts::INTERACT);
        if let Deed::Inject(id) = deed {
            let patient = (self.patient(w, person))
                .filter(|&patient| pressed && self.workers[patient].id == id);
            let Some(patient) = patient else {
                self.workers[w].hold = None;
                return self.tell(w, "They got away: the dose is still there".into());
            };
            if passed >= doppely::serum::INJECT_TICKS {
                self.workers[w].hold = None;
                self.inject(w, patient, person);
            }
            return;
        }
        let on = self.sight(w, person, tick) == Some(Ok(deed));
        if deed.at_serum() {
            return self.go_on_serum(w, deed, on, pressed);
        }
        let goes_on = pressed && on;
        let over = match deed {
            Deed::Refuel(_) => passed >= REFUEL_TICKS,
            Deed::Read(_) => passed >= READ_TICKS,
            Deed::Break(_) => passed >= BREAK_TICKS,
            Deed::Pour(_, n) if goes_on => self.pour(w, n),
            Deed::Repair(_) if goes_on => {
                self.repair(w);
                false
            }
            _ => false,
        };
        if goes_on && !over {
            return;
        }
        self.workers[w].hold = None;
        if let Deed::Refuel(m) | Deed::Pour(m, _) = deed {
            self.release(m);
        }
        match deed {
            Deed::Refuel(_) if !goes_on => self.tell(w, "Refuelling interrupted: hold E".into()),
            Deed::Read(_) if !goes_on => self.tell(w, "Reading interrupted: hold E".into()),
            Deed::Refuel(_) => {
                if let Some(&Work::Refuel { item }) = self.open_work(w, WorkKind::Generator) {
                    self.destroy(item);
                }
                self.finish(w, WorkKind::Generator);
            }
            Deed::Read(_) => self.finish(w, WorkKind::Observe),
            Deed::Pour(_, n) if !goes_on => self.stop_pouring(w, n),
            Deed::Break(_) if goes_on => {
                self.broken = true;
                self.workers[w].put = Some(tick);
                self.black_out();
                for other in 0..self.workers.len() {
                    self.tell(
                        other,
                        "The electricity is gone! Repair the generators".into(),
                    );
                }
            }
            _ => {}
        }
    }

    /// One tick of filling a flask. True when it ran over: that one is begun anew.
    fn pour(&mut self, w: usize, n: usize) -> bool {
        let Some(Work::Mix(flasks)) = self.work(w, WorkKind::Mix) else {
            return true;
        };
        let flask = &mut flasks[n];
        flask.level += 100.0 / POUR_TICKS as f32;
        let over = flask.level > f32::from(flask.line + POUR_MARGIN);
        if over {
            flask.level = 0.0;
            self.tell(w, "Too much: this flask is empty again".into());
        }
        over
    }

    fn stop_pouring(&mut self, w: usize, n: usize) {
        let Some(Work::Mix(flasks)) = self.work(w, WorkKind::Mix) else {
            return;
        };
        let flask = &mut flasks[n];
        flask.done = flask.level >= f32::from(flask.line);
        let (done, all) = (flask.done, flasks.iter().all(|flask| flask.done));
        if all {
            self.finish(w, WorkKind::Mix);
        } else if done {
            self.tell(w, "Up to the line. The next flask".into());
        } else {
            self.tell(w, "Not up to the line yet: hold E again".into());
        }
    }

    fn turn(&mut self, w: usize, m: usize, right: bool, tick: u32) {
        let Some(Work::Tune { at, mark }) = self.work(w, WorkKind::Tune) else {
            return;
        };
        *at = if right { *at + 1 } else { at.saturating_sub(1) }.min(DIAL - 1);
        let (at, mark) = (*at, *mark);
        self.begin(w, WorkKind::Tune);
        if at == mark {
            self.release(m);
            self.finish(w, WorkKind::Tune);
        } else {
            let machine = &mut self.machines[m];
            machine.user = Some(self.workers[w].id);
            machine.since = tick;
            machine.shows = Shows::Dial { at, mark };
        }
    }

    // ---- The doppelganger's own deeds and what comes of them ---------------------------------

    /// One tick of one person's work on the generators. Whoever only pretends moves nothing.
    fn repair(&mut self, w: usize) {
        let Some(done) = &mut self.dark else {
            return;
        };
        if !self.workers[w].rights.employee() {
            return;
        }
        *done += 1;
        self.workers[w].helped += 1;
        if *done < REPAIR_TICKS {
            return;
        }
        self.dark = None;
        for m in 0..self.machines.len() {
            if self.kind_of(m) == StationKind::Generator {
                self.release(m);
            }
        }
        for w in 0..self.workers.len() {
            let worker = &mut self.workers[w];
            worker
                .hold
                .take_if(|(deed, _)| matches!(deed, Deed::Repair(_)));
            let paid = worker.helped >= HELPED_TICKS;
            worker.repairs += u16::from(paid);
            worker.helped = 0;
            let text = if paid {
                format!("The electricity is back: +{} LF", day::REPAIR_FUNDS)
            } else {
                "The electricity is back".into()
            };
            self.tell(w, text);
        }
    }

    /// Everything spoiled can be done again: that is all the harm there is.
    fn spoil(&mut self, w: usize, deed: Deed, tick: u32) {
        let mut told: Vec<(usize, &str)> = Vec::new();
        match deed {
            Deed::Sweep => {
                let lying: Vec<Thing> = (self.things.iter().copied())
                    .filter(|thing| matches!(thing.place, Place::Tray { .. }))
                    .collect();
                for thing in lying {
                    let owner = self.workers.iter().position(|w| w.id == thing.owner);
                    if let (Some(owner), ItemKind::Vial(sign)) = (owner, thing.kind)
                        && let Some(Work::Sort { left }) = self.work(owner, WorkKind::Sort)
                    {
                        left.push(sign);
                        told.push((owner, "Your vials were swept off the table: take new ones"));
                    }
                    self.destroy(thing.id);
                }
            }
            Deed::Smash(m) => {
                let user = self.machines[m].user;
                if user == Some(TEAM) {
                    self.release(m);
                } else if let Some(owner) = self.workers.iter().position(|w| Some(w.id) == user) {
                    self.end_round(owner, m);
                    told.push((owner, "Your sample was smashed: take a new one"));
                }
            }
            Deed::Spoil => {
                for owner in 0..self.workers.len() {
                    if let Some(Work::Mix(flasks)) = self.work(owner, WorkKind::Mix)
                        && let Some(flask) = flasks.iter_mut().find(|flask| flask.level > 0.0)
                    {
                        (flask.level, flask.done) = (0.0, false);
                        told.push((owner, "One of your flasks was emptied: fill it again"));
                    }
                }
            }
            _ => return,
        }
        told.dedup();
        for (owner, text) in told {
            self.tell(owner, text.into());
        }
        let worker = &mut self.workers[w];
        worker.spoils += 1;
        worker.put = Some(tick);
        self.tell(w, "Spoiled. Better be gone".into());
    }

    /// Who would be struck: the nearest person in front, within reach and not behind a wall.
    fn victim(&self, w: usize, person: &Person) -> Option<usize> {
        if !self.workers[w].rights.may(4) {
            return None;
        }
        self.closest(person, |worker| worker.rights.employee())
    }

    /// The nearest living person in front, within reach and not behind a wall.
    fn closest(&self, person: &Person, fits: impl Fn(&Worker) -> bool) -> Option<usize> {
        (self.people.iter())
            .filter(|other| other.id != person.id && flat(other.at, person.at) <= BLOW_REACH)
            .filter(|other| {
                let way = other.at - person.at;
                let turn = f32::atan2(-way.x, -way.z) - person.yaw;
                doppely::manner::wrap(turn).abs() <= BLOW_ASIDE
                    && self.in_view(person, character::eye(other.at))
            })
            .filter_map(|other| {
                let index = self
                    .workers
                    .iter()
                    .position(|worker| worker.id == other.id)?;
                let worker = &self.workers[index];
                let far = flat(other.at, person.at);
                (fits(worker) && !worker.lost()).then_some((index, far))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    /// Seconds until the next blow, 0 when there is none to wait for.
    fn winded(&self, w: usize, tick: u32) -> u32 {
        let passed = |struck: u32| tick.wrapping_sub(struck);
        let left = (self.workers[w].struck).map_or(0, |s| BLOW_TICKS.saturating_sub(passed(s)));
        left.div_ceil(TICKS_PER_SECOND)
            .max(self.truce().unwrap_or_default().into())
    }

    /// The first blow tears the suit, the second one ends the match for its wearer.
    fn strike(&mut self, w: usize, victim: usize, tick: u32) {
        let wait = self.winded(w, tick);
        if wait > 0 {
            return self.tell(w, format!("Wait {wait} s"));
        }
        let worker = &mut self.workers[w];
        worker.struck = Some(tick);
        worker.blows = worker.blows.wrapping_add(1);
        let struck = &mut self.workers[victim];
        if struck.torn {
            struck.out = true;
            self.outs.push(struck.id);
        } else {
            struck.torn = true;
            self.tell(
                victim,
                "Your suit is torn! One more blow and you are out: run".into(),
            );
        }
    }

    /// What somebody struck down takes along. Asked before [`Self::leave`].
    pub fn farewell(&self, id: u32) -> Option<Worklist> {
        let worker = self.workers.iter().find(|worker| worker.id == id)?;
        let (points, quota) = (worker.points(), worker.quota(self.day));
        let (extra, repairs) = (worker.extra, worker.repairs);
        Some(Worklist {
            quota,
            notice: (worker.notice.0.wrapping_add(1), "You are out".into()),
            result: (worker.rights.employee())
                .then(|| OwnResult::new(points, quota, extra, repairs, true, worker.funds)),
            ..default()
        })
    }

    /// Those struck down since the last call.
    pub fn take_out(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.outs)
    }

    /// Nobody is left to work or to hunt.
    pub fn deserted(&self) -> bool {
        !(self.workers.iter()).any(|worker| worker.rights.employee() && !worker.lost())
    }

    /// Number of the one that is about today, dead or alive.
    pub fn doppelganger(&self) -> Option<u32> {
        (self.workers.iter())
            .find(|worker| !worker.rights.employee())
            .map(|worker| worker.id)
    }

    /// Per cent of the repair done while there is no electricity.
    pub fn darkness(&self) -> Option<u8> {
        self.dark.map(|done| (done * 100 / REPAIR_TICKS) as u8)
    }

    /// Nobody switched the generators on: the next day begins without electricity.
    pub fn left_off(&self) -> bool {
        let on = |job: &Job| job.work.kind() == WorkKind::Generator && !job.state.open();
        self.day == 1 && !self.workers.iter().any(|worker| worker.jobs.iter().any(on))
    }

    /// Funds of everybody who is told of them.
    pub fn funds(&self) -> impl Iterator<Item = (u32, u16)> {
        (self.workers.iter()).filter_map(|worker| Some((worker.id, worker.result?.total)))
    }

    /// The analyser is free, whatever the sample was good for.
    fn end_round(&mut self, w: usize, m: usize) {
        self.release(m);
        self.discard(w, |kind| matches!(kind, ItemKind::Reagent(_)));
        if let Some(Work::Research { phase, .. }) = self.work(w, WorkKind::Research) {
            *phase = Phase::Sample;
        }
    }

    /// Own things of these kinds are gone, wherever they lie.
    fn discard(&mut self, w: usize, fits: impl Fn(ItemKind) -> bool) {
        let old: Vec<u16> = self.own(w, fits).map(|thing| thing.id).collect();
        for item in old {
            self.destroy(item);
        }
    }

    /// G: on the floor in front, never into a wall or furniture. A crate over its zone is there.
    fn drop(&mut self, w: usize, person: &Person) {
        if self.workers[w].arms.is_some()
            && let Some(&Work::Haul { to, .. }) = self.open_work(w, WorkKind::Haul)
            && let zone = self.stations[to].spots()[0]
            && flat(person.at, zone) <= REACH / 2.0
            && self.in_view(person, zone)
        {
            return self.perform(w, Deed::SetDown, 0);
        }
        if let Some(id) = self.held(w).map(|thing| thing.id) {
            let worker = &mut self.workers[w];
            worker.grabs = worker.grabs.wrapping_add(1);
            self.put_down(w, id, person);
        }
    }

    /// Out of the hands or a pocket, onto the floor in front of the body.
    fn put_down(&mut self, w: usize, id: u16, person: &Person) {
        let Some(&Thing { kind, .. }) = self.thing(id) else {
            return;
        };
        let size = kind.size();
        let side = size.x.max(size.z) / 2.0;
        let feet = person.at.with_y(0.0);
        let ahead = Quat::from_rotation_y(person.yaw) * Vec3::NEG_Z;
        let at = [0.8, 0.6, 0.4]
            .map(|far| feet + ahead * (far + side / 2.0))
            .into_iter()
            .find(|&at| self.floor_free(feet, at, side))
            .unwrap_or(feet);
        self.let_go(w, id);
        self.place(
            id,
            Place::Floor {
                at,
                yaw: person.yaw,
            },
        );
    }

    /// No wall between the eyes and a point.
    fn in_view(&self, person: &Person, at: Vec3) -> bool {
        let eye = character::eye(person.at);
        let crossed = |&(min, max): &(Vec3, Vec3)| {
            ray_box(eye, at - eye, min, max).is_some_and(|wall| wall < 1.0)
        };
        !self.walls.iter().any(crossed)
    }

    /// Whether a thing this wide can lie at `at`, with nothing between it and `from`.
    fn floor_free(&self, from: Vec3, at: Vec3, side: f32) -> bool {
        let up = Vec3::Y * 0.2;
        let pad = Vec3::new(side, 0.0, side);
        let way = at - from;
        let standing = self.stations.iter().chain(&self.furniture);
        let furniture = standing.filter(|s| s.kind.solid()).map(|s| {
            let r = s.footprint();
            (
                world_point(r.x0, 0, r.y0),
                world_point(r.x1, s.kind.size()[2] as i64, r.y1),
            )
        });
        !self
            .walls
            .iter()
            .copied()
            .chain(furniture)
            .any(|(min, max)| {
                ray_box(from + up, way, min - pad, max + pad).is_some_and(|t| t <= 1.0)
            })
    }

    fn tell(&mut self, w: usize, text: String) {
        let notice = &mut self.workers[w].notice;
        *notice = (notice.0.wrapping_add(1), text);
    }

    fn begin(&mut self, w: usize, kind: WorkKind) {
        for job in &mut self.workers[w].jobs {
            if job.work.kind() == kind && job.state == WorkState::Assigned {
                job.state = WorkState::InProgress;
            }
        }
    }

    /// A finished task never opens again. It gives nothing yet: see [`Self::confirm`].
    fn finish(&mut self, w: usize, kind: WorkKind) {
        for job in &mut self.workers[w].jobs {
            if job.work.kind() == kind && job.state.open() {
                job.state = WorkState::Done;
            }
        }
        let title = kind.title();
        self.tell(w, format!("{title}: done. Tab, then E confirms it"));
    }

    // ---- The device on the arm and the day ---------------------------------------------------

    /// E at the raised screen: the first finished task counts from now on, once.
    fn confirm(&mut self, w: usize) {
        let quota = self.workers[w].quota(self.day);
        let worker = &mut self.workers[w];
        let met = quota > 0 && worker.points() >= quota;
        let Some(job) = worker.jobs.iter_mut().find(|j| j.state == WorkState::Done) else {
            return self.tell(w, "Nothing to confirm yet".into());
        };
        job.state = WorkState::Confirmed;
        let kind = job.work.kind();
        worker.extra += u16::from(met);
        self.tell(w, format!("{}: +{}", kind.title(), kind.points()));
    }

    /// Confirmed points of the team.
    pub fn points(&self) -> u16 {
        self.gone.0
            + self
                .workers
                .iter()
                .filter(|worker| worker.rights.employee())
                .map(Worker::points)
                .sum::<u16>()
    }

    pub fn quota(&self) -> u16 {
        self.gone.1
            + self
                .workers
                .iter()
                .map(|worker| worker.quota(self.day))
                .sum::<u16>()
    }

    pub fn stance(&self, id: u32) -> Stance {
        let worker = self.workers.iter().find(|worker| worker.id == id);
        Stance {
            screen: worker.is_some_and(|worker| worker.screen),
            still: self.over || worker.is_some_and(|worker| worker.dead),
            torn: worker.is_some_and(|worker| worker.torn),
            down: worker.is_some_and(|worker| worker.dead),
            blows: worker.map_or(0, |worker| worker.blows),
            doing: match worker.and_then(|worker| worker.hold) {
                None => Doing::Nothing,
                Some((Deed::Inject(_), _)) => Doing::Inject,
                Some(_) => Doing::Work,
            },
            presses: worker.map_or(0, |worker| worker.presses),
            grabs: worker.map_or(0, |worker| worker.grabs),
        }
    }

    /// 21:00. Work stops where it is, only the confirmed counts.
    pub fn end(&mut self, people: &[Person]) -> TeamResult {
        self.over = true;
        // The hunt is over before its time: nobody had to be home yet.
        let deserted = self.deserted();
        // So is the last day once the serum hit the right one.
        let saved = self.day >= day::DAYS && self.cured();
        for m in 0..self.machines.len() {
            self.release(m);
        }
        let (mut late, mut missed) = (0, 0);
        for w in 0..self.workers.len() {
            let quota = self.workers[w].quota(self.day);
            let id = self.workers[w].id;
            let in_time = (people.iter())
                .any(|person| person.id == id && self.room_at(person.at) == room::BARRACKS);
            let worker = &mut self.workers[w];
            let employee = worker.rights.employee() && !worker.lost();
            // Nobody expects the dead to be home.
            let in_time = in_time || worker.dead || saved;
            if employee && self.day == 1 {
                let done = |job: &&Job| job.state == WorkState::Confirmed;
                missed += (worker.jobs.len() - worker.jobs.iter().filter(done).count()) as u16;
            }
            late += u16::from(employee && !in_time && !deserted);
            worker.hold = None;
            worker.progress = None;
            worker.screen = false;
            worker.hint.clear();
            worker.result = worker.rights.employee().then(|| {
                let (points, extra) = (worker.points(), worker.extra);
                OwnResult::new(points, quota, extra, worker.repairs, in_time, worker.funds)
            });
        }
        TeamResult::new(self.quota(), self.points(), late, missed)
    }

    // ---- What is shown -----------------------------------------------------------------------

    /// Things in sight, for everybody.
    pub fn items(&self) -> impl Iterator<Item = Item> {
        self.things.iter().filter_map(Thing::item)
    }

    pub fn desks(&self) -> impl Iterator<Item = Desk> {
        self.machines.iter().map(|machine| Desk {
            station: machine.station as u8,
            shows: machine.shows,
        })
    }

    /// E is held for something.
    pub fn refuelling(&self, id: u32) -> bool {
        (self.workers.iter()).any(|worker| worker.id == id && worker.hold.is_some())
    }

    pub fn hands(&self, id: u32) -> Hands {
        let worker = self.workers.iter().position(|worker| worker.id == id);
        Hands(worker.and_then(|w| self.held(w)).map(|thing| thing.kind))
    }

    /// Refreshes the hint under the sight. A few times a second is enough.
    pub fn look(&mut self, person: &Person, tick: u32) {
        let Some(w) = self.workers.iter().position(|w| w.id == person.id) else {
            return;
        };
        if self.over || self.workers[w].lost() {
            return;
        }
        let done = || {
            let job = (self.workers[w].jobs.iter()).find(|job| job.state == WorkState::Done);
            job.map(|job| job.work.kind())
        };
        let hint = if self.workers[w].screen {
            match done() {
                Some(kind) => format!("E: confirm “{}”, +{}", kind.title(), kind.points()),
                None if !self.workers[w].rights.employee() => {
                    "No tasks. Blend in and get in the way.".into()
                }
                None => "Finished tasks are confirmed here".into(),
            }
        } else if self.victim(w, person).is_some() {
            match self.winded(w, tick) {
                0 => "E: strike".into(),
                wait => format!("Wait {wait} s"),
            }
        } else if self.patient(w, person).is_some() {
            "Hold E: inject the serum. A mistake kills".into()
        } else {
            match self.sight(w, person, tick) {
                Some(Ok(deed)) => self.describe(w, deed),
                Some(Err(why)) => why,
                None => String::new(),
            }
        };
        let progress = self.workers[w].hold.map(|(deed, since)| {
            let part = |whole: u32| tick.wrapping_sub(since) * 100 / whole;
            let part = match deed {
                Deed::Read(_) => part(READ_TICKS),
                Deed::Break(_) => part(BREAK_TICKS),
                Deed::Repair(_) => self.darkness().unwrap_or(100).into(),
                Deed::Pour(_, n) => self.flask(w, n).map_or(0, |flask| flask.level as u32),
                Deed::Inject(_) => part(doppely::serum::INJECT_TICKS),
                deed if deed.at_serum() => {
                    (self.serum_progress(deed)).map_or(0, |(part, _)| part.into())
                }
                _ => part(REFUEL_TICKS),
            };
            part.min(100) as u8
        });
        let worker = &mut self.workers[w];
        worker.hint = hint;
        worker.progress = progress;
    }

    fn flask(&self, w: usize, n: usize) -> Option<Flask> {
        match self.open_work(w, WorkKind::Mix) {
            Some(Work::Mix(flasks)) => Some(flasks[n]),
            _ => None,
        }
    }

    fn describe(&self, w: usize, deed: Deed) -> String {
        match deed {
            Deed::Take(id) => {
                let name = self.thing(id).map(|thing| thing.kind.text());
                format!("E: take the {}", name.unwrap_or_default())
            }
            Deed::Deliver => "E: put the parcel on the shelf".into(),
            Deed::SetDown => "E: put the crate down here".into(),
            Deed::TakeVial => {
                let full = self.workers[w].slots.iter().flatten().count();
                format!("E: take a vial ({full} of {SLOTS} slots full)")
            }
            Deed::PutVial(sign) => format!("E: put the vial into the {} tray", sign.text()),
            Deed::Refuel(_) => "Hold E: refuel the generator".into(),
            Deed::Switch(_, lever) => match self.open_work(w, WorkKind::Generator) {
                Some(Work::Switches { order, .. }) => {
                    let [a, b, c, d] = order.map(|lever| lever + 1);
                    format!("E: switch {} (order {a}-{b}-{c}-{d})", lever + 1)
                }
                _ => format!("E: switch {}", lever + 1),
            },
            Deed::Insert(_) => "E: insert the sample".into(),
            Deed::Give(_, sign) => format!("E: add the {} reagent", sign.text()),
            Deed::TakeSample => "E: take a sample".into(),
            Deed::TakeReagent(sign) => format!("E: take the {} reagent", sign.text()),
            Deed::Read(_) => "Hold E: take the readings of the capsule".into(),
            Deed::Turn(_, right) => {
                let way = if right { "right" } else { "left" };
                format!("E: turn the dial to the {way}")
            }
            Deed::Pour(..) => "Hold E: fill the flask up to the line".into(),
            Deed::Repair(_) => "Hold E: repair the generators".into(),
            Deed::Sweep => "E: sweep the vials off the table".into(),
            Deed::Smash(_) => "E: smash the sample".into(),
            Deed::Spoil => "E: empty somebody's flask".into(),
            Deed::Break(_) => "Hold E: break the generators".into(),
            _ => self.describe_serum(w, deed),
        }
    }

    /// Everything the owner of these tasks may know.
    pub fn worklist(&self, id: u32) -> Option<Worklist> {
        let w = self.workers.iter().position(|worker| worker.id == id)?;
        let worker = &self.workers[w];
        let kind = |id: u16| self.thing(id).map(|thing| thing.kind);
        Some(Worklist {
            quota: worker.quota(self.day),
            tasks: worker
                .jobs
                .iter()
                .map(|job| TaskLine {
                    kind: job.work.kind(),
                    state: job.state,
                    step: self.step(w, job),
                })
                .collect(),
            // What is in its place needs no mark any more.
            items: (self.own(w, |_| true).filter(|thing| !thing.fixed))
                .map(|thing| thing.id)
                .collect(),
            slots: worker.slots.map(|slot| slot.and_then(kind)),
            selected: worker.selected as u8,
            hint: worker.hint.clone(),
            progress: worker.progress,
            mark: match worker.hold {
                Some((Deed::Pour(_, n), _)) => self.flask(w, n).map(|flask| flask.line),
                Some((deed, _)) => self.serum_progress(deed).and_then(|(_, line)| line),
                _ => None,
            },
            notice: worker.notice.clone(),
            chain: self.chain(w),
            result: worker.result,
        })
    }

    fn step(&self, w: usize, job: &Job) -> Step {
        if !job.state.open() {
            return Step::Done;
        }
        let carried = |id: u16| self.holds(w, id);
        let room = |station: usize| self.stations[station].room;
        // A thing put down on the way is not where the task began. One in somebody else's hands
        // is named where it was last seen lying: the list never follows a person.
        let lies = |id: u16, home: u8| match self.thing(id) {
            Some(&Thing {
                place: Place::Floor { at, .. },
                ..
            }) => self.room_at(at),
            Some(&Thing {
                place: Place::Carried,
                seen: Some(seen),
                ..
            }) => seen,
            _ => home,
        };
        match &job.work {
            &Work::Deliver { item, to, .. } if carried(item) => Step::PutParcel { room: room(to) },
            &Work::Deliver { item, from, .. } => Step::TakeParcel {
                room: lies(item, room(from)),
            },
            &Work::Haul { item, to, .. } if carried(item) => Step::PutCrate { room: room(to) },
            &Work::Haul { item, from, to, .. } => Step::TakeCrate {
                room: lies(item, room(from)),
                to: room(to),
            },
            &Work::Refuel { item } if carried(item) => Step::Refuel,
            &Work::Refuel { item } => Step::TakeFuel {
                room: lies(item, room::WAREHOUSE),
            },
            &Work::Switches { order, on, .. } => Step::Switches { order, on },
            Work::Sort { left } => {
                let vials = || self.own(w, |kind| matches!(kind, ItemKind::Vial(_)));
                Step::Sort {
                    left: left.len() as u8,
                    carried: vials().filter(|t| carried(t.id)).count() as u8,
                    right: self.sorted(w) as u8,
                    lost: vials().find_map(|t| match t.place {
                        Place::Floor { .. } => Some(lies(t.id, room::STORAGE)),
                        Place::Carried if !carried(t.id) => Some(lies(t.id, room::STORAGE)),
                        _ => None,
                    }),
                }
            }
            &Work::Research { round, phase } => match phase {
                Phase::Sample if self.carries_sample(w) => Step::InsertSample { round },
                Phase::Sample => Step::TakeSample { round },
                Phase::Analysing => Step::Analysing { round },
                Phase::Reagent(sign) => Step::GiveReagent { round, sign },
            },
            Work::Observe => Step::Observe,
            &Work::Tune { at, mark } => Step::Tune { at, mark },
            Work::Mix(flasks) => Step::Mix {
                done: flasks.map(|flask| flask.done),
            },
        }
    }

    /// Room of a point on the floor, 0 in a corridor.
    fn room_at(&self, at: Vec3) -> u8 {
        self.floors
            .iter()
            .find(|(_, min, max)| {
                (min.x..=max.x).contains(&at.x) && (min.z..=max.z).contains(&at.z)
            })
            .map_or(0, |&(room, ..)| room)
    }
}

impl Worker {
    /// Struck down or hit by the serum.
    fn lost(&self) -> bool {
        self.out || self.dead
    }

    /// Personal quota is fixed by the actual set of awarded jobs, not their completion.
    /// Round 85% upward to a multiple of five; at most about 17.6% over quota is possible.
    fn quota(&self, day: u8) -> u16 {
        if !self.rights.employee() || !(2..=6).contains(&day) {
            return 0;
        }
        let possible: u16 = self
            .jobs
            .iter()
            .map(|job| u16::from(job.work.kind().points()))
            .sum();
        ((possible * 85 + 499) / 500 * 5).min(possible)
    }

    /// Confirmed ones.
    fn points(&self) -> u16 {
        (self.jobs.iter())
            .filter(|job| job.state == WorkState::Confirmed)
            .map(|job| job.work.kind().points() as u16)
            .sum()
    }
}

impl Machine {
    /// What it shows when nobody is at it.
    fn idle(&self, stations: &[Station], day: u8) -> Shows {
        match stations[self.station].kind {
            StationKind::Capsule if day < ESCAPE_DAY => Shows::Whole,
            StationKind::Capsule => Shows::Broken,
            _ => Shows::Idle,
        }
    }
}

/// Kinds of the tasks one employee gets on this day. Whatever is drawn, its points reach the
/// quota. `haul` — there is still a crate and a place for it.
fn assignment(day: u8, haul: bool, rng: &mut StdRng) -> Vec<WorkKind> {
    use WorkKind::*;
    let mut light = vec![Deliver, Tune];
    let mut medium = vec![Sort, Generator];
    if haul {
        medium.push(Haul);
    }
    light.shuffle(rng);
    medium.shuffle(rng);
    let mut take = |mut from: Vec<WorkKind>, count: usize| {
        from.shuffle(rng);
        from.truncate(count);
        from
    };
    match day {
        1 => vec![Generator, Deliver, Observe],
        2 => take([light, medium, vec![Observe]].concat(), 5),
        3 => {
            let hard = take(vec![Research, Mix], 1);
            [take([light, medium].concat(), 4), hard].concat()
        }
        4 => [vec![Deliver, Research], medium].concat(),
        5 | 6 => {
            // One easy task less on the sixth day.
            let mut sure = vec![Research, Mix];
            sure.extend(medium.pop());
            sure.extend(if day == 5 { light.pop() } else { medium.pop() });
            let rest = take([light, medium].concat(), 1);
            [sure, rest].concat()
        }
        _ => Vec::new(),
    }
}

/// Distance on the floor.
fn flat(a: Vec3, b: Vec3) -> f32 {
    (a - b).with_y(0.0).length()
}

#[cfg(test)]
#[path = "shift_tests.rs"]
mod tests;
