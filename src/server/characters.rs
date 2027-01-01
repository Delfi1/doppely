//! Stage 4: employees' bodies on the server — who gets one, whose input moves it, and which
//! room it stands in.
//!
//! Order inside a tick: input of the tick (Lightyear, `FixedPreUpdate`) → observation
//! ([`super::npc`]) → movement
//! ([`character::walk`]) → physics step (`FixedPostUpdate`). The observation
//! therefore always shows the world before the action recorded with it (D03).

use avian3d::prelude::*;
use doppely::character::{self, Character, Intent, Place, Pose};
use doppely::day::Stance;
use doppely::map::scene::BARRACKS;
use doppely::map::world::WorldDescription;
use doppely::suit::{ALPHABET, COLOURS, LENGTH, Suit};
use doppely::work::Hands;
use leafwing_input_manager::InputControlKind;
use leafwing_input_manager::action_state::ActionKindData;
use leafwing_input_manager::prelude::{ActionState, Actionlike};
use lightyear::input::input_message::{ActionStateSequence, InputMessage, InputTarget};
use lightyear::input::leafwing::input_message::LeafwingSequence;
use lightyear::prelude::input::leafwing::LeafwingBuffer;
use lightyear::prelude::server::input::{InputSystems, InputValidationAppExt};
use rand::seq::SliceRandom;
use serde::Deserialize;

use super::*;

type Inputs = InputMessage<LeafwingSequence<PlayerAction>>;

/// Steps of one tick on the server, in this order.
#[derive(SystemSet, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TickSystems {
    Observe,
    Walk,
    /// Hands and tasks, where the bodies stand now ([`super::work`]).
    Act,
}

/// Number of the player this body belongs to. Server only: replicating it would show clients
/// which player has no body (D05).
#[derive(Component, Clone, Copy, Debug)]
pub struct Owner(pub u32);

/// Inputs of a connection the server refused.
#[derive(Component, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct RefusedInputs {
    /// Aimed at something the sender does not control.
    pub foreign: u64,
    /// Too long or not made of this game's actions.
    pub malformed: u64,
    /// Messages over [`MAX_MESSAGES`]: a flood, or an honest client after a long stall.
    pub surplus: u64,
}

/// Messages of one connection read per server update. A client sends one a tick and repeats the
/// last five ticks in each, so after a pause the newest ones are enough.
const MAX_MESSAGES: usize = 16;
/// Ticks in one message; the game's own client sends five.
const MAX_TICKS: usize = 32;
/// Changes within one tick; there are nine actions.
const MAX_CHANGES: usize = 16;

pub struct CharactersPlugin;

impl Plugin for CharactersPlugin {
    fn build(&self, app: &mut App) {
        app.configure_sets(
            FixedUpdate,
            (TickSystems::Observe, TickSystems::Walk, TickSystems::Act).chain(),
        )
        .add_systems(
            FixedUpdate,
            (character::walk::<()>, locate)
                .chain()
                .in_set(TickSystems::Walk),
        )
        .add_observer(left)
        .add_observer(condition);
        app.add_input_validator(check_inputs);
        app.add_systems(PreUpdate, keep_look.after(InputSystems::ReceiveInputs));
        if std::env::args_os().any(|arg| arg == "--report") {
            app.add_systems(FixedLast, report);
        }
    }
}

/// Lightyear starts the input of a body anew with its first packet, so the body would look along
/// zero until the tick that packet is for, and everybody would see it glance aside.
fn keep_look(mut bodies: Query<Started, Added<LeafwingBuffer<PlayerAction>>>) {
    for (rotation, mut input) in &mut bodies {
        let (yaw, pitch) = character::look_angles(rotation.0);
        Intent::new(Vec2::ZERO, yaw, pitch, false).write(&mut input);
    }
}

type Started = (&'static Rotation, &'static mut ActionState<PlayerAction>);

/// `--link`: the simulated network starts right after the handshake.
fn condition(trigger: On<Add<Connected>>, mut links: Query<&mut Link, With<ClientOf>>) {
    if let Ok(mut link) = links.get_mut(trigger.entity) {
        doppely::link::condition(&mut link);
    }
}

/// Numbers and colours of a match: all different, drawn apart from who plays which role.
fn suits(count: usize, rng: &mut impl rand::Rng) -> Vec<Suit> {
    let letters = ALPHABET.as_bytes();
    let mut colours: Vec<u8> = (0..COLOURS.len() as u8).collect();
    colours.shuffle(rng);
    let mut suits: Vec<Suit> = Vec::new();
    while suits.len() < count {
        let serial: String = std::iter::once('#')
            .chain((0..LENGTH).map(|_| letters[rng.random_range(0..letters.len())] as char))
            .collect();
        if suits.iter().all(|other| other.serial != serial) {
            let colour = colours[suits.len() % colours.len()];
            suits.push(Suit { serial, colour });
        }
    }
    suits
}

/// Gives everyone a body at a random barracks spawn, independently of their role.
/// The owner predicts it; everybody else sees it interpolated.
pub fn spawn(
    commands: &mut Commands,
    world: &WorldDescription,
    members: &[(Entity, u32)],
    ai: Option<u32>,
    lost: impl Fn(u32) -> bool,
    mind: impl Fn(f32, f32) -> npc::brain::Brain,
    rng: &mut impl rand::Rng,
) {
    let mut points: Vec<_> = world.spawns.iter().filter(|s| s.room == BARRACKS).collect();
    // Shuffle all ten doors anew every morning, without bias from yesterday or roles.
    points.shuffle(rng);
    let people = (members.iter())
        .filter(|&&(_, id)| !lost(id))
        .map(|&(link, id)| (Some(link), id));
    let mut employees: Vec<_> = people.chain(ai.map(|id| (None, id))).collect();
    employees.shuffle(rng);
    let count = employees.len();
    let suits = suits(count, rng);
    for (((link, id), point), suit) in employees.into_iter().zip(points).zip(suits) {
        let pose = Pose::spawn(point);
        // Until the first input arrives the body keeps looking where it was put.
        let (yaw, pitch) = character::look_angles(pose.rotation.0);
        let mut input = ActionState::default();
        Intent::new(Vec2::ZERO, yaw, pitch, false).write(&mut input);
        let others = members
            .iter()
            .map(|m| m.0)
            .filter(|&other| Some(other) != link)
            .collect();
        let mut body = commands.spawn((
            Name::new(format!("Character {id}")),
            (Character, super::lobby::MatchThing),
            GameObject::Player,
            Owner(id),
            Place::default(),
            (Hands::default(), Stance::default(), suit),
            input,
            (
                character::body(),
                pose.position,
                pose.rotation,
                pose.velocity,
            ),
            (
                Replicate::to_clients(NetworkTarget::All),
                InterpolationTarget::manual(others),
            ),
        ));
        match link {
            Some(link) => body.insert((
                PredictionTarget::manual(vec![link]),
                ControlledBy {
                    owner: link,
                    lifetime: Lifetime::SessionBased,
                },
            )),
            None => body.insert(mind(yaw, pitch)),
        };
    }
    // Never identify a player in the ordinary log.
    info!("{count} characters appeared in the barracks");
}

fn left(_: On<Remove<Owner>>, owners: Query<&Owner>) {
    info!("A character removed, {} left", owners.iter().len() - 1);
}

type InputLink = (
    Entity,
    &'static mut MessageReceiver<Inputs>,
    Option<&'static mut RefusedInputs>,
);

/// Keeps only well-formed inputs aimed at the sender's own body; the rest is dropped and logged.
///
/// Lightyear applies whatever arrives here, and Leafwing panics when an action is used as a
/// different kind (a press of `Move`): one crafted message would stop the server for everybody.
fn check_inputs(
    mut links: Query<InputLink, With<Connected>>,
    bodies: Query<&ControlledBy, With<Character>>,
    mut commands: Commands,
) {
    for (link, mut receiver, seen) in &mut links {
        let before = seen.as_deref().copied().unwrap_or_default();
        let mut total = before;
        let mut surplus = 0usize;
        receiver.retain_messages(|_| {
            surplus += 1;
            true
        });
        surplus = surplus.saturating_sub(MAX_MESSAGES);
        total.surplus += surplus as u64;
        receiver.retain_messages(|message| {
            if surplus > 0 {
                surplus -= 1;
                return false;
            }
            total.foreign += drop_foreign(message, |target| {
                bodies.get(target).is_ok_and(|body| body.owner == link)
            });
            let own = message.inputs.len();
            message.inputs.truncate(1);
            message.inputs.retain(|data| well_formed(&data.states));
            total.malformed += (own - message.inputs.len()) as u64;
            // An emptied message still tells Lightyear which tick the client is at.
            true
        });
        if total == before {
            continue;
        }
        // The first one and then every thousandth: a hostile client must not flood the log.
        let news =
            |before: u64, now: u64| now != before && (before == 0 || now / 1000 != before / 1000);
        if news(before.foreign, total.foreign) {
            let count = total.foreign;
            warn!("Input for a foreign character dropped: connection {link}, {count} so far");
        }
        if news(before.malformed, total.malformed) {
            let count = total.malformed;
            warn!("Malformed input dropped: connection {link}, {count} so far");
        }
        if news(before.surplus, total.surplus) {
            let count = total.surplus;
            warn!("Too many inputs at once, the oldest dropped: connection {link}, {count} so far");
        }
        match seen {
            Some(mut seen) => *seen = total,
            None => {
                commands.entity(link).insert(total);
            }
        }
    }
}

/// What [`LeafwingSequence`] puts on the wire; its own fields are private.
#[derive(Deserialize)]
struct Sequence {
    start_state: ActionState<PlayerAction>,
    diffs: Vec<Vec<Change>>,
}

/// Lightyear's private `ActionDiff`.
#[derive(Deserialize)]
#[allow(dead_code, reason = "the values only have to be numbers")]
enum Change {
    Pressed {
        action: PlayerAction,
    },
    Released {
        action: PlayerAction,
    },
    AxisChanged {
        action: PlayerAction,
        value: f32,
    },
    AxisPairChanged {
        action: PlayerAction,
        axis_pair: Vec2,
    },
    AxisTripleChanged {
        action: PlayerAction,
        axis_triple: Vec3,
    },
}

impl Change {
    fn fits(&self) -> bool {
        use InputControlKind::*;
        let (action, kind) = match self {
            Self::Pressed { action } | Self::Released { action } => (action, Button),
            Self::AxisChanged { action, .. } => (action, Axis),
            Self::AxisPairChanged { action, .. } => (action, DualAxis),
            Self::AxisTripleChanged { action, .. } => (action, TripleAxis),
        };
        action.input_control_kind() == kind
    }
}

/// Holds the start of a JSON text and refuses to grow: a tick may name millions of changes.
struct Bounded(Vec<u8>);

impl Bounded {
    /// Several times more than [`MAX_TICKS`] with [`MAX_CHANGES`] each need.
    const LIMIT: usize = 64 * 1024;
}

impl io::Write for Bounded {
    fn write(&mut self, part: &[u8]) -> io::Result<usize> {
        if self.0.len() + part.len() > Self::LIMIT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Whether the sequence is short and uses every action as the kind it is. Numbers that are not
/// finite do not survive JSON and are refused with the rest.
fn well_formed(sequence: &LeafwingSequence<PlayerAction>) -> bool {
    if sequence.len() > MAX_TICKS {
        return false;
    }
    let mut text = Bounded(Vec::new());
    let Ok(Sequence { start_state, diffs }) =
        serde_json::to_writer(&mut text, sequence).and_then(|()| serde_json::from_slice(&text.0))
    else {
        return false;
    };
    start_state.all_action_data().iter().all(|(action, data)| {
        let kind = match data.kind_data {
            ActionKindData::Button(_) => InputControlKind::Button,
            ActionKindData::Axis(_) => InputControlKind::Axis,
            ActionKindData::DualAxis(_) => InputControlKind::DualAxis,
            ActionKindData::TripleAxis(_) => InputControlKind::TripleAxis,
        };
        action.input_control_kind() == kind
    }) && diffs
        .iter()
        .all(|tick| tick.len() <= MAX_CHANGES && tick.iter().all(Change::fits))
}

/// Removes targets the sender may not move and says how many there were.
fn drop_foreign<S>(message: &mut InputMessage<S>, own: impl Fn(Entity) -> bool) -> u64 {
    let before = message.inputs.len();
    message.inputs.retain(|data| match data.target {
        InputTarget::Entity(target) => own(target),
        // Nothing in this game is spawned ahead of the server.
        InputTarget::PreSpawned(_) => false,
    });
    (before - message.inputs.len()) as u64
}

/// Notes which room, doorway or corridor every body stands in.
fn locate(mut bodies: Query<(&Position, &mut Place), Changed<Position>>, map: Res<map::MatchMap>) {
    let Some(map) = map.published() else {
        return;
    };
    for (position, mut place) in &mut bodies {
        place.set_if_neq(Place::of(&map.description, position.0));
    }
}

/// `--report`: `CHARS {tick, players}` ten times a second while there are characters.
fn report(
    timeline: Res<LocalTimeline>,
    bodies: Query<(&Owner, &Position, &Rotation, &Place)>,
    mut shown: Local<bool>,
) {
    let tick = timeline.tick().0;
    if !tick.is_multiple_of(character::REPORT_TICKS) || (bodies.is_empty() && !*shown) {
        return;
    }
    *shown = !bodies.is_empty();
    let mut players: Vec<_> = bodies.iter().collect();
    players.sort_by_key(|(owner, ..)| owner.0);
    let players: Vec<_> = players
        .into_iter()
        .map(|(owner, position, rotation, place)| {
            serde_json::json!({
                "id": owner.0,
                "at": position.0.to_array(),
                "look": character::look_angles(rotation.0),
                "place": place.to_string(),
            })
        })
        .collect();
    println!(
        "CHARS {}",
        serde_json::json!({"tick": tick, "players": players})
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mind(yaw: f32, pitch: f32) -> npc::brain::Brain {
        npc::brain::Brain::new(1, yaw, pitch)
    }
    use doppely::map::world::SpawnPoint;
    use lightyear::input::input_message::PerTargetData;
    use rand::{SeedableRng, rngs::StdRng};

    fn world() -> WorldDescription {
        let point = |room, k: u32| SpawnPoint {
            room,
            x: 20_000 + k * 1_000,
            y: 20_000,
            facing: 2,
        };
        WorldDescription {
            // The laboratory's points come first, as in a real world.
            spawns: (0..8)
                .map(|k| point(doppely::map::scene::LABORATORY, k))
                .chain((0..10).map(|k| point(BARRACKS, k)))
                .collect(),
            ..default()
        }
    }

    /// Everybody looks different, and neither the place in the list nor the role shows.
    #[test]
    fn suits_are_different_and_follow_nothing() {
        let mut first = [0u32; 8];
        for seed in 0..2_000 {
            let suits = suits(8, &mut StdRng::seed_from_u64(seed));
            for (i, suit) in suits.iter().enumerate() {
                assert_eq!(suit.serial.len(), LENGTH + 1);
                let mut letters = suit.serial.strip_prefix('#').unwrap().chars();
                assert!(letters.all(|c| ALPHABET.contains(c) && !"01OI".contains(c)));
                for other in &suits[..i] {
                    assert!(suit.serial != other.serial && suit.colour != other.colour);
                }
            }
            first[usize::from(suits[0].colour)] += 1;
        }
        // Each colour comes to the first one about every eighth time.
        assert!(first.iter().all(|n| (170..340).contains(n)), "{first:?}");
    }

    /// A doppelganger is spawned by the same call as anybody else: all bodies are made of the
    /// same components.
    #[test]
    fn all_bodies_are_made_of_the_same() {
        let mut app = App::new();
        let members: Vec<_> = (1..=8)
            .map(|id| (app.world_mut().spawn_empty().id(), id))
            .collect();
        let mut rng = StdRng::seed_from_u64(3);
        spawn(
            &mut app.world_mut().commands(),
            &world(),
            &members,
            None,
            |_| false,
            mind,
            &mut rng,
        );
        app.world_mut().flush();
        let world = app.world_mut();
        let bodies: Vec<_> = (world
            .query_filtered::<Entity, With<Character>>()
            .iter(world))
        .collect();
        assert_eq!(bodies.len(), 8);
        let kinds = |body: Entity| world.entity(body).archetype().components().to_vec();
        assert!(bodies.iter().all(|&body| kinds(body) == kinds(bodies[0])));
    }

    /// The one nobody plays differs only in what stays on the server: it has a mind and no
    /// connection.
    #[test]
    fn the_ai_has_the_body_of_everybody() {
        let mut app = App::new();
        let members: Vec<_> = (1..=7)
            .map(|id| (app.world_mut().spawn_empty().id(), id))
            .collect();
        let mut rng = StdRng::seed_from_u64(3);
        let mut commands = app.world_mut().commands();
        spawn(
            &mut commands,
            &world(),
            &members,
            Some(8),
            |_| false,
            mind,
            &mut rng,
        );
        app.world_mut().flush();
        let world = app.world_mut();
        let owners: Vec<(Entity, u32)> = (world.query::<(Entity, &Owner)>().iter(world))
            .map(|(entity, owner)| (entity, owner.0))
            .collect();
        assert_eq!(owners.len(), 8);
        let kinds = |id: u32| -> std::collections::HashSet<String> {
            let (entity, _) = owners.iter().find(|(_, own)| *own == id).unwrap();
            (world.entity(*entity).archetype().components().iter())
                .map(|&kind| {
                    world
                        .components()
                        .get_name(kind)
                        .unwrap()
                        .shortname()
                        .to_string()
                })
                .collect()
        };
        let differ: Vec<String> = kinds(8).symmetric_difference(&kinds(1)).cloned().collect();
        let server = ["Brain", "ControlledBy", "Predict", "ControlledSend"];
        for kind in &differ {
            assert!(server.iter().any(|own| kind.contains(own)), "{differ:?}");
        }
        assert!(kinds(8).contains("Brain") && !kinds(1).contains("Brain"));
    }

    #[test]
    fn everybody_gets_a_body_at_distinct_points() {
        for count in [4u32, 8] {
            let mut app = App::new();
            let world = world();
            let members: Vec<_> = (1..=count)
                .map(|id| (app.world_mut().spawn_empty().id(), id))
                .collect();
            spawn(
                &mut app.world_mut().commands(),
                &world,
                &members,
                None,
                |_| false,
                mind,
                &mut StdRng::seed_from_u64(7),
            );
            app.world_mut().flush();
            let mut bodies: Vec<_> = app
                .world_mut()
                .query::<(
                    &Owner,
                    &Position,
                    &ControlledBy,
                    &ActionState<PlayerAction>,
                    &Rotation,
                )>()
                .iter(app.world())
                .map(|(owner, position, by, input, rotation)| {
                    // Nobody turns or walks before the first input arrives.
                    let intent = Intent::read(input);
                    assert_eq!(intent.walk, Vec2::ZERO);
                    assert!(intent.rotation().angle_between(rotation.0) < 1e-3);
                    (owner.0, position.0, by.owner)
                })
                .collect();
            bodies.sort_by_key(|b| b.0);
            let owners: Vec<_> = bodies.iter().map(|b| (b.2, b.0)).collect();
            assert_eq!(owners, members);
            let points: Vec<_> = world
                .spawns
                .iter()
                .filter(|s| s.room == BARRACKS)
                .map(|point| Pose::spawn(point).position.0)
                .collect();
            for (i, body) in bodies.iter().enumerate() {
                assert!(points.contains(&body.1));
                assert!(bodies[..i].iter().all(|other| other.1 != body.1));
            }
        }
    }

    /// The first point must not tell that the first player has a body (D05).
    #[test]
    fn places_do_not_follow_the_order_of_joining() {
        let world = world();
        let mut first = std::collections::BTreeSet::new();
        for seed in 0..200 {
            let mut app = App::new();
            let members: Vec<_> = (1..=8)
                .map(|id| (app.world_mut().spawn_empty().id(), id))
                .collect();
            let mut rng = StdRng::seed_from_u64(seed);
            spawn(
                &mut app.world_mut().commands(),
                &world,
                &members,
                None,
                |_| false,
                mind,
                &mut rng,
            );
            app.world_mut().flush();
            let point = world.spawns.iter().find(|s| s.room == BARRACKS).unwrap();
            let start = Pose::spawn(point).position.0;
            first.extend(
                app.world_mut()
                    .query::<(&Owner, &Position)>()
                    .iter(app.world())
                    .filter(|(_, position)| position.0 == start)
                    .map(|(owner, _)| owner.0),
            );
        }
        assert_eq!(first, (1..=8).collect());
    }

    #[test]
    fn ten_doors_are_used_randomly_including_repeats() {
        let world = world();
        let points: Vec<_> = world
            .spawns
            .iter()
            .filter(|s| s.room == BARRACKS)
            .map(|p| Pose::spawn(p).position.0)
            .collect();
        let mut rng = StdRng::seed_from_u64(113);
        let mut seen: [std::collections::HashSet<usize>; 8] =
            std::array::from_fn(|_| std::collections::HashSet::new());
        let mut last = [usize::MAX; 8];
        let mut repeats = 0;
        for _ in 0..200 {
            // A fresh lightyear-free test world, as in the other spawn tests.
            let mut app = App::new();
            let members: Vec<_> = (1..=8)
                .map(|id| (app.world_mut().spawn_empty().id(), id))
                .collect();
            spawn(
                &mut app.world_mut().commands(),
                &world,
                &members,
                None,
                |_| false,
                mind,
                &mut rng,
            );
            app.world_mut().flush();
            let bodies: Vec<_> = app
                .world_mut()
                .query::<(Entity, &Owner, &Position)>()
                .iter(app.world())
                .map(|(e, owner, at)| {
                    (
                        e,
                        owner.0 as usize - 1,
                        points.iter().position(|p| *p == at.0).unwrap(),
                    )
                })
                .collect();
            assert_eq!(bodies.len(), 8);
            let mut used = std::collections::HashSet::new();
            for (_, id, point) in bodies {
                assert!(used.insert(point));
                seen[id].insert(point);
                repeats += usize::from(last[id] == point);
                last[id] = point;
            }
        }
        assert!(seen.iter().all(|doors| doors.len() == 10));
        assert!(
            (90..240).contains(&repeats),
            "{repeats} repeats in 1592 assignments"
        );
    }

    fn sequence(
        start: ActionState<PlayerAction>,
        diffs: serde_json::Value,
    ) -> LeafwingSequence<PlayerAction> {
        let start = serde_json::to_value(start).unwrap();
        serde_json::from_value(serde_json::json!({"start_state": start, "diffs": diffs})).unwrap()
    }

    #[test]
    fn only_inputs_made_of_the_games_actions_pass() {
        use serde_json::json;
        let mut walking = ActionState::default();
        Intent::new(Vec2::Y, 1.0, 0.5, true).write(&mut walking);
        let turn = json!({"AxisPairChanged": {"action": "Rotation", "axis_pair": [1.0, 0.2]}});
        let run = json!({"Pressed": {"action": "Shift"}});
        let stop = json!({"Released": {"action": "Shift"}});
        let good = json!([[turn, run], [], [stop]]);
        assert!(well_formed(&sequence(walking.clone(), good)));
        assert!(well_formed(&sequence(ActionState::default(), json!([]))));

        for bad in [
            json!({"Pressed": {"action": "Move"}}),
            json!({"Released": {"action": "Rotation"}}),
            json!({"AxisChanged": {"action": "Move", "value": 1.0}}),
            json!({"AxisPairChanged": {"action": "Shift", "axis_pair": [1.0, 0.0]}}),
            json!({"AxisTripleChanged": {"action": "Move", "axis_triple": [1.0, 0.0, 0.0]}}),
        ] {
            let bad = sequence(walking.clone(), json!([[], [bad]]));
            assert!(!well_formed(&bad), "{bad:?}");
            // This is what the check is for: the library itself panics on it.
            let applied = std::panic::catch_unwind(|| {
                bad.get_snapshots_from_message(std::time::Duration::from_millis(16))
                    .count()
            });
            assert!(applied.is_err());
        }

        // A start state with a button where an axis pair belongs.
        let mut state = serde_json::to_value(&walking).unwrap();
        state["action_data"]["Move"] = state["action_data"]["Shift"].clone();
        let bad = serde_json::from_value(json!({"start_state": state, "diffs": []})).unwrap();
        assert!(!well_formed(&bad));

        // Too long, too many changes in a tick.
        let ticks = |n: usize| json!(vec![Vec::<u8>::new(); n]);
        assert!(well_formed(&sequence(
            walking.clone(),
            ticks(MAX_TICKS - 1)
        )));
        assert!(!well_formed(&sequence(walking.clone(), ticks(MAX_TICKS))));
        let crowd = json!([vec![turn_again(); MAX_CHANGES + 1]]);
        assert!(!well_formed(&sequence(walking.clone(), crowd)));
        let full = json!(vec![vec![turn_again(); MAX_CHANGES]; MAX_TICKS - 1]);
        assert!(well_formed(&sequence(walking.clone(), full)));
        let huge = json!([vec![turn_again(); 20_000]]);
        assert!(!well_formed(&sequence(walking, huge)));
    }

    fn turn_again() -> serde_json::Value {
        serde_json::json!({"AxisPairChanged": {"action": "Rotation", "axis_pair": [1.0, 0.2]}})
    }

    #[test]
    fn foreign_targets_are_dropped_and_counted() {
        let [own, other] = [1, 2].map(Entity::from_bits);
        let data = |target| PerTargetData { target, states: () };
        let mut message = InputMessage {
            interpolation_delay: None,
            end_tick: Tick(5),
            inputs: vec![
                data(InputTarget::Entity(other)),
                data(InputTarget::Entity(own)),
                data(InputTarget::PreSpawned(7)),
            ],
            rebroadcast: false,
        };
        assert_eq!(drop_foreign(&mut message, |target| target == own), 2);
        assert_eq!(message.inputs, vec![data(InputTarget::Entity(own))]);
        assert_eq!(drop_foreign(&mut message, |target| target == own), 0);
    }
}
