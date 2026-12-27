//! Pairs what a player saw with what they did.
//!
//! [`Steps`] puts ticks together into whole [`Step`]s, [`Output`] hands them to the file and
//! learning threads without ever waiting for them, [`Files`] is the work of the file thread.
//! Nothing here stores or logs who a body belongs to.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use avian3d::prelude::*;
use doppely::character::{self, Character, Intent, Pose};
use doppely::day::Stance;
use doppely::gesture::{Gesture, GestureKind};
use doppely::work::Hands;
use leafwing_input_manager::prelude::ActionState;
use lightyear::input::input_message::{ActionStateSequence, InputMessage, InputTarget};
use lightyear::prelude::input::leafwing::{LeafwingBuffer, LeafwingSequence};
use lightyear::prelude::server::input::InputSystems;
use rand::seq::SliceRandom;

use super::characters::{Owner, TickSystems};
use super::demo::{
    Action, Features, Header, MEMORY, STEP_TICKS, Source, Step, write_header, write_step,
};
use super::learn::{Lesson, Network};
use super::observe::{Own, Sight};
use super::*;

/// Steps waiting for a thread: about 14 seconds of seven players.
const QUEUE: usize = 1024;
/// A killed server loses about this much.
const FLUSH: Duration = Duration::from_secs(1);

/// Adds recording and live learning when their flags are given.
pub fn build(app: &mut App) {
    let flag = |name| has(name).then(|| argument(name));
    let start = weights();
    let teacher = learn::Teacher::new(start.clone());
    app.insert_resource(teacher.clone());
    let learn = has("--learn") || start.is_some();
    let options = std::env::current_exe()
        .map_err(|error| format!("The server's own folder is unknown: {error}"))
        .and_then(|server| Options::new(flag("--record"), flag("--record-to"), learn, &server));
    match options {
        Ok(Some(options)) => install(app, options, start, teacher),
        Ok(None) => {}
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

/// Weights that every match begins with. Without them the doppelganger of the server goes by
/// its rules.
fn weights() -> Option<Network> {
    Network::start()?
        .inspect_err(|error| error!("The network is not used: {error}"))
        .ok()
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq)]
struct Options {
    record: Option<(Source, PathBuf)>,
    learn: bool,
}

impl Options {
    /// A flag is `None` when absent and `Some(None)` when its value is missing. The result is
    /// `None` when there is nothing to do.
    fn new(
        record: Option<Option<String>>,
        to: Option<Option<String>>,
        learn: bool,
        server: &Path,
    ) -> Result<Option<Self>, String> {
        let source = match record.as_ref().map(Option::as_deref) {
            None => None,
            Some(Some("people")) => Some(Source::People),
            Some(Some("bots")) => Some(Source::Bots),
            Some(Some(other)) => {
                return Err(format!("--record expects people or bots, not \"{other}\""));
            }
            Some(None) => return Err("--record expects people or bots".into()),
        };
        let folder = match to {
            None => default_folder(server),
            Some(_) if source.is_none() => {
                return Err("--record-to works only with --record people|bots".into());
            }
            Some(Some(folder)) if !folder.starts_with("--") => folder.into(),
            Some(_) => return Err("--record-to expects a folder".into()),
        };
        let record = source.map(|source| (source, folder));
        Ok((record.is_some() || learn).then_some(Self { record, learn }))
    }
}

/// Where recordings go without `--record-to`, by the names of the server's folders alone:
/// - the installed `…/game/server.exe` → `…/cache/npc`;
/// - a build anywhere in `…/cache/` → `…/cache/npc`;
/// - any other place → `cache/npc` next to the server.
fn default_folder(server: &Path) -> PathBuf {
    let named = |folder: &Path, name: &str| {
        folder
            .file_name()
            .is_some_and(|own| own.eq_ignore_ascii_case(name))
    };
    let home = server.parent().unwrap_or(Path::new("."));
    let cache = match home.parent() {
        Some(root) if named(home, "game") => root.join("cache"),
        _ => match home.ancestors().find(|folder| named(folder, "cache")) {
            Some(cache) => cache.into(),
            None => home.join("cache"),
        },
    };
    cache.join("npc")
}

fn install(app: &mut App, options: Options, start: Option<Network>, teacher: learn::Teacher) {
    app.insert_resource(Recorder {
        steps: Steps::default(),
        output: Output::start(options, start, teacher),
        over: false,
    })
    .init_resource::<Arrivals>()
    .add_systems(
        PreUpdate,
        note_arrivals
            .after(InputSystems::ValidateInputs)
            .before(InputSystems::ReceiveInputs),
    )
    .add_systems(FixedUpdate, record.in_set(TickSystems::Observe));
}

/// Ticks of every body whose input really came from its player.
///
/// Lightyear's buffer alone does not tell: when a message starts later than the last one ended,
/// the buffer fills the ticks between with copies of the last input, and `get` returns them
/// like received ones.
#[derive(Resource, Default)]
pub(super) struct Arrivals(HashMap<Entity, Ticks>);

/// Mirrors what `ActionStateSequence::update_buffer` takes from messages.
#[derive(Default)]
struct Ticks {
    ahead: BTreeSet<u32>,
    last: Option<u32>,
}

impl Ticks {
    /// Lightyear ignores messages farther than this from the current tick.
    const REACH: u32 = 64;

    /// A message with the inputs of ticks `first..=end` came after tick `now`.
    fn note(&mut self, first: u32, end: u32, now: u32) {
        if end.abs_diff(now) > Self::REACH {
            return;
        }
        // The buffer does not change any more up to the end of an earlier message, even where
        // it holds copies.
        let first = self.last.map_or(first, |last| first.max(last + 1));
        self.ahead.extend(first.max(now + 1)..=end);
        self.last = self.last.max(Some(end));
    }

    /// Whether the input of `tick` came. Forgets everything up to it.
    fn take(&mut self, tick: u32) -> bool {
        let later = self.ahead.split_off(&(tick + 1));
        std::mem::replace(&mut self.ahead, later).contains(&tick)
    }
}

type Inputs = InputMessage<LeafwingSequence<PlayerAction>>;
type Buffer = LeafwingBuffer<PlayerAction>;

/// Looks through the checked messages just before Lightyear puts them into the buffers.
fn note_arrivals(
    timeline: Res<LocalTimeline>,
    mut links: Query<&mut MessageReceiver<Inputs>, With<Connected>>,
    bodies: Query<Has<Buffer>, With<Character>>,
    mut arrivals: ResMut<Arrivals>,
) {
    let now = timeline.tick().0;
    for mut receiver in &mut links {
        // The only way to read messages without taking them.
        receiver.retain_messages(|message| {
            for data in &message.inputs {
                let InputTarget::Entity(body) = data.target else {
                    continue;
                };
                let Ok(buffered) = bodies.get(body) else {
                    continue;
                };
                let ticks = arrivals.0.entry(body).or_default();
                if !buffered {
                    // Lightyear makes the first buffer anew for every message of this update.
                    *ticks = Ticks::default();
                }
                let end = message.end_tick.0;
                // `end` is the client's word, it may be anything.
                let first = end
                    .saturating_add(1)
                    .saturating_sub(data.states.len() as u32);
                ticks.note(first, end, now);
            }
            true
        });
    }
}

/// One body at one tick, before the input of the tick moves it.
#[derive(Clone, Copy)]
struct Body {
    entity: Entity,
    pose: Pose,
    intent: Intent,
    real: bool,
    doppelganger: bool,
    hands: Hands,
    gesture: u8,
}

#[derive(Resource)]
pub(super) struct Recorder {
    steps: Steps,
    output: Output,
    /// No match is running. Every day has a file of its own, but the learning goes on from day
    /// to day until this is so.
    over: bool,
}

type BodyData = (
    Entity,
    &'static ActionState<PlayerAction>,
    Option<&'static Buffer>,
    &'static Position,
    &'static Rotation,
    &'static LinearVelocity,
    &'static Owner,
);

/// Lightyear wrote the input of this tick into `ActionState` in `FixedPreUpdate`, and
/// [`character::walk`] reads the same value right after this. The buffer has lost only the
/// ticks before the current one.
pub(super) fn record(
    timeline: Res<LocalTimeline>,
    bodies: Query<(BodyData, Looks), (With<Character>, Without<super::brain::Brain>)>,
    sight: Sight,
    session: Res<crate::lobby::Session>,
    mut arrivals: ResMut<Arrivals>,
    mut recorder: ResMut<Recorder>,
) {
    let tick = timeline.tick();
    let bodies: Vec<_> = bodies
        .iter()
        // After 21:00 the keys move nobody: that would teach the wrong thing.
        .filter(|(_, (stance, ..))| stance.is_none_or(|stance| !stance.still))
        .map(
            |(
                (entity, input, buffer, &position, &rotation, &velocity, owner),
                (_, hands, gesture),
            )| Body {
                doppelganger: session.is_doppelganger(owner.0),
                hands: hands.copied().unwrap_or_default(),
                gesture: gesture.map_or(0, number),
                entity,
                pose: Pose {
                    position,
                    rotation,
                    velocity,
                },
                intent: Intent::read(input),
                real: arrivals.0.get_mut(&entity).is_some_and(|t| t.take(tick.0))
                    && buffer.is_some_and(|buffer| buffer.get(tick).is_some()),
            },
        )
        .collect();
    if arrivals.0.len() > bodies.len() {
        arrivals
            .0
            .retain(|entity, _| bodies.iter().any(|body| body.entity == *entity));
    }
    recorder.over = !session.is_playing();
    recorder.tick(tick.0, &bodies, |body, previous, memory| {
        let own = Own {
            doppelganger: body.doppelganger,
            previous,
            memory,
            hands: body.hands,
        };
        sight.view(body.entity, &body.pose, own).encode()
    });
}

type Looks = (
    Option<&'static Stance>,
    Option<&'static Hands>,
    Option<&'static Gesture>,
);

fn number(gesture: &Gesture) -> u8 {
    let at = GestureKind::ALL
        .iter()
        .position(|&kind| kind == gesture.kind);
    at.map_or(0, |at| at as u8 + 1)
}

/// What was done in the last steps, the newest first.
type Memory = [Action; MEMORY];

impl Recorder {
    fn tick(
        &mut self,
        tick: u32,
        bodies: &[Body],
        observe: impl FnMut(&Body, Action, Memory) -> Features,
    ) {
        self.output.retry();
        if self.steps.leave(bodies) {
            self.close();
        }
        if self.over {
            self.output.forget();
        }
        for step in self.steps.tick(tick, bodies, observe) {
            self.output.step(step);
        }
    }

    fn close(&mut self) {
        let incomplete = std::mem::take(&mut self.steps).incomplete;
        self.output.close(incomplete);
    }
}

impl Drop for Recorder {
    /// The server may exit in the middle of a match.
    fn drop(&mut self) {
        if self.steps.leave(&[]) {
            self.close();
        }
        self.output.finish();
    }
}

/// Inputs to remember: of the tick before a step and back to the one a step earlier.
const PAST: usize = STEP_TICKS + 1;

/// A body of the current match.
struct Track {
    entity: Entity,
    number: u8,
    /// Applied inputs of the last ticks, newest last; only the last `known` are in a row.
    past: [Intent; PAST],
    known: usize,
    /// The step being collected.
    step: Option<Step>,
    /// First tick that may start a step: a file must not hold a tick twice.
    free: u32,
    memory: Memory,
}

/// Puts ticks together into steps. Only six ticks in a row make one.
#[derive(Default)]
struct Steps {
    last: Option<u32>,
    /// By number.
    tracks: Vec<Track>,
    numbered: usize,
    /// Steps that began, or should have begun, but were not seen whole.
    incomplete: u64,
}

impl Steps {
    /// Forgets the bodies that are gone. True when the last one of the match left.
    fn leave(&mut self, bodies: &[Body]) -> bool {
        let before = self.tracks.len();
        let incomplete = &mut self.incomplete;
        self.tracks.retain(|track| {
            let here = bodies.iter().any(|body| body.entity == track.entity);
            *incomplete += u64::from(!here && track.step.is_some());
            here
        });
        before > 0 && self.tracks.is_empty()
    }

    /// Numbers new bodies in a random order: it must not tell who they belong to.
    fn arrive(&mut self, bodies: &[Body]) {
        let mut new: Vec<_> = bodies
            .iter()
            .filter(|body| self.tracks.iter().all(|track| track.entity != body.entity))
            .collect();
        new.shuffle(&mut rand::rng());
        for body in new {
            let Ok(number) = u8::try_from(self.numbered) else {
                return;
            };
            self.numbered += 1;
            // Not moved yet, so it still looks where `characters::spawn` made it look. Its
            // `ActionState` may already be the player's.
            let (yaw, pitch) = character::look_angles(body.pose.rotation.0);
            self.tracks.push(Track {
                entity: body.entity,
                number,
                past: [Intent::new(Vec2::ZERO, yaw, pitch, false); PAST],
                known: PAST,
                step: None,
                free: 0,
                memory: default(),
            });
        }
    }

    /// One tick of all bodies. `observe` is asked only where a step starts.
    fn tick(
        &mut self,
        tick: u32,
        bodies: &[Body],
        mut observe: impl FnMut(&Body, Action, Memory) -> Features,
    ) -> Vec<Step> {
        if self.last.is_none_or(|last| tick != last.wrapping_add(1)) {
            for track in &mut self.tracks {
                track.known = 0;
                track.memory = default();
                self.incomplete += u64::from(track.step.take().is_some());
            }
        }
        self.last = Some(tick);
        self.arrive(bodies);
        let mut whole = Vec::new();
        for track in &mut self.tracks {
            let Some(body) = bodies.iter().find(|body| body.entity == track.entity) else {
                continue;
            };
            if tick.is_multiple_of(STEP_TICKS as u32) {
                if track.known == PAST && tick >= track.free {
                    let previous = track.past[PAST - 1];
                    let earlier_look = Vec2::new(track.past[0].yaw, track.past[0].pitch);
                    let before = Action::new(&previous, earlier_look);
                    track.step = Some(Step {
                        tick,
                        body: track.number,
                        features: observe(body, before, track.memory),
                        at: body.pose.position.xz(),
                        gesture: body.gesture,
                        previous,
                        earlier_look,
                        applied: [Intent::default(); STEP_TICKS],
                        real: 0,
                    });
                    track.memory.rotate_right(1);
                    track.memory[0] = before;
                    track.free = tick + STEP_TICKS as u32;
                } else {
                    self.incomplete += 1;
                }
            }
            if let Some(step) = &mut track.step {
                let i = (tick - step.tick) as usize;
                step.applied[i] = body.intent;
                step.real |= u8::from(body.real) << i;
                if i == STEP_TICKS - 1 {
                    whole.extend(track.step.take());
                }
            }
            track.past.rotate_left(1);
            track.past[PAST - 1] = body.intent;
            track.known = (track.known + 1).min(PAST);
        }
        whole
    }
}

/// What the file thread cannot know about a match that ended.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Missing {
    lost: u64,
    incomplete: u64,
}

enum Order {
    Step(Box<Step>),
    Close(Missing),
}

/// The tick's ends of the channels. Never waits, except in [`Output::finish`].
#[derive(Default)]
struct Output {
    files: Option<SyncSender<Order>>,
    writer: Option<thread::JoinHandle<()>>,
    /// End of a match the file thread does not know about yet: its queue was full. Until then
    /// steps of the next match are lost rather than written into the old file.
    closing: Option<Missing>,
    lost: u64,
    learner: Option<SyncSender<Lesson>>,
    /// The end of a match the learning thread does not know about yet.
    unfinished: bool,
    /// There have been steps since the last match.
    taught: bool,
    unlearned: u64,
}

impl Output {
    fn start(options: Options, network: Option<Network>, teacher: learn::Teacher) -> Self {
        let mut output = Self::default();
        if let Some((source, folder)) = options.record {
            let shown = folder.display();
            println!(
                "Matches are recorded to {shown}: what players see and what they press, \
                 without names, addresses or player numbers"
            );
            if let Err(error) = std::fs::create_dir_all(&folder) {
                error!("Matches cannot be recorded to {shown}: {error}");
            }
            let (sender, orders) = sync_channel(QUEUE);
            let files = Files::new(source, folder);
            match spawn("npc-record", move || files.run(orders)) {
                Ok(thread) => {
                    output.files = Some(sender);
                    output.writer = Some(thread);
                }
                Err(error) => error!("Matches are not recorded, no thread for it: {error}"),
            }
        }
        if options.learn {
            let (sender, steps) = sync_channel(QUEUE);
            let report = has("--report") || has("--perf");
            let learning = move || learn::live(steps, network, teacher, report);
            match spawn("npc-learn", learning) {
                Ok(_) => output.learner = Some(sender),
                Err(error) => error!("Live learning is off, no thread for it: {error}"),
            }
        }
        output
    }

    fn step(&mut self, step: Step) {
        self.taught = true;
        if self.learner.is_some()
            && (self.unfinished || !self.teach(Lesson::Step(Box::new(step.clone()))))
        {
            self.unlearned += 1;
        }
        if self.files.is_some()
            && (self.closing.is_some() || !self.send(Order::Step(Box::new(step))))
        {
            self.lost += 1;
        }
    }

    fn teach(&mut self, lesson: Lesson) -> bool {
        let Some(learner) = &self.learner else {
            return false;
        };
        match learner.try_send(lesson) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => {
                error!("The learning thread is gone, the match goes on without it");
                self.learner = None;
                false
            }
        }
    }

    /// The match is over.
    fn close(&mut self, incomplete: u64) {
        let unlearned = std::mem::take(&mut self.unlearned);
        if unlearned > 0 {
            warn!("Live learning was too slow for {unlearned} steps of this match");
        }
        let missing = self.closing.get_or_insert_default();
        missing.lost += std::mem::take(&mut self.lost);
        missing.incomplete += incomplete;
        self.retry();
    }

    /// The match is over: what was learnt in it goes.
    fn forget(&mut self) {
        if std::mem::take(&mut self.taught) {
            self.unfinished = true;
            self.retry();
        }
    }

    /// Tells the threads about an ended match as soon as there is room.
    fn retry(&mut self) {
        if self.unfinished && (self.learner.is_none() || self.teach(Lesson::Over)) {
            self.unfinished = false;
        }
        if let Some(missing) = self.closing
            && (self.files.is_none() || self.send(Order::Close(missing)))
        {
            self.closing = None;
        }
    }

    fn send(&mut self, order: Order) -> bool {
        let Some(files) = &self.files else {
            return false;
        };
        match files.try_send(order) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => {
                error!("The recording thread is gone, the match goes on without it");
                self.files = None;
                false
            }
        }
    }

    /// The server is exiting: now there is time to wait for the disk. Nobody waits for the
    /// learner: nothing it knows outlives the match.
    fn finish(&mut self) {
        if let Some(files) = self.files.take()
            && let Some(missing) = self.closing.take()
        {
            // Fails only when the thread is gone, which the join below reports.
            let _ = files.send(Order::Close(missing));
        }
        if let Some(writer) = self.writer.take()
            && writer.join().is_err()
        {
            error!("The recording thread failed, the last file may be incomplete");
        }
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new().name(name.into()).spawn(work)
}

struct Episode {
    path: PathBuf,
    to: BufWriter<File>,
}

/// How a match ended for its file.
#[derive(Debug, Default, PartialEq)]
struct Summary {
    written: u64,
    /// Among the written ones.
    invented: u64,
    lost: u64,
}

/// Writes one file per match, in a thread of its own.
struct Files {
    source: Source,
    folder: PathBuf,
    episode: Option<Episode>,
    /// Nothing more goes into this match's file: half a step in the middle would ruin it.
    failed: bool,
    summary: Summary,
    /// Steps since the last flush, and how many of them hold invented input.
    buffered: (u64, u64),
}

impl Files {
    fn new(source: Source, folder: PathBuf) -> Self {
        Self {
            source,
            folder,
            episode: None,
            failed: false,
            summary: Summary::default(),
            buffered: (0, 0),
        }
    }

    fn run(mut self, orders: Receiver<Order>) {
        let mut flushed = Instant::now();
        loop {
            match orders.recv_timeout(FLUSH) {
                Ok(Order::Step(step)) => self.step(&step),
                Ok(Order::Close(missing)) => {
                    self.close(missing);
                }
                Err(RecvTimeoutError::Timeout) => {}
                // The recorder has closed the last match before it let go of the channel.
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if flushed.elapsed() >= FLUSH {
                self.flush();
                flushed = Instant::now();
            }
        }
    }

    fn step(&mut self, step: &Step) {
        if self.failed {
            self.summary.lost += 1;
            return;
        }
        self.buffered.0 += 1;
        self.buffered.1 += u64::from(!step.usable());
        if let Err(error) = self.write(step) {
            self.fail(error);
        }
    }

    fn write(&mut self, step: &Step) -> io::Result<()> {
        let episode = match &mut self.episode {
            Some(episode) => episode,
            // Created by the first step, so a match that gave none leaves no empty file.
            none => {
                let mut episode = create(&self.folder, self.source)?;
                write_header(&mut episode.to, &Header::new(self.source))?;
                info!(
                    "This match is recorded without names to {}",
                    episode.path.display()
                );
                none.insert(episode)
            }
        };
        write_step(&mut episode.to, step)
    }

    fn flush(&mut self) {
        if self.failed {
            return;
        }
        if let Some(episode) = &mut self.episode
            && let Err(error) = episode.to.flush()
        {
            self.fail(error);
            return;
        }
        let (written, invented) = std::mem::take(&mut self.buffered);
        self.summary.written += written;
        self.summary.invented += invented;
    }

    fn fail(&mut self, error: io::Error) {
        self.failed = true;
        self.summary.lost += std::mem::take(&mut self.buffered).0;
        let folder = self.folder.display();
        error!("Recording to {folder} failed, the match goes on without it: {error}");
    }

    fn close(&mut self, missing: Missing) -> Summary {
        self.flush();
        self.failed = false;
        let mut summary = std::mem::take(&mut self.summary);
        summary.lost += missing.lost;
        let name = match self.episode.take() {
            Some(episode) => episode.path.display().to_string(),
            None => "no file".into(),
        };
        info!(
            "Recording of the match closed ({name}): {} steps written, {} of them with invented \
             input, {} lost, {} dropped as incomplete",
            summary.written, summary.invented, summary.lost, missing.incomplete
        );
        summary
    }
}

/// A new file named by the current time. Never touches an existing one.
fn create(folder: &Path, source: Source) -> io::Result<Episode> {
    std::fs::create_dir_all(folder)?;
    let source = match source {
        Source::People => "people",
        Source::Bots => "bots",
    };
    let mut time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    loop {
        let path = folder.join(format!("{time}-{source}.episode"));
        match File::create_new(&path) {
            Ok(file) => {
                let to = BufWriter::new(file);
                return Ok(Episode { path, to });
            }
            // Another match of the same millisecond.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => time += 1,
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::demo::{self, RAYS, VIEW_RADIUS, at};
    use super::super::observe::tests::room;
    use super::*;
    use bevy::app::FixedMain;
    use doppely::character::{CENTER_HEIGHT, look_rotation};
    use lightyear::prelude::input::leafwing::LeafwingSnapshot;

    const TICK: Duration = Duration::from_micros(16_667);

    /// A folder of one test, deleted with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("doppely-record-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn read(&self) -> Vec<demo::Episode> {
            demo::episodes(&self.0)
                .unwrap()
                .iter()
                .map(|path| demo::Episode::read(path).unwrap())
                .collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn record_to(folder: &Path) -> Options {
        Options {
            record: Some((Source::Bots, folder.into())),
            learn: false,
        }
    }

    /// Another input every tick.
    fn intent(tick: u32) -> Intent {
        Intent::new(Vec2::Y, tick as f32 / 100.0, 0.25, tick.is_multiple_of(2))
    }

    fn body(id: u64, intent: Intent) -> Body {
        Body {
            entity: Entity::from_bits(id),
            pose: Pose {
                position: Position(Vec3::ZERO),
                rotation: Rotation(look_rotation(0.5, 0.0)),
                velocity: LinearVelocity::ZERO,
            },
            intent,
            real: true,
            doppelganger: false,
            hands: Hands::default(),
            gesture: 0,
        }
    }

    /// The bodies `ids` at `ticks`.
    fn run(steps: &mut Steps, ids: &[u64], ticks: impl IntoIterator<Item = u32>) -> Vec<Step> {
        let mut all = Vec::new();
        for tick in ticks {
            let bodies: Vec<_> = ids.iter().map(|&id| body(id, intent(tick))).collect();
            steps.leave(&bodies);
            all.extend(steps.tick(tick, &bodies, |_, previous, memory| {
                let mut features = [0.0; demo::FEATURES];
                previous.encode(&mut features);
                demo::remember(&memory, &mut features);
                features
            }));
        }
        all
    }

    fn ticks(steps: &[Step]) -> Vec<u32> {
        steps.iter().map(|step| step.tick).collect()
    }

    #[test]
    fn flags_are_read_strictly() {
        let server = Path::new("/d/Doppely/game/server.exe");
        let value = |text: &str| Some(Some(text.to_string()));
        assert_eq!(Options::new(None, None, false, server), Ok(None));
        let learn = Options::new(None, None, true, server).unwrap().unwrap();
        assert_eq!((learn.record, learn.learn), (None, true));
        let both = Options::new(value("people"), value("x/y"), true, server);
        let record = Some((Source::People, "x/y".into()));
        assert_eq!(
            both,
            Ok(Some(Options {
                record,
                learn: true
            }))
        );
        for bad in [value("robots"), value("--learn"), Some(None)] {
            let error = Options::new(bad, None, false, server).unwrap_err();
            assert!(error.contains("people or bots"), "{error}");
        }
        assert!(Options::new(None, value("x"), true, server).is_err());
        assert!(Options::new(value("bots"), Some(None), false, server).is_err());
        assert!(Options::new(value("bots"), value("--learn"), true, server).is_err());

        for (server, folder) in [
            ("/d/Doppely/game/server.exe", "/d/Doppely/cache/npc"),
            (
                "/d/Doppely/cache/target/main/debug/server.exe",
                "/d/Doppely/cache/npc",
            ),
            ("/home/me/build/server", "/home/me/build/cache/npc"),
        ] {
            assert_eq!(default_folder(Path::new(server)), Path::new(folder));
        }
    }

    #[test]
    fn steps_know_the_input_before_them() {
        let mut steps = Steps::default();
        // The body appears in the middle of a step: that one is not recorded.
        let all = run(&mut steps, &[1], 57..72);
        assert_eq!(ticks(&all), [60, 66]);
        assert_eq!(all[0].previous, intent(59));
        // Before its first tick it looked where it was put.
        assert!((all[0].earlier_look - Vec2::new(0.5, 0.0)).length() < 1e-5);
        assert_eq!(all[1].previous, intent(65));
        assert_eq!(all[1].earlier_look, Vec2::new(intent(59).yaw, 0.25));
        for step in &all {
            let applied = std::array::from_fn(|i| intent(step.tick + i as u32));
            assert_eq!(step.applied, applied);
            assert!(step.usable());
        }
        // Each knows the action before it, and the second one also what came before that.
        let mut memory = Memory::default();
        for step in &all {
            let mut known = [0.0; demo::FEATURES];
            step.before().encode(&mut known);
            demo::remember(&memory, &mut known);
            assert!(step.features == known, "tick {}", step.tick);
            memory[0] = step.before();
        }

        let first = run(&mut Steps::default(), &[1], 60..66).remove(0);
        assert_eq!(first.previous.walk, Vec2::ZERO);
        assert!((first.previous.yaw - 0.5).abs() < 1e-5);
        assert_eq!(first.before().turn, Vec2::ZERO);
    }

    #[test]
    fn gaps_and_repeated_ticks_never_make_a_step() {
        // A hole: the step it is in is lost, and so is the next one, whose past is not whole.
        let mut steps = Steps::default();
        let all = run(&mut steps, &[1], (60..68).chain(69..84));
        assert_eq!(ticks(&all), [60, 78]);
        assert_eq!(steps.incomplete, 2);

        // The same tick twice.
        let mut steps = Steps::default();
        let all = run(&mut steps, &[1], (60..69).chain(68..84));
        assert_eq!(ticks(&all), [60, 78]);

        // Back in time: the ticks already recorded do not come again.
        let mut steps = Steps::default();
        let all = run(&mut steps, &[1], (60..72).chain(50..84));
        assert_eq!(ticks(&all), [60, 66, 72, 78]);
        for step in all {
            assert_eq!(step.applied[5], intent(step.tick + 5));
        }
    }

    #[test]
    fn a_body_that_leaves_takes_its_step_along() {
        let mut steps = Steps::default();
        let mut all = run(&mut steps, &[1, 2], 60..69);
        all.extend(run(&mut steps, &[2], 69..78));
        assert_eq!(ticks(&all), [60, 60, 66, 72]);
        assert_eq!(all[2].body, all[3].body);
        assert_eq!(steps.incomplete, 1);
        // Somebody new gets a number nobody had.
        all = run(&mut steps, &[2, 3], 78..84);
        assert_eq!(all[1].body, 2);
        assert!(!steps.leave(&[body(3, intent(0))]));
        assert!(steps.leave(&[]));
        assert!(!steps.leave(&[]));
    }

    #[test]
    fn numbers_do_not_follow_the_order_of_bodies() {
        let mut first = BTreeSet::new();
        for _ in 0..200 {
            let mut steps = Steps::default();
            run(&mut steps, &[1, 2, 3, 4], 60..61);
            let mut numbers: Vec<_> = steps.tracks.iter().map(|t| t.number).collect();
            let one = Entity::from_bits(1);
            first.extend(
                steps
                    .tracks
                    .iter()
                    .filter(|t| t.entity == one)
                    .map(|t| t.number),
            );
            numbers.sort();
            assert_eq!(numbers, [0, 1, 2, 3]);
        }
        assert_eq!(first.len(), 4);
    }

    /// What a client sends for `count` ticks up to `end`.
    fn message(end: u32, count: u32) -> LeafwingSequence<PlayerAction> {
        let mut sent = Buffer::default();
        for tick in end + 1 - count..=end {
            let mut state = ActionState::default();
            intent(tick).write(&mut state);
            sent.set(Tick(tick), LeafwingSnapshot(state));
        }
        LeafwingSequence::build_from_input_buffer(&sent, count as usize, Tick(end)).unwrap()
    }

    /// Lightyear's buffer does hold copies for ticks that never came, and the ticks told
    /// apart here are exactly the rest.
    #[test]
    fn copies_in_the_buffer_are_not_real_input() {
        let mut buffer = Buffer::default();
        let mut came = Ticks::default();
        let mut deliver = |end, count| {
            message(end, count).update_buffer(&mut buffer, Tick(end), TICK);
            came.note(end + 1 - count, end, 100);
        };
        deliver(105, 5);
        // Everything between was lost.
        deliver(112, 5);
        // Late: Lightyear keeps its copies, so these inputs are never applied.
        deliver(107, 5);
        // An older one again, and one from far away that Lightyear refuses.
        deliver(104, 5);
        came.note(300, 304, 100);
        for tick in 101..=113 {
            let held = buffer.get(Tick(tick));
            assert_eq!(held.is_some(), tick <= 112, "{tick}");
            let own = held.is_some_and(|state| Intent::read(&state.0) == intent(tick));
            assert_eq!(came.take(tick), own, "{tick}");
            assert_eq!(own, !(106..=107).contains(&tick) && tick <= 112, "{tick}");
        }
        assert!(came.ahead.is_empty());
    }

    /// The server's own plugins and schedule around a small room; nothing is sent or bound.
    struct Server(App);

    impl Server {
        fn new(options: Options) -> Self {
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                AssetPlugin::default(),
                bevy::mesh::MeshPlugin,
                bevy::state::app::StatesPlugin,
                ServerPlugins::default(),
                SharedPlugin,
            ))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(TICK))
            .insert_resource(crate::lobby::Session::with_doppelganger(2))
            .configure_sets(
                FixedUpdate,
                (TickSystems::Observe, TickSystems::Walk).chain(),
            )
            .add_systems(FixedUpdate, character::walk::<()>.in_set(TickSystems::Walk));
            install(&mut app, options, None, default());
            app.finish();
            app.cleanup();
            room(app.world_mut());
            // Lightyear applies inputs only while a server runs.
            app.world_mut().spawn(Started);
            for _ in 0..4 {
                app.update();
            }
            Self(app)
        }

        fn now(&self) -> u32 {
            self.0.world().resource::<LocalTimeline>().tick().0
        }

        fn tick(&mut self) {
            self.0.world_mut().run_schedule(FixedMain);
        }

        /// Runs until the next tick starts a step.
        fn align(&mut self) {
            while !(self.now() + 1).is_multiple_of(STEP_TICKS as u32) {
                self.tick();
            }
        }

        fn spawn(&mut self, x: f32) -> Entity {
            let mut input = ActionState::default();
            Intent::default().write(&mut input);
            self.0
                .world_mut()
                .spawn((
                    Character,
                    Owner(1 + x as u32),
                    GameObject::Player,
                    input,
                    character::body(),
                    Position(Vec3::new(x, CENTER_HEIGHT, 4.0)),
                    Rotation(Quat::IDENTITY),
                    LinearVelocity::ZERO,
                ))
                .id()
        }

        /// A message arrives, as in Lightyear's `receive_input_message`.
        fn deliver(&mut self, body: Entity, end: u32, count: u32) {
            let now = self.now();
            let world = self.0.world_mut();
            if world.get::<Buffer>(body).is_none() {
                world
                    .entity_mut(body)
                    .insert((Buffer::default(), ActionState::<PlayerAction>::default()));
            }
            let mut buffer = world.get_mut::<Buffer>(body).unwrap();
            message(end, count).update_buffer(&mut buffer, Tick(end), TICK);
            let mut arrivals = world.resource_mut::<Arrivals>();
            let ticks = arrivals.0.entry(body).or_default();
            ticks.note(end + 1 - count, end, now);
        }
    }

    #[test]
    fn the_world_before_a_tick_goes_with_the_input_of_that_tick() {
        let folder = Folder::new("pairs");
        let mut server = Server::new(record_to(&folder.0));
        server.align();
        let start = server.now() + 1;
        let body = server.spawn(0.0);
        let mut poses = Vec::new();
        for tick in start..start + 24 {
            // The packet of one tick in the third step is late, the next one brings both.
            if tick != start + 14 {
                server.deliver(body, tick, 3);
            }
            let world = server.0.world();
            poses.push((
                world.get::<Position>(body).unwrap().0,
                world.get::<LinearVelocity>(body).unwrap().0,
            ));
            server.tick();
            assert_eq!(server.now(), tick);
        }
        drop(server);

        let episodes = folder.read();
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].header.source, Source::Bots);
        let steps = &episodes[0].steps;
        assert_eq!(
            ticks(steps),
            [0, 6, 12, 18].map(|after| start + after).to_vec()
        );
        let near = |a: &Intent, b: &Intent| {
            a.walk.distance(b.walk) < 1e-5
                && (a.yaw - b.yaw).abs() < 1e-5
                && (a.pitch - b.pitch).abs() < 1e-5
                && a.run == b.run
        };
        for (k, step) in steps.iter().enumerate() {
            let late = (k == 2).then_some(2);
            for i in 0..STEP_TICKS {
                // Without the packet the server repeats the input before it.
                let source = step.tick + i as u32 - u32::from(late == Some(i));
                assert!(near(&step.applied[i], &intent(source)), "{k} {i}");
                assert_eq!(step.real >> i & 1 == 1, late != Some(i), "{k} {i}");
            }
            assert_eq!(step.usable(), k != 2);
            // Where the body was before the first tick of the step, not after it.
            let (at, velocity) = poses[(step.tick - start) as usize];
            let yaw = if k == 0 { 0.0 } else { step.previous.yaw };
            let facing = Quat::from_rotation_y(yaw) * Vec3::NEG_Z;
            assert!((step.features[at::YAW] - yaw.sin()).abs() < 1e-4);
            let forward = step.features[at::VELOCITY + 1] * MAX_SPEED;
            assert!((forward - velocity.dot(facing)).abs() < 1e-3, "{k}");
            // The way to the wall ahead (z = -3) or to the one on the left (x = -2).
            let ahead = (at.z + 3.0) / -facing.z;
            let left = match facing.x {
                x if x < -1e-6 => (at.x + 2.0) / -x,
                _ => f32::INFINITY,
            };
            let ray = step.features[at::RAYS] * VIEW_RADIUS;
            assert!((ray - ahead.min(left)).abs() < 2e-3, "{k}: {ray}");
            if k > 0 {
                assert!(near(&step.previous, &intent(step.tick - 1)));
            }
        }
        // The body walked, so the checks above tell "before" from "after".
        assert!(poses[6].0.distance(poses[7].0) > 0.05);
        assert_eq!(steps[0].previous, Intent::default());
        assert_eq!(steps[0].earlier_look, Vec2::ZERO);
        assert!((steps[2].earlier_look.x - intent(start + 5).yaw).abs() < 1e-5);
        assert!(
            steps[0].features[at::RAYS..][..RAYS]
                .iter()
                .all(|&r| r < 1.0)
        );
    }

    #[test]
    fn every_match_has_its_own_file_and_an_empty_one_none() {
        let folder = Folder::new("matches");
        let mut server = Server::new(record_to(&folder.0));
        let mut run = |count: u32| {
            server.align();
            let bodies = [0.0, 1.0].map(|x| server.spawn(x));
            for _ in 0..count {
                let next = server.now() + 1;
                server.deliver(bodies[0], next, 1);
                server.tick();
            }
            for body in bodies {
                server.0.world_mut().despawn(body);
            }
            server.tick();
        };
        run(15);
        // Over before the first step was whole.
        run(4);
        run(6);
        drop(server);

        let episodes = folder.read();
        let [first, second] = &episodes[..] else {
            panic!("{} files", episodes.len());
        };
        for (episode, count) in [(first, 4), (second, 2)] {
            assert_eq!(episode.steps.len(), count);
            let bodies: BTreeSet<_> = episode.steps.iter().map(|s| s.body).collect();
            assert_eq!(bodies, [0, 1].into());
            // Nobody sent input for the second body.
            let usable = episode.steps.iter().filter(|s| s.usable()).count();
            assert_eq!(usable, count / 2);
            let silent = episode.steps.iter().filter(|s| s.real == 0).count();
            assert_eq!(silent, count / 2);
            // One of the two is the doppelganger, and only its own steps say so.
            let secret: BTreeSet<_> = (episode.steps.iter())
                .map(|s| (s.body, s.features[at::ROLE] == 1.0))
                .collect();
            assert_eq!(secret.len(), 2);
            assert_eq!(secret.iter().filter(|(_, role)| *role).count(), 1);
            // They stand side by side and see each other.
            for step in &episode.steps {
                let player = at::OBJECTS + GameObject::Player.index();
                assert_eq!(step.features[player], 1.0);
            }
        }
        assert!(second.steps[0].tick > first.steps[3].tick);
    }

    fn step(tick: u32) -> Step {
        demo::tests::step(tick, 0, intent(tick), intent(tick + 1))
    }

    #[test]
    fn a_full_queue_loses_steps_and_nobody_waits() {
        let (sender, orders) = sync_channel(2);
        let (teacher, lessons) = sync_channel(1);
        let mut output = Output {
            files: Some(sender),
            learner: Some(teacher),
            ..default()
        };
        // Nobody reads: waiting for room would hang here.
        for tick in 0..5 {
            output.step(step(tick * 6));
        }
        assert_eq!((output.lost, output.unlearned), (3, 4));
        output.close(7);
        output.forget();
        // The next match begins before there is room to end the last one.
        output.step(step(60));
        output.retry();
        assert_eq!(output.lost, 1);
        assert!((0..2).all(|_| matches!(orders.recv(), Ok(Order::Step(_)))));
        output.retry();
        let Ok(Order::Close(missing)) = orders.try_recv() else {
            panic!("the end of the match did not come");
        };
        assert_eq!((missing.lost, missing.incomplete), (3, 7));
        output.step(step(66));
        assert!(matches!(orders.try_recv(), Ok(Order::Step(s)) if s.tick == 66));
        assert_eq!(output.lost, 1);

        // The learning thread gets everything in order, and the end of the match too.
        assert!(matches!(lessons.recv(), Ok(Lesson::Step(s)) if s.tick == 0));
        output.retry();
        assert!(matches!(lessons.try_recv(), Ok(Lesson::Over)));
        output.step(step(72));
        assert!(matches!(lessons.try_recv(), Ok(Lesson::Step(s)) if s.tick == 72));
        // Either thread may die.
        drop((orders, lessons));
        output.step(step(78));
        assert!(output.learner.is_none() && output.files.is_none());
        output.step(step(84));
        output.close(0);
        assert!(output.closing.is_none());
        output.finish();
    }

    #[test]
    fn a_folder_that_cannot_be_written_only_loses_steps() {
        let folder = Folder::new("broken");
        let file = folder.0.join("file");
        std::fs::write(&file, "").unwrap();
        let mut files = Files::new(Source::People, file.join("inside"));
        for tick in 0..3 {
            files.step(&step(tick * 6));
        }
        let missing = Missing {
            lost: 2,
            incomplete: 1,
        };
        let expected = Summary {
            lost: 5,
            ..default()
        };
        assert_eq!(files.close(missing), expected);

        // The next match tries again.
        files.folder = folder.0.clone();
        let mut invented = step(6);
        invented.real = 0;
        files.step(&step(0));
        files.step(&invented);
        let expected = Summary {
            written: 2,
            invented: 1,
            lost: 0,
        };
        assert_eq!(files.close(Missing::default()), expected);
        assert_eq!(folder.read()[0].steps.len(), 2);

        // Through the thread: the match itself does not notice.
        let mut output = Output::start(record_to(&file.join("inside")), None, default());
        output.step(step(0));
        output.close(0);
        output.finish();
    }

    /// A killed server leaves what was flushed a moment ago.
    #[test]
    fn files_are_flushed_while_the_match_goes_on() {
        let folder = Folder::new("flush");
        let mut output = Output::start(record_to(&folder.0), None, default());
        output.step(step(0));
        let deadline = Instant::now() + FLUSH * 10;
        while folder_is_empty(&folder) {
            assert!(Instant::now() < deadline, "nothing was flushed");
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(folder.read()[0].steps, [step(0)]);
        output.close(0);
        output.finish();
    }

    fn folder_is_empty(folder: &Folder) -> bool {
        demo::episodes(&folder.0)
            .unwrap()
            .iter()
            .all(|path| std::fs::metadata(path).unwrap().len() == 0)
    }
}
