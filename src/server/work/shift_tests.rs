use super::*;
use crate::map::MapGenerator;
use crate::rooms::{MapSettings, parse_rooms_file};

fn map(seed: u64) -> doppely::map::MapDescription {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/server/rooms.json"
    ));
    let settings = MapSettings {
        rooms: parse_rooms_file(&bytes.unwrap()).unwrap().rooms,
        loaded: true,
    };
    let map = MapGenerator::generate(&settings, seed).unwrap();
    map.description(&settings)
}

fn world(seed: u64) -> WorldDescription {
    WorldDescription::build(&map(seed)).unwrap()
}

/// Everybody's tasks on the fourth day.
const FOURTH: [WorkKind; 5] = [
    WorkKind::Deliver,
    WorkKind::Haul,
    WorkKind::Generator,
    WorkKind::Sort,
    WorkKind::Research,
];

/// Somebody who teleports to whatever they work on, looks at it and presses keys.
struct Play {
    shift: Shift,
    tick: u32,
}

impl Play {
    fn new(employees: &[u32]) -> Self {
        Self {
            shift: Shift::new(&world(1), employees, 5),
            tick: 1000,
        }
    }

    fn person(id: u32, feet: Vec3, target: Vec3, acts: Acts) -> Person {
        let at = feet.with_y(character::CENTER_HEIGHT);
        let way = target - character::eye(at);
        Person {
            id,
            at,
            yaw: f32::atan2(-way.x, -way.z),
            pitch: f32::atan2(way.y, way.with_y(0.0).length()),
            acts,
        }
    }

    fn step(&mut self, people: &[Person]) {
        self.tick += 1;
        self.shift.tick(people, self.tick);
        for person in people {
            self.shift.look(person, self.tick);
        }
    }

    fn press(&mut self, person: Person) {
        for acts in [person.acts, Acts::default()] {
            self.step(&[Person { acts, ..person }]);
        }
    }

    fn worker(&self, id: u32) -> usize {
        (self.shift.workers.iter())
            .position(|w| w.id == id)
            .unwrap()
    }

    fn station(&self, kind: StationKind, nth: usize) -> Station {
        self.shift.stations[self.shift.all(kind)[nth]]
    }

    /// In front of a station, looking at one of its spots.
    fn at(id: u32, s: &Station, spot: usize, key: Acts) -> Person {
        let target = s.spots()[spot];
        let front = s.point(0.0, s.kind.size()[1] as f32 / 1000.0 + 0.5, 0.0);
        let aside = (target - front).with_y(0.0);
        let feet = front + aside - s.direction() * aside.dot(s.direction());
        Self::person(id, feet.with_y(0.0), target, key)
    }

    fn use_spot(&mut self, id: u32, s: &Station, spot: usize) {
        self.press(Self::at(id, s, spot, Acts::INTERACT));
    }

    /// Looks at a thing from the middle of the room, where it can be seen.
    fn near(&self, id: u32, item: u16, key: Acts) -> Person {
        let seen = self.shift.thing(item).unwrap().item().unwrap();
        let s = (self.shift.stations.iter())
            .min_by(|a, b| {
                let far = |s: &&Station| flat(s.point(0.0, 0.25, 0.0), seen.at);
                far(a).total_cmp(&far(b))
            })
            .unwrap();
        let target = seen.at + Vec3::Y * seen.kind.size().y / 2.0;
        Self::person(id, seen.at.with_y(0.0) + s.direction() * 0.9, target, key)
    }

    fn grab(&mut self, id: u32, item: u16) {
        self.press(self.near(id, item, Acts::INTERACT));
    }

    /// Somebody far from everything: only keys that need no sight do anything.
    fn away(id: u32, acts: Acts) -> Person {
        Person {
            id,
            at: Vec3::new(-50.0, character::CENTER_HEIGHT, -50.0),
            yaw: 0.0,
            pitch: 0.0,
            acts,
        }
    }

    /// Raises the screen, presses E there and lowers it again.
    fn confirm(&mut self, id: u32) {
        for acts in [Acts::SCREEN, Acts::INTERACT, Acts::SCREEN] {
            self.press(Self::away(id, acts));
        }
    }

    /// As if the work itself had been done.
    fn complete(&mut self, id: u32, kinds: &[WorkKind]) {
        let w = self.worker(id);
        for &kind in kinds {
            self.shift.finish(w, kind);
        }
    }

    fn view(&self, id: u32) -> Worklist {
        self.shift.worklist(id).unwrap()
    }

    fn line(&self, id: u32, kind: WorkKind) -> TaskLine {
        *(self.view(id).tasks.iter())
            .find(|task| task.kind == kind)
            .unwrap()
    }

    fn items_of(&self, id: u32, kind: ItemKind) -> Vec<u16> {
        self.shift
            .own(self.worker(id), |k| k == kind)
            .map(|thing| thing.id)
            .collect()
    }

    fn haul(&self, id: u32) -> (u16, usize) {
        match self.shift.open_work(self.worker(id), WorkKind::Haul) {
            Some(&Work::Haul { item, to, .. }) => (item, to),
            _ => panic!("no crate"),
        }
    }

    fn deliver(&self, id: u32) -> (u16, usize) {
        match self.shift.open_work(self.worker(id), WorkKind::Deliver) {
            Some(&Work::Deliver { item, to, .. }) => (item, to),
            _ => panic!("no parcel"),
        }
    }

    /// Makes the generator task of this variant whatever was drawn.
    fn set_generator(&mut self, id: u32, refuel: bool) {
        let w = self.worker(id);
        if let Some(&Work::Refuel { item }) = self.shift.open_work(w, WorkKind::Generator) {
            self.shift.destroy(item);
        }
        let new = if refuel {
            let shelf = self.shift.all(StationKind::FuelShelf)[0];
            let place = Place::Shelf {
                at: self.shift.shelf_places(shelf)[4],
                yaw: 0.0,
            };
            Work::Refuel {
                item: self.shift.create(ItemKind::Canister, id, place),
            }
        } else {
            Work::Switches {
                order: [2, 0, 3, 1],
                on: 0,
                panel: None,
            }
        };
        *self.shift.work(w, WorkKind::Generator).unwrap() = new;
    }
}

#[test]
fn everybody_gets_all_five_tasks_with_own_things() {
    let world = world(1);
    let (mut orders, mut fuel, mut pairs) = (Vec::new(), 0, Vec::new());
    for seed in 0..40 {
        let ids = [1, 2, 4, 5, 6, 7, 8];
        let shift = Shift::new(&world, &ids, seed);
        let mut seen: Vec<Item> = shift.items().collect();
        let mut zones = Vec::new();
        for id in ids {
            let list = shift.worklist(id).unwrap();
            assert_eq!(list.tasks.len(), 5);
            for kind in FOURTH {
                let line = list.tasks.iter().find(|t| t.kind == kind).unwrap();
                assert_eq!(line.state, WorkState::Assigned);
            }
            let room = |step: &dyn Fn(&Step) -> Option<u8>| {
                list.tasks.iter().find_map(|t| step(&t.step)).unwrap()
            };
            let from = room(&|s| match s {
                Step::TakeParcel { room } => Some(*room),
                _ => None,
            });
            let w = shift.workers.iter().position(|w| w.id == id).unwrap();
            let Some(&Work::Deliver { to, .. }) = shift.open_work(w, WorkKind::Deliver) else {
                panic!()
            };
            assert_ne!(from, shift.stations[to].room);
            pairs.push((from, shift.stations[to].room));
            let Some(&Work::Haul { to, .. }) = shift.open_work(w, WorkKind::Haul) else {
                panic!()
            };
            assert_ne!(shift.stations[to].room, room::WAREHOUSE);
            zones.push(to);
            orders.push(list.tasks.iter().map(|t| t.kind).collect::<Vec<_>>());
            fuel += list
                .tasks
                .iter()
                .filter(|t| matches!(t.step, Step::TakeFuel { .. }))
                .count();
            assert_eq!(list.points(), 0);
        }
        zones.sort();
        zones.dedup();
        assert_eq!(zones.len(), ids.len(), "a zone for each crate");
        // No two things in one place, no number twice.
        while let Some(item) = seen.pop() {
            assert!(
                seen.iter()
                    .all(|o| o.id != item.id && o.at.distance(item.at) > 0.3)
            );
        }
    }
    orders.sort_by_key(|o| format!("{o:?}"));
    orders.dedup();
    pairs.sort();
    pairs.dedup();
    assert!(orders.len() > 50, "{} orders", orders.len());
    assert!(pairs.len() > 30, "{} pairs", pairs.len());
    assert!((80..200).contains(&fuel), "{fuel} of 280 refuel");
}

#[test]
fn a_parcel_goes_to_its_shelf_once() {
    let mut play = Play::new(&[1, 2]);
    let (item, to) = play.deliver(1);
    play.grab(1, item);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Parcel)));
    assert_eq!(play.line(1, WorkKind::Deliver).state, WorkState::InProgress);
    assert!(
        play.shift.items().all(|i| i.id != item),
        "still on the shelf"
    );
    // Not on another shelf.
    let wrong = *(play.shift.all(StationKind::Shelf).iter())
        .find(|&&s| s != to)
        .unwrap();
    let wrong = play.shift.stations[wrong];
    play.use_spot(1, &wrong, 1);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Parcel)));
    assert!(
        play.view(1).notice.1.contains("belongs in"),
        "{:?}",
        play.view(1).notice
    );
    let right = play.shift.stations[to];
    play.use_spot(1, &right, 1);
    assert_eq!(play.line(1, WorkKind::Deliver).state, WorkState::Done);
    assert_eq!(play.view(1).points(), 0, "not confirmed yet");
    play.confirm(1);
    assert_eq!(play.view(1).points(), 10);
    assert_eq!(play.shift.hands(1), Hands(None));
    // It stays there and gives nothing more.
    play.grab(1, item);
    assert_eq!(play.shift.hands(1), Hands(None));
    assert!(play.shift.items().any(|i| i.id == item));
    assert_eq!(play.view(1).points(), 10);
}

#[test]
fn a_crate_takes_both_arms_and_goes_to_its_zone() {
    let mut play = Play::new(&[1, 2]);
    let (parcel, _) = play.deliver(1);
    play.grab(1, parcel);
    let (item, to) = play.haul(1);
    play.grab(1, item);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Crate)));
    assert!(!play.shift.hands(1).may_run());
    // The inventory is out of use: no slot, no other thing.
    let person = Play::at(1, &play.station(StationKind::Shelf, 0), 0, Acts::SLOT[2]);
    let selected = play.view(1).selected;
    play.press(person);
    assert_eq!(play.view(1).selected, selected);
    let rack = play.station(StationKind::LabTable, 0);
    play.use_spot(1, &rack, 0);
    assert!(play.items_of(1, ItemKind::Sample).is_empty());
    // Put down on the way and taken again.
    let zone = play.shift.stations[to];
    let other = play.station(
        StationKind::DropZone,
        usize::from(play.shift.all(StationKind::DropZone)[0] == to),
    );
    play.use_spot(1, &other, 0);
    assert_eq!(
        play.shift.hands(1),
        Hands(Some(ItemKind::Crate)),
        "somebody else's zone"
    );
    let spot = other.spots()[0] + other.direction();
    play.press(Play::person(1, spot, spot + other.direction(), Acts::DROP));
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Parcel)));
    let Step::TakeCrate { room, to } = play.line(1, WorkKind::Haul).step else {
        panic!()
    };
    assert_eq!((room, to), (other.room, zone.room));
    play.grab(1, item);
    play.use_spot(1, &zone, 0);
    assert_eq!(play.line(1, WorkKind::Haul).state, WorkState::Done);
    play.confirm(1);
    assert_eq!(play.view(1).points(), 15);
    let lies = play.shift.items().find(|i| i.id == item).unwrap();
    assert_eq!(lies.at, zone.spots()[0]);
}

#[test]
fn nobody_touches_other_peoples_things() {
    let mut play = Play::new(&[1, 2]);
    let things: Vec<Item> = play.shift.items().collect();
    for item in &things {
        let owner = play.shift.thing(item.id).unwrap().owner;
        let person = play.near(3 - owner, item.id, Acts::INTERACT);
        play.press(person);
        assert_eq!(play.shift.hands(3 - owner), Hands(None), "{item:?}");
        let notice = play.view(3 - owner).notice.1;
        assert!(notice.starts_with("Not yours"), "{item:?}: {notice}");
    }
    assert_eq!(play.shift.items().collect::<Vec<_>>(), things);
    // Another one's vial in a tray and sample holder are out of bounds as well.
    let (shelf, table) = (
        play.station(StationKind::MedicineShelf, 0),
        play.station(StationKind::SortingTable, 0),
    );
    play.use_spot(1, &shelf, 1);
    play.use_spot(1, &table, 0);
    let vial = play.shift.things.last().unwrap().id;
    assert!(matches!(
        play.shift.thing(vial).unwrap().place,
        Place::Tray { .. }
    ));
    play.grab(2, vial);
    assert_eq!(play.shift.hands(2), Hands(None));
}

#[test]
fn reach_and_walls_are_checked_here() {
    let mut play = Play::new(&[1, 2]);
    let (item, _) = play.deliver(1);
    let near = play.near(1, item, Acts::INTERACT);
    let thing = play.shift.thing(item).unwrap().item().unwrap();
    let away = (near.at - thing.at).with_y(0.0).normalize();
    // Too far, looking exactly at it.
    let far = Play::person(
        1,
        thing.at.with_y(0.0) + away * 2.6,
        thing.at + Vec3::Y * 0.07,
        Acts::INTERACT,
    );
    play.press(far);
    assert_eq!(play.shift.hands(1), Hands(None));
    // From behind the wall the shelf stands at: near enough, but not through it.
    let behind = Play::person(
        1,
        thing.at.with_y(0.0) - away * 0.9,
        thing.at + Vec3::Y * 0.07,
        Acts::INTERACT,
    );
    play.press(behind);
    assert_eq!(play.shift.hands(1), Hands(None));
    // Looking aside.
    play.press(Person {
        yaw: near.yaw + 1.0,
        ..near
    });
    assert_eq!(play.shift.hands(1), Hands(None));
    play.press(near);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Parcel)));
}

#[test]
fn slots_fill_up_and_things_can_be_put_down() {
    let mut play = Play::new(&[1]);
    let shelf = play.station(StationKind::MedicineShelf, 0);
    for _ in 0..5 {
        play.use_spot(1, &shelf, 1);
    }
    let view = play.view(1);
    assert!(view.slots.iter().all(Option::is_some));
    assert_eq!(play.items_of(1, view.slots[0].unwrap()).len().min(1), 1);
    assert_eq!(view.notice.1, "Your inventory is full");
    let Step::Sort {
        left,
        carried,
        right,
        ..
    } = play.line(1, WorkKind::Sort).step
    else {
        panic!()
    };
    assert_eq!((left, carried, right), (3, 3, 0));
    // Choose the second slot and drop it; it lies within reach.
    let front = Play::at(1, &shelf, 1, Acts::SLOT[1]);
    play.press(front);
    assert_eq!(play.view(1).selected, 1);
    play.press(Person {
        acts: Acts::DROP,
        ..front
    });
    let view = play.view(1);
    assert!(view.slots[1].is_none() && view.slots[0].is_some() && view.slots[2].is_some());
    assert_eq!(play.shift.hands(1), Hands(None));
    let dropped = play
        .shift
        .items()
        .find(|i| i.at.y == 0.0 && matches!(i.kind, ItemKind::Vial(_)))
        .unwrap();
    assert!(flat(dropped.at, front.at) < REACH);
    play.press(Play::person(
        1,
        front.at.with_y(0.0),
        dropped.at + Vec3::Y * 0.05,
        Acts::INTERACT,
    ));
    assert!(play.view(1).slots[1].is_some());
}

#[test]
fn refuelling_takes_a_long_press_at_a_free_generator() {
    let mut play = Play::new(&[1, 2]);
    for id in [1, 2] {
        play.set_generator(id, true);
    }
    let can = play.items_of(1, ItemKind::Canister)[0];
    let generator = play.station(StationKind::Generator, 0);
    play.use_spot(1, &generator, 0);
    assert_eq!(play.view(1).notice.1, "Generator: fuel needed");
    play.grab(1, can);
    let hold = Play::at(1, &generator, 0, Acts::INTERACT);
    for _ in 0..REFUEL_TICKS / 2 {
        play.step(&[hold]);
    }
    assert!((45..=50).contains(&play.view(1).progress.unwrap()));
    assert_eq!(play.shift.stance(1).doing, doppely::day::Doing::Work);
    // The other one is refused meanwhile.
    let can2 = play.items_of(2, ItemKind::Canister)[0];
    let near = play.near(2, can2, Acts::INTERACT);
    play.step(&[hold, near]);
    let second = Play::at(2, &generator, 0, Acts::default());
    play.step(&[hold, second]);
    play.step(&[
        hold,
        Person {
            acts: Acts::INTERACT,
            ..second
        },
    ]);
    assert_eq!(play.view(2).notice.1, "Somebody is using it");
    // Let go: from the beginning.
    play.step(&[Person {
        acts: Acts::default(),
        ..hold
    }]);
    assert_eq!(play.view(1).progress, None);
    assert_eq!(play.shift.stance(1).doing, doppely::day::Doing::Nothing);
    assert!(play.view(1).notice.1.contains("interrupted"));
    for _ in 0..REFUEL_TICKS {
        play.step(&[hold]);
    }
    assert_ne!(play.line(1, WorkKind::Generator).state, WorkState::Done);
    play.step(&[hold]);
    assert_eq!(play.line(1, WorkKind::Generator).state, WorkState::Done);
    assert!(play.items_of(1, ItemKind::Canister).is_empty());
    play.confirm(1);
    assert_eq!(play.view(1).points(), 20);
    assert!((play.shift.desks()).all(|d| matches!(d.shows, Shows::Idle | Shows::Broken)));
    // Looking away interrupts too.
    let hold = Play::at(2, &generator, 0, Acts::INTERACT);
    play.step(&[second]);
    play.step(&[hold]);
    play.step(&[Person {
        yaw: hold.yaw + 1.5,
        ..hold
    }]);
    assert!(play.view(2).notice.1.contains("interrupted"));
}

#[test]
fn switches_want_their_order() {
    let mut play = Play::new(&[1, 2]);
    for id in [1, 2] {
        play.set_generator(id, false);
    }
    let [panel, other] = [0, 1].map(|n| play.station(StationKind::Panel, n));
    let on = |play: &Play, id| match play.line(id, WorkKind::Generator).step {
        Step::Switches { on, .. } => on,
        _ => 4,
    };
    play.use_spot(1, &panel, 2);
    play.use_spot(1, &panel, 0);
    assert_eq!(on(&play, 1), 2);
    assert!(play.shift.desks().any(|d| d.shows == Shows::Levers(0b101)));
    // Somebody else's panel; the second one is free.
    play.step(&[
        Play::at(1, &panel, 0, Acts::default()),
        Play::at(2, &panel, 2, Acts::INTERACT),
    ]);
    assert_eq!((on(&play, 1), on(&play, 2)), (2, 0));
    play.step(&[
        Play::at(1, &panel, 0, Acts::default()),
        Play::at(2, &panel, 2, Acts::default()),
    ]);
    // Wrong one: everything goes back.
    play.use_spot(1, &panel, 1);
    assert_eq!(on(&play, 1), 0);
    assert!(play.view(1).notice.1.contains("Wrong switch"));
    play.use_spot(1, &panel, 2);
    play.use_spot(1, &other, 2);
    assert_eq!(on(&play, 1), 1, "two panels do not add up");
    for lever in [0, 3, 1] {
        play.use_spot(1, &other, lever);
    }
    assert_eq!(play.line(1, WorkKind::Generator).state, WorkState::Done);
    play.confirm(1);
    assert_eq!(play.view(1).points(), 20);
    assert!((play.shift.desks()).all(|d| matches!(d.shows, Shows::Idle | Shows::Broken)));
    // Walking away frees the panel.
    play.use_spot(2, &panel, 2);
    assert_eq!(on(&play, 2), 1);
    play.press(Play::person(
        2,
        panel.point(0.0, 6.0, 0.0),
        panel.spots()[0],
        Acts::default(),
    ));
    assert_eq!(on(&play, 2), 0);
    assert!(play.shift.machines.iter().all(|m| m.user.is_none()));
}

#[test]
fn sorting_counts_only_the_right_trays() {
    let mut play = Play::new(&[1]);
    let shelf = play.station(StationKind::MedicineShelf, 0);
    let table = play.station(StationKind::SortingTable, 0);
    let tray = |sign: Sign| Sign::ALL.iter().position(|&s| s == sign).unwrap();
    play.use_spot(1, &shelf, 1);
    let Hands(Some(ItemKind::Vial(sign))) = play.shift.hands(1) else {
        panic!()
    };
    let wrong = (tray(sign) + 1) % 3;
    play.use_spot(1, &table, wrong);
    let right = |play: &Play| match play.line(1, WorkKind::Sort).step {
        Step::Sort { right, .. } => right,
        _ => 6,
    };
    assert_eq!(right(&play), 0);
    assert!(play.view(1).notice.1.contains("Wrong tray"));
    // Back out of the tray and into the right one.
    let vial = play.shift.things.last().unwrap().id;
    play.grab(1, vial);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Vial(sign))));
    play.use_spot(1, &table, tray(sign));
    assert_eq!(right(&play), 1);
    for expected in 2..=6 {
        play.use_spot(1, &shelf, 1);
        let Hands(Some(ItemKind::Vial(sign))) = play.shift.hands(1) else {
            panic!("no vial")
        };
        play.use_spot(1, &table, tray(sign));
        assert_eq!(right(&play), expected);
    }
    assert_eq!(play.line(1, WorkKind::Sort).state, WorkState::Done);
    play.confirm(1);
    assert_eq!(play.view(1).points(), 15);
    assert!(
        play.shift
            .things
            .iter()
            .all(|t| !matches!(t.kind, ItemKind::Vial(_)))
    );
    play.use_spot(1, &shelf, 1);
    assert_eq!(play.shift.hands(1), Hands(None));
}

#[test]
fn research_goes_three_rounds_and_mistakes_cost_one() {
    let mut play = Play::new(&[1, 2]);
    let table = play.station(StationKind::LabTable, 0);
    let analyser = play.station(StationKind::Analyzer, 0);
    let wait = |play: &mut Play, ticks: u32| {
        let idle = Play::at(1, &analyser, 0, Acts::default());
        for _ in 0..ticks {
            play.step(&[idle]);
        }
    };
    let wanted = |play: &Play| match play.line(1, WorkKind::Research).step {
        Step::GiveReagent { sign, .. } => Sign::ALL.iter().position(|&s| s == sign).unwrap(),
        step => panic!("{step:?}"),
    };
    let insert = |play: &mut Play| {
        play.use_spot(1, &table, 0);
        assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Sample)));
        play.use_spot(1, &analyser, 0);
        assert_eq!(play.shift.hands(1), Hands(None));
        wait(play, ANALYSIS_TICKS - 3);
        assert!(play.shift.desks().any(|d| d.shows == Shows::Busy));
        wait(play, 4);
    };
    play.use_spot(1, &table, 1);
    assert_eq!(
        play.shift.hands(1),
        Hands(None),
        "no reagent before an analysis"
    );
    insert(&mut play);
    // Occupied for everybody else.
    play.use_spot(2, &table, 0);
    play.use_spot(2, &analyser, 0);
    assert_eq!(play.view(2).notice.1, "Somebody is using it");
    // The wrong reagent spoils the sample.
    let wrong = (wanted(&play) + 1) % 3;
    play.use_spot(1, &table, 1 + wrong);
    play.use_spot(1, &analyser, 1);
    assert_eq!(
        play.line(1, WorkKind::Research).step,
        Step::TakeSample { round: 1 }
    );
    assert_eq!(play.shift.hands(1), Hands(None));
    for round in 1..=3 {
        assert_eq!(
            play.line(1, WorkKind::Research).step,
            Step::TakeSample { round }
        );
        insert(&mut play);
        let right = wanted(&play);
        // Changing one's mind at the table: still one reagent.
        play.use_spot(1, &table, 1 + (right + 1) % 3);
        play.use_spot(1, &table, 1 + right);
        assert_eq!(play.view(1).slots.iter().flatten().count(), 1);
        play.use_spot(1, &analyser, 1);
    }
    assert_eq!(play.line(1, WorkKind::Research).state, WorkState::Done);
    play.confirm(1);
    assert_eq!(play.view(1).points(), 30);
    assert!(play.shift.machines.iter().all(|m| m.user.is_none()));
}

#[test]
fn a_forgotten_analysis_frees_the_analyser() {
    let mut play = Play::new(&[1]);
    let table = play.station(StationKind::LabTable, 0);
    let analyser = play.station(StationKind::Analyzer, 1);
    play.use_spot(1, &table, 0);
    play.use_spot(1, &analyser, 0);
    let away = Play::at(1, &play.station(StationKind::Shelf, 0), 0, Acts::default());
    for _ in 0..ANALYSIS_TICKS + ABANDONED_TICKS + 2 {
        play.tick += 1;
        play.shift.tick(&[away], play.tick);
    }
    assert!(play.shift.machines.iter().all(|m| m.user.is_none()));
    assert_eq!(
        play.line(1, WorkKind::Research).step,
        Step::TakeSample { round: 1 }
    );
}

/// What was put down on the way is named by the room it lies in, and a sample can be replaced.
#[test]
fn things_left_behind_are_not_lost() {
    let mut play = Play::new(&[1]);
    play.set_generator(1, true);
    let lab = play.station(StationKind::LabTable, 0);
    let leave = |play: &mut Play| {
        let away = Play::at(1, &lab, 0, Acts::DROP);
        play.press(Play::person(
            1,
            away.at.with_y(0.0),
            away.at + lab.direction(),
            Acts::DROP,
        ));
        assert_eq!(play.shift.hands(1), Hands(None));
    };
    let can = play.items_of(1, ItemKind::Canister)[0];
    let step = |play: &Play| play.line(1, WorkKind::Generator).step;
    assert_eq!(
        step(&play),
        Step::TakeFuel {
            room: room::WAREHOUSE
        }
    );
    play.grab(1, can);
    leave(&mut play);
    assert_eq!(step(&play), Step::TakeFuel { room: lab.room });
    play.use_spot(1, &lab, 0);
    let first = play.items_of(1, ItemKind::Sample);
    leave(&mut play);
    let line = play.line(1, WorkKind::Research);
    assert_eq!(line.step, Step::TakeSample { round: 1 });
    play.use_spot(1, &lab, 0);
    let second = play.items_of(1, ItemKind::Sample);
    assert!(second.len() == 1 && second != first);
    play.use_spot(1, &lab, 0);
    assert_eq!(play.items_of(1, ItemKind::Sample), second);
    assert_eq!(play.view(1).notice.1, "You already took a sample");
    let shelf = play.station(StationKind::MedicineShelf, 0);
    play.use_spot(1, &shelf, 1);
    leave(&mut play);
    let Step::Sort { lost, .. } = play.line(1, WorkKind::Sort).step else {
        panic!()
    };
    assert_eq!(lost, Some(lab.room));
}

#[test]
fn nobody_keeps_a_panel_for_good() {
    let mut play = Play::new(&[1, 2, 3]);
    for id in [1, 2, 3] {
        play.set_generator(id, id == 3);
    }
    let panel = play.station(StationKind::Panel, 0);
    play.use_spot(1, &panel, 2);
    let idle = Play::at(1, &panel, 2, Acts::default());
    for _ in 0..PANEL_IDLE_TICKS - 3 {
        play.step(&[idle]);
    }
    play.step(&[idle, Play::at(2, &panel, 2, Acts::INTERACT)]);
    assert_eq!(play.view(2).notice.1, "Somebody is using it");
    for _ in 0..2 {
        play.step(&[idle]);
    }
    assert_eq!(play.view(1).notice.1, "Too slow: the switches went back");
    play.step(&[idle, Play::at(2, &panel, 2, Acts::default())]);
    play.use_spot(2, &panel, 2);
    assert_eq!(
        play.line(2, WorkKind::Generator).state,
        WorkState::InProgress
    );
    play.use_spot(3, &panel, 0);
    assert!(play.view(3).notice.1.ends_with("to refuel a generator"));
}

#[test]
fn a_crate_does_not_go_through_a_wall() {
    let mut play = Play::new(&[1]);
    let (item, to) = play.haul(1);
    play.grab(1, item);
    let zone = play.shift.stations[to];
    let middle = zone.spots()[0];
    // Behind the wall the zone lies at.
    let behind = middle - zone.direction() * 0.97;
    play.press(Play::person(1, behind, middle, Acts::DROP));
    assert_ne!(play.line(1, WorkKind::Haul).state, WorkState::Done);
    let mut play = Play::new(&[1]);
    play.grab(1, item);
    let front = middle + zone.direction() * 0.8;
    play.press(Play::person(1, front, middle, Acts::DROP));
    assert_eq!(play.line(1, WorkKind::Haul).state, WorkState::Done);
    assert!(!play.view(1).items.contains(&item), "no mark any more");
}

#[test]
fn of_two_presses_in_one_tick_one_wins() {
    let mut winners = Vec::new();
    for offset in 0..2 {
        let mut play = Play::new(&[1, 2]);
        play.tick += offset;
        for id in [1, 2] {
            play.set_generator(id, false);
        }
        let panel = play.station(StationKind::Panel, 0);
        play.step(&[
            Play::at(1, &panel, 2, Acts::INTERACT),
            Play::at(2, &panel, 2, Acts::INTERACT),
        ]);
        let on: Vec<u8> = [1, 2]
            .map(|id| match play.line(id, WorkKind::Generator).step {
                Step::Switches { on, .. } => on,
                _ => panic!(),
            })
            .to_vec();
        assert_eq!(on.iter().sum::<u8>(), 1, "{on:?}");
        let loser = if on[0] == 1 { 2 } else { 1 };
        assert_eq!(play.view(loser).notice.1, "Somebody is using it");
        assert_eq!(
            play.line(loser, WorkKind::Generator).state,
            WorkState::Assigned
        );
        winners.push(loser);
    }
    assert_ne!(winners[0], winners[1], "nobody is always the first");
}

#[test]
fn whoever_leaves_takes_everything_along() {
    let mut play = Play::new(&[1, 2]);
    let others: Vec<Item> = {
        let own = play.view(2).items;
        play.shift.items().filter(|i| own.contains(&i.id)).collect()
    };
    let table = play.station(StationKind::LabTable, 0);
    let analyser = play.station(StationKind::Analyzer, 0);
    play.use_spot(1, &table, 0);
    play.use_spot(1, &analyser, 0);
    let (parcel, _) = play.deliver(1);
    play.grab(1, parcel);
    assert!(play.shift.machines.iter().any(|m| m.user == Some(1)));
    play.shift.leave(1, Vec3::ZERO);
    assert!(play.shift.worklist(1).is_none());
    assert_eq!(play.shift.hands(1), Hands(None));
    assert_eq!(play.shift.items().collect::<Vec<_>>(), others);
    assert!((play.shift.desks()).all(|d| matches!(d.shows, Shows::Idle | Shows::Broken)));
    play.use_spot(2, &table, 0);
    play.use_spot(2, &analyser, 0);
    assert!(play.shift.machines.iter().any(|m| m.user == Some(2)));
    // In the middle of refuelling as well.
    play.set_generator(2, true);
    let can = play.items_of(2, ItemKind::Canister)[0];
    play.grab(2, can);
    play.step(&[Play::at(
        2,
        &play.station(StationKind::Generator, 1),
        0,
        Acts::INTERACT,
    )]);
    play.shift.leave(2, Vec3::ZERO);
    assert!(play.shift.things.is_empty() && play.shift.machines.iter().all(|m| m.user.is_none()));
}

#[test]
fn doppelganger_has_no_tasks_points_quota_or_late_fine() {
    for count in [4, 8] {
        let employees: Vec<_> = (1..count).collect();
        let mut shift = on_day(4, &employees, Some(count));
        let quota = employees
            .iter()
            .map(|&id| shift.worklist(id).unwrap().quota)
            .sum::<u16>();
        assert_eq!(shift.quota(), quota);
        assert_eq!(shift.points(), 0);
        assert!(shift.worklist(count).unwrap().tasks.is_empty());
        let at = shift
            .floors
            .iter()
            .find(|(id, _, _)| *id == room::BARRACKS)
            .map(|(_, a, b)| (*a + *b) / 2.0)
            .unwrap();
        let mut people: Vec<_> = employees
            .iter()
            .map(|&id| Play::person(id, at, at + Vec3::Z, Acts::default()))
            .collect();
        people.push(Play::away(count, Acts::SCREEN));
        shift.tick(&people, 1);
        assert!(shift.stance(count).screen);
        let result = shift.end(&people);
        assert_eq!(result.late, 0);
        assert_eq!(result.fine, quota);
        assert!(shift.worklist(count).unwrap().result.is_none());
        assert!(shift.stance(count).still);
    }
}

#[test]
fn doppelganger_departure_returns_foreign_item_without_changing_quota() {
    let mut play = Play::new(&[1]);
    play.shift.add(9, Rights::Doppelganger(1), Vec::new());
    play.set_generator(1, true);
    let can = play.items_of(1, ItemKind::Canister)[0];
    let at = play.near(9, can, Acts::INTERACT).at;
    play.grab(9, can);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Canister)));
    let quota = play.shift.quota();
    play.shift.leave(9, at);
    let thing = play.shift.thing(can).unwrap();
    assert_eq!(thing.owner, 1);
    assert_eq!(thing.item().unwrap().at, at.with_y(0.0));
    assert_eq!(play.shift.quota(), quota);
    assert!(play.shift.worklist(9).is_none());
    assert!(play.view(1).items.contains(&can));
}

impl Play {
    /// Employees and the doppelganger 9.
    fn with_doppelganger(employees: &[u32]) -> Self {
        let mut play = Self::new(employees);
        play.shift.add(9, Rights::Doppelganger(1), Vec::new());
        play
    }

    /// Time passes without anybody doing anything.
    fn later(&mut self, ticks: u32) {
        self.tick += ticks;
    }

    fn lies(&self, item: u16) -> Vec3 {
        self.shift.thing(item).unwrap().item().unwrap().at
    }

    fn refused(&self, id: u32) -> String {
        self.view(id).hint
    }

    /// Looks at a thing and leaves the key alone: what the hint would say.
    fn glance(&mut self, id: u32, item: u16) -> String {
        let person = self.near(id, item, Acts::default());
        self.step(&[person]);
        self.refused(id)
    }
}

#[test]
fn a_doppelganger_moves_one_foreign_thing_with_pauses_and_a_limit() {
    let mut play = Play::with_doppelganger(&[1, 2]);
    play.set_generator(1, true);
    let (parcel, to) = play.deliver(1);
    let can = play.items_of(1, ItemKind::Canister)[0];
    let home = play.line(1, WorkKind::Deliver).step;
    play.grab(9, parcel);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Parcel)));
    // Its owner is told where it was, not who has it.
    assert_eq!(play.line(1, WorkKind::Deliver).step, home);
    assert!(play.view(1).items.contains(&parcel));
    // One thing at a time, the crate included.
    assert_eq!(play.glance(9, can), "You can carry only one thing");
    let (crate_, _) = play.haul(1);
    play.grab(9, crate_);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Parcel)));
    let front = Play::at(9, &play.station(StationKind::FuelShelf, 0), 1, Acts::DROP);
    for round in 1..=MOVES {
        play.press(front);
        assert_eq!(play.shift.hands(9), Hands(None), "round {round}");
        assert_eq!(play.glance(9, parcel), "Wait 20 s");
        play.later(REST_TICKS);
        if round < MOVES {
            play.grab(9, parcel);
            assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Parcel)));
        }
    }
    assert_eq!(play.glance(9, parcel), "You have moved this one enough");
    play.grab(9, parcel);
    assert_eq!(play.shift.hands(9), Hands(None));
    // Another thing may still be taken, and the owner finishes the task.
    play.grab(9, can);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Canister)));
    play.press(front);
    play.grab(1, parcel);
    let shelf = play.shift.stations[to];
    play.use_spot(1, &shelf, 1);
    assert_eq!(play.line(1, WorkKind::Deliver).state, WorkState::Done);
    play.later(REST_TICKS);
    assert_eq!(play.glance(9, parcel), "Finished work cannot be undone");
    play.grab(9, parcel);
    assert_eq!(play.shift.hands(9), Hands(None));
}

#[test]
fn what_a_doppelganger_holds_is_put_down_after_a_while() {
    let mut play = Play::with_doppelganger(&[1]);
    play.set_generator(1, true);
    let (crate_, to) = play.haul(1);
    let hold = play.near(9, crate_, Acts::default());
    play.grab(9, crate_);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Crate)));
    play.later(CARRY_TICKS - 10);
    play.step(&[hold]);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Crate)));
    play.later(10);
    play.step(&[hold]);
    assert_eq!(play.shift.hands(9), Hands(None));
    assert!(play.view(9).notice.1.starts_with("Time is up"));
    let room = play.shift.room_at(play.lies(crate_));
    let Step::TakeCrate { room: told, .. } = play.line(1, WorkKind::Haul).step else {
        panic!()
    };
    assert_eq!(told, room);
    play.grab(1, crate_);
    let zone = play.shift.stations[to];
    play.use_spot(1, &zone, 0);
    assert_eq!(play.line(1, WorkKind::Haul).state, WorkState::Done);

    // A pocket is no hiding place.
    let can = play.items_of(1, ItemKind::Canister)[0];
    let hold = play.near(9, can, Acts::default());
    play.later(REST_TICKS);
    play.grab(9, can);
    let slot = (play.view(9).selected as usize + 1) % SLOTS;
    play.press(hold_key(hold, Acts::SLOT[slot]));
    assert_eq!(play.shift.hands(9), Hands(None));
    play.later(CARRY_TICKS);
    play.step(&[hold]);
    assert!(play.view(9).slots.iter().all(Option::is_none));
    assert!(play.shift.thing(can).unwrap().item().is_some());
}

#[test]
fn a_doppelganger_can_undo_sorting_only_until_it_is_done() {
    let mut play = Play::with_doppelganger(&[1, 2]);
    let shelf = play.station(StationKind::MedicineShelf, 0);
    let table = play.station(StationKind::SortingTable, 0);
    let tray = |sign: Sign| Sign::ALL.iter().position(|&s| s == sign).unwrap();
    let sorted = |play: &Play, id: u32| match play.line(id, WorkKind::Sort).step {
        Step::Sort { right, .. } => right,
        _ => 6,
    };
    let take = |play: &mut Play, id: u32| {
        play.use_spot(id, &shelf, 1);
        let Hands(Some(ItemKind::Vial(sign))) = play.shift.hands(id) else {
            panic!("no vial")
        };
        sign
    };
    let sign = take(&mut play, 1);
    play.use_spot(1, &table, tray(sign));
    assert_eq!(sorted(&play, 1), 1);
    let vial = play.items_of(1, ItemKind::Vial(sign))[0];
    play.grab(9, vial);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Vial(sign))));
    assert_eq!(sorted(&play, 1), 0);
    // Back where it counts is help, not sabotage.
    play.use_spot(9, &table, tray(sign));
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Vial(sign))));
    assert_eq!(play.refused(9), "Not into the tray of its colour");
    play.use_spot(9, &table, (tray(sign) + 1) % 3);
    assert_eq!(play.shift.hands(9), Hands(None));
    // Both finish at the same table.
    let other = take(&mut play, 2);
    play.use_spot(2, &table, tray(other));
    assert_eq!(sorted(&play, 2), 1);
    play.grab(1, vial);
    play.use_spot(1, &table, tray(sign));
    assert_eq!(sorted(&play, 1), 1);
    for id in [1, 2] {
        for _ in 1..6 {
            let sign = take(&mut play, id);
            play.use_spot(id, &table, tray(sign));
        }
        assert_eq!(play.line(id, WorkKind::Sort).state, WorkState::Done);
    }
}

#[test]
fn a_sample_in_a_doppelgangers_hands_does_not_stop_the_research() {
    let mut play = Play::with_doppelganger(&[1]);
    let table = play.station(StationKind::LabTable, 0);
    play.use_spot(1, &table, 0);
    let sample = play.items_of(1, ItemKind::Sample)[0];
    let front = Play::at(1, &play.station(StationKind::FuelShelf, 0), 1, Acts::DROP);
    play.press(front);
    play.grab(9, sample);
    assert_eq!(play.shift.hands(9), Hands(Some(ItemKind::Sample)));
    assert_eq!(
        play.line(1, WorkKind::Research).step,
        Step::TakeSample { round: 1 }
    );
    play.use_spot(1, &table, 0);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Sample)));
    assert_eq!(play.shift.hands(9), Hands(None));
}

/// Nothing but carrying: the machines stay the employees'.
#[test]
fn a_doppelganger_uses_no_workplace() {
    let mut play = Play::with_doppelganger(&[1]);
    play.set_generator(1, true);
    let can = play.items_of(1, ItemKind::Canister)[0];
    play.grab(9, can);
    for (kind, spot) in [
        (StationKind::Generator, 0),
        (StationKind::Panel, 0),
        (StationKind::MedicineShelf, 1),
        (StationKind::LabTable, 0),
        (StationKind::LabTable, 1),
        (StationKind::Analyzer, 0),
    ] {
        let s = play.station(kind, 0);
        play.use_spot(9, &s, spot);
        assert!(
            play.shift.machines.iter().all(|m| m.user.is_none()),
            "{kind:?}"
        );
        assert_eq!(play.view(9).slots.iter().flatten().count(), 1, "{kind:?}");
    }
    assert!(play.view(9).tasks.is_empty() && play.view(9).items.is_empty());
}

fn hold_key(person: Person, acts: Acts) -> Person {
    Person { acts, ..person }
}

/// What one client is told never mentions anybody else.
#[test]
fn a_worklist_is_about_its_owner_only() {
    let mut play = Play::new(&[1, 2, 3]);
    let before = [2, 3].map(|id| play.view(id));
    let (item, _) = play.deliver(1);
    play.grab(1, item);
    assert_eq!([2, 3].map(|id| play.view(id)), before);
    let lists = [1, 2, 3].map(|id| play.view(id).items);
    for (i, list) in lists.iter().enumerate() {
        for other in &lists[i + 1..] {
            assert!(list.iter().all(|id| !other.contains(id)));
        }
    }
}

#[test]
fn boxes_are_entered_where_the_ray_meets_them() {
    let cube = |from: Vec3, way: Vec3| ray_box(from, way, Vec3::splat(-1.0), Vec3::ONE);
    assert_eq!(cube(Vec3::new(-3.0, 0.0, 0.0), Vec3::X), Some(2.0));
    assert_eq!(cube(Vec3::ZERO, Vec3::X), Some(0.0));
    assert_eq!(cube(Vec3::new(-3.0, 0.0, 0.0), Vec3::NEG_X), None);
    assert_eq!(cube(Vec3::new(-3.0, 2.0, 0.0), Vec3::X), None);
}

/// Wherever somebody stands in reach, what they point at is what they get.
#[test]
fn every_spot_can_be_aimed_at_from_every_free_cell() {
    use doppely::map::stations::{Grid, reaches};
    let map = map(1);
    let play = Play::new(&[1]);
    let grid = Grid::new(&map, &play.shift.stations);
    let mut wrong = Vec::new();
    let mut seen = 0;
    for (i, s) in play.shift.stations.iter().enumerate() {
        for (n, spot) in s.spots().into_iter().enumerate() {
            let wanted = match s.kind {
                StationKind::SortingTable => Target::Tray(Sign::ALL[n]),
                StationKind::Panel => Target::Lever(i, n as u8),
                StationKind::LabTable if n > 0 => Target::Bottle(Sign::ALL[n - 1]),
                StationKind::LabTable => Target::Rack,
                _ => Target::Station(i),
            };
            for cell in (0..64).flat_map(|y| (0..64).map(move |x| doppely::map::Cell { x, y })) {
                if !grid.free(cell) || !reaches(cell, spot) {
                    continue;
                }
                let person = Play::person(1, cell.world_center(), spot, Acts::default());
                let aimed = play.shift.aimed(&person);
                let small = |t: &&Target| !matches!(t, Target::Station(_) | Target::Thing(_));
                let first = match wanted {
                    Target::Station(_) => aimed.iter().find(|t| **t == wanted),
                    _ => aimed.iter().find(small),
                };
                // Behind a wall nothing is aimed at.
                if let Some(first) = first {
                    seen += 1;
                    if *first != wanted {
                        wrong.push((s.kind, n, cell, *first));
                    }
                }
            }
        }
    }
    assert!(seen > 100, "{seen}");
    assert!(wrong.is_empty(), "{} of {seen}: {wrong:?}", wrong.len());
}

// ---- Stage 6: the device and the day -----------------------------------------------------------

use doppely::day::{self, LATE_FINE};

fn barracks(shift: &Shift) -> Vec3 {
    let room = shift.floors.iter().find(|(id, ..)| *id == room::BARRACKS);
    let &(_, min, max) = room.unwrap();
    (min + max) / 2.0
}

fn standing(id: u32, at: Vec3) -> Person {
    Person {
        at: at.with_y(character::CENTER_HEIGHT),
        ..Play::away(id, Acts::default())
    }
}

#[test]
fn a_task_counts_once_and_only_after_it_is_confirmed() {
    let mut play = Play::new(&[1, 2]);
    // Nothing is done yet.
    play.confirm(1);
    assert_eq!((play.view(1).points(), play.shift.points()), (0, 0));
    assert_eq!(play.view(1).notice.1, "Nothing to confirm yet");
    play.complete(1, &[WorkKind::Deliver, WorkKind::Sort]);
    assert_eq!(play.shift.points(), 0);
    // Not with somebody else's device, and not without raising the own one.
    play.confirm(2);
    play.press(Play::away(1, Acts::INTERACT));
    assert_eq!(play.shift.points(), 0);
    // One press, one task. Holding E is one press.
    play.press(Play::away(1, Acts::SCREEN));
    for _ in 0..5 {
        play.step(&[Play::away(1, Acts::INTERACT)]);
    }
    let first = play.view(1).points();
    assert!([10, 15].contains(&first), "{first}");
    play.step(&[Play::away(1, Acts::default())]);
    play.press(Play::away(1, Acts::INTERACT));
    assert_eq!(play.view(1).points(), 25);
    play.press(Play::away(1, Acts::INTERACT));
    assert_eq!((play.view(1).points(), play.shift.points()), (25, 25));
    assert_eq!(play.view(2).points(), 0);
    // A confirmed task cannot be finished or begun again.
    play.complete(1, &[WorkKind::Sort]);
    assert_eq!(play.line(1, WorkKind::Sort).state, WorkState::Confirmed);
    let shelf = play.station(StationKind::MedicineShelf, 0);
    play.press(Play::away(1, Acts::SCREEN));
    play.use_spot(1, &shelf, 1);
    assert_eq!(play.shift.hands(1), Hands(None));
}

#[test]
fn hands_rest_while_the_screen_is_up() {
    let mut play = Play::new(&[1]);
    let (item, _) = play.deliver(1);
    let raise = |play: &mut Play| play.press(Play::away(1, Acts::SCREEN));
    raise(&mut play);
    assert!(play.shift.stance(1).screen);
    play.grab(1, item);
    assert_eq!(play.shift.hands(1), Hands(None), "took with the screen up");
    play.press(Play::away(1, Acts::SLOT[2]));
    assert_eq!(play.view(1).selected, 0);
    raise(&mut play);
    assert!(!play.shift.stance(1).screen);
    play.grab(1, item);
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Parcel)));
    raise(&mut play);
    play.press(Play::away(1, Acts::DROP));
    assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Parcel)));
    raise(&mut play);
    play.press(Play::away(1, Acts::DROP));
    // Both arms hold a crate.
    let (crate_, _) = play.haul(1);
    play.grab(1, crate_);
    raise(&mut play);
    assert!(!play.shift.stance(1).screen);
    assert!(play.view(1).notice.1.contains("hands are full"));
}

#[test]
fn refuelling_goes_on_whatever_is_pressed() {
    let mut play = Play::new(&[1]);
    play.set_generator(1, true);
    let can = play.items_of(1, ItemKind::Canister)[0];
    play.grab(1, can);
    let generator = play.station(StationKind::Generator, 0);
    play.step(&[Play::at(1, &generator, 0, Acts::INTERACT)]);
    let both = Acts::INTERACT.with(Acts::SCREEN, true);
    for _ in 0..=REFUEL_TICKS {
        play.step(&[Play::at(1, &generator, 0, both)]);
    }
    assert_eq!(play.line(1, WorkKind::Generator).state, WorkState::Done);
    assert!(!play.shift.stance(1).screen);
}

#[test]
fn the_day_ends_with_the_confirmed_points() {
    let mut play = Play::new(&[1, 2, 3]);
    let quota = play.shift.quota();
    assert_eq!(
        quota,
        [1, 2, 3].iter().map(|&id| play.view(id).quota).sum::<u16>()
    );
    use WorkKind::*;
    // 65 by the quota and two more tasks after it.
    play.complete(1, &[Haul, Generator, Research, Deliver, Sort]);
    for _ in 0..5 {
        play.confirm(1);
    }
    // Enough done, not enough confirmed.
    play.complete(2, &[Haul, Generator, Research]);
    play.confirm(2);
    let second = play.view(2).points();
    assert!(second < play.view(2).quota);
    let home = barracks(&play.shift);
    let hall = Vec3::new(-50.0, 0.0, -50.0);
    play.press(Play::away(3, Acts::SCREEN));
    let people = [standing(1, home), standing(2, home), standing(3, hall)];
    let team = play.shift.end(&people);
    let points = 90 + second;
    assert_eq!((team.quota, team.points, team.late), (quota, points, 1));
    assert_eq!(team.short, quota - points);
    assert_eq!(team.fine, team.short + LATE_FINE);
    let own = [1, 2, 3].map(|id| play.view(id).result.unwrap());
    assert!(own[0].met && own[0].in_time && own[0].points == 90);
    // A bonus plus any task confirmed after the actual personal quota was reached.
    assert!((5..=6).contains(&own[0].funds), "{:?}", own[0]);
    assert!(!own[1].met && own[1].in_time && own[1].funds == 0);
    assert!(!own[2].met && !own[2].in_time && own[2].points == 0);
    // Nothing moves any more.
    assert!([1, 2, 3].iter().all(|&id| play.shift.stance(id).still));
    assert!(!play.shift.stance(3).screen);
    play.confirm(2);
    let (item, _) = play.deliver(3);
    play.grab(3, item);
    assert_eq!(play.shift.hands(3), Hands(None));
    assert_eq!(play.shift.points(), points);
    assert!([1, 2, 3].iter().all(|&id| !play.shift.stance(id).screen));
}

#[test]
fn whoever_leaves_does_the_team_no_harm() {
    let mut play = Play::new(&[1, 2, 3]);
    use WorkKind::*;
    play.complete(1, &[Generator]);
    play.confirm(1);
    play.complete(2, &[Haul, Generator, Research, Deliver, Sort]);
    for _ in 0..5 {
        play.confirm(2);
    }
    let (q2, q3) = (play.view(2).quota, play.view(3).quota);
    // The points already earned stay with the team; the unearned quota leaves.
    play.shift.leave(1, Vec3::ZERO);
    assert_eq!(
        (play.shift.points(), play.shift.quota()),
        (110, 20 + q2 + q3)
    );
    play.shift.leave(2, Vec3::ZERO);
    assert_eq!(
        (play.shift.points(), play.shift.quota()),
        (110, 20 + q2 + q3)
    );
    play.shift.leave(3, Vec3::ZERO);
    assert_eq!((play.shift.points(), play.shift.quota()), (110, 20 + q2));
    let team = play.shift.end(&[]);
    assert_eq!((team.short, team.late, team.fine), (0, 0, 0));
}

/// The quota can be reached on every map, and the last half minute is enough to come back.
#[test]
fn every_map_gives_enough_work_and_a_way_home_in_time() {
    use doppely::map::Cell;
    use doppely::map::stations::Grid;
    let mut farthest = 0;
    for seed in 0..60 {
        let map = map(seed);
        let world = WorldDescription::build(&map).unwrap();
        let ids = [1, 2, 3, 4, 5, 6, 7];
        let shift = Shift::new(&world, &ids, seed);
        for id in ids {
            let tasks = shift.worklist(id).unwrap().tasks;
            let points: u16 = tasks.iter().map(|t| t.kind.points() as u16).sum();
            assert!(points >= day::quota(4), "map {seed}: {points}");
        }
        let grid = Grid::new(&map, &shift.stations);
        let cells = || (0..64).flat_map(|y| (0..64).map(move |x| Cell { x, y }));
        let home = |cell: Cell| shift.room_at(cell.world_center()) == room::BARRACKS;
        // From the barracks outwards: the steps to every cell at once.
        let mut steps = vec![None; 64 * 64];
        let mut wave: Vec<Cell> = cells().filter(|&c| home(c) && grid.free(c)).collect();
        assert!(!wave.is_empty());
        let mut far = 0;
        while !wave.is_empty() {
            for cell in &wave {
                steps[cell.generator_index()].get_or_insert(far);
            }
            let mut next: Vec<Cell> = (wave.iter())
                .flat_map(|&c| {
                    let open =
                        doppely::map::Side::ALL.map(|s| (grid.open(c, s)).then(|| c.neighbor(s)));
                    open.into_iter().flatten().flatten()
                })
                .filter(|c| steps[c.generator_index()].is_none())
                .collect();
            next.sort_by_key(|c| c.generator_index());
            next.dedup();
            wave = next;
            far += 1;
        }
        // Nobody works where the way home was not measured.
        for station in &shift.stations {
            let reached = cells().any(|c| {
                let near = c.world_center().distance(station.spots()[0]) < 3.0;
                near && steps[c.generator_index()].is_some()
            });
            assert!(reached, "map {seed}: {station:?}");
        }
        farthest = farthest.max(far);
    }
    let seconds = farthest as f32 / character::RUN_SPEED;
    println!("the farthest way home: {farthest} m, {seconds:.1} s");
    let given = (day::DAY_MINUTES - day::WORK_MINUTES) as f32;
    assert!(seconds < given, "{farthest} m take {seconds:.1} s");
}

// ---- The week ----------------------------------------------------------------------------------

fn on_day(day: u8, employees: &[u32], doppelganger: Option<u32>) -> Shift {
    let morning = Morning {
        day,
        employees,
        doppelganger,
        ..default()
    };
    Shift::begin_day(&world(1), &morning, 5)
}

/// The doppelganger is number 9.
fn day_play(day: u8, employees: &[u32]) -> Play {
    Play {
        shift: on_day(day, employees, Some(9)),
        tick: 1000,
    }
}

impl Play {
    /// Holds E at a place for so many ticks, then lets go.
    fn hold(&mut self, id: u32, s: &Station, spot: usize, ticks: u32) {
        for _ in 0..ticks {
            self.step(&[Self::at(id, s, spot, Acts::INTERACT)]);
        }
        self.step(&[Self::at(id, s, spot, Acts::default())]);
    }

    fn state(&self, id: u32, kind: WorkKind) -> WorkState {
        self.line(id, kind).state
    }

    fn give(&mut self, id: u32, work: Work) {
        let w = self.worker(id);
        self.shift.workers[w].jobs.push(Job {
            work,
            state: WorkState::Assigned,
        });
    }

    fn flasks(&self, id: u32) -> [Flask; FLASKS] {
        match self.shift.open_work(self.worker(id), WorkKind::Mix) {
            Some(Work::Mix(flasks)) => *flasks,
            _ => panic!("no flasks"),
        }
    }
}

/// Whatever is drawn, everybody can reach the quota of the day.
#[test]
fn a_thousand_draws_give_enough_points() {
    use WorkKind::*;
    let mut rng = StdRng::seed_from_u64(9);
    for day in 1..=7 {
        let mut kinds_seen = std::collections::HashSet::new();
        let mut least = u16::MAX;
        for n in 0..1000 {
            let kinds = assignment(day, n % 10 != 0, &mut rng);
            let count = [3, 5, 5, 5, 5, 5, 0][day as usize - 1];
            assert!(kinds.len() == count || n % 10 == 0, "day {day}: {kinds:?}");
            let mut once = kinds.clone();
            once.sort_by_key(|kind| *kind as u8);
            once.dedup();
            assert_eq!(once.len(), kinds.len(), "day {day}: {kinds:?} twice");
            assert!(day < 3 || !kinds.contains(&Observe), "nobody to observe");
            assert!(day > 2 || !kinds.contains(&Research) && !kinds.contains(&Mix));
            if day == 5 || day == 6 {
                assert!(kinds.contains(&Research) && kinds.contains(&Mix));
            }
            least = least.min(kinds.iter().map(|k| u16::from(k.points())).sum());
            kinds_seen.extend(once.iter().map(|kind| *kind as u8));
        }
        assert!(least >= day::quota(day), "day {day}: {least}");
        println!(
            "day {day}: at least {least} for {}, {} kinds",
            day::quota(day),
            kinds_seen.len()
        );
    }
    // The same with the things that go with them, for the largest team.
    let world = world(1);
    for seed in 0..60 {
        for day in 2..=6 {
            let employees = [1, 2, 3, 4, 5, 6, 7, 8];
            let morning = Morning {
                day,
                employees: &employees,
                ..default()
            };
            let shift = Shift::begin_day(&world, &morning, seed);
            for id in employees {
                let tasks = shift.worklist(id).unwrap().tasks;
                let points: u16 = tasks.iter().map(|t| u16::from(t.kind.points())).sum();
                let quota = shift.worklist(id).unwrap().quota;
                assert!(
                    (3..=5).contains(&tasks.len()),
                    "day {day}, seed {seed}: {tasks:?}"
                );
                assert!(quota <= points && u32::from(quota) * 100 >= u32::from(points) * 85);
                assert!(
                    points >= day::quota(day),
                    "day {day}, seed {seed}: {tasks:?}"
                );
            }
        }
    }
}

#[test]
fn the_first_day_has_duties_and_no_quota() {
    use WorkKind::*;
    let mut play = Play {
        shift: on_day(1, &[1, 2], None),
        tick: 1000,
    };
    assert_eq!(play.shift.quota(), 0);
    let capsule = play.station(StationKind::Capsule, 0);
    // Two read at once, one of them lets go too early.
    for tick in 0..=READ_TICKS {
        let short = tick < READ_TICKS / 2;
        let second = if short {
            Acts::INTERACT
        } else {
            Acts::default()
        };
        play.step(&[
            Play::at(1, &capsule, 0, Acts::INTERACT),
            Play::at(2, &capsule, 0, second),
        ]);
    }
    assert_eq!(play.state(1, Observe), WorkState::Done);
    assert_eq!(play.state(2, Observe), WorkState::InProgress);
    let Step::Switches { .. } = play.line(1, Generator).step else {
        panic!("they have to be switched on")
    };
    play.complete(1, &[Deliver]);
    for _ in 0..3 {
        play.confirm(1);
    }
    let home = barracks(&play.shift);
    assert!(play.shift.left_off(), "nobody switched them on");
    let team = play.shift.end(&[standing(1, home), standing(2, home)]);
    assert_eq!((team.missed, team.short, team.fine), (4, 0, 40));
    let own = play.view(1).result.unwrap();
    assert_eq!((own.met, own.funds), (false, 0));
}

#[test]
fn a_day_without_generators_begins_dark() {
    let employees = [1, 2, 3];
    let funds = HashMap::from([(1, 12), (2, 5)]);
    let morning = Morning {
        day: 2,
        employees: &employees,
        dark: true,
        funds: Some(&funds),
        ..default()
    };
    let mut play = Play {
        shift: Shift::begin_day(&world(1), &morning, 5),
        tick: 1000,
    };
    let generator = play.station(StationKind::Generator, 0);
    assert_eq!(play.shift.darkness(), Some(0));
    // Two work at it, one of them only for a moment.
    let mut ticks = 0;
    while play.shift.darkness().is_some() {
        let second = if ticks < 60 {
            Acts::INTERACT
        } else {
            Acts::default()
        };
        play.step(&[
            Play::at(1, &generator, 0, Acts::INTERACT),
            Play::at(2, &generator, 0, second),
        ]);
        ticks += 1;
        assert!(ticks < 2 * REPAIR_TICKS, "never repaired");
    }
    assert!(ticks < REPAIR_TICKS, "the second one was no help");
    let home = barracks(&play.shift);
    play.shift.end(&[1, 2, 3].map(|id| standing(id, home)));
    let own = |id| play.view(id).result.unwrap();
    assert_eq!((own(1).funds, own(1).total), (3, 15));
    assert_eq!((own(2).funds, own(2).total), (0, 5), "a moment is no help");
    assert_eq!(own(3).total, 0);
}

#[test]
fn the_dial_goes_to_its_mark() {
    // Nobody is given this task on that day by itself.
    let mut play = day_play(4, &[1, 2]);
    for id in [1, 2] {
        play.give(id, Work::Tune { at: 6, mark: 3 });
    }
    let console = play.station(StationKind::Console, 0);
    play.use_spot(1, &console, 0);
    let Step::Tune { at: 5, mark: 3 } = play.line(1, WorkKind::Tune).step else {
        panic!("{:?}", play.line(1, WorkKind::Tune))
    };
    // One at a time, as long as the first one is there.
    play.step(&[
        Play::at(1, &console, 0, Acts::default()),
        Play::at(2, &console, 0, Acts::INTERACT),
    ]);
    assert_eq!(play.state(2, WorkKind::Tune), WorkState::Assigned);
    play.step(&[1, 2].map(|id| Play::at(id, &console, 0, Acts::default())));
    play.use_spot(1, &console, 1);
    for _ in 0..3 {
        play.use_spot(1, &console, 0);
    }
    assert_eq!(play.state(1, WorkKind::Tune), WorkState::Done);
    // Free again for the next one.
    play.use_spot(2, &console, 0);
    assert_eq!(play.state(2, WorkKind::Tune), WorkState::InProgress);
}

#[test]
fn flasks_are_filled_to_the_line_and_not_over_it() {
    let mut play = day_play(5, &[1]);
    let table = play.station(StationKind::MixTable, 0);
    let ticks = |percent: f32| (percent / 100.0 * POUR_TICKS as f32) as u32;
    let line = f32::from(play.flasks(1)[0].line);
    // Too little, then the rest.
    play.hold(1, &table, 0, ticks(line / 2.0));
    assert!(!play.flasks(1)[0].done && play.flasks(1)[0].level > 10.0);
    let missing = line - play.flasks(1)[0].level;
    play.hold(1, &table, 0, ticks(missing) + 12);
    assert!(play.flasks(1)[0].done, "{:?}", play.flasks(1)[0]);
    // Far too much: empty again, and still to be done.
    play.hold(1, &table, 1, POUR_TICKS + 30);
    assert_eq!(
        (play.flasks(1)[1].done, play.flasks(1)[1].level),
        (false, 0.0)
    );
    for n in [1, 2] {
        let line = f32::from(play.flasks(1)[n].line);
        play.hold(1, &table, n, ticks(line) + 12);
    }
    assert_eq!(play.state(1, WorkKind::Mix), WorkState::Done);
    play.confirm(1);
    assert_eq!(play.view(1).points(), 25);
}

/// On every day the doppelganger may do what the day allows and nothing above it.
#[test]
fn power_grows_with_the_days() {
    for day in 3..=7 {
        let power = day::power(day).unwrap();
        let fresh = || day_play(day, &[1, 2]);

        let mut play = fresh();
        let shelf = play.shift.all(StationKind::Shelf)[0];
        let place = Place::Shelf {
            at: play.shift.shelf_places(shelf)[4],
            yaw: 0.0,
        };
        let parcel = play.shift.create(ItemKind::Parcel, 1, place);
        play.grab(9, parcel);
        assert!(play.shift.hands(9).0.is_some(), "day {day}: off a shelf");

        let mut play = fresh();
        let s = play.station(StationKind::CrateSpot, 0);
        let place = Place::Floor {
            at: s.spots()[0],
            yaw: s.yaw(),
        };
        let taken = play.shift.things.iter().find(|t| t.kind == ItemKind::Crate);
        let item = match taken {
            Some(thing) => thing.id,
            None => play.shift.create(ItemKind::Crate, 1, place),
        };
        play.grab(9, item);
        assert_eq!(
            play.shift.hands(9).0.is_some(),
            power >= 1,
            "day {day}: a crate"
        );

        let mut play = fresh();
        let w = play.worker(1);
        if play.shift.open_work(w, WorkKind::Mix).is_none() {
            let flask = Flask {
                level: 0.0,
                line: 60,
                done: false,
            };
            play.give(1, Work::Mix([flask; FLASKS]));
        }
        let table = play.station(StationKind::MixTable, 0);
        play.hold(1, &table, 0, 60);
        assert!(play.flasks(1)[0].level > 10.0);
        play.use_spot(9, &table, 0);
        assert_eq!(
            play.flasks(1)[0].level == 0.0,
            power >= 2,
            "day {day}: a flask"
        );

        let mut play = fresh();
        let generator = play.station(StationKind::Generator, 0);
        play.hold(9, &generator, 0, BREAK_TICKS + 2);
        assert_eq!(
            play.shift.darkness().is_some(),
            power >= 3,
            "day {day}: generators"
        );

        let mut play = fresh();
        play.shift.age = TRUCE_TICKS;
        let at = Vec3::new(-50.0, 0.0, -50.0);
        let prey = Play::person(1, at, at + Vec3::X, Acts::default());
        let hunter = |acts| Play::person(9, at + Vec3::X, at.with_y(1.5), acts);
        play.step(&[prey, hunter(Acts::default())]);
        play.step(&[prey, hunter(Acts::INTERACT)]);
        assert_eq!(play.shift.stance(1).torn, power >= 4, "day {day}: a blow");
    }
}

/// Whatever was spoiled or broken, every task can still be done.
#[test]
fn nothing_spoiled_is_lost() {
    use WorkKind::*;
    let mut play = day_play(6, &[1]);
    let w = play.worker(1);
    for (kind, work) in [
        (
            Sort,
            Work::Sort {
                left: Sign::ALL.repeat(VIALS_PER_SIGN),
            },
        ),
        (Tune, Work::Tune { at: 1, mark: 6 }),
    ] {
        if play.shift.open_work(w, kind).is_none() {
            play.give(1, work);
        }
    }
    // A vial into its tray, a sample into the analyser, a flask half full.
    let shelf = play.station(StationKind::MedicineShelf, 0);
    let table = play.station(StationKind::SortingTable, 0);
    play.use_spot(1, &shelf, 1);
    let Some(ItemKind::Vial(sign)) = play.shift.hands(1).0 else {
        panic!("no vial")
    };
    let tray = Sign::ALL.iter().position(|&s| s == sign).unwrap();
    play.use_spot(1, &table, tray);
    let lab = play.station(StationKind::LabTable, 0);
    let analyzer = play.station(StationKind::Analyzer, 0);
    play.use_spot(1, &lab, 0);
    play.use_spot(1, &analyzer, 0);
    let mix = play.station(StationKind::MixTable, 0);
    play.hold(1, &mix, 0, 60);
    let vials = |play: &Play| match play.line(1, Sort).step {
        Step::Sort { left, .. } => left,
        _ => panic!(),
    };
    let left = vials(&play);
    for s in [&table, &analyzer, &mix] {
        play.use_spot(9, s, 0);
        assert!(
            play.view(9).notice.1.contains("Spoiled"),
            "{:?}",
            play.view(9)
        );
        // At once again: not before a pause.
        play.use_spot(9, s, 0);
        play.tick += REST_TICKS;
    }
    assert_eq!(vials(&play), left + 1, "the vial is back on the shelf");
    assert!(
        play.shift
            .items()
            .all(|item| !matches!(item.kind, ItemKind::Vial(_)))
    );
    assert!(matches!(
        play.line(1, Research).step,
        Step::TakeSample { .. }
    ));
    assert_eq!(play.flasks(1)[0].level, 0.0);
    // The generators once a day; a dark base stops the machines, not the repair.
    let generator = play.station(StationKind::Generator, 0);
    play.hold(9, &generator, 0, BREAK_TICKS + 2);
    assert!(play.shift.darkness().is_some());
    let console = play.station(StationKind::Console, 0);
    let before = play.line(1, Tune).step;
    play.use_spot(1, &console, 1);
    assert_eq!(play.line(1, Tune).step, before);
    assert!(play.view(1).notice.1.contains("No electricity"));
    // Its own hands bring nothing back.
    play.hold(9, &generator, 0, 300);
    assert_eq!(play.shift.darkness(), Some(0));
    play.hold(1, &generator, 0, REPAIR_TICKS + 2);
    assert_eq!(play.shift.darkness(), None);
    play.tick += REST_TICKS;
    play.hold(9, &generator, 0, BREAK_TICKS + 2);
    assert_eq!(play.shift.darkness(), None, "twice in a day");
    // The spoiled work goes on.
    play.use_spot(1, &console, 1);
    assert_ne!(play.line(1, Tune).step, before);
    play.use_spot(1, &shelf, 1);
    play.use_spot(1, &lab, 0);
    assert!(
        play.view(1).slots.iter().flatten().count() == 2,
        "{:?}",
        play.view(1).slots
    );
    // And there is an end to the mischief.
    let flask = |play: &mut Play| {
        play.hold(1, &mix, 1, 60);
        play.tick += REST_TICKS;
        play.use_spot(9, &mix, 0);
        play.flasks(1)[1].level == 0.0
    };
    assert!(flask(&mut play), "the fourth time");
    assert!(!flask(&mut play), "the fifth time");
}

#[test]
fn two_blows_take_somebody_out() {
    let mut play = day_play(7, &[1, 2]);
    play.shift.age = TRUCE_TICKS;
    assert!(play.view(1).tasks.is_empty());
    let at = Vec3::new(-50.0, 0.0, -50.0);
    let stand =
        |id, x: f32| Play::person(id, at + Vec3::X * x, at + Vec3::X * 9.0, Acts::default());
    let hunter = |acts| Play::person(9, at, at.with_y(1.5) + Vec3::X, acts);
    let strike = |play: &mut Play, prey: Person| {
        play.step(&[prey, stand(2, 5.0), hunter(Acts::INTERACT)]);
        play.step(&[prey, stand(2, 5.0), hunter(Acts::default())]);
    };
    // Out of reach, then behind the back.
    strike(&mut play, stand(1, BLOW_REACH + 0.3));
    strike(&mut play, stand(1, -1.0));
    assert_eq!(play.shift.stance(9).blows, 0);
    strike(&mut play, stand(1, 1.0));
    assert!(play.shift.stance(1).torn && play.shift.stance(9).blows == 1);
    // Time to run.
    strike(&mut play, stand(1, 1.0));
    assert!(play.shift.take_out().is_empty());
    play.tick += BLOW_TICKS;
    strike(&mut play, stand(1, 1.0));
    assert_eq!(play.shift.take_out(), [1]);
    assert!(play.shift.farewell(1).unwrap().result.is_some());
    play.shift.leave(1, at);
    assert!(!play.shift.deserted());
    play.shift.leave(2, at);
    assert!(play.shift.deserted());
    assert_eq!(play.shift.end(&[hunter(Acts::default())]).fine, 0);
}

#[test]
fn funds_and_fines_add_up_over_a_week() {
    let mut work = crate::work::Work::new_week(false, false);
    let mut commands = World::new();
    let world = world(1);
    let mut rng = StdRng::seed_from_u64(1);
    let home = |shift: &Shift| standing(1, barracks(shift));
    let mut fines = 0;
    for day in 1..=7 {
        let mut queue = bevy::ecs::world::CommandQueue::default();
        let mut buffer = Commands::new(&mut queue, &commands);
        work.begin(&mut buffer, &world, day, &[1], None, &mut rng);
        queue.apply(&mut commands);
        let shift = work.shift.as_mut().unwrap();
        for w in 0..shift.workers.len() {
            for n in 0..shift.workers[w].jobs.len() {
                // One duty of the first day is forgotten.
                if day > 1 || n > 0 {
                    let kind = shift.workers[w].jobs[n].work.kind();
                    shift.finish(w, kind);
                }
            }
        }
        for tick in 0..12 {
            let key = [Acts::INTERACT, Acts::default()][tick % 2];
            let key = if tick == 0 { Acts::SCREEN } else { key };
            shift.tick(&[Play::away(1, key)], tick as u32);
        }
        let people = [home(shift)];
        assert_eq!(work.day().fine, fines);
        work.evening(&people);
        let now = work.day();
        fines += now.result.unwrap().fine;
        assert_eq!((now.number, now.next.is_some()), (day, day < 7));
        work.clear();
    }
    assert_eq!(fines, 10, "only the forgotten duty");
    // 5 for each of five quotas, and what came on top of them.
    assert!(work.week.funds[&1] >= 25, "{:?}", work.week.funds);
}

// ---- Stage 10: the serum -------------------------------------------------------------------------

impl Play {
    /// A day of a week; the doppelganger is number 9.
    fn week(day: u8, employees: &[u32], serum: Serum) -> Self {
        let morning = Morning {
            day,
            employees,
            doppelganger: (day >= day::ESCAPE_DAY).then_some(9),
            serum: Some(serum),
            ..default()
        };
        Self {
            shift: Shift::begin_day(&world(1), &morning, 5),
            tick: 1000,
        }
    }

    /// The next morning.
    fn next(&self, day: u8, employees: &[u32]) -> Self {
        Self::week(day, employees, self.shift.serum().unwrap())
    }

    fn spot(&self, id: u32, kind: StationKind, key: Acts) -> Person {
        Self::at(id, &self.station(kind, 0), 0, key)
    }

    fn at_spot(&mut self, id: u32, kind: StationKind) {
        self.press(self.spot(id, kind, Acts::INTERACT));
    }

    fn keep(&mut self, person: Person, ticks: u32) {
        for _ in 0..ticks {
            self.step(&[person]);
        }
        self.step(&[Person {
            acts: Acts::default(),
            ..person
        }]);
    }

    fn chain(&self, id: u32) -> (u8, ChainStep) {
        let chain = self.view(id).chain.unwrap();
        (chain.done, chain.step)
    }

    fn injector(&self) -> u16 {
        self.shift.bench.injector
    }

    fn step_one(&mut self, id: u32) {
        self.complete(id, &[WorkKind::Observe]);
        self.at_spot(id, StationKind::Capsule);
        self.at_spot(id, StationKind::SerumRack);
    }

    /// `other` brings the reagent.
    fn step_two(&mut self, id: u32, other: u32) {
        self.at_spot(id, StationKind::SerumRack);
        self.at_spot(id, StationKind::Analyzer);
        let away = Self::away(id, Acts::default());
        self.keep(away, ANALYSIS_TICKS + 1);
        let ChainStep::Reagent { sign, .. } = self.chain(other).1 else {
            panic!("{:?}", self.chain(other));
        };
        let table = self.station(StationKind::LabTable, 0);
        let n = Sign::ALL.iter().position(|&s| s == sign).unwrap();
        self.use_spot(other, &table, n + 1);
        self.at_spot(other, StationKind::Analyzer);
    }

    fn step_three(&mut self, id: u32) {
        let line = f32::from(self.shift.bench.line);
        let ticks = ((line + 2.0) / 100.0 * POUR_TICKS as f32) as u32;
        self.keep(
            self.spot(id, StationKind::SerumRack, Acts::INTERACT),
            ticks + 1,
        );
    }

    fn step_four(&mut self, id: u32) {
        self.at_spot(id, StationKind::SerumRack);
        for _ in 0..30 * TICKS_PER_SECOND {
            let view = self.view(id);
            let (Some(needle), Some(mark)) = (view.progress, view.mark) else {
                break;
            };
            let key = Acts::default().with(Acts::INTERACT, needle < mark);
            self.step(&[self.spot(id, StationKind::SerumRack, key)]);
        }
    }

    /// Everything up to the dose in the centrifuge, by one employee on the fifth day.
    fn cook(&mut self, id: u32) {
        self.step_one(id);
        self.step_two(id, id);
        self.step_three(id);
        self.step_four(id);
        self.keep(
            self.spot(id, StationKind::Centrifuge, Acts::INTERACT),
            4 * doppely::serum::LOAD_TICKS + 2,
        );
        self.keep(
            Self::away(id, Acts::default()),
            doppely::serum::SPIN_TICKS + 2,
        );
    }

    fn arm(&mut self, id: u32) {
        self.grab(id, self.injector());
        self.at_spot(id, StationKind::Centrifuge);
        assert_eq!(self.shift.hands(id), Hands(Some(ItemKind::Injector(true))));
    }

    /// Two people face to face; the first one holds these keys.
    fn face(id: u32, other: u32, far: f32, acts: Acts) -> [Person; 2] {
        let feet = Vec3::new(-50.0, 0.0, -50.0);
        let there = feet + Vec3::X * far;
        [
            Self::person(id, feet, there + Vec3::Y * 1.6, acts),
            Self::person(other, there, feet + Vec3::Y * 1.6, Acts::default()),
        ]
    }
}

use doppely::serum::{ChainStep, Facts, INJECT_TICKS, Outcome, STEPS, TRUCE_TICKS};

#[test]
fn a_step_a_day_and_the_dose_by_the_fifth() {
    let mut play = Play::week(1, &[1, 2], Serum::default());
    assert_eq!(play.chain(1), (0, ChainStep::Goal));
    play.step_one(1);
    assert_eq!(play.chain(1).0, 0, "nothing on the first day");

    let mut play = play.next(2, &[1, 2]);
    assert_eq!(play.chain(1), (0, ChainStep::TakeProbe));
    play.step_one(1);
    assert_eq!(play.chain(2), (1, ChainStep::Tomorrow));
    let rack = play.shift.all(StationKind::SerumRack)[0] as u8;
    let desk = play.shift.desks().find(|desk| desk.station == rack);
    assert_eq!(desk.unwrap().shows, Shows::Flasks(1));
    // One more than allowed today.
    play.at_spot(1, StationKind::SerumRack);
    assert!(play.view(1).notice.1.contains("tomorrow"));

    let mut play = play.next(3, &[1, 2]);
    play.step_two(1, 2);
    assert_eq!(play.chain(1), (2, ChainStep::Tomorrow));
    // Left out on the fourth day, made up for on the fifth.
    let mut play = play.next(4, &[1, 2]).next(5, &[1, 2]);
    play.step_three(1);
    assert_eq!(play.chain(2), (3, ChainStep::Steady));
    play.step_four(2);
    assert_eq!(play.chain(2), (4, ChainStep::Load));
    let w = play.worker(2);
    assert_eq!(play.shift.workers[w].repairs, 1, "one step paid");
    play.keep(play.spot(1, StationKind::Centrifuge, Acts::INTERACT), 130);
    assert_eq!(play.shift.serum().unwrap(), play.shift.serum.unwrap());
    play.keep(play.spot(2, StationKind::Centrifuge, Acts::INTERACT), 130);
    assert_eq!(play.chain(1), (4, ChainStep::Spin));

    // It stands in the dark and keeps what it has done, over the night as well.
    let away = Play::away(1, Acts::default());
    play.keep(away, doppely::serum::SPIN_TICKS / 2);
    play.shift.black_out();
    play.keep(away, 2 * doppely::serum::SPIN_TICKS);
    assert_eq!(play.chain(1).1, ChainStep::Spin);
    let mut play = play.next(6, &[1, 2]);
    play.keep(away, doppely::serum::SPIN_TICKS / 2 + 5);
    assert_eq!(
        play.chain(1).1,
        ChainStep::Injector {
            room: room::MEDICAL
        }
    );
    play.arm(1);
    assert_eq!(play.chain(1).1, ChainStep::Inject);
    assert_eq!(play.chain(2).1, ChainStep::Loaded { room: 0 });
    // In the morning it is back in its place with the dose in it.
    let play = play.next(7, &[1, 2]);
    assert_eq!(
        play.chain(2).1,
        ChainStep::Loaded {
            room: room::MEDICAL
        }
    );
}

#[test]
fn a_wrong_reagent_and_too_much_of_the_base_lose_only_the_step() {
    let mut play = Play::week(5, &[1, 2], Serum::default());
    play.step_one(1);
    play.at_spot(1, StationKind::SerumRack);
    play.at_spot(1, StationKind::Analyzer);
    play.keep(Play::away(1, Acts::default()), ANALYSIS_TICKS + 1);
    let ChainStep::Reagent { sign, .. } = play.chain(1).1 else {
        panic!()
    };
    let wrong = Sign::ALL.iter().position(|&s| s != sign).unwrap();
    let table = play.station(StationKind::LabTable, 0);
    play.use_spot(1, &table, wrong + 1);
    play.at_spot(1, StationKind::Analyzer);
    assert_eq!(play.chain(1), (1, ChainStep::TakeFlask));
    play.step_two(1, 1);
    play.keep(
        play.spot(1, StationKind::SerumRack, Acts::INTERACT),
        POUR_TICKS,
    );
    assert_eq!(play.chain(1), (2, ChainStep::Fill));
    play.step_three(1);
    assert_eq!(play.chain(1).0, 3);
    // Whoever turns away from the needle begins anew.
    play.at_spot(1, StationKind::SerumRack);
    play.keep(Play::away(1, Acts::INTERACT), 5);
    assert_eq!(play.chain(1), (3, ChainStep::Steady));
    play.step_four(1);
    assert_eq!(play.chain(1).0, STEPS);
}

#[test]
fn a_spilled_flask_can_be_filled_again_and_the_dose_is_safe() {
    // Not allowed before the fifth day.
    let mut play = Play::week(5, &[1], Serum::default());
    play.step_one(1);
    let mut play = play.next(4, &[1]);
    play.at_spot(9, StationKind::SerumRack);
    assert_eq!(play.chain(1).0, 1);
    let mut play = play.next(5, &[1]);
    play.at_spot(9, StationKind::SerumRack);
    assert_eq!(play.chain(1), (0, ChainStep::TakeProbe));
    play.step_one(1);
    play.keep(Play::away(9, Acts::default()), REST_TICKS + 1);
    play.at_spot(9, StationKind::SerumRack);
    assert_eq!(play.chain(1).0, 1, "once a day");
    play.step_two(1, 1);
    play.step_three(1);
    play.step_four(1);
    let mut play = play.next(6, &[1]);
    play.keep(play.spot(1, StationKind::Centrifuge, Acts::INTERACT), 70);
    play.at_spot(9, StationKind::SerumRack);
    assert_eq!(play.chain(1).0, STEPS, "the centrifuge has begun");
    play.keep(play.spot(1, StationKind::Centrifuge, Acts::INTERACT), 200);
    play.keep(
        Play::away(1, Acts::default()),
        doppely::serum::SPIN_TICKS + 2,
    );
    play.at_spot(9, StationKind::Centrifuge);
    assert!(matches!(play.chain(1).1, ChainStep::Injector { .. }));
}

#[test]
fn a_doppelganger_carries_the_injector_in_sight_and_cannot_use_it() {
    let mut play = Play::week(5, &[1, 2], Serum::default());
    play.cook(1);
    play.arm(1);
    play.press(Play::away(1, Acts::DROP));
    play.grab(9, play.injector());
    let shown = Hands(Some(ItemKind::Injector(true)));
    assert_eq!(play.shift.hands(9), shown);
    play.press(Play::away(9, Acts::SLOT[2]));
    assert_eq!(play.shift.hands(9), shown, "not into a pocket");
    for _ in 0..2 * INJECT_TICKS {
        play.step(&Play::face(9, 1, 0.8, Acts::INTERACT));
    }
    assert!(!play.shift.stance(1).down);
    play.keep(Play::away(9, Acts::default()), CARRY_TICKS);
    assert_eq!(play.shift.hands(9), Hands(None), "put down after a while");
    assert!(play.shift.items().any(|item| item.id == play.injector()));
}

#[test]
fn the_dose_is_spent_once_and_only_on_whoever_stays() {
    for victim in [2, 9] {
        let mut play = Play::week(5, &[1, 2, 3], Serum::default());
        play.cook(1);
        // An empty one does nothing.
        play.grab(1, play.injector());
        for _ in 0..2 * INJECT_TICKS {
            play.step(&Play::face(1, victim, 0.8, Acts::INTERACT));
        }
        assert!(!play.shift.stance(victim).down);
        play.press(Play::away(1, Acts::default()));
        play.at_spot(1, StationKind::Centrifuge);
        // Too far, and gone in the middle of it.
        for far in [3.0, 0.8] {
            for _ in 0..INJECT_TICKS / 2 {
                play.step(&Play::face(1, victim, far, Acts::INTERACT));
            }
            play.step(&Play::face(1, victim, 3.0, Acts::INTERACT));
            play.step(&Play::face(1, victim, 3.0, Acts::default()));
        }
        assert!(play.view(1).notice.1.contains("got away"));
        assert_eq!(play.chain(1).1, ChainStep::Inject);
        play.step(&Play::face(1, victim, 0.8, Acts::default()));
        for _ in 0..=INJECT_TICKS {
            play.step(&Play::face(1, victim, 0.8, Acts::INTERACT));
        }
        assert_eq!(play.shift.take_downs(), [victim]);
        assert!(play.shift.stance(victim).down);
        assert_eq!(play.chain(3).1, ChainStep::Spent);
        assert_eq!(play.shift.cured(), victim == 9);
        // Nothing is left for the next one, not even another day.
        for _ in 0..3 * INJECT_TICKS {
            play.step(&Play::face(1, 3, 0.8, Acts::INTERACT));
        }
        assert!(play.shift.take_downs().is_empty());
        let mut play = play.next(6, &[1, 3]);
        play.grab(1, play.injector());
        assert_eq!(play.shift.hands(1), Hands(Some(ItemKind::Injector(false))));
    }
}

/// From the injection on the two cases look the same to everybody else, even if the victim
/// leaves the game.
#[test]
fn nobody_can_tell_whom_it_hit_before_the_evening() {
    let seen = |victim: u32| {
        let mut play = Play::week(5, &[1, 2, 3], Serum::default());
        play.complete(2, &[WorkKind::Research]);
        play.confirm(2);
        play.cook(1);
        play.arm(1);
        for _ in 0..=INJECT_TICKS + 1 {
            play.step(&Play::face(1, victim, 0.8, Acts::INTERACT));
        }
        let mut seen = Vec::new();
        for left in [false, true] {
            if left {
                play.shift.leave(victim, Vec3::ZERO);
            }
            play.keep(Play::away(3, Acts::default()), 10);
            let desks: Vec<Desk> = play.shift.desks().collect();
            let things = play.shift.items().count();
            seen.push((
                things,
                (play.shift.points(), play.shift.quota()),
                (play.shift.darkness(), play.shift.truce(), desks),
                (
                    play.view(1).notice,
                    play.view(1).chain,
                    play.shift.stance(1),
                ),
                (play.view(3).notice, play.view(3).chain),
            ));
        }
        (seen, play.shift.mistaken(), play.shift.cured())
    };
    let ((one, missed, none), (other, hit, cured)) = (seen(2), seen(9));
    assert_eq!(one, other);
    assert_eq!((missed, none, hit, cured), (true, false, false, true));
}

/// A sample in an analyser and things on shelves are an employee's: nothing happens to them
/// when the serum hits their owner, or when the owner leaves the game after that.
#[test]
fn what_the_dead_were_doing_gives_nothing_away() {
    let mut play = Play::week(5, &[1, 2, 3], Serum::default());
    play.cook(1);
    play.arm(1);
    play.at_spot(2, StationKind::LabTable);
    play.at_spot(2, StationKind::Analyzer);
    let busy = |play: &Play| {
        play.shift
            .desks()
            .filter(|d| d.shows == Shows::Busy)
            .count()
    };
    assert_eq!(busy(&play), 1);
    let things = play.shift.items().count();
    play.press(Play::away(1, Acts::default()));
    for _ in 0..=INJECT_TICKS + 1 {
        play.step(&Play::face(1, 2, 0.8, Acts::INTERACT));
    }
    assert!(play.shift.stance(2).down);
    assert_eq!((busy(&play), play.shift.items().count()), (1, things));
    let team = (play.shift.points(), play.shift.quota());
    play.shift.leave(2, Vec3::ZERO);
    play.keep(Play::away(3, Acts::default()), 10);
    assert_eq!((busy(&play), play.shift.items().count()), (1, things));
    assert_eq!((play.shift.points(), play.shift.quota()), team);
    assert!(play.shift.mistaken());
}

/// Nothing done until the fifth day, an outage in the middle of the centrifuge's work, and the
/// dose is there all the same. Every step pays as a repair does.
#[test]
fn missed_steps_are_made_up_for_and_the_dark_only_stops_the_centrifuge() {
    let mut play = Play::week(5, &[1], Serum::default());
    play.step_one(1);
    play.step_two(1, 1);
    play.step_three(1);
    play.step_four(1);
    assert_eq!(play.chain(1).0, STEPS);
    let worker = |play: &Play| play.shift.workers.iter().position(|w| w.id == 1).unwrap();
    assert_eq!(play.shift.workers[worker(&play)].repairs, u16::from(STEPS));
    let load = u32::from(STEPS) * doppely::serum::LOAD_TICKS + 10;
    play.keep(play.spot(1, StationKind::Centrifuge, Acts::INTERACT), load);
    assert_eq!(play.chain(1).1, ChainStep::Spin);
    play.shift.black_out();
    let idle = Play::away(1, Acts::default());
    play.keep(idle, 2 * doppely::serum::SPIN_TICKS);
    assert_eq!(play.chain(1).1, ChainStep::Spin, "it stands in the dark");
    play.shift.dark = None;
    play.keep(idle, doppely::serum::SPIN_TICKS + 2);
    assert!(matches!(play.chain(1).1, ChainStep::Injector { .. }));
}

#[test]
fn a_probe_goes_into_the_rack_before_the_analyser() {
    let mut play = Play::week(2, &[1], Serum::default());
    play.at_spot(1, StationKind::Capsule);
    play.at_spot(1, StationKind::Analyzer);
    assert!(play.shift.desks().all(|desk| desk.shows != Shows::Busy));
    assert_eq!(play.chain(1).0, 0);
}

#[test]
fn nobody_is_late_when_the_last_day_is_won_early() {
    let mut play = Play::week(5, &[1, 2], Serum::default());
    play.cook(1);
    let mut play = play.next(7, &[1, 2]);
    play.arm(1);
    for _ in 0..=INJECT_TICKS + 1 {
        play.step(&Play::face(1, 9, 0.8, Acts::INTERACT));
    }
    assert!(play.shift.cured());
    let result = play.shift.end(&Play::face(1, 9, 0.8, Acts::default()));
    assert_eq!((result.late, result.fine), (0, 0));
}

#[test]
fn the_dead_keep_their_points_and_are_not_late() {
    let mut play = Play::week(5, &[1, 2], Serum::default());
    play.complete(2, &[WorkKind::Research]);
    play.confirm(2);
    play.cook(1);
    play.arm(1);
    let before = (play.shift.points(), play.shift.quota());
    for _ in 0..=INJECT_TICKS + 1 {
        play.step(&Play::face(1, 2, 0.8, Acts::INTERACT));
    }
    assert_eq!((play.shift.points(), play.shift.quota()), before);
    assert!(!play.shift.deserted());
    let people = Play::face(1, 2, 0.8, Acts::default());
    let result = play.shift.end(&people);
    assert_eq!((result.points, result.late), (30, 1), "only the living one");
}

#[test]
fn nobody_is_struck_in_the_first_half_minute_of_the_last_day() {
    let mut play = Play::week(7, &[1], Serum::default());
    assert_eq!(play.shift.truce(), Some(30));
    let blow = |play: &mut Play| {
        for key in [Acts::INTERACT, Acts::default()] {
            play.step(&Play::face(9, 1, 0.8, key));
        }
    };
    blow(&mut play);
    assert!(!play.shift.stance(1).torn);
    play.keep(Play::away(1, Acts::default()), TRUCE_TICKS);
    assert_eq!(play.shift.truce(), None);
    blow(&mut play);
    assert!(play.shift.stance(1).torn);
}

/// The one with the injector is struck down in the very tick the dose would go in.
#[test]
fn a_blow_and_an_injection_in_one_tick_have_one_winner() {
    for shift in 0..4 {
        let mut play = Play::week(5, &[1, 2], Serum::default());
        play.cook(1);
        play.arm(1);
        let serum = play.shift.serum().unwrap();
        let mut play = Play::week(7, &[1, 2], serum);
        play.grab(1, play.injector());
        play.keep(Play::away(2, Acts::default()), TRUCE_TICKS + shift);
        let w = play.worker(1);
        play.shift.workers[w].torn = true;
        for n in 0..=INJECT_TICKS {
            let mut people = Play::face(1, 9, 0.8, Acts::INTERACT);
            people[1].acts = Acts::default().with(Acts::INTERACT, n == INJECT_TICKS);
            play.step(&people);
        }
        let (outs, downs) = (play.shift.take_out(), play.shift.take_downs());
        assert_eq!(outs.len() + downs.len(), 1, "{outs:?} {downs:?}");
        assert_eq!(play.shift.cured(), downs == [9]);
    }
}

/// Weeks of anything that may happen, in any order: each of them ends exactly once.
#[test]
fn every_week_has_one_end() {
    let mut rng = StdRng::seed_from_u64(10);
    let mut ends: HashMap<Outcome, u32> = HashMap::new();
    for _ in 0..10_000 {
        let (mut employees, mut fine, mut cured, mut dose) =
            (3 + rng.random_range(0..5), 0, false, true);
        let heavy = rng.random_range(0..40);
        let mut told = Vec::new();
        'week: for day in 1..=day::DAYS {
            let events = rng.random_range(0..4);
            for _ in 0..events {
                match rng.random_range(0..6) {
                    0 if employees > 0 => employees -= 1,
                    1 if day >= 5 && dose => {
                        dose = false;
                        if rng.random() {
                            cured = true;
                        } else {
                            employees -= 1;
                        }
                    }
                    2 if day == day::DAYS && !cured => employees -= 1,
                    _ => {}
                }
                let facts = Facts {
                    day,
                    evening: false,
                    cured,
                    employees: employees > 0,
                    fine,
                };
                if let Some(end) = Outcome::of(facts) {
                    told.push(end);
                    break 'week;
                }
            }
            fine += rng.random_range(0..=heavy);
            let facts = Facts {
                day,
                evening: true,
                cured,
                employees: employees > 0,
                fine,
            };
            if let Some(end) = Outcome::of(facts) {
                told.push(end);
                break;
            }
        }
        let [end] = told[..] else {
            panic!("{told:?}");
        };
        assert_eq!(cured, matches!(end, Outcome::Victory | Outcome::Escaped));
        *ends.entry(end).or_default() += 1;
    }
    assert_eq!(ends.len(), 5, "{ends:?}");
}
