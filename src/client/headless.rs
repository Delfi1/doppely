use super::characters::{Others, Own, Wish, WishSystems};
use super::*;
use avian3d::prelude::{Position, Rotation};
use doppely::character::{self, Intent, Place};
use doppely::gesture::{Gesture, GestureKind, GestureRequest};
use doppely::map::{Cell, stations::Grid};
use doppely::nature::Skill;
use doppely::suit::Suit;
use doppely::work::{Acts, Desk, Hands, Item};
use leafwing_input_manager::prelude::{ActionState, InputMap};
use lightyear::input::input_message::{InputMessage, InputTarget, PerTargetData};
use lightyear::input::leafwing::input_message::LeafwingSequence;
use lightyear::prediction::diagnostics::PredictionMetrics;
use lightyear::prelude::input::InputChannel;
use serde_json::json;
use std::{
    io::BufRead,
    sync::{Mutex, mpsc},
    thread,
};

type Inputs = InputMessage<LeafwingSequence<PlayerAction>>;

#[derive(Resource)]
pub(super) struct Input(Mutex<mpsc::Receiver<String>>);

pub(super) fn run(addr: SocketAddr) {
    let mut app = App::new();
    app.add_plugins((
        // Several headless peers share one test machine; avoid spinning between frames.
        MinimalPlugins.set(bevy::app::ScheduleRunnerPlugin::run_loop(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        )),
        bevy::state::app::StatesPlugin,
        AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
    ));
    network(&mut app);
    app.add_plugins(autopilot::AutopilotPlugin);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
        let _ = tx.send("leave".into());
    });
    app.insert_resource(Input(Mutex::new(rx)));
    app.insert_resource(PendingConnection(Some(ClientSettings {
        server_addr: addr,
        shared: NETCODE_PRIVATE_KEY,
    })));
    app.init_resource::<Script>()
        .add_systems(Update, (control.after(replies), act.after(control)))
        .add_systems(Update, forget.after(replies).before(act))
        .add_systems(
            FixedPreUpdate,
            follow.in_set(WishSystems).before(characters::write),
        )
        .add_systems(FixedLast, report_bodies.run_if(not(is_in_rollback)))
        .add_systems(PostUpdate, (report, report_looks, report_things));
    app.run();
}

fn control(
    input: Res<Input>,
    mut links: CommandLinks,
    mut commands: Commands,
    mut member: ResMut<Membership>,
    disconnected: Query<&Disconnected, With<Client>>,
    mut exit: MessageWriter<AppExit>,
    mut script: ResMut<Script>,
) {
    if !disconnected.is_empty() {
        println!(
            "CLOSED {}",
            member.disconnected.as_deref().unwrap_or("Disconnected")
        );
        exit.write(AppExit::Success);
        return;
    }
    let Ok((entity, mut tx)) = links.single_mut() else {
        return;
    };
    if !member.notice.is_empty() {
        println!("RESULT {}", std::mem::take(&mut member.notice));
    }
    for line in input.0.lock().unwrap().try_iter() {
        if line == "leave" {
            commands.trigger(Disconnect { entity });
            break;
        }
        if let Some(cmd) = action(&line) {
            tx.send::<LobbyChannel>(cmd);
        } else {
            script.orders.push(line);
        }
    }
}

/// Orders for the scripted player, see [`act`].
#[derive(Resource, Default)]
struct Script {
    orders: Vec<String>,
    /// Cells still to walk through, the next one last.
    route: Vec<Cell>,
    run: bool,
}

/// `work` does all own tasks, `steal` goes for those of others, `sabotage` moves crates and
/// vials about as a doppelganger may, `hunt` strikes whoever is near, `serum` does only the common work, `arm` fetches the injector and
/// fills it, `inject SERIAL` goes after the one with this number, `spill` empties a flask of
/// the serum, `break-power` breaks the
/// generators ([`autopilot`]), `daily` does what the role asks for every day until the lobby
/// opens, `gesture NAME` asks for one, `hold KEYS` keeps
/// the keys of [`Acts`] pressed; `walk ROOM` and `run ROOM` go to a room, `look YAW PITCH` turns, `stop` stands still,
/// `natural [SEED]` makes the autopilot live like a person from now on, `natural
/// novice|ordinary|expert [SEED]` like one who knows so much of the base, `wander` lets it walk about
/// that way without any work until it is told to walk, look or do something else,
/// `forge` also sends the input of this client for everybody else's body, as a cheater would,
/// `break KIND` sends input no honest client can produce: `kind`, `start`, `long` or `flood`.
fn act(
    mut script: ResMut<Script>,
    mut wish: ResMut<Wish>,
    mut pilot: ResMut<autopilot::Autopilot>,
    assembly: Res<Assembly>,
    body: Query<&Position, Own>,
    others: Query<Entity, Others>,
    own: Query<Entity, Own>,
    mut sender: Query<&mut MessageSender<Inputs>, With<Client>>,
    mut gestures: Query<&mut MessageSender<GestureRequest>, With<Client>>,
    timeline: Res<LocalTimeline>,
    mut commands: Commands,
) {
    if script.orders.is_empty() {
        return;
    }
    for order in std::mem::take(&mut script.orders) {
        let words: Vec<&str> = order.split_whitespace().collect();
        let done = match words[..] {
            [pace @ ("walk" | "run"), room] => (|| {
                let ready = assembly.ready()?;
                let map = &ready.description;
                let goal = Place::Room(room.parse().ok()?);
                let from = Cell::from_world(body.single().ok()?.0)?;
                let grid = Grid::of(map, &ready.world);
                let reached = grid.flood([grid.route(from, |_| true)?.pop()?]);
                let to = Cell::all()
                    .filter(|c| {
                        reached[c.generator_index()] && Place::of(map, c.world_center()) == goal
                    })
                    .last()?;
                script.route = grid.route(from, |cell| cell == to)?;
                script.route.reverse();
                script.run = pace == "run";
                pilot.interrupt();
                Some(())
            })()
            .is_some(),
            ["look", yaw, pitch] => {
                if let (Ok(yaw), Ok(pitch)) = (yaw.parse(), pitch.parse()) {
                    pilot.interrupt();
                    wish.0 = Intent::new(wish.0.walk, yaw, pitch, wish.0.run);
                    true
                } else {
                    false
                }
            }
            [
                "work" | "steal" | "sabotage" | "wander" | "hunt" | "break-power" | "arm" | "spill"
                | "serum",
            ] => pilot.begin(words[0]),
            ["inject", serial] => {
                pilot.inject(serial);
                true
            }
            ["daily"] => {
                pilot.live_daily();
                true
            }
            ["natural"] => {
                pilot.behave(rand::random());
                true
            }
            ["natural", skill] if Skill::from_code(skill).is_some() => {
                let skill = Skill::from_code(skill).unwrap_or(Skill::Ordinary);
                pilot.behave_as(skill, rand::random());
                true
            }
            ["natural", skill, seed] => (|| {
                pilot.behave_as(Skill::from_code(skill)?, seed.parse().ok()?);
                Some(())
            })()
            .is_some(),
            ["natural", seed] => seed.parse().is_ok_and(|seed| {
                pilot.behave(seed);
                true
            }),
            ["gesture", name] => (|| {
                let kind = GestureKind::from_code(name)?;
                gestures
                    .single_mut()
                    .ok()?
                    .send::<LobbyChannel>(GestureRequest(kind));
                Some(())
            })()
            .is_some(),
            ["hold", keys] => keys.parse().is_ok_and(|bits| {
                pilot.interrupt();
                wish.0.acts = Acts::from_bits(bits);
                true
            }),
            ["stop"] => {
                script.route.clear();
                pilot.stop();
                wish.0.walk = Vec2::ZERO;
                true
            }
            ["forge"] => {
                for entity in &others {
                    commands
                        .entity(entity)
                        .insert(InputMap::<PlayerAction>::default());
                }
                !others.is_empty()
            }
            ["break", how] => (|| {
                let target = InputTarget::Entity(own.single().ok()?);
                let mut sender = sender.single_mut().ok()?;
                let (states, count) = broken(how)?;
                for _ in 0..count {
                    sender.send::<InputChannel>(InputMessage {
                        interpolation_delay: None,
                        end_tick: timeline.tick(),
                        inputs: vec![PerTargetData {
                            target,
                            states: states.clone(),
                        }],
                        rebroadcast: false,
                    });
                }
                Some(())
            })()
            .is_some(),
            _ => false,
        };
        // What kind of person it is stays with whoever asked for it.
        let told = if done && words[0] == "natural" {
            "natural"
        } else {
            order.as_str()
        };
        println!("SCRIPT {} {told}", if done { "ok" } else { "refused" });
    }
}

/// Input no honest client can produce and how many times to send it.
fn broken(how: &str) -> Option<(LeafwingSequence<PlayerAction>, usize)> {
    let mut state = ActionState::<PlayerAction>::default();
    Intent::default().write(&mut state);
    let mut state = serde_json::to_value(state).ok()?;
    let nothing = || vec![json!([])];
    let (diffs, count) = match how {
        // The library panics on a press of an axis pair.
        "kind" => (vec![json!([{"Pressed": {"action": "Move"}}])], 1),
        "start" => {
            state["action_data"]["Move"] = state["action_data"]["Shift"].clone();
            (nothing(), 1)
        }
        "long" => (vec![json!([]); 1000], 1),
        "flood" => (nothing(), 300),
        _ => return None,
    };
    let states = serde_json::from_value(json!({"start_state": state, "diffs": diffs})).ok()?;
    Some((states, count))
}

/// One tick along the route.
fn follow(
    mut script: ResMut<Script>,
    mut wish: ResMut<Wish>,
    body: Query<&Position, Own>,
    time: Res<Time>,
) {
    let Ok(at) = body.single() else {
        return;
    };
    while let Some(goal) = script.route.last().map(|cell| cell.world_center()) {
        if Vec2::new(goal.x - at.x, goal.z - at.z).length() > 0.05 {
            wish.0 = character::walk_to(at.0, goal, script.run, time.delta_secs());
            return;
        }
        script.route.pop();
        if script.route.is_empty() {
            wish.0.walk = Vec2::ZERO;
            println!("ARRIVED");
        }
    }
}

/// `BODY {tick, me, others, rollbacks}` ten times a second while there are characters: the own
/// predicted body and what this client sees of the others.
fn report_bodies(
    timeline: Res<LocalTimeline>,
    own: Query<(&Position, &Rotation), Own>,
    others: Query<(&Position, &Rotation), Others>,
    metrics: Option<Res<PredictionMetrics>>,
    mut shown: Local<bool>,
) {
    let tick = timeline.tick().0;
    let empty = own.is_empty() && others.is_empty();
    if !tick.is_multiple_of(character::REPORT_TICKS) || (empty && !*shown) {
        return;
    }
    *shown = !empty;
    let pose = |(position, rotation): (&Position, &Rotation)| json!({"at": position.0.to_array(), "look": character::look_angles(rotation.0)});
    let line = json!({
        "tick": tick,
        "me": own.iter().next().map(pose),
        "others": others.iter().map(pose).collect::<Vec<_>>(),
        "rollbacks": metrics.as_ref().map(|m| m.rollbacks),
        "repeated": metrics.as_ref().map(|m| m.rollback_ticks),
    });
    println!("BODY {line}");
}

type Looks = (
    &'static Suit,
    &'static Hands,
    Option<&'static Gesture>,
    Option<&'static doppely::day::Stance>,
    Has<Predicted>,
);

/// `LOOK {bodies}` whenever anything that tells them apart changes: number, colour, what they
/// hold and show. By number, so that the order of entities says nothing.
fn report_looks(bodies: Query<Looks>, mut last: Local<String>) {
    let mut seen: Vec<_> = (bodies.iter())
        .map(|(suit, hands, gesture, stance, own)| {
            json!({
                "serial": suit.serial,
                "colour": suit.colour,
                "hands": hands.0,
                "gesture": gesture.map(|g| g.kind.code()),
                "begun": gesture.map(|g| g.begun),
                "torn": stance.is_some_and(|stance| stance.torn),
                "down": stance.is_some_and(|stance| stance.down),
                "own": own,
            })
        })
        .collect();
    if seen.is_empty() {
        return;
    }
    seen.sort_by_key(|body| body["serial"].to_string());
    let line = json!({"bodies": seen}).to_string();
    if *last != line {
        println!("LOOK {line}");
        *last = line;
    }
}

pub(super) fn report(
    lobby: Query<(Ref<LobbyInfo>, Ref<ServerState>)>,
    assembly: Res<Assembly>,
    member: Res<Membership>,
    headless: Option<Res<Input>>,
    scene: Option<Res<super::scene::ShownScene>>,
    mut last_scene: Local<Option<(Option<u32>, usize)>>,
) {
    let (Some(me), Ok((info, state))) = (member.id, lobby.single()) else {
        return;
    };
    // Only a rebuilt or removed scene counts; switching inspection viewpoints does not.
    let scene_now = scene.as_ref().map(|s| (s.key.map(|k| k.0), s.items));
    let scene_changed = scene_now != *last_scene;
    *last_scene = scene_now;
    if !member.is_changed()
        && !info.is_changed()
        && !state.is_changed()
        && !assembly.is_changed()
        && !scene_changed
    {
        return;
    }
    // Everything below comes from the real assembler, not from raw replicated components.
    let (map, chunks) = match assembly.ready() {
        Some(ready) => {
            let grid = &ready.description.grid;
            let world = ready.world.counts();
            let chunks: Vec<_> = (0..MAP_CHUNK_COUNT as u16)
                .map(|index| MapChunk {
                    generation: ready.generation,
                    index,
                    cells: doppely::map::chunk_cells(grid, index),
                })
                .collect();
            let map = json!({
                "status": assembly.label(),
                "generation": ready.generation,
                "digest": doppely::map::wire::hex(&ready.digest),
                "layout": doppely::map::wire::hex(&doppely::map::wire::encode_layout(&ready.description)),
                "rooms": ready.description.rooms.len(),
                "doors": ready.description.doors.len(),
                "barriers": ready.description.barriers.len(),
                "mock_doors": ready.description.mock_doors.len(),
                "world": {
                    "digest": doppely::map::wire::hex(&ready.world.digest()),
                    "slabs": world[0],
                    "walls": world[1],
                    "openings": world[2],
                    "decor": world[3],
                    "spawns": world[4],
                    "stations": world[5],
                    "furniture": world[6],
                },
            });
            (map, chunks)
        }
        None => (
            json!({"status": assembly.label(), "error": assembly.error()}),
            Vec::new(),
        ),
    };
    let mut data = json!({"me":me,"host":info.host,"ids":info.players,"players":info.players.len(),"ready":info.map == MapStatus::Ready,"server_map":server_map_label(info.map),"mode":info.mode,"week":info.week,"state":*state,"map":map,"chunks":chunks});
    // Only the headless controller receives this client’s own assignment.
    if headless.is_some() {
        data["role"] = json!(member.role);
    }
    // Stage 3.7: window clients say which map their scene shows (not a visual check).
    if let Some(scene) = scene {
        data["scene"] = json!({
            "generation": scene.key.map(|k| k.0),
            "items": scene.items,
        });
    }
    println!("SNAP {data}");
}

/// Orders of the last match end with it.
fn forget(
    member: Res<Membership>,
    mut round: Local<u32>,
    mut script: ResMut<Script>,
    mut pilot: ResMut<autopilot::Autopilot>,
    states: Query<&ServerState>,
) {
    if *round != member.round {
        *round = member.round;
        script.route.clear();
        if states.iter().any(|state| *state == ServerState::Lobby) {
            pilot.forget();
        } else {
            pilot.next_day();
        }
    }
}

/// `THINGS n` whenever the number of items and machines this client is shown changes.
fn report_things(things: Query<(), Or<(With<Item>, With<Desk>)>>, mut last: Local<usize>) {
    let now = things.iter().count();
    if *last != now {
        println!("THINGS {now}");
        *last = now;
    }
}
