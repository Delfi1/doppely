use bevy::ecs::{lifecycle::HookContext, world::DeferredWorld};
use bevy_react::prelude::*;
use doppely::map::assembly::{AssemblyState, MapAssembler};
use doppely::*;
use lightyear::{
    netcode::{NetcodeClient, client_plugin::NetcodeConfig},
    prelude::{client::ClientPlugins, *},
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

mod air;
mod autopilot;
mod characters;
mod contact;
mod employee;
mod exit;
mod film;
mod graphics;
mod headless;
mod light;
mod menu;
mod mid;
mod models;
mod play;
mod portal;
#[cfg(feature = "render-probe")]
mod render_probe;
mod scene;
mod sound;
mod suit;
mod surface;
mod wheel;
mod work;

const CLIENT_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

#[derive(Component, Clone, Debug)]
#[component(on_add = ClientSettings::on_add)]
struct ClientSettings {
    server_addr: SocketAddr,
    shared: [u8; 32],
}

impl ClientSettings {
    fn on_add(mut world: DeferredWorld, context: HookContext) {
        let entity = context.entity;
        world.commands().queue(move |world: &mut World| -> Result {
            let mut client = world.entity_mut(entity);
            let settings = client.take::<ClientSettings>().unwrap();
            let mut link = Link::default();
            doppely::link::condition(&mut link);
            client.insert((
                ReplicationReceiver,
                link,
                LocalAddr(CLIENT_ADDR),
                PeerAddr(settings.server_addr),
                Name::new("Client"),
            ));
            let authentication = Authentication::Manual {
                server_addr: settings.server_addr,
                client_id: rand::random(),
                private_key: settings.shared,
                protocol_id: PROTOCOL_ID,
            };
            client.insert(NetcodeClient::new(
                authentication,
                NetcodeConfig {
                    client_timeout_secs: SILENCE_SECS,
                    ..default()
                },
            )?);
            client.insert(UdpIo::default());
            Ok(())
        });
    }
}

#[react_message(name = "network.connect")]
struct ConnectToServer {
    address: String,
}

#[react_event(name = "network.status")]
struct NetworkStatus {
    status: String,
    message: String,
}

#[derive(Resource, Default)]
struct PendingConnection(Option<ClientSettings>);

fn connect_request(
    request: On<ConnectToServer>,
    mut pending: ResMut<PendingConnection>,
    clients: Query<(), With<Client>>,
    events: ReactEvents,
) {
    if !clients.is_empty() || pending.0.is_some() {
        events.send(&NetworkStatus {
            status: "error".into(),
            message: "A connection is already in progress or established".into(),
        });
        return;
    }

    let address = request.event().address.trim();
    let server_addr = match parse_server_addr(address) {
        Ok(address) => address,
        Err(()) => {
            events.send(&NetworkStatus {
                status: "error".into(),
                message: "Enter an IP address or IP:port".into(),
            });
            return;
        }
    };
    info!("Client connecting to {server_addr}");

    pending.0 = Some(ClientSettings {
        server_addr,
        shared: NETCODE_PRIVATE_KEY,
    });
    events.send(&NetworkStatus {
        status: "connecting".into(),
        message: format!("Connecting to {server_addr}..."),
    });
}

fn parse_server_addr(address: &str) -> Result<SocketAddr, ()> {
    if let Ok(address) = address.parse::<SocketAddr>() {
        return Ok(address);
    }
    address
        .parse::<IpAddr>()
        .map(|ip| SocketAddr::new(ip, 5000))
        .map_err(|_| ())
}

fn start_pending_client(world: &mut World) {
    let settings = {
        let Some(mut pending) = world.get_resource_mut::<PendingConnection>() else {
            return;
        };
        pending.0.take()
    };
    let Some(settings) = settings else {
        return;
    };

    let entity = world.spawn(settings).id();
    world.flush();
    if world.get::<Client>(entity).is_some() {
        world.trigger(Connect { entity });
    } else {
        error!("Failed to create network client");
    }
}

/// Stage 3.7 inspection line: empty outside the inspection mode (F3).
#[react_event(name = "scene.view")]
struct SceneView {
    label: String,
}

#[react_message(name = "lobby.action")]
struct LobbyAction {
    action: String,
}

#[react_event(name = "lobby.state")]
struct LobbyView {
    dev_spectator: bool,
    me: u32,
    host: Option<u32>,
    players: Vec<u32>,
    min: u32,
    max: u32,
    /// The server has a map ready for the match (enables Start).
    ready: bool,
    /// Server map state: "pending", "ready" or "failed".
    server_map: String,
    /// This client's own map: "idle", "loading", "ready" or "error".
    map: String,
    map_error: String,
    mode: String,
    /// A match is a week, not one day.
    week: bool,
    day: u8,
    role: String,
    notice: String,
}

#[derive(Resource, Default)]
struct Membership {
    id: Option<u32>,
    role: Option<Role>,
    /// Role in the next match, when it comes before this client has seen the last one go.
    next: Option<Role>,
    /// The day is over, its results are on screen.
    over: bool,
    /// Grows with every match left behind; whoever keeps something of a match compares it.
    round: u32,
    notice: String,
    disconnected: Option<String>,
}

impl Membership {
    /// False for a second role on the same day.
    fn assign(&mut self, role: Role) -> bool {
        let observes = |role: Option<Role>| role == Some(Role::Observer);
        if role == Role::Observer && self.role.is_some() {
            // Out of the match, perhaps at the very end of a day: then it stays so on the next
            // one, and is told again there.
            self.role = Some(role);
            if self.over {
                self.next = Some(role);
            }
            return true;
        }
        let place = if self.role.is_none() || (observes(self.role) && !self.over) {
            &mut self.role
        } else if self.over && (self.next.is_none() || observes(self.next)) {
            &mut self.next
        } else {
            return false;
        };
        *place = Some(role);
        true
    }

    /// What arrives now already belongs to the next match.
    fn early(&self) -> bool {
        // Whoever is out has nothing of the next day: only the results of this one still come.
        self.over && self.next.is_some_and(|role| role != Role::Observer)
    }
}

/// Forgets the match once the server opens the lobby again: the connection stays the same.
/// Messages and replicated state come apart, so the next role may be here before that.
fn back_to_lobby(
    states: Query<&ServerState>,
    mut member: ResMut<Membership>,
    mut last: Local<Option<ServerState>>,
) {
    if !member.over && member.next.is_some() {
        // A frame later on purpose: everybody has seen that there was no role.
        member.role = member.next.take();
    }
    let now = states.iter().next().copied();
    let before = std::mem::replace(&mut *last, now);
    if before == now {
        return;
    }
    member.over = now == Some(ServerState::Ended);
    // On a bad link one of the states in between may never be seen.
    let left = matches!(
        (before, now),
        (Some(ServerState::Ended), Some(_))
            | (Some(ServerState::InGame { .. }), Some(ServerState::Lobby))
            | (
                Some(ServerState::InGame { .. }),
                Some(ServerState::InGame { .. })
            )
    );
    if left {
        member.role = None;
        if now == Some(ServerState::Lobby) && member.next == Some(Role::Observer) {
            // That was about the match that is over.
            member.next = None;
        }
        member.round += 1;
        member.notice.clear();
    }
}

fn action(text: &str) -> Option<LobbyCommand> {
    match text {
        "start" => Some(LobbyCommand::Start),
        "again" => Some(LobbyCommand::Again),
        "human" => Some(LobbyCommand::Select(Mode::Human)),
        "model" => Some(LobbyCommand::Select(Mode::Model)),
        "week" => Some(LobbyCommand::Week(true)),
        "one-day" => Some(LobbyCommand::Week(false)),
        _ => None,
    }
}

type ActiveClient = (With<Client>, With<Connected>);
type CommandLinks<'w, 's> =
    Query<'w, 's, (Entity, &'static mut MessageSender<LobbyCommand>), ActiveClient>;

fn lobby_action(request: On<LobbyAction>, mut links: CommandLinks, mut commands: Commands) {
    let Ok((entity, mut tx)) = links.single_mut() else {
        return;
    };
    let text = request.event().action.as_str();
    if text == "leave" {
        commands.trigger(Disconnect { entity });
    } else if let Some(cmd) = action(text) {
        tx.send::<LobbyChannel>(cmd);
    }
}

fn replies(
    mut links: Query<(Entity, &mut MessageReceiver<LobbyReply>), ActiveClient>,
    mut member: ResMut<Membership>,
    mut commands: Commands,
) {
    for (entity, mut rx) in &mut links {
        for reply in rx.receive() {
            match reply {
                LobbyReply::Welcome(id) => {
                    member.id = Some(id);
                }
                LobbyReply::Denied(reason) => {
                    member.disconnected = Some(format!("{reason:?}"));
                    commands.trigger(Disconnect { entity });
                }
                LobbyReply::Assigned(role) => {
                    if !member.assign(role) {
                        member.disconnected = Some("Unexpected duplicate role assignment".into());
                        commands.trigger(Disconnect { entity });
                    }
                }
                LobbyReply::Accepted => member.notice = "Accepted".into(),
                LobbyReply::Refused(reason) => member.notice = format!("{reason:?}"),
            }
        }
    }
}

type LostClient = (With<Client>, Added<Disconnected>);
fn report_connection_status(
    connected: Query<(), (With<Client>, Added<Connected>)>,
    disconnected: Query<(Entity, &Disconnected), LostClient>,
    mut member: ResMut<Membership>,
    mut commands: Commands,
    events: ReactEvents,
) {
    for _ in &connected {
        events.send(&NetworkStatus {
            status: "connected".into(),
            message: "Waiting for lobby admission...".into(),
        });
    }
    for (entity, reason) in &disconnected {
        let message = member
            .disconnected
            .take()
            .unwrap_or_else(|| format!("Disconnected: {}", reason.reason));
        *member = Membership::default();
        events.send(&NetworkStatus {
            status: "error".into(),
            message,
        });
        commands.entity(entity).despawn();
    }
}

/// Fewest and most people of a mode: the AI takes one of the places.
fn people(mode: Mode) -> (u32, u32) {
    let ai = u32::from(mode == Mode::Model);
    (MIN_PLAYERS as u32 - ai, MAX_PLAYERS as u32 - ai)
}

fn show_lobby(
    member: Res<Membership>,
    assembly: Res<Assembly>,
    lobby: Query<(Ref<LobbyInfo>, Ref<ServerState>)>,
    events: ReactEvents,
    mut last_day: Local<u8>,
) {
    let (Some(me), Ok((info, state))) = (member.id, lobby.single()) else {
        return;
    };
    if !(member.is_changed() || assembly.is_changed() || info.is_changed() || state.is_changed())
        || !info.players.contains(&me)
    {
        return;
    }
    let (min, max) = people(info.mode);
    match *state {
        ServerState::InGame { day } => *last_day = day,
        ServerState::Lobby => *last_day = 0,
        ServerState::Ended => {}
    }
    events.send(&LobbyView {
        dev_spectator: info.dev_spectator,
        me,
        host: info.host,
        players: info.players.clone(),
        min,
        max,
        ready: info.map == MapStatus::Ready,
        server_map: server_map_label(info.map).into(),
        map: assembly.label().into(),
        map_error: assembly.error(),
        mode: format!("{:?}", info.mode),
        week: info.week,
        day: *last_day,
        role: match member.role {
            Some(Role::Observer) => "Observer",
            Some(Role::Doppelganger) => "Doppelganger",
            Some(Role::Employee) => "Employee",
            None => "",
        }
        .into(),
        notice: member.notice.clone(),
    });
}

fn server_map_label(status: MapStatus) -> &'static str {
    match status {
        MapStatus::Pending => "pending",
        MapStatus::Ready => "ready",
        MapStatus::Failed => "failed",
    }
}

/// This client's map assembler (stage 3.4), shared by the window and `--headless`.
#[derive(Resource, Default, Deref, DerefMut)]
struct Assembly(MapAssembler);

impl Assembly {
    fn label(&self) -> &'static str {
        match self.state() {
            AssemblyState::Idle => "idle",
            AssemblyState::Collecting => "loading",
            AssemblyState::Ready(_) => "ready",
            AssemblyState::Failed(_) => "error",
        }
    }

    fn error(&self) -> String {
        match self.state() {
            AssemblyState::Failed(e) => e.to_string(),
            _ => String::new(),
        }
    }
}

type NewLink = (With<Client>, Or<(Added<Connected>, Added<Disconnected>)>);

/// Feeds replicated map pieces to the assembler; resets it whenever the connection changes or
/// the server takes the map away.
fn assemble_map(
    links: Query<(), NewLink>,
    headers: Query<Ref<MapHeader>>,
    chunks: Query<Ref<MapChunk>>,
    time: Res<Time<Real>>,
    mut assembly: ResMut<Assembly>,
    mut started: Local<Option<std::time::Instant>>,
) {
    let now = time.elapsed();
    // The received map is immutable. No copying or comparing its whole geometry
    // on every rendered frame (or every tick of a headless client).
    let before = assembly.state().clone();
    let assembler = &mut assembly.bypass_change_detection().0;
    let withdrawn = (assembler.ready())
        .is_some_and(|map| headers.iter().all(|h| h.generation != map.generation));
    if !links.is_empty() || withdrawn {
        assembler.reset();
    }
    for header in &headers {
        if header.is_changed() {
            started.get_or_insert_with(std::time::Instant::now);
            assembler.header(&header, now);
        }
    }
    for chunk in &chunks {
        if chunk.is_changed() {
            started.get_or_insert_with(std::time::Instant::now);
            assembler.chunk(&chunk, now);
        }
    }
    assembler.tick(now);
    if *assembler.state() == before {
        return;
    }
    match assembler.state() {
        AssemblyState::Ready(map) => {
            info!(
                "Map assembled: generation={} digest={} elapsed_ms={}",
                map.generation,
                doppely::map::wire::hex(&map.digest),
                started.take().map_or(0, |t| t.elapsed().as_millis())
            );
            let [slabs, walls, openings, decor, spawns, stations, furniture] = map.world.counts();
            info!(
                "World built: generation={} slabs={} walls={} openings={} decor={} spawns={} stations={} furniture={} digest={}",
                map.generation,
                slabs,
                walls,
                openings,
                decor,
                spawns,
                stations,
                furniture,
                doppely::map::wire::hex(&map.world.digest())
            );
        }
        AssemblyState::Failed(error) => error!("Map assembly failed: {error}"),
        _ => {}
    }
    assembly.set_changed();
}

/// Hands the assembled world to the scene (stage 3.7); `None` whenever there is no ready map.
fn scene_source(assembly: Res<Assembly>, mut source: ResMut<scene::SceneSource>) {
    if !assembly.is_changed() {
        return;
    }
    let ready = assembly.ready();
    let key = ready.map(|m| (m.generation, m.digest));
    if source.key != key {
        source.key = key;
        source.world = ready.map(|m| m.world.clone());
    }
}

fn show_scene_view(shown: Res<scene::ShownScene>, events: ReactEvents, mut last: Local<String>) {
    let label = shown.label();
    if *last != label {
        events.send(&SceneView {
            label: label.clone(),
        });
        *last = label;
    }
}

fn network(app: &mut App) {
    app.add_plugins((
        ClientPlugins::default(),
        SharedPlugin,
        characters::CharactersPlugin,
        work::TasksPlugin,
    ))
    .init_resource::<Membership>()
    .init_resource::<PendingConnection>()
    .init_resource::<Assembly>()
    .add_systems(
        Update,
        (start_pending_client, back_to_lobby, replies, assemble_map).chain(),
    );
}

#[derive(Component)]
struct FpsCounter;

fn setup_ui_camera(mut commands: Commands) {
    commands.spawn((Camera2d, IsDefaultUiCamera));

    commands.spawn((
        FpsCounter,
        Text::new("FPS: —"),
        TextFont::from_font_size(20.0),
        TextColor(Color::WHITE),
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.65)),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(10.0),
            right: Val::Px(10.0),
            padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
            ..default()
        },
        GlobalZIndex(i32::MAX),
        bevy::ui::FocusPolicy::Pass,
    ));
}

fn update_fps(
    time: Res<Time<Real>>,
    mut sample: Local<(f64, u32)>,
    mut label: Query<&mut Text, With<FpsCounter>>,
) {
    sample.0 += time.delta_secs_f64();
    sample.1 += 1;
    if sample.0 < 0.5 {
        return;
    }
    let text = format!("FPS: {:.0}", f64::from(sample.1) / sample.0);
    for mut label in &mut label {
        if label.0 != text {
            label.0.clone_from(&text);
        }
    }
    *sample = (0.0, 0);
}

fn register_react_bindings(app: &mut App) {
    app.add_react_handler(connect_request);
    app.add_react_event::<NetworkStatus>();
    app.add_react_handler(lobby_action);
    app.add_react_event::<LobbyView>();
    app.add_react_event::<SceneView>();
    app.add_react_event::<play::PlayState>();
    app.add_react_event::<play::SpectatorState>();
    app.add_react_event::<work::WorkState>();
    app.add_react_event::<work::DayState>();
    app.add_react_event::<wheel::WheelState>();
    sound::register_react_bindings(app);
    graphics::register_react_bindings(app);
}

/// The game window. Vertical sync is disabled by default; `--vsync` or the
/// diagnostic `--perf-vsync` opts back in. Measurement runs can fix window size.
fn window_plugin() -> WindowPlugin {
    let mut window = Window::default();
    graphics::GraphicsSettings::load().apply_window(&mut window, true);
    let vsync = std::env::args_os().any(|arg| arg == "--vsync" || arg == "--perf-vsync");
    if vsync {
        window.present_mode = bevy::window::PresentMode::AutoVsync;
    } else if doppely::perf::enabled() {
        window.present_mode = bevy::window::PresentMode::AutoNoVsync;
    }
    if doppely::perf::enabled() {
        if std::env::args_os().any(|arg| arg == "--perf-mailbox") {
            window.present_mode = bevy::window::PresentMode::Mailbox;
        }
        if std::env::args_os().any(|arg| arg == "--perf-latency-one") {
            window.desired_maximum_frame_latency = std::num::NonZeroU32::new(1);
        }
        if let Some((w, h, pos)) = doppely::perf::window_geometry() {
            window.mode = bevy::window::WindowMode::Windowed;
            window.resolution =
                bevy::window::WindowResolution::new(w, h).with_scale_factor_override(1.0);
            if let Some((x, y)) = pos {
                window.position = bevy::window::WindowPosition::At(IVec2::new(x, y));
            }
        }
    }
    if film::folder().is_some() {
        window.visible = false;
        window.resolution = bevy::window::WindowResolution::new(1600, 900);
    }
    WindowPlugin {
        primary_window: Some(window),
        ..default()
    }
}

/// `PERF client …` every 10 s with `--perf`. `since_scene_s` lets the measuring script drop
/// the warm-up after a new scene (pipelines and shaders compile then).
fn report_perf(
    mut stats: ResMut<doppely::perf::PerfStats>,
    shown: Res<scene::ShownScene>,
    entities: Query<Entity>,
    drawn: Query<(&Mesh3d, &ViewVisibility)>,
    meshes: Res<Assets<Mesh>>,
    materials: Res<Assets<StandardMaterial>>,
    mut scene_since: Local<Option<(Option<u32>, std::time::Instant)>>,
    diagnostics: Option<Res<bevy::diagnostic::DiagnosticsStore>>,
) {
    let key = shown.key.map(|k| k.0);
    if scene_since.is_none_or(|(k, _)| k != key) {
        *scene_since = Some((key, std::time::Instant::now()));
    }
    let Some((work, frame)) = stats.take() else {
        return;
    };
    let mut visible = 0;
    let mut triangles = 0;
    for (mesh, view) in &drawn {
        if !view.get() {
            continue;
        }
        visible += 1;
        if let Some(mesh) = meshes.get(&mesh.0) {
            triangles += mesh.indices().map_or(mesh.count_vertices(), |i| i.len()) / 3;
        }
    }
    let since = scene_since.map_or(0.0, |(_, t)| t.elapsed().as_secs_f64());
    println!(
        "PERF client scene={} since_scene_s={:.0} frames={} fps={:.1} frame_mean_ms={:.3} \
         frame_p95_ms={:.3} frame_max_ms={:.3} work_mean_ms={:.3} work_p95_ms={:.3} \
         entities={} items={} drawn={} visible_meshes={} triangles={} meshes={} materials={}",
        key.map_or(-1, i64::from),
        since,
        frame.count,
        if frame.mean > 0.0 {
            1000.0 / frame.mean
        } else {
            0.0
        },
        frame.mean,
        frame.p95,
        frame.max,
        work.mean,
        work.p95,
        entities.iter().count(),
        shown.items,
        shown.drawn,
        visible,
        triangles,
        meshes.len(),
        materials.len(),
    );
    if std::env::args_os().any(|arg| arg == "--perf-render")
        && let Some(diagnostics) = diagnostics
    {
        for d in diagnostics.iter() {
            if let Some(avg) = d.average() {
                println!("RENDER_DIAG {} average={:.3}{}", d.path(), avg, d.suffix);
            }
        }
    }
}

fn perf_shot(
    member: Res<Membership>,
    mut timer: Local<Option<std::time::Instant>>,
    mut done: Local<bool>,
    mut commands: Commands,
) {
    if *done || member.role.is_none() {
        return;
    }
    let since = timer.get_or_insert_with(std::time::Instant::now);
    if since.elapsed().as_secs() < 15 {
        return;
    }
    *done = true;
    if let Some(path) = std::env::args_os()
        .skip_while(|a| a != "--perf-shot")
        .nth(1)
    {
        use bevy::render::view::screenshot::{Screenshot, save_to_disk};
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(std::path::PathBuf::from(path)));
    }
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    if flag.as_deref() == Some(std::ffi::OsStr::new("--export-bindings")) {
        let path = args.next().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "missing bindings output path",
            )
        })?;
        let mut app = App::new();
        ReactPlugins::register_bindings(&mut app);
        register_react_bindings(&mut app);
        return app.export_react_typescript(path);
    }

    if flag.as_deref() == Some(std::ffi::OsStr::new("--headless")) {
        let addr = args
            .next()
            .and_then(|s| parse_server_addr(s.to_str()?).ok())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "expected server IP[:port]",
                )
            })?;
        headless::run(addr);
        return Ok(());
    }
    #[cfg(feature = "render-probe")]
    let probe = if flag.as_deref() == Some(std::ffi::OsStr::new("--render-probe")) {
        let mode = args.next();
        Some(
            render_probe::ProbeMode::parse(mode.as_deref().and_then(|s| s.to_str())).ok_or_else(
                || {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "expected 2d, 3d or models",
                    )
                },
            )?,
        )
    } else {
        None
    };

    let mut app = App::new();
    #[cfg(feature = "render-probe")]
    if let Some(mode) = probe {
        render_probe::before_plugins(&mut app, mode);
        app.add_plugins(DefaultPlugins.set(render_probe::window_plugin()));
        render_probe::add(&mut app, mode);
    } else {
        app.add_plugins(DefaultPlugins.set(window_plugin()));
    }
    #[cfg(not(feature = "render-probe"))]
    app.add_plugins(DefaultPlugins.set(window_plugin()));
    network(&mut app);
    app.add_plugins(ReactPlugins);
    app.add_systems(Startup, setup_ui_camera)
        .add_systems(Update, update_fps);
    // Stage 3.7: the map scene under the UI, window client only.
    app.add_plugins((
        graphics::GraphicsPlugin,
        models::ModelsPlugin,
        employee::EmployeePlugin,
        scene::ScenePlugin,
        menu::MenuPlugin,
        portal::PortalPlugin,
        light::LightPlugin,
        air::AirPlugin,
        contact::ContactPlugin,
        play::PlayPlugin,
        mid::MidPlugin,
        exit::ExitPlugin,
        work::WorkViewPlugin,
        // Only here: the headless client is silent.
        sound::SoundPlugin,
    ))
    .insert_resource(GlobalAmbientLight {
        color: Color::WHITE,
        brightness: 260.0,
        affects_lightmapped_meshes: true,
    })
    .add_systems(
        Update,
        (
            scene_source.after(assemble_map).before(scene::sync_scene),
            show_scene_view.after(scene::place_camera),
        ),
    );
    register_react_bindings(&mut app);
    app.add_systems(
        Update,
        (report_connection_status, show_lobby)
            .chain()
            .after(replies),
    );
    if std::env::args_os().any(|arg| arg == "--report") {
        app.add_systems(PostUpdate, headless::report);
    }
    // GPU/CPU render-pass timestamps, only for explicitly requested diagnostics.
    if doppely::perf::enabled() && std::env::args_os().any(|arg| arg == "--perf-render") {
        app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
    }
    // Stage 3.8: frame timing, only for measurement runs.
    if doppely::perf::enabled() {
        app.add_plugins(doppely::perf::PerfPlugin)
            .add_systems(Last, report_perf);
        if std::env::args_os().any(|a| a == "--perf-shot") {
            app.add_systems(Last, perf_shot);
        }
    }
    if let Some(folder) = film::folder() {
        film::add(&mut app, folder);
    }
    // Skips the Connect click: measurement runs and recorded matches (stage 4.5).
    let address = std::env::args()
        .skip_while(|arg| arg != "--connect")
        .nth(1)
        .and_then(|a| parse_server_addr(&a).ok());
    if let Some(server_addr) = address {
        info!("Client connecting to {server_addr} (--connect)");
        app.insert_resource(PendingConnection(Some(ClientSettings {
            server_addr,
            shared: NETCODE_PRIVATE_KEY,
        })));
    }

    app.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn server_address_supports_default_and_explicit_ports() {
        assert_eq!(
            parse_server_addr("127.0.0.1"),
            Ok("127.0.0.1:5000".parse().unwrap())
        );
        assert_eq!(parse_server_addr("127.0.0.1:5100").unwrap().port(), 5100);
        assert!(parse_server_addr("bad address").is_err());
    }
    #[test]
    fn commands_never_select_a_participant() {
        assert_eq!(action("start"), Some(LobbyCommand::Start));
        assert_eq!(action("human"), Some(LobbyCommand::Select(Mode::Human)));
        assert_eq!(action("model"), Some(LobbyCommand::Select(Mode::Model)));
        assert_eq!(action("again"), Some(LobbyCommand::Again));
        assert_eq!(action("week"), Some(LobbyCommand::Week(true)));
        assert_eq!(action("one-day"), Some(LobbyCommand::Week(false)));
        assert_eq!(action("select 3"), None);
    }
    #[test]
    fn the_ai_takes_a_place() {
        assert_eq!(people(Mode::Human), (4, 8));
        assert_eq!(people(Mode::Model), (3, 7));
    }

    /// One match after another on the same connection.
    struct Matches(App);

    impl Matches {
        fn new() -> Self {
            let mut app = App::new();
            app.init_resource::<Membership>()
                .add_systems(Update, back_to_lobby);
            app.world_mut().spawn(ServerState::Lobby);
            app.update();
            Self(app)
        }

        fn see(&mut self, state: ServerState) {
            let world = self.0.world_mut();
            *world.query::<&mut ServerState>().single_mut(world).unwrap() = state;
            self.0.update();
        }

        fn member(&mut self) -> Mut<'_, Membership> {
            self.0.world_mut().resource_mut()
        }
    }

    const DAY: ServerState = ServerState::InGame { day: 4 };

    #[test]
    fn a_role_lasts_until_the_lobby_opens_again() {
        let mut matches = Matches::new();
        for round in 0..3 {
            // The role comes before the state.
            assert!(matches.member().assign(Role::Doppelganger));
            matches.see(ServerState::Lobby);
            matches.see(DAY);
            assert!(!matches.member().assign(Role::Employee), "a second role");
            matches.see(ServerState::Ended);
            assert!(matches.member().role == Some(Role::Doppelganger));
            assert_eq!(matches.member().round, round);
            matches.see(ServerState::Lobby);
            assert!(matches.member().role.is_none());
            assert_eq!(matches.member().round, round + 1);
        }
        assert!(matches.member().assign(Role::Employee));
        matches.see(DAY);
        // The end got lost on the way.
        matches.see(ServerState::Lobby);
        assert!(matches.member().role.is_none());
    }

    #[test]
    fn roles_change_from_day_to_day() {
        let mut matches = Matches::new();
        let day = |day| ServerState::InGame { day };
        for number in 1..=7 {
            let role = if number < 3 {
                Role::Employee
            } else {
                Role::Doppelganger
            };
            assert!(matches.member().assign(role));
            matches.see(day(number));
            matches.see(day(number));
            assert!(matches.member().role == Some(role), "day {number}");
            assert_eq!(matches.member().round, u32::from(number) - 1);
            matches.see(ServerState::Ended);
        }
        // Struck down at the end of the last day: that is no role of the next match.
        assert!(matches.member().assign(Role::Observer));
        assert!(!matches.member().early());
        matches.see(ServerState::Lobby);
        assert!(matches.member().role.is_none());
    }

    #[test]
    fn a_role_may_overtake_the_lobby() {
        let mut matches = Matches::new();
        assert!(matches.member().assign(Role::Employee));
        matches.see(DAY);
        matches.see(ServerState::Ended);
        assert!(matches.member().assign(Role::Doppelganger));
        assert!(matches.member().early());
        assert!(!matches.member().assign(Role::Employee), "a third role");
        assert!(matches.member().role == Some(Role::Employee));
        matches.see(DAY);
        assert!(matches.member().role.is_none() && !matches.member().early());
        matches.see(DAY);
        assert!(matches.member().role == Some(Role::Doppelganger));
        assert_eq!(matches.member().round, 1);
    }
}
