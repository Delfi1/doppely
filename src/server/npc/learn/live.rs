//! Learning on the running match, in a thread of its own.
//!
//! The match begins with the weights of the kit. The thread trains a copy on what the players
//! do and hands it over only when it predicts the part of the match kept aside for this no
//! worse than the weights in use. When the match is over everything begins anew: nothing is
//! kept between matches (D25). Without weights in the kit nothing steers by the network, but
//! the learning goes on all the same.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use doppely::perf::REPORT_EVERY;

use super::demo::Hindsight;
use super::*;

/// Steps kept to learn from: about four minutes of eight players.
const STEPS: usize = 20_000;
/// Steps kept aside to compare weights on, and how many of them it takes.
const ASIDE: usize = 2_000;
const ASIDE_LEAST: usize = 200;
/// Every fifth stretch of ten seconds is kept aside, whole: neighbouring steps are alike.
const STRETCH: u32 = 600;
const EVERY: u32 = 5;
/// Without new steps for this long training rests.
const PAUSE: Duration = Duration::from_secs(1);
/// Weights are compared, and changed, this often at most.
const CHANGE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// For the thread: a step of somebody, or the end of the match.
pub enum Lesson {
    Step(Box<Step>),
    Over,
}

/// Weights in use and how many times they changed.
#[derive(Default)]
struct Board {
    network: Option<Network>,
    version: u64,
}

/// Where the thread leaves its weights and the doppelganger of the server takes them.
#[derive(Resource, Clone, Default)]
pub struct Teacher(Arc<Mutex<Board>>);

impl Teacher {
    pub fn new(network: Option<Network>) -> Self {
        Self(Arc::new(Mutex::new(Board {
            network,
            version: 1,
        })))
    }

    /// The weights, if they are not those of `seen`.
    pub fn news(&self, seen: &mut u64) -> Option<Option<Network>> {
        let board = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (std::mem::replace(seen, board.version) != board.version).then(|| board.network.clone())
    }

    fn publish(&self, network: Option<Network>) {
        let mut board = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        board.network = network;
        board.version += 1;
    }
}

/// What one match has taught so far.
struct Course {
    learner: Learner,
    hindsight: Hindsight,
    kept: VecDeque<Sample>,
    aside: VecDeque<Sample>,
    /// In use now.
    current: Option<Network>,
    seen: usize,
    batches: usize,
    /// Batches with a loss that is not a number.
    skipped: usize,
    /// Changes of the weights, and weights that were worse.
    taken: usize,
    refused: usize,
    compared: (f64, f64),
}

impl Course {
    fn new(start: &Option<Network>) -> Self {
        Self {
            learner: start
                .as_ref()
                .map_or_else(|| Learner::new(1), Learner::from),
            hindsight: Hindsight::default(),
            kept: VecDeque::new(),
            aside: VecDeque::new(),
            current: start.clone(),
            seen: 0,
            batches: 0,
            skipped: 0,
            taken: 0,
            refused: 0,
            compared: (f64::NAN, f64::NAN),
        }
    }

    fn step(&mut self, step: Step) {
        self.seen += 1;
        for step in self.hindsight.push(step) {
            let Some(sample) = sound(&step) else {
                continue;
            };
            let apart = (step.tick / STRETCH).is_multiple_of(EVERY);
            let (into, most) = if apart {
                (&mut self.aside, ASIDE)
            } else {
                (&mut self.kept, STEPS)
            };
            if into.len() == most {
                into.pop_front();
            }
            into.push_back(sample);
        }
    }

    fn train(&mut self, rng: &mut StdRng) {
        let batch: Vec<_> = (0..BATCH)
            .map(|_| &self.kept[rng.random_range(0..self.kept.len())])
            .collect();
        match self.learner.step(&batch) {
            Some(_) => self.batches += 1,
            None => self.skipped += 1,
        }
    }

    /// New weights for the match, if they are no worse than those in use.
    fn better(&mut self) -> Option<Network> {
        let current = self.current.as_ref()?;
        if self.aside.len() < ASIDE_LEAST || self.batches == 0 {
            return None;
        }
        let aside = self.aside.make_contiguous();
        let aside = &*aside;
        let score = |network: &Network| loss(&Score::new(aside, &network.predict(aside)));
        let next = self.learner.snapshot();
        self.compared = (score(&next), score(current));
        let fine = next.is_finite() && self.compared.0 <= self.compared.1;
        if !fine {
            // It learned something wrong: goes on from what is known to work.
            self.refused += 1;
            self.learner = Learner::from(current);
            return None;
        }
        self.taken += 1;
        self.current = Some(next.clone());
        Some(next)
    }
}

/// Trains on the steps of the running match until the sender is gone.
pub fn live(lessons: Receiver<Lesson>, start: Option<Network>, teacher: Teacher, report: bool) {
    let mut rng = StdRng::seed_from_u64(1);
    let mut course = Course::new(&start);
    let mut arrived = Instant::now();
    let mut reported = Instant::now();
    let mut changed = Instant::now();
    loop {
        let busy = course.kept.len() >= BATCH && arrived.elapsed() < PAUSE;
        let mut wait = REPORT_EVERY.saturating_sub(reported.elapsed());
        if busy {
            let began = Instant::now();
            course.train(&mut rng);
            // Half of one core at most: the match needs the computer more.
            wait = began.elapsed();
        }
        let first = match lessons.recv_timeout(wait) {
            Ok(first) => Some(first),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        for lesson in first.into_iter().chain(lessons.try_iter().take(STEPS)) {
            match lesson {
                Lesson::Step(step) => {
                    arrived = Instant::now();
                    course.step(*step);
                }
                Lesson::Over => {
                    if report {
                        tell("over", &course);
                    }
                    course = Course::new(&start);
                    teacher.publish(start.clone());
                }
            }
        }
        if busy && changed.elapsed() >= CHANGE {
            changed = Instant::now();
            if let Some(network) = course.better() {
                teacher.publish(Some(network));
            }
        }
        if reported.elapsed() >= REPORT_EVERY {
            reported = Instant::now();
            if report && course.seen > 0 {
                tell("live", &course);
            }
        }
    }
    if report && course.seen > 0 {
        tell("stopped", &course);
    }
}

fn tell(what: &str, course: &Course) {
    println!(
        "NPC {what} steps={} kept={} aside={} batches={} skipped={} taken={} refused={} loss_new={:.4} loss_used={:.4}",
        course.seen,
        course.kept.len(),
        course.aside.len(),
        course.batches,
        course.skipped,
        course.taken,
        course.refused,
        course.compared.0,
        course.compared.1,
    );
}

/// Live steps have not been through a file, where bad numbers are refused: one would spoil every
/// batch it gets into.
pub(super) fn sound(step: &Step) -> Option<Sample> {
    let fine = step.features.iter().all(|f| f.abs() <= 10.0) && step.target().turn.is_finite();
    (fine && step.usable()).then(|| Sample::new(step)).flatten()
}
