//! Sound of the window client. It only listens to the state this client already has: where
//! characters are, what they hold and do, what the machines show, the day and the own task list.
//! Nothing is sent and the protocol knows nothing of it.
//!
//! Whatever another character does sounds the same for everybody: no rule here asks who it is.
//! Private things (refused, task done, win or defeat) come from the own state only and are heard
//! in this window alone.
//!
//! The files are built into the client like the models. Without a sound card Bevy warns and
//! plays nothing; voices still end after their length, so nothing piles up.

use std::collections::HashMap;

use avian3d::prelude::Position;
use bevy::audio::{
    AudioSinkPlayback, AudioSource, SpatialAudioSink, SpatialListener, SpatialScale, Volume,
};
use doppely::character::Character;
use doppely::day::{Day, Stance};
use doppely::map::MAP_HALF_M;
use doppely::map::stations::{StationKind, room};
use doppely::map::world::{Level, Owner, WorldDescription};
use doppely::serum::Outcome;
use doppely::work::{Desk, Hands, ItemKind, Shows, WorkKind, WorkState as Progress};

use super::scene::{SceneSource, WorldCamera};
use super::suit::Noted;
use super::work::Tasks;
use super::*;

macro_rules! sounds {
    ($($id:ident = $name:literal,)+) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        enum Sound {
            $($id,)+
        }

        /// Name and contents, in the order of [`Sound`].
        const FILES: &[(&str, &[u8])] = &[$((
            $name,
            include_bytes!(concat!("../../assets/sounds/", $name, ".wav")),
        ),)+];
    };
}

sounds! {
    StepMetal1 = "step_metal_1",
    StepMetal2 = "step_metal_2",
    StepMetal3 = "step_metal_3",
    StepMetal4 = "step_metal_4",
    StepConcrete1 = "step_concrete_1",
    StepConcrete2 = "step_concrete_2",
    StepConcrete3 = "step_concrete_3",
    StepConcrete4 = "step_concrete_4",
    StepSoft1 = "step_soft_1",
    StepSoft2 = "step_soft_2",
    StepSoft3 = "step_soft_3",
    StepSoft4 = "step_soft_4",
    PickUp = "pick_up",
    PutDown = "put_down",
    DropHeavy = "drop_heavy",
    ScreenOn = "screen_on",
    ScreenOff = "screen_off",
    Button = "button",
    TaskDone = "task_done",
    Refused = "refused",
    Pour = "pour",
    GeneratorStart = "generator_start",
    GeneratorLoop = "generator_loop",
    GeneratorStop = "generator_stop",
    AnalyserLoop = "analyser_loop",
    CentrifugeStart = "centrifuge_start",
    CentrifugeLoop = "centrifuge_loop",
    CentrifugeStop = "centrifuge_stop",
    Injector = "injector",
    Blow = "blow",
    BodyFall = "body_fall",
    AlarmLoop = "alarm_loop",
    DoorOpen = "door_open",
    RoomLoop = "room_loop",
    Win = "win",
    Defeat = "defeat",
}

/// Farther than this nothing in the world is heard, metres; it fades over the last part.
const HEARING: f32 = 15.0;
const FADING: f32 = 4.0;
/// Rodio weakens a sound with the square of the distance: this brings metres to a gentle curve.
const SCALE: f32 = 0.3;
/// Sounds at once.
const VOICES: usize = 24;
/// The volume has this many steps over off.
const STEPS: u8 = 10;
const DEFAULT_STEP: u8 = 7;
/// Quiet after a day appears or changes: bodies and things are put in their places then.
const SETTLE: f32 = 0.75;
/// More than this between two frames is a jump, not a walk.
const JUMP: f32 = 1.5;
/// The door waits this long before it moves (`exit`).
const DOOR_WAIT: f32 = 0.7;
/// The loop of the centrifuge takes over this long before its start ends.
const CROSSFADE: f32 = 0.08;

/// Volume of this window, kept until it closes: the client stores no settings.
#[derive(Resource)]
struct Loudness(u8);

impl Default for Loudness {
    fn default() -> Self {
        // Filmed checks run on somebody's computer: silent.
        let silent = super::film::folder().is_some();
        Self(if silent { 0 } else { DEFAULT_STEP })
    }
}

impl Loudness {
    fn gain(&self) -> f32 {
        f32::from(self.0) / f32::from(STEPS)
    }

    fn change(&mut self, by: i32) {
        self.0 = (i32::from(self.0) + by.signum()).clamp(0, STEPS.into()) as u8;
    }
}

/// `change` is -1, 1 or 0 to only ask.
#[react_message(name = "sound.volume")]
struct SoundVolume {
    change: i32,
}

#[react_event(name = "sound.state")]
struct SoundState {
    percent: u32,
}

pub fn register_react_bindings(app: &mut App) {
    app.add_react_handler(set_volume);
    app.add_react_event::<SoundState>();
}

fn set_volume(request: On<SoundVolume>, mut loudness: ResMut<Loudness>, events: ReactEvents) {
    loudness.change(request.event().change);
    events.send(&SoundState {
        percent: u32::from(loudness.0) * 100 / u32::from(STEPS),
    });
}

pub struct SoundPlugin;

impl Plugin for SoundPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Loudness>()
            .init_resource::<Queue>()
            .add_systems(Startup, load)
            .add_observer(clicked)
            .add_observer(volume_clicked)
            .add_systems(Update, (give_ears, listen, speak).chain().after(replies))
            .add_systems(PostUpdate, mix.before(TransformSystems::Propagate));
    }
}

/// Sounds and their lengths in seconds.
#[derive(Resource)]
struct Bank(Vec<(Handle<AudioSource>, f32)>);

/// Length of a file: mono PCM, 16 bit, 48 kHz, a plain header.
fn seconds(bytes: &[u8]) -> f32 {
    bytes.len().saturating_sub(44) as f32 / 96_000.0
}

fn load(mut sources: ResMut<Assets<AudioSource>>, mut commands: Commands) {
    let bank = (FILES.iter())
        .map(|&(_, bytes)| {
            let source = AudioSource {
                bytes: bytes.into(),
            };
            (sources.add(source), seconds(bytes))
        })
        .collect();
    commands.insert_resource(Bank(bank));
}

/// One sound being played.
#[derive(Component)]
struct Voice {
    base: f32,
    /// In the world; `None` is heard the same from anywhere.
    at: Option<Vec3>,
    /// Seconds before it starts, and before it goes away.
    wait: f32,
    left: f32,
}

/// What a loop belongs to: there is never more than one of each.
#[derive(Component, Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Source {
    Room,
    Alarm,
    Generator(u8),
    Pour(u8),
    Analyser(u8),
    Centrifuge(u8),
}

/// A sound that is wanted.
struct Cue {
    sound: Sound,
    at: Option<Vec3>,
    base: f32,
    wait: f32,
}

impl Cue {
    fn here(sound: Sound) -> Self {
        Self {
            sound,
            at: None,
            base: 1.0,
            wait: 0.0,
        }
    }

    fn there(sound: Sound, at: Option<Vec3>) -> Self {
        Self {
            at,
            ..Self::here(sound)
        }
    }

    fn loud(self, base: f32) -> Self {
        Self { base, ..self }
    }

    fn after(self, wait: f32) -> Self {
        Self { wait, ..self }
    }
}

/// What [`speak`] has to play once, and the loops that should be running now.
#[derive(Resource, Default)]
struct Queue {
    once: Vec<Cue>,
    loops: HashMap<Source, Cue>,
}

fn clicked(_: On<LobbyAction>, mut queue: ResMut<Queue>) {
    queue.once.push(Cue::here(Sound::Button));
}

fn volume_clicked(request: On<SoundVolume>, mut queue: ResMut<Queue>) {
    if request.event().change != 0 {
        queue.once.push(Cue::here(Sound::Button));
    }
}

type NewCamera = (Added<WorldCamera>, Without<SpatialListener>);

fn give_ears(cameras: Query<Entity, NewCamera>, mut commands: Commands) {
    for camera in &cameras {
        // Rodio makes the ear that is farther from a sound the louder one: they are swapped here.
        commands.entity(camera).insert(SpatialListener {
            left_ear_offset: Vec3::X * 0.15,
            right_ear_offset: Vec3::X * -0.15,
        });
    }
}

// ---- What happens ------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Floor {
    /// Corridors and technical rooms.
    Metal,
    /// The main corridor and the laboratory.
    Concrete,
    /// Where people live, and the containment.
    Soft,
}

fn floor_of(owner: Owner) -> Floor {
    match owner {
        Owner::Room(room::BARRACKS | room::MEDICAL | room::RECREATION | room::CONTAINMENT) => {
            Floor::Soft
        }
        Owner::Room(
            room::GENERATOR | room::ENGINEERING | room::WAREHOUSE | room::COMMS | room::SECURITY,
        )
        | Owner::Corridor => Floor::Metal,
        _ => Floor::Concrete,
    }
}

fn floor_at(world: &WorldDescription, at: Vec3) -> Floor {
    let mm = |metres: f32| ((metres + MAP_HALF_M) * 1000.0).max(0.0) as u32;
    let (x, y) = (mm(at.x), mm(at.z));
    let under = (world.slabs.iter()).find(|slab| {
        slab.level == Level::Floor
            && (slab.x0..slab.x1).contains(&x)
            && (slab.y0..slab.y1).contains(&y)
    });
    floor_of(under.map_or(Owner::Corridor, |slab| slab.owner))
}

/// One of the four, never the one just heard.
fn step_sound(floor: Floor, last: &mut usize, draw: usize) -> Sound {
    let four = match floor {
        Floor::Metal => [
            Sound::StepMetal1,
            Sound::StepMetal2,
            Sound::StepMetal3,
            Sound::StepMetal4,
        ],
        Floor::Concrete => [
            Sound::StepConcrete1,
            Sound::StepConcrete2,
            Sound::StepConcrete3,
            Sound::StepConcrete4,
        ],
        Floor::Soft => [
            Sound::StepSoft1,
            Sound::StepSoft2,
            Sound::StepSoft3,
            Sound::StepSoft4,
        ],
    };
    *last = (*last + 1 + draw % 3) % 4;
    four[*last]
}

/// Way between two steps, as the legs of the model go: longer when running.
fn stride(speed: f32) -> f32 {
    let run = ((speed - 1.5) / 2.5).clamp(0.0, 1.0);
    0.75 + run * (4.0 / 3.0 - 0.75)
}

#[derive(Default)]
struct Walk {
    speed: f32,
    way: f32,
}

impl Walk {
    /// Takes the way of one frame; true when a foot comes down.
    fn go(&mut self, way: f32, dt: f32) -> bool {
        if way > JUMP || dt <= 0.0 {
            *self = Self::default();
            return false;
        }
        // Positions of the own body change by ticks, not by frames.
        self.speed += (way / dt - self.speed) * (1.0 - (-dt / 0.15).exp());
        let stride = stride(self.speed);
        if self.speed < 0.3 {
            // The first step comes soon after setting off.
            self.way = stride / 2.0;
            return false;
        }
        self.way += way;
        let down = self.way >= stride;
        if down {
            self.way %= stride;
        }
        down
    }
}

/// What was seen of a character the frame before.
struct Body {
    at: Vec3,
    hands: Option<ItemKind>,
    stance: Stance,
    walk: Walk,
    last: usize,
}

/// What the hands of somebody did between two looks at them.
fn handled(before: (Option<ItemKind>, Stance), now: (Option<ItemKind>, Stance)) -> Option<Sound> {
    let grabbed = before.1.grabs != now.1.grabs;
    if before.0 != now.0 {
        Some(match (before.0, now.0) {
            (_, Some(_)) => Sound::PickUp,
            (Some(ItemKind::Crate), None) => Sound::DropHeavy,
            _ => Sound::PutDown,
        })
    } else if grabbed {
        // Straight into the pocket: the hands show nothing new.
        Some(Sound::PickUp)
    } else {
        (before.1.presses != now.1.presses).then_some(Sound::Button)
    }
}

#[derive(Default)]
struct Memory {
    day: Option<u8>,
    round: u32,
    settle: f32,
    ended: bool,
    bodies: HashMap<Entity, Body>,
    desks: HashMap<u8, Shows>,
    /// Stations whose centrifuge was seen starting: seconds of its start left.
    starting: HashMap<u8, f32>,
    tasks: Vec<(WorkKind, Progress)>,
    notice: u32,
    refusal: String,
    noted: String,
}

/// Notices of the server that are news, not a "no" to the own key.
fn refusal(notice: &str) -> bool {
    const NEWS: [&str; 12] = [
        "Right reagent",
        "Up to the line",
        "Analysis finished",
        "The electricity",
        "Somebody is injecting",
        "Spoiled.",
        "Your suit is torn",
        "You are out",
        "Time is up",
        "Your vials were",
        "Your sample was",
        "One of your flasks",
    ];
    let done = notice.contains(": done.") || notice.contains(": +");
    !(notice.is_empty() || done || NEWS.iter().any(|news| notice.starts_with(news)))
}

type Characters<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Position,
        Option<&'static Hands>,
        Option<&'static Stance>,
        Has<Predicted>,
    ),
    With<Character>,
>;

#[derive(bevy::ecs::system::SystemParam)]
struct Heard<'w, 's> {
    days: Query<'w, 's, &'static Day>,
    characters: Characters<'w, 's>,
    desks: Query<'w, 's, &'static Desk>,
    source: Res<'w, SceneSource>,
    member: Res<'w, Membership>,
    tasks: Res<'w, Tasks>,
    noted: Res<'w, Noted>,
}

fn listen(heard: Heard, time: Res<Time>, mut queue: ResMut<Queue>, mut memory: Local<Memory>) {
    let dt = time.delta_secs();
    let day = heard.days.iter().next();
    queue.loops.clear();

    if memory.round != heard.member.round || day.is_none() {
        // The notice and the number of the last match are not news.
        *memory = Memory {
            round: heard.member.round,
            notice: heard.tasks.notice.0,
            noted: heard.noted.saved.clone(),
            refusal: std::mem::take(&mut memory.refusal),
            ..default()
        };
    }
    let (notice, text) = &heard.tasks.notice;
    if memory.notice != *notice {
        memory.notice = *notice;
        if *notice != 0 && refusal(text) {
            queue.once.push(Cue::here(Sound::Refused));
        }
    }
    if memory.refusal != heard.member.notice {
        memory.refusal.clone_from(&heard.member.notice);
        if !matches!(memory.refusal.as_str(), "" | "Accepted") {
            queue.once.push(Cue::here(Sound::Refused));
        }
    }
    if memory.noted != heard.noted.saved {
        memory.noted.clone_from(&heard.noted.saved);
        if !memory.noted.is_empty() {
            queue.once.push(Cue::here(Sound::Button));
        }
    }

    let (Some(day), Some(world)) = (day, &heard.source.world) else {
        return;
    };
    if memory.day != Some(day.number) {
        // A match joined at its end says nothing.
        memory.ended = memory.day.is_none() && day.ending.is_some();
        memory.day = Some(day.number);
        memory.settle = SETTLE;
        memory.bodies.clear();
        memory.desks.clear();
        memory.starting.clear();
        memory.tasks.clear();
    }
    let settled = memory.settle <= 0.0;
    memory.settle -= dt;

    own_tasks(&heard.tasks, &mut memory, settled, &mut queue.once);
    for (entity, position, hands, stance, own) in &heard.characters {
        let now = position.0;
        let hands = hands.and_then(|hands| hands.0);
        let stance = stance.copied().unwrap_or_default();
        let Some(body) = memory.bodies.get_mut(&entity) else {
            let body = Body {
                at: now,
                hands,
                stance,
                walk: Walk::default(),
                last: 0,
            };
            memory.bodies.insert(entity, body);
            continue;
        };
        // The own body is where the ears are.
        let at = (!own || stance.down).then_some(now);
        let way = (now - body.at).with_y(0.0).length();
        body.at = now;
        if body.walk.go(way, dt) && !stance.down && settled {
            let floor = floor_at(world, now);
            let draw = rand::random::<u32>() as usize;
            let sound = step_sound(floor, &mut body.last, draw);
            let base = if body.walk.speed > 5.0 { 0.9 } else { 0.6 };
            queue.once.push(Cue::there(sound, at).loud(base));
        }
        if settled {
            let before = body.stance;
            if let Some(sound) = handled((body.hands, before), (hands, stance)) {
                queue.once.push(Cue::there(sound, at));
            }
            if before.screen != stance.screen {
                let sound = if stance.screen {
                    Sound::ScreenOn
                } else {
                    Sound::ScreenOff
                };
                queue.once.push(Cue::there(sound, at).loud(0.6));
            }
            if before.blows != stance.blows {
                queue.once.push(Cue::there(Sound::Blow, at));
            }
            if stance.down && !before.down {
                queue.once.push(Cue::there(Sound::Injector, at));
                queue.once.push(Cue::there(Sound::BodyFall, at));
            }
        }
        (body.hands, body.stance) = (hands, stance);
    }
    memory
        .bodies
        .retain(|&entity, _| heard.characters.contains(entity));

    for desk in &heard.desks {
        let Some(station) = world.stations.get(desk.station as usize) else {
            continue;
        };
        let (id, shows) = (desk.station, desk.shows);
        let at = Some(station.point(0.0, 0.0, 0.0) + Vec3::Y);
        let before = memory.desks.insert(id, shows);
        let changed = before.filter(|&before| before != shows && settled);
        match station.kind {
            StationKind::Generator => {
                if shows != Shows::Broken {
                    let cue = Cue::there(Sound::GeneratorLoop, at);
                    queue.loops.insert(Source::Generator(id), cue);
                    if changed == Some(Shows::Broken) {
                        queue.once.push(Cue::there(Sound::GeneratorStart, at));
                    }
                } else if changed.is_some() {
                    queue.once.push(Cue::there(Sound::GeneratorStop, at));
                }
                if shows == Shows::Busy {
                    let cue = Cue::there(Sound::Pour, at);
                    queue.loops.insert(Source::Pour(id), cue);
                }
            }
            StationKind::MixTable if shows == Shows::Busy => {
                let cue = Cue::there(Sound::Pour, at);
                queue.loops.insert(Source::Pour(id), cue);
            }
            StationKind::Analyzer if shows == Shows::Busy => {
                let cue = Cue::there(Sound::AnalyserLoop, at);
                queue.loops.insert(Source::Analyser(id), cue);
            }
            StationKind::Centrifuge => {
                if shows == Shows::Spinning {
                    if changed.is_some() {
                        queue.once.push(Cue::there(Sound::CentrifugeStart, at));
                        let start = seconds(FILES[Sound::CentrifugeStart as usize].1);
                        memory.starting.insert(id, start - CROSSFADE);
                    }
                    let left = memory.starting.get(&id).copied().unwrap_or(0.0);
                    memory.starting.insert(id, left - dt);
                    if left <= 0.0 {
                        let cue = Cue::there(Sound::CentrifugeLoop, at);
                        queue.loops.insert(Source::Centrifuge(id), cue);
                    }
                } else if changed == Some(Shows::Spinning) {
                    queue.once.push(Cue::there(Sound::CentrifugeStop, at));
                }
            }
            _ => {}
        }
    }

    if day.ending.is_none() {
        let room = Cue::here(Sound::RoomLoop).loud(0.5);
        queue.loops.insert(Source::Room, room);
        if day.repair.is_some() {
            let alarm = Cue::here(Sound::AlarmLoop).loud(0.35);
            queue.loops.insert(Source::Alarm, alarm);
        }
        return;
    }
    // The match is over: the machines fall silent.
    queue.loops.clear();
    if let (false, Some(ending)) = (memory.ended, day.ending) {
        memory.ended = true;
        // As the screen has it: the team getting out is no win of the doppelganger.
        let own = heard.member.role == Some(Role::Doppelganger);
        let won = ending.outcome.won() && !own;
        let verdict = if won { Sound::Win } else { Sound::Defeat };
        queue.once.push(Cue::here(verdict));
        if ending.outcome == Outcome::Victory
            && let Some((face, ..)) = super::exit::door(world)
        {
            let door = Cue::there(Sound::DoorOpen, Some(face + Vec3::Y));
            queue.once.push(door.after(DOOR_WAIT));
        }
    }
}

/// Finished and confirmed tasks of this player alone.
fn own_tasks(tasks: &Tasks, memory: &mut Memory, settled: bool, once: &mut Vec<Cue>) {
    let now: Vec<_> = (tasks.tasks.iter())
        .map(|task| (task.kind, task.state))
        .collect();
    if settled {
        for (kind, state) in &now {
            let before = memory.tasks.iter().find(|(other, _)| other == kind);
            let Some(&(_, before)) = before else {
                continue;
            };
            if before.open() && !state.open() {
                once.push(Cue::here(Sound::TaskDone));
            } else if before == Progress::Done && *state == Progress::Confirmed {
                once.push(Cue::here(Sound::Button));
            }
        }
    }
    memory.tasks = now;
}

// ---- Playing -----------------------------------------------------------------------------------

/// How much of a sound at `at` reaches the ears, before rodio's own distance and panning.
fn reach(at: Option<Vec3>, ears: Option<Vec3>) -> f32 {
    match (at, ears) {
        (Some(at), Some(ears)) => ((HEARING - at.distance(ears)) / FADING).clamp(0.0, 1.0),
        (Some(_), None) => 0.0,
        (None, _) => 1.0,
    }
}

fn spawn(commands: &mut Commands, bank: &Bank, cue: &Cue, gain: f32, again: bool) -> Entity {
    let (source, length) = &bank.0[cue.sound as usize];
    let mut settings = if again {
        PlaybackSettings::LOOP
    } else {
        PlaybackSettings::DESPAWN
    }
    .with_volume(Volume::Linear(cue.base * gain));
    settings.paused = cue.wait > 0.0;
    if cue.at.is_some() {
        settings = settings
            .with_spatial(true)
            .with_spatial_scale(SpatialScale::new(SCALE));
    }
    let voice = Voice {
        base: cue.base,
        at: cue.at,
        wait: cue.wait,
        left: if again {
            f32::INFINITY
        } else {
            cue.wait + length + 0.25
        },
    };
    let place = Transform::from_translation(cue.at.unwrap_or_default());
    let entity = (
        AudioPlayer(source.clone()),
        settings,
        place,
        GlobalTransform::from(place),
        voice,
    );
    commands.spawn(entity).id()
}

fn speak(
    mut queue: ResMut<Queue>,
    bank: Option<Res<Bank>>,
    loudness: Res<Loudness>,
    cameras: Query<&Transform, With<WorldCamera>>,
    voices: Query<(Entity, Option<&Source>), With<Voice>>,
    mut commands: Commands,
) {
    let Some(bank) = bank else {
        return;
    };
    let ears = cameras.iter().next().map(|camera| camera.translation);
    let gain = loudness.gain();
    let mut playing = voices.iter().count();
    let Queue { once, loops } = &mut *queue;
    // Loops out of hearing do not exist: they would only take places.
    let mut wanted: Vec<_> = (loops.iter())
        .filter(|(_, cue)| reach(cue.at, ears) > 0.0)
        .collect();
    for (entity, source) in &voices {
        let Some(source) = source else {
            continue;
        };
        match wanted.iter().position(|(other, _)| *other == source) {
            Some(i) => {
                wanted.swap_remove(i);
            }
            None => {
                commands.entity(entity).despawn();
                playing -= 1;
            }
        }
    }
    for (source, cue) in wanted {
        if playing < VOICES {
            let entity = spawn(&mut commands, &bank, cue, gain * reach(cue.at, ears), true);
            commands.entity(entity).insert(*source);
            playing += 1;
        }
    }
    for cue in once.drain(..) {
        let near = reach(cue.at, ears);
        if near > 0.0 && gain > 0.0 && playing < VOICES {
            spawn(&mut commands, &bank, &cue, gain * near, false);
            playing += 1;
        }
    }
}

/// Keeps what plays at the volume of now and of the distance, starts what waited and removes what
/// is over. A change of the volume would not reach a playing sound by itself.
fn mix(
    time: Res<Time>,
    loudness: Res<Loudness>,
    cameras: Query<&Transform, With<WorldCamera>>,
    mut voices: Query<(
        Entity,
        &mut Voice,
        Option<&mut AudioSink>,
        Option<&mut SpatialAudioSink>,
    )>,
    mut commands: Commands,
) {
    let ears = cameras.iter().next().map(|camera| camera.translation);
    for (entity, mut voice, plain, spatial) in &mut voices {
        voice.wait -= time.delta_secs();
        voice.left -= time.delta_secs();
        if voice.left <= 0.0 {
            // Without a sound card nothing else would end it.
            commands.entity(entity).try_despawn();
            continue;
        }
        let volume = Volume::Linear(voice.base * loudness.gain() * reach(voice.at, ears));
        let start = voice.wait <= 0.0;
        if let Some(mut sink) = plain {
            tune(&mut *sink, volume, start);
        }
        if let Some(mut sink) = spatial {
            tune(&mut *sink, volume, start);
        }
    }
}

fn tune(sink: &mut impl AudioSinkPlayback, volume: Volume, start: bool) {
    sink.set_volume(volume);
    if start && sink.is_paused() {
        sink.play();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::character::{RUN_SPEED, WALK_SPEED};

    #[test]
    fn every_file_is_used_and_every_name_has_its_file() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds");
        let mut there: Vec<String> = (std::fs::read_dir(folder).unwrap())
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        let mut named: Vec<String> = (FILES.iter())
            .map(|(name, _)| format!("{name}.wav"))
            .collect();
        there.sort();
        named.sort();
        assert_eq!(named, there);
        assert_eq!(FILES.len(), 36);
        for (name, bytes) in FILES {
            // What `seconds` takes for granted.
            assert_eq!(&bytes[36..40], b"data", "{name}");
            assert!((0.1..13.0).contains(&seconds(bytes)), "{name}");
        }
        // No sound is only listed: each is named again where it is played.
        let code = include_str!("sound.rs").replace('\r', "");
        let code = code.split("#[cfg(test)]").next().unwrap();
        let list = code.split("sounds! {\n").nth(1).unwrap();
        for line in list.lines().take(FILES.len()) {
            let id = line.split('=').next().unwrap().trim();
            let found = code
                .match_indices(&format!("Sound::{id}"))
                .any(|(at, found)| {
                    !code[at + found.len()..].starts_with(|c: char| c.is_alphanumeric())
                });
            assert!(found, "{id} is never played");
        }
    }

    #[test]
    fn floors_of_rooms_and_corridors() {
        let floor = |id| floor_of(Owner::Room(id));
        assert_eq!(floor_of(Owner::Corridor), Floor::Metal);
        assert_eq!(floor_of(Owner::MainCorridor), Floor::Concrete);
        assert_eq!(floor(room::LABORATORY), Floor::Concrete);
        assert_eq!(floor(room::STORAGE), Floor::Concrete);
        assert_eq!(floor(room::GENERATOR), Floor::Metal);
        assert_eq!(floor(room::WAREHOUSE), Floor::Metal);
        assert_eq!(floor(room::BARRACKS), Floor::Soft);
        assert_eq!(floor(room::CONTAINMENT), Floor::Soft);
    }

    #[test]
    fn steps_follow_the_way_and_never_repeat_at_once() {
        let steps = |speed: f32| {
            let mut walk = Walk::default();
            let dt = 1.0 / 60.0;
            (0..600).filter(|_| walk.go(speed * dt, dt)).count()
        };
        assert_eq!(steps(0.0), 0);
        // Ten seconds of walking and of running.
        let (walking, running) = (steps(WALK_SPEED), steps(RUN_SPEED));
        assert!((27..=33).contains(&walking), "{walking}");
        assert!((42..=48).contains(&running), "{running}");
        assert!(!Walk::default().go(20.0, 0.016), "a jump is no step");
        let (mut last, mut before) = (0, None);
        for draw in 0..60 {
            let sound = step_sound(Floor::Soft, &mut last, draw * 7 + draw / 3);
            assert_ne!(Some(sound), before);
            before = Some(sound);
        }
    }

    #[test]
    fn hands_are_heard_once() {
        let still = Stance::default();
        let grabbed = Stance { grabs: 1, ..still };
        let pressed = Stance {
            presses: 1,
            ..still
        };
        let (none, crate_) = (None, Some(ItemKind::Crate));
        let heard = |from, to| handled(from, to);
        assert_eq!(heard((none, still), (crate_, grabbed)), Some(Sound::PickUp));
        assert_eq!(
            heard((crate_, still), (none, grabbed)),
            Some(Sound::DropHeavy)
        );
        assert_eq!(heard((none, still), (none, grabbed)), Some(Sound::PickUp));
        assert_eq!(heard((none, still), (none, pressed)), Some(Sound::Button));
        assert_eq!(heard((none, still), (none, still)), None);
    }

    #[test]
    fn volume_and_distance_stay_within_limits() {
        let mut loudness = Loudness::default();
        assert_eq!(loudness.gain(), 0.7);
        for _ in 0..20 {
            loudness.change(-1);
        }
        assert_eq!(loudness.gain(), 0.0);
        for _ in 0..20 {
            loudness.change(1);
        }
        assert_eq!(loudness.gain(), 1.0);
        let ears = Some(Vec3::ZERO);
        assert_eq!(reach(None, None), 1.0);
        assert_eq!(reach(Some(Vec3::X * 3.0), ears), 1.0);
        assert_eq!(reach(Some(Vec3::X * HEARING), ears), 0.0);
    }

    #[test]
    fn news_is_not_a_refusal() {
        assert!(refusal("Somebody is using it"));
        assert!(refusal("Wrong switch: all of them went back"));
        assert!(refusal("Your inventory is full"));
        assert!(!refusal("Sorting: done. Tab, then E confirms it"));
        assert!(!refusal("Sorting: +15"));
        assert!(!refusal("Up to the line. The next flask"));
    }
}
