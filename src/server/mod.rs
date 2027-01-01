use bevy::ecs::{lifecycle::HookContext, world::DeferredWorld};
use doppely::*;
use lightyear::prelude::{server::*, *};
use std::{
    io::{self, BufRead},
    sync::{Mutex, mpsc},
    thread,
};

mod characters;
mod gesture;
mod lobby;
pub mod map;
mod npc;
#[cfg(test)]
mod physics_probe;
pub mod rooms;
mod work;

fn server_bind() -> &'static str {
    if std::env::args_os().any(|arg| arg == "--loopback") {
        "127.0.0.1"
    } else {
        "0.0.0.0"
    }
}
const SERVER_PORT: u16 = 5000;
const SERVER_PRIVATE_KEY: [u8; 32] = NETCODE_PRIVATE_KEY;

#[derive(Component, Debug)]
#[component(on_add = ServerSettings::on_add)]
struct ServerSettings {
    bind_addr: std::net::SocketAddr,
    private_key: [u8; 32],
}

impl ServerSettings {
    fn on_add(mut world: DeferredWorld, context: HookContext) {
        let entity = context.entity;
        world.commands().queue(move |world: &mut World| -> Result {
            let mut server = world.entity_mut(entity);
            let settings = server.take::<ServerSettings>().unwrap();
            server.insert((
                Name::new("Server"),
                Endpoint::default(),
                NetcodeServer::new(NetcodeConfig {
                    protocol_id: PROTOCOL_ID,
                    private_key: settings.private_key,
                    server_addr_check: false,
                    ..default()
                }),
                LocalAddr(settings.bind_addr),
                ServerUdpIo::default(),
            ));
            Ok(())
        });
    }
}

#[derive(Resource)]
struct CliReceiver(Mutex<mpsc::Receiver<String>>);

fn read_cli(sender: mpsc::Sender<String>) {
    thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(line) => {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    eprintln!("Failed to read command: {error}");
                    break;
                }
            }
        }
    });
}

fn process_cli(
    receiver: Res<CliReceiver>,
    mut console: ResMut<lobby::Console>,
    servers: Query<Entity, With<Server>>,
    mut commands: Commands,
    mut leaving: Local<Option<u8>>,
    mut app_exit: MessageWriter<AppExit>,
    session: Res<lobby::Session>,
    work: Res<work::Work>,
    timeline: Res<LocalTimeline>,
    bodies: Query<
        (
            Entity,
            &characters::Owner,
            &ControlledBy,
            &doppely::work::Hands,
            &doppely::day::Stance,
        ),
        With<doppely::character::Character>,
    >,
) {
    if let Some(left) = &mut *leaving {
        // The goodbye goes out at the end of an update.
        *left -= 1;
        if *left == 0 {
            app_exit.write(AppExit::Success);
            *leaving = None;
        }
        return;
    }
    let Ok(receiver) = receiver.0.lock() else {
        error!("CLI receiver lock poisoned");
        return;
    };

    while let Ok(line) = receiver.try_recv() {
        match line.trim().to_ascii_lowercase().as_str() {
            "start" if console.dev => console.start = true,
            "start" => println!("Host only: console start requires --dev"),
            command if command.starts_with("clock ") && console.dev => {
                match doppely::day::parse_clock(command["clock ".len()..].trim()) {
                    Some(minute) => console.clock = Some(minute),
                    None => println!("DEV clock: expected a time from 09:00 to 21:00"),
                }
            }
            "exit" => {
                info!("Shutting down the server");
                // Told so, the clients need not wait until the silence is long enough.
                for server in &servers {
                    commands.trigger(Stop { entity: server });
                }
                *leaving = Some(10);
                return;
            }
            command if command.starts_with("day ") && console.dev => {
                match command["day ".len()..].trim().parse() {
                    Ok(day @ 1..=doppely::day::DAYS) => console.day = Some(day),
                    _ => println!("DEV day: expected a number from 1 to 7"),
                }
            }
            // Local QA only: inspect the host's actual replicated gesture without the wheel.
            command
                if command.starts_with("gesture ")
                    && console.dev
                    && server_bind() == "127.0.0.1" =>
            {
                let kind =
                    doppely::gesture::GestureKind::from_code(command["gesture ".len()..].trim());
                let target = bodies.iter().find(|(_, owner, by, hands, stance)| {
                    session.spectator_host(true, by.owner) == Some(owner.0)
                        && doppely::gesture::may_gesture(**hands, **stance)
                        && !work.refuelling(owner.0)
                });
                if let (Some(kind), Some((entity, ..))) = (kind, target) {
                    gesture::show(&mut commands, entity, kind, timeline.tick().0);
                    println!("DEV gesture: {}", kind.name());
                } else {
                    println!("DEV gesture refused");
                }
            }
            "" => {}
            command => warn!("Unknown command: {command}. Available commands: start, exit"),
        }
    }
}

fn setup_lobby(mut commands: Commands) {
    commands.spawn((
        Name::new("Lobby"),
        LobbyInfo::default(),
        ServerState::Lobby,
        Replicate::to_clients(NetworkTarget::All),
    ));
}

/// `--report`: the published map once it is ready, for tests/network.py and the launcher.
fn report_map(
    state: Res<map::MatchMap>,
    headers: Query<&MapHeader>,
    chunks: Query<&MapChunk>,
    mut sent: Local<Option<u32>>,
) {
    let Some(generation) = state.ready_generation() else {
        return;
    };
    if *sent == Some(generation) {
        return;
    }
    let Some(header) = headers.iter().find(|h| h.generation == generation) else {
        return;
    };
    let mut map: Vec<_> = chunks
        .iter()
        .filter(|c| c.generation == generation)
        .collect();
    map.sort_by_key(|c| c.index);
    let report = serde_json::json!({
        "generation": header.generation,
        "schema": header.schema,
        "algorithm": header.algorithm,
        "seed": header.seed.to_string(),
        "digest": doppely::map::wire::hex(&header.digest),
        "layout": doppely::map::wire::hex(&header.layout),
        "chunks": map,
        "world": state.published().map(|map| world_report(&map.world)),
        "physics": state.published().map(|map| serde_json::json!({
            "colliders": map.physics.len(),
            "digest": doppely::map::wire::hex(&doppely::map::physics::digest(&map.physics)),
        })),
    });
    println!("MAP {report}");
    *sent = Some(generation);
}

/// Digest and counts of a world description, as `MAP` and the clients' `SNAP` print them.
pub fn world_report(world: &doppely::map::world::WorldDescription) -> serde_json::Value {
    let [slabs, walls, openings, decor, spawns, stations, furniture] = world.counts();
    serde_json::json!({
        "digest": doppely::map::wire::hex(&world.digest()),
        "slabs": slabs,
        "walls": walls,
        "openings": openings,
        "decor": decor,
        "spawns": spawns,
        "stations": stations,
        "furniture": furniture,
    })
}

fn create_server(mut commands: Commands, mut created: Local<bool>) {
    if *created {
        return;
    }

    let bind_addr = format!("{}:{SERVER_PORT}", server_bind())
        .parse()
        .expect("SERVER_BIND and SERVER_PORT must form a valid socket address");
    commands.spawn(ServerSettings {
        bind_addr,
        private_key: SERVER_PRIVATE_KEY,
    });
    *created = true;
}

fn log_server_started(started_servers: Query<Entity, Added<Started>>) {
    for _ in &started_servers {
        info!("UDP server started on {}:{SERVER_PORT}", server_bind());
    }
}

fn start_server(
    servers: Query<Entity, With<Server>>,
    mut commands: Commands,
    mut started: Local<bool>,
) {
    if *started {
        return;
    }
    let Some(server) = servers.iter().next() else {
        return;
    };

    commands.trigger(Start { entity: server });
    *started = true;
}

/// Payload bytes of all connections since the last `PERF` line (without UDP and IP headers).
#[derive(Resource, Default)]
struct Traffic {
    received: usize,
    sent: usize,
}

/// The buffers can only be drained, so every packet is put back as it was.
fn count_received(mut links: Query<&mut Link, With<ClientOf>>, mut traffic: ResMut<Traffic>) {
    for mut link in &mut links {
        for packet in link.recv.drain().collect::<Vec<_>>() {
            traffic.received += packet.len();
            link.recv.push_raw(packet);
        }
    }
}

fn count_sent(mut links: Query<&mut Link, With<ClientOf>>, mut traffic: ResMut<Traffic>) {
    for mut link in &mut links {
        for packet in link.send.drain().collect::<Vec<_>>() {
            traffic.sent += packet.len();
            link.send.push(packet);
        }
    }
}

/// `PERF server …` every 10 s with `--perf`: work per update and time between updates.
fn report_perf(
    mut stats: ResMut<doppely::perf::PerfStats>,
    entities: Query<Entity>,
    colliders: Query<(), With<map::MapCollider>>,
    characters: Query<(), With<characters::Owner>>,
    links: Query<(), (With<ClientOf>, With<Connected>)>,
    mut traffic: ResMut<Traffic>,
) {
    let Some((work, period)) = stats.take() else {
        return;
    };
    let Traffic { received, sent } = std::mem::take(&mut *traffic);
    let seconds = period.mean * period.count as f64 / 1000.0;
    let peers = links.iter().count().max(1) as f64;
    let per_peer = |bytes: usize| bytes as f64 / seconds.max(0.001) / peers;
    println!(
        "PERF server updates={} work_mean_ms={:.3} work_p95_ms={:.3} work_max_ms={:.3} \
         period_mean_ms={:.3} period_p95_ms={:.3} entities={} colliders={} characters={} \
         peer_in_bps={:.0} peer_out_bps={:.0}",
        work.count,
        work.mean,
        work.p95,
        work.max,
        period.mean,
        period.p95,
        entities.iter().count(),
        colliders.iter().count(),
        characters.iter().count(),
        per_peer(received),
        per_peer(sent),
    );
}

fn main() {
    // Stage 3.8: map preparation timing without a network, then exit.
    let mut args = std::env::args()
        .skip_while(|arg| arg != "--perf-maps")
        .skip(1);
    if let Some(count) = args.next() {
        let count = count.parse().unwrap_or(130);
        if let Err(error) = map::perf_maps(count) {
            eprintln!("perf-maps failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    // Stage 4.5: training on recorded matches without a network, then exit.
    if npc::has("--train") {
        let folder = npc::argument("--train").filter(|folder| !folder.starts_with("--"));
        let Some(folder) = folder else {
            eprintln!("--train expects a folder with recorded matches");
            std::process::exit(1);
        };
        if let Err(error) = npc::learn::train(std::path::Path::new(&folder)) {
            eprintln!("train failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let (cli_sender, cli_receiver) = mpsc::channel();
    read_cli(cli_sender);
    println!("Server commands: start, exit");

    let mut app = App::new();
    app.insert_resource(CliReceiver(Mutex::new(cli_receiver)));

    let server_plugins = ServerPlugins::default();
    let tick = server_plugins.tick_duration;
    app.add_plugins((
        bevy::log::LogPlugin {
            // Lightyear reports every late or rewritten input of a client as an error with a
            // dump of the buffer. That is ordinary on a bad network and lets a client flood the
            // log; RUST_LOG brings it back.
            filter: format!("{},lightyear_debug::input=off", bevy::log::DEFAULT_FILTER),
            ..default()
        },
        // Stage 3.8: one update per server tick (lightyear's default 60 Hz) instead of a loop
        // without rest, which kept two to three cores busy even with no players.
        MinimalPlugins.set(bevy::app::ScheduleRunnerPlugin::run_loop(tick)),
        AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
        bevy::state::app::StatesPlugin,
        server_plugins,
    ));
    app.add_plugins(rooms::RoomsPlugin);
    app.add_plugins(map::MapPlugin);
    app.add_plugins(SharedPlugin);
    app.add_plugins(npc::NpcPlugin);
    app.add_plugins(characters::CharactersPlugin);
    app.add_plugins(work::WorkPlugin);
    app.add_plugins(gesture::GesturePlugin);
    let one_day = std::env::args_os().any(|arg| arg == "--one-day");
    app.insert_resource(lobby::Session::new(!one_day))
        .init_resource::<lobby::Admissions>()
        .insert_resource(lobby::Console {
            dev: std::env::args_os().any(|arg| arg == "--dev"),
            start: false,
            clock: None,
            day: None,
            endless: std::env::args_os().any(|arg| arg == "--endless"),
        })
        .add_observer(lobby::connected);
    if std::env::args_os().any(|arg| arg == "--report") {
        app.add_systems(Update, report_map);
    }
    // Stage 3.8: timing of every update, only for measurement runs.
    if doppely::perf::enabled() {
        app.add_plugins(doppely::perf::PerfPlugin)
            .init_resource::<Traffic>()
            .add_systems(
                PreUpdate,
                count_received
                    .after(LinkSystems::Receive)
                    .before(ConnectionSystems::Receive),
            )
            .add_systems(
                PostUpdate,
                count_sent
                    .after(ConnectionSystems::Send)
                    .before(LinkSystems::Send),
            )
            .add_systems(Last, report_perf);
    }
    app.add_systems(Startup, setup_lobby);
    app.add_systems(
        Update,
        (
            create_server,
            start_server,
            log_server_started,
            lobby::maintain,
            process_cli,
            lobby::update,
        )
            .chain(),
    );
    app.run();
}
