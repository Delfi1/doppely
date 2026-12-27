//! One demonstration: what a player saw before a tenth of a second and what they did in it.
//!
//! An episode is one match in one file. Files hold no names, addresses or player numbers;
//! `body` only tells the bodies of one match apart. Everything derived from the raw record (the
//! target of the prediction, which steps are usable) is computed here, so recording and training
//! cannot disagree.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use doppely::character::Intent;
use doppely::manner::AHEAD;
use doppely::work::{Acts, Hands, ItemKind};
use serde::{Deserialize, Serialize};

use super::*;

/// Raise on any change of [`Features`], [`Step`] or the file: old files and weights are refused.
pub const SCHEMA: u32 = 5;

/// Ticks in one decision: ten decisions a second.
pub const STEP_TICKS: usize = 6;

pub const RAYS: usize = 16;
pub const MAX_OBJECTS: usize = 16;
/// Walls and objects farther than this are not seen, metres.
pub const VIEW_RADIUS: f32 = 32.0;

/// Walking directions, standing included.
pub const WALKS: usize = 9;
/// Look change within a step that becomes 1 in the features and targets, radians.
pub const TURN_SCALE: f32 = 0.5;

/// Steps remembered before the previous one.
pub const MEMORY: usize = 4;
/// Steps until a goal nobody has reached is given up: three seconds.
const HORIZON: usize = 30;

/// Where each group of features starts. All are within [-1, 1].
pub mod at {
    use super::*;
    /// 0 — employee, 1 — doppelganger (D03).
    pub const ROLE: usize = 0;
    /// Velocity to the right and forward / `MAX_SPEED`, turned by yaw only.
    pub const VELOCITY: usize = 1;
    /// Pitch / (π/2).
    pub const PITCH: usize = 3;
    /// Sine and cosine of yaw.
    pub const YAW: usize = 4;
    /// Distance to the wall / `VIEW_RADIUS`, 1 — none so near. From the eye, horizontally; the
    /// first ray goes where the body faces, the next ones turn left (growing yaw).
    pub const RAYS: usize = 6;
    /// [`Action`] of the previous tick and turn of the previous step: walk one-hot, run, yaw, pitch.
    pub const PREVIOUS: usize = RAYS + super::RAYS;
    /// Visible objects, nearest first: kind one-hot, right, up, forward / `VIEW_RADIUS` (turned by
    /// yaw only, from the eye), held. Empty slots are zeros.
    pub const OBJECTS: usize = PREVIOUS + WALKS + 3;
    pub const OBJECT: usize = OBJECT_KIND_COUNT + 4;
    /// Holds something; holds a crate.
    pub const HANDS: usize = OBJECTS + MAX_OBJECTS * OBJECT;
    /// Older steps, the newest first: walk to the right and forward, run, yaw, pitch.
    pub const MEMORY: usize = HANDS + 2;
    pub const MEMORY_STEP: usize = 5;
    /// Where the way leads, see [`super::goal`]: known, right, forward, how far of `AHEAD`.
    pub const GOAL: usize = MEMORY + super::MEMORY * MEMORY_STEP;
    pub const END: usize = GOAL + 4;
}

pub const FEATURES: usize = at::END;
pub type Features = [f32; FEATURES];

/// What a player does in one step, as the network predicts it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Action {
    /// `0` — stands; `1 + k` — walks, turned left from forward by `k` eighths of a circle.
    pub walk: usize,
    pub run: bool,
    /// Change of yaw and pitch, radians.
    pub turn: Vec2,
}

impl Action {
    /// `before` is the look (yaw, pitch) the turn is counted from.
    pub fn new(intent: &Intent, before: Vec2) -> Self {
        let walk = if intent.walk.length() < 0.1 {
            0
        } else {
            let left = f32::atan2(-intent.walk.x, intent.walk.y);
            1 + (left / std::f32::consts::FRAC_PI_4).round().rem_euclid(8.0) as usize % 8
        };
        Self {
            walk,
            run: intent.run,
            turn: Vec2::new(wrap(intent.yaw - before.x), intent.pitch - before.y),
        }
    }

    /// Direction to walk in, as [`Intent::walk`].
    pub fn direction(walk: usize) -> Vec2 {
        if walk == 0 {
            return Vec2::ZERO;
        }
        let left = (walk - 1) as f32 * std::f32::consts::FRAC_PI_4;
        Vec2::new(-left.sin(), left.cos())
    }

    /// Writes the [`at::PREVIOUS`] group.
    pub fn encode(&self, features: &mut Features) {
        let group = &mut features[at::PREVIOUS..at::OBJECTS];
        group.fill(0.0);
        group[self.walk] = 1.0;
        group[WALKS] = f32::from(self.run);
        group[WALKS + 1] = (self.turn.x / TURN_SCALE).clamp(-1.0, 1.0);
        group[WALKS + 2] = (self.turn.y / TURN_SCALE).clamp(-1.0, 1.0);
    }
}

/// Writes the [`at::MEMORY`] group: the actions before the previous one, the newest first.
pub fn remember(memory: &[Action; MEMORY], features: &mut Features) {
    let (slots, _) = features[at::MEMORY..at::GOAL].as_chunks_mut::<{ at::MEMORY_STEP }>();
    for (slot, action) in slots.iter_mut().zip(memory) {
        let way = Action::direction(action.walk);
        let turn = (action.turn / TURN_SCALE).clamp(Vec2::NEG_ONE, Vec2::ONE);
        *slot = [way.x, way.y, f32::from(action.run), turn.x, turn.y];
    }
}

/// Writes the [`at::GOAL`] group: the way leads `by` (world x and z) from here. In recorded
/// matches that is where the body really was once it had come [`AHEAD`] metres, or three seconds
/// later: the past does not tell where somebody wants to go. Whoever steers a body knows it.
pub fn goal(by: Vec2, features: &mut Features) {
    // The yaw as the features hold it.
    let (sin, cos) = (features[at::YAW], features[at::YAW + 1]);
    let way = by.normalize_or_zero();
    let right = way.x * cos - way.y * sin;
    let forward = -way.x * sin - way.y * cos;
    let far = (by.length() / AHEAD).min(1.0);
    features[at::GOAL..at::END].copy_from_slice(&[1.0, right, forward, far]);
}

/// Writes the [`at::HANDS`] group.
pub fn holding(hands: Hands, features: &mut Features) {
    features[at::HANDS] = f32::from(hands.0.is_some());
    features[at::HANDS + 1] = f32::from(hands.0 == Some(ItemKind::Crate));
}

/// `[-π, π)`.
pub fn wrap(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// The record of one body for [`STEP_TICKS`] ticks.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// First tick of the step. The observation is the world before its input moved anybody.
    pub tick: u32,
    /// Number of the body within the episode.
    pub body: u8,
    pub features: Features,
    /// Input of the tick before the step, and the look one step earlier: what "goes on as
    /// before" means.
    pub previous: Intent,
    pub earlier_look: Vec2,
    /// Input applied on each tick of the step.
    pub applied: [Intent; STEP_TICKS],
    /// Bit `i`: the input of tick `i` came from the player. Otherwise the packet was late and the
    /// server repeated the last one.
    pub real: u8,
    /// World x and z at the start.
    pub at: Vec2,
    /// What the body was showing: 0 — nothing, else the number of the gesture from 1.
    pub gesture: u8,
}

impl Step {
    pub const ALL_REAL: u8 = (1 << STEP_TICKS) - 1;

    /// Only whole steps of the player's own input teach anything.
    pub fn usable(&self) -> bool {
        self.real == Self::ALL_REAL
    }

    fn look(&self) -> Vec2 {
        Vec2::new(self.previous.yaw, self.previous.pitch)
    }

    /// What the network has to predict: the input at the end of the step and the whole turn.
    pub fn target(&self) -> Action {
        Action::new(&self.applied[STEP_TICKS - 1], self.look())
    }

    /// What was going on before the step. The simple rules start from it, and the features
    /// contain the same thing.
    pub fn before(&self) -> Action {
        Action::new(&self.previous, self.earlier_look)
    }
}

/// Whose input the episode holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    People,
    /// Scripted clients: good for testing the pipeline, says nothing about people.
    Bots,
}

/// First line of a file, JSON. Steps follow in binary, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub schema: u32,
    pub features: usize,
    pub step_ticks: usize,
    pub source: Source,
}

impl Header {
    pub fn new(source: Source) -> Self {
        Self {
            schema: SCHEMA,
            features: FEATURES,
            step_ticks: STEP_TICKS,
            source,
        }
    }
}

const INTENT: usize = 4 * 4 + 1;
const STEP: usize = 4 + 1 + 1 + FEATURES * 4 + INTENT + 8 + INTENT * STEP_TICKS + 8 + 1;

fn put(bytes: &mut Vec<u8>, values: &[f32]) {
    for value in values {
        bytes.extend(value.to_le_bytes());
    }
}

fn put_intent(bytes: &mut Vec<u8>, i: &Intent) {
    put(bytes, &[i.walk.x, i.walk.y, i.yaw, i.pitch]);
    // Bit 0 — running, the rest — keys of [`Acts`].
    bytes.push(u8::from(i.run) | i.acts.0 << 1);
}

pub fn write_header(to: &mut impl Write, header: &Header) -> io::Result<()> {
    serde_json::to_writer(&mut *to, header)?;
    to.write_all(b"\n")
}

pub fn write_step(to: &mut impl Write, step: &Step) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(STEP);
    bytes.extend(step.tick.to_le_bytes());
    bytes.extend([step.body, step.real]);
    put(&mut bytes, &step.features);
    put_intent(&mut bytes, &step.previous);
    put(&mut bytes, &step.earlier_look.to_array());
    for intent in &step.applied {
        put_intent(&mut bytes, intent);
    }
    put(&mut bytes, &step.at.to_array());
    bytes.push(step.gesture);
    debug_assert_eq!(bytes.len(), STEP);
    to.write_all(&bytes)
}

fn read_step(bytes: &[u8]) -> io::Result<Step> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let mut rest = bytes;
    fn take<const N: usize>(rest: &mut &[u8]) -> [u8; N] {
        let (head, tail) = rest.split_at(N);
        *rest = tail;
        head.try_into().unwrap()
    }
    let tick = u32::from_le_bytes(take(&mut rest));
    let [body, real] = take(&mut rest);
    let mut finite = true;
    let mut number = |rest: &mut &[u8]| {
        let value = f32::from_le_bytes(take(rest));
        finite &= value.is_finite();
        value
    };
    let mut features = [0.0; FEATURES];
    for value in &mut features {
        *value = number(&mut rest);
    }
    let mut intent = |rest: &mut &[u8]| {
        let [x, y, yaw, pitch] = std::array::from_fn(|_| number(rest));
        let [keys] = take(rest);
        Intent::new(Vec2::new(x, y), yaw, pitch, keys & 1 != 0)
            .with_acts(Acts::from_bits(keys >> 1))
    };
    let previous = intent(&mut rest);
    let earlier_look = {
        let [yaw, pitch]: [f32; 2] = std::array::from_fn(|_| f32::from_le_bytes(take(&mut rest)));
        Vec2::new(yaw, pitch)
    };
    let applied = std::array::from_fn(|_| intent(&mut rest));
    let at = Vec2::from_array(std::array::from_fn(|_| f32::from_le_bytes(take(&mut rest))));
    let [gesture] = take(&mut rest);
    if !finite || !earlier_look.is_finite() || !at.is_finite() {
        return Err(bad("a number is not finite"));
    }
    Ok(Step {
        tick,
        body,
        features,
        previous,
        earlier_look,
        applied,
        real,
        at,
        gesture,
    })
}

/// Holds steps back until it is known where they led, and writes their [`goal`].
#[derive(Default)]
pub struct Hindsight(Vec<Step>);

impl Hindsight {
    /// One more step, in the order of ticks; the finished ones come back. Steps of a body whose
    /// record broke off are dropped: nobody knows where they led.
    pub fn push(&mut self, step: Step) -> Vec<Step> {
        let next = |old: &Step| {
            let steps = step.tick.wrapping_sub(old.tick) as usize / STEP_TICKS;
            (old.body == step.body).then_some(steps)
        };
        let whole = (self.0.iter().rev())
            .find(|old| old.body == step.body)
            .is_none_or(|old| next(old) == Some(1));
        if !whole {
            self.0.retain(|old| old.body != step.body);
        }
        let mut done: Vec<Step> = (self.0)
            .extract_if(.., |old| {
                let far = old.at.distance(step.at) >= AHEAD;
                next(old).is_some_and(|steps| far || steps >= HORIZON)
            })
            .collect();
        for old in &mut done {
            goal(step.at - old.at, &mut old.features);
        }
        self.0.push(step);
        done
    }
}

pub struct Episode {
    pub path: PathBuf,
    pub header: Header,
    pub steps: Vec<Step>,
}

impl Episode {
    /// Reads a whole file. A server that was killed may leave half a step at the end: dropped.
    /// Another schema, a repeated step or steps out of order are errors.
    pub fn read(path: &Path) -> io::Result<Self> {
        let bad = |what: String| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {what}", path.display()),
            )
        };
        let mut file = BufReader::new(std::fs::File::open(path)?);
        let mut line = String::new();
        file.read_line(&mut line)?;
        let header: Header = serde_json::from_str(&line).map_err(|e| bad(e.to_string()))?;
        if header != Header::new(header.source) {
            return Err(bad(format!("recorded with another schema: {header:?}")));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let mut steps = Vec::with_capacity(bytes.len() / STEP);
        let mut latest = [None::<u32>; 256];
        for chunk in bytes.as_chunks::<STEP>().0 {
            let step = read_step(chunk).map_err(|e| bad(e.to_string()))?;
            let last = &mut latest[step.body as usize];
            if last.is_some_and(|last| step.tick < last + STEP_TICKS as u32) {
                return Err(bad(format!(
                    "tick {} of body {} twice",
                    step.tick, step.body
                )));
            }
            *last = Some(step.tick);
            steps.push(step);
        }
        Ok(Self {
            path: path.into(),
            header,
            steps,
        })
    }

    /// Keeps the steps of which it is known where they led, with their [`goal`].
    pub fn finish(mut self) -> Self {
        let mut hindsight = Hindsight::default();
        self.steps = (self.steps.into_iter())
            .flat_map(|step| hindsight.push(step))
            .collect();
        self.steps.sort_by_key(|step| (step.tick, step.body));
        self
    }

    /// Steps to learn from: the player's own input of bodies somebody really played. Seats
    /// filled with silent clients do not walk or turn; a single jump of the look, as when the
    /// first packet comes, does not make them players: one step of a hundred has to be active.
    pub fn usable(&self) -> impl Iterator<Item = &Step> {
        let mut seats = [(0usize, 0usize); 256];
        for step in self.steps.iter().filter(|s| s.usable()) {
            let first = &step.applied[0];
            let active = step.applied.iter().any(|i| {
                i.walk != Vec2::ZERO
                    || wrap(i.yaw - first.yaw).abs() > 1e-3
                    || (i.pitch - first.pitch).abs() > 1e-3
            });
            let seat = &mut seats[step.body as usize];
            seat.0 += 1;
            seat.1 += usize::from(active);
        }
        self.steps.iter().filter(move |s| {
            let (steps, active) = seats[s.body as usize];
            s.usable() && active * 100 >= steps
        })
    }
}

/// Every `*.episode` file of a folder, by name. Names start with the time of the recording.
pub fn episodes(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<_> = std::fs::read_dir(folder)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<_>>()?;
    files.retain(|path| path.extension().is_some_and(|e| e == "episode"));
    files.sort();
    Ok(files)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    /// A step of somebody who keeps `before` and ends up doing `after`.
    pub fn step(tick: u32, body: u8, before: Intent, after: Intent) -> Step {
        let mut features = [0.0; FEATURES];
        let previous = Action::new(&before, Vec2::new(before.yaw, before.pitch));
        previous.encode(&mut features);
        Step {
            tick,
            body,
            features,
            previous: before,
            earlier_look: Vec2::new(before.yaw, before.pitch),
            applied: [after; STEP_TICKS],
            real: Step::ALL_REAL,
            at: Vec2::ZERO,
            gesture: 0,
        }
    }

    /// The goal is where the body came, seen from where it looked; standing it is here.
    #[test]
    fn hindsight_tells_where_a_step_led() {
        let mut hindsight = Hindsight::default();
        let mut done = Vec::new();
        for i in 0..80u32 {
            for body in 0..2 {
                // Looks to -X; body 0 walks there at 4 m/s, body 1 stands.
                let mut step = step(6 * i, body, Intent::default(), Intent::default());
                step.features[at::YAW..][..2].copy_from_slice(&[1.0, 0.0]);
                step.at = Vec2::new(-0.4 * i as f32 * (1 - body) as f32, 3.0);
                done.extend(hindsight.push(step));
            }
        }
        let goals = |body| {
            (done.iter().filter(move |s: &&Step| s.body == body))
                .map(|s| <[f32; 4]>::try_from(&s.features[at::GOAL..]).unwrap())
                .collect::<Vec<_>>()
        };
        assert!(goals(0).len() >= 74 && goals(1).len() == 50);
        for [known, right, forward, far] in goals(0) {
            assert!(known == 1.0 && right.abs() < 1e-5);
            assert!((forward - 1.0).abs() < 1e-5 && far == 1.0);
        }
        assert!(goals(1).iter().all(|&goal| goal == [1.0, 0.0, 0.0, 0.0]));
        // A gap: what came before it led nowhere anybody knows.
        let late = step(6 * 200, 0, Intent::default(), Intent::default());
        assert!(hindsight.push(late).is_empty());
        assert!(hindsight.0.iter().filter(|s| s.body == 0).count() == 1);
    }

    #[test]
    fn walk_classes_turn_left_and_come_back() {
        let walk = |x, y| Action::new(&Intent::new(Vec2::new(x, y), 0.0, 0.0, false), Vec2::ZERO);
        assert_eq!(walk(0.0, 0.0).walk, 0);
        assert_eq!(walk(0.0, 1.0).walk, 1);
        assert_eq!(walk(-1.0, 1.0).walk, 2);
        assert_eq!(walk(-1.0, 0.0).walk, 3);
        assert_eq!(walk(0.0, -1.0).walk, 5);
        assert_eq!(walk(1.0, 0.0).walk, 7);
        assert_eq!(walk(1.0, 1.0).walk, 8);
        for k in 0..WALKS {
            let way = Action::direction(k);
            assert_eq!(walk(way.x, way.y).walk, k);
        }
    }

    #[test]
    fn turns_take_the_short_way() {
        let intent = Intent::new(Vec2::ZERO, -PI + 0.1, 0.2, false);
        let turn = Action::new(&intent, Vec2::new(PI - 0.1, 0.0)).turn;
        assert!((turn - Vec2::new(0.2, 0.2)).length() < 1e-5, "{turn}");
    }

    #[test]
    fn target_is_the_end_of_the_step_and_before_is_what_was_going_on() {
        let before = Intent::new(Vec2::Y, 1.0, 0.0, false);
        let mut step = step(60, 0, before, before);
        step.earlier_look = Vec2::new(0.7, 0.0);
        // Turns and stops in the middle of the step.
        for intent in &mut step.applied[3..] {
            *intent = Intent::new(Vec2::ZERO, 1.2, 0.1, true);
        }
        assert_eq!((step.before().walk, step.before().run), (1, false));
        assert!((step.before().turn - Vec2::new(0.3, 0.0)).length() < 1e-5);
        assert_eq!((step.target().walk, step.target().run), (0, true));
        assert!((step.target().turn - Vec2::new(0.2, 0.1)).length() < 1e-5);
        assert!(step.usable());
        step.real &= !2;
        assert!(!step.usable());
    }

    #[test]
    fn files_come_back_and_refuse_what_is_wrong() {
        let folder = std::env::temp_dir().join(format!("doppely-demo-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("1.episode");
        let walking = Intent::new(Vec2::Y, FRAC_PI_2, -0.3, true);
        let still = Intent::default();
        let steps = [
            step(60, 0, walking, walking),
            step(60, 1, still, still),
            step(66, 0, walking, still),
        ];
        let save = |header: Header, steps: &[Step], tail: &[u8]| {
            let mut file = std::fs::File::create(&path).unwrap();
            write_header(&mut file, &header).unwrap();
            for step in steps {
                write_step(&mut file, step).unwrap();
            }
            file.write_all(tail).unwrap();
        };
        let header = Header::new(Source::Bots);
        // Half a step at the end of a killed server's file is dropped.
        save(header, &steps, &[1, 2, 3]);
        let read = Episode::read(&path).unwrap();
        assert_eq!((read.header, &read.steps[..]), (header, &steps[..]));
        // Body 1 never moved: an empty seat.
        assert_eq!(read.usable().map(|s| s.body).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(episodes(&folder).unwrap(), std::slice::from_ref(&path));

        save(header, &[steps[0].clone(), steps[0].clone()], &[]);
        assert!(Episode::read(&path).is_err());
        save(
            Header {
                schema: 0,
                ..header
            },
            &steps,
            &[],
        );
        assert!(Episode::read(&path).is_err());
        let mut wrong = steps[0].clone();
        wrong.features[3] = f32::NAN;
        save(header, &[wrong], &[]);
        assert!(Episode::read(&path).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
