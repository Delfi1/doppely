//! The network, its training and the comparison with simple rules.
//!
//! Everything is judged on whole matches the network never saw. The main opponent is a table of
//! how often each action followed each other one: a player mostly goes on with what they do, so
//! accuracy alone says nothing.
use std::io;
use std::path::Path;
use std::time::Instant;

use burn::module::Module;
use doppely::perf::Spread;
use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};
use serde::Serialize;

use super::demo::{self, Action, Episode, Features, SCHEMA, Source, Step, TURN_SCALE, WALKS, at};
use super::*;

mod judge;
mod live;
mod network;
#[cfg(test)]
mod tests;

use judge::{Counts, Score, Table, Verdict, verdict};
pub use live::{Lesson, Teacher, live};
pub use network::Network;
use network::{BATCH, Learner, TURN_WEIGHT};

/// The longest a decision may take, ms, p95.
const DECISION_LIMIT: f64 = 5.0;
const DECISIONS_TIMED: usize = 1000;
/// Share of the doppelganger's steps learned from in every pass: what matters most is to look
/// like an employee (D03).
const FOREIGN_SHARE: f64 = 0.5;

/// What a network is not told, to see what it is worth.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Blind {
    Nothing,
    /// Where the way leads. Recorded matches know it from what came after, so whether a player
    /// was understood is judged without it.
    Goal,
    Role,
    Memory,
}

impl Blind {
    fn hide(self, samples: &[Sample]) -> Vec<Sample> {
        let group = match self {
            Self::Nothing => 0..0,
            Self::Goal => at::GOAL..at::END,
            Self::Role => at::ROLE..at::ROLE + 1,
            Self::Memory => at::MEMORY..at::GOAL,
        };
        let mut samples = samples.to_vec();
        for sample in &mut samples {
            sample.features[group.clone()].fill(0.0);
        }
        samples
    }
}

#[derive(Clone)]
struct Settings {
    seeds: Vec<u64>,
    /// Batches between two looks at the stopping episode, at most one pass over the data.
    round: usize,
    /// Rounds at most.
    rounds: usize,
    /// Rounds without progress before stopping.
    patience: usize,
    /// A match of people counts when somebody played at least this many steps of it.
    whole: usize,
    /// Matches of people needed for a verdict: to train on and to check on.
    enough: (usize, usize),
    /// Also train networks that are told less, see [`Blind`].
    compare: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            seeds: vec![1, 2, 3],
            round: 200,
            rounds: 100,
            patience: 10,
            // 2.5 of the 3 minutes a match is recorded for.
            whole: 1500,
            enough: (7, 3),
            compare: true,
        }
    }
}

/// One step as everybody who predicts sees it.
#[derive(Clone)]
pub struct Sample {
    features: Features,
    /// As the features hold it: a turn of more than `TURN_SCALE` is cut there.
    before: Action,
    /// The same turn uncut, for the rule that repeats it.
    turned: Vec2,
    target: Action,
}

impl Sample {
    /// `None` — the features do not say what was going on before the step: the network would be
    /// denied what the simple rules know.
    fn new(step: &Step) -> Option<Self> {
        let mut before = step.before();
        let turned = before.turn;
        let limit = Vec2::splat(TURN_SCALE);
        before.turn = before.turn.clamp(-limit, limit);
        let mut expected = step.features;
        before.encode(&mut expected);
        let group = at::PREVIOUS..at::OBJECTS;
        let same = std::iter::zip(&step.features[group.clone()], &expected[group])
            .all(|(have, want)| (have - want).abs() < 1e-3);
        same.then(|| Self {
            features: step.features,
            before,
            turned,
            target: step.target(),
        })
    }
}

/// Probabilities of the actions and the expected turn, radians.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Prediction {
    pub walk: [f64; WALKS],
    pub run: [f64; 2],
    pub turn: Vec2,
}

fn bad(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

/// What `LEARN` prints.
#[derive(Serialize)]
struct Report {
    schema: u32,
    source: Source,
    debug_build: bool,
    /// Episodes of scripted clients, when there are people's.
    bots_left_out: Vec<String>,
    /// Episodes without a single usable step.
    empty: Vec<String>,
    /// Matches nobody played long enough.
    short: Vec<String>,
    /// Why there is no verdict, whatever the numbers are.
    inconclusive: Option<String>,
    /// The last one only tells when to stop.
    training: Vec<String>,
    check: Vec<String>,
    steps_learned: usize,
    steps_stopping: usize,
    steps_check: usize,
    /// Share of the recorded steps that can teach anything.
    usable_share: f64,
    training_counts: Counts,
    check_counts: Counts,
    /// Goes on as before; its turn error is that of "repeats the previous turn".
    as_before: Score,
    /// The same when it knows of a fast turn only what the network does.
    turn_before_cut_degrees: f64,
    /// Counted on all training episodes; its turn error is that of "does not turn".
    table: Score,
    /// Without the goal; the verdict is about these.
    seeds: Vec<SeedReport>,
    verdict: Verdicts,
    /// The same with everything known, as the doppelganger of the server uses it, and without
    /// one thing more. Means over the seeds.
    known: Vec<Worth>,
    /// Stage 8A: the weights a match begins with, on the same check set, to be compared with
    /// `known`: do they still fit the players of today?
    start: Option<Score>,
    parameters: usize,
    /// Whose weights are saved: the best on the stopping episode, not on the check set.
    saved_seed: u64,
    decision: Decision,
}

#[derive(Serialize)]
struct SeedReport {
    seed: u64,
    /// Passes over the data until the chosen weights.
    epochs: f64,
    epochs_run: f64,
    batches_run: usize,
    train_seconds: f64,
    stopping_loss: f64,
    untrained: Score,
    trained: Score,
}

#[derive(Serialize)]
struct Worth {
    without: Blind,
    stopping_loss: f64,
    walk: f64,
    run: f64,
    turn_degrees: f64,
}

#[derive(Debug, PartialEq, Serialize)]
struct Verdicts {
    walk: Verdict,
    run: Verdict,
    turn: Verdict,
}

#[derive(Serialize)]
struct Decision {
    mean_ms: f64,
    p95_ms: f64,
    max_ms: f64,
    limit_ms: f64,
    fast_enough: bool,
}

/// `--train DIR`: trains on recorded matches and prints the `LEARN {…}` report.
pub fn train(folder: &Path) -> io::Result<()> {
    let episodes = demo::episodes(folder)?
        .iter()
        .map(|path| Episode::read(path).map(Episode::finish))
        .collect::<io::Result<_>>()?;
    let (report, network) = study(episodes, &Settings::default())?;
    report.print();
    println!("LEARN {}", serde_json::to_string(&report)?);
    let path = folder.join(format!("network-{SCHEMA}.bin"));
    network.save(&path)?;
    if Network::load(&path)?.weights() != network.weights() {
        return Err(bad(format!("{}: written wrongly", path.display())));
    }
    println!("weights: {}", path.display());
    Ok(())
}

struct Match {
    name: String,
    samples: Vec<Sample>,
}

/// Whole episodes, in the order of their names: `(training, check)`.
fn split(mut matches: Vec<Match>) -> io::Result<(Vec<Match>, Vec<Match>)> {
    matches.sort_by(|a, b| a.name.cmp(&b.name));
    let check = (matches.len() * 3).div_ceil(10).max(1);
    let Some(training) = matches.len().checked_sub(check).filter(|n| *n >= 2) else {
        return Err(bad(format!(
            "{} usable episodes of one source: at least 3 are needed, 2 to train and 1 to check",
            matches.len()
        )));
    };
    let check = matches.split_off(training);
    Ok((matches, check))
}

fn study(mut episodes: Vec<Episode>, settings: &Settings) -> io::Result<(Report, Network)> {
    let name = |e: &Episode| {
        let name = e.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    // Scripted clients say nothing about people and must not dilute them.
    let people = episodes.iter().any(|e| e.header.source == Source::People);
    let source = if people { Source::People } else { Source::Bots };
    let left_out = episodes.extract_if(.., |e| e.header.source != source);
    let bots_left_out = left_out.map(|e| name(&e)).collect();

    let recorded: usize = episodes.iter().map(|e| e.steps.len()).sum();
    let mut matches = Vec::new();
    let mut empty = Vec::new();
    let mut short = Vec::new();
    for episode in &episodes {
        let name = name(episode);
        let sample = |step: &Step| {
            Sample::new(step).ok_or_else(|| {
                bad(format!(
                    "{name}: tick {} of body {}: the features disagree with the input before it",
                    step.tick, step.body
                ))
            })
        };
        let samples: Vec<_> = episode.usable().map(sample).collect::<io::Result<_>>()?;
        let mut played = [0; 256];
        episode
            .usable()
            .for_each(|step| played[step.body as usize] += 1);
        if samples.is_empty() {
            empty.push(name);
        } else if people && played.iter().all(|steps| *steps < settings.whole) {
            short.push(name);
        } else {
            matches.push(Match { name, samples });
        }
    }
    drop(episodes);
    let usable: usize = matches.iter().map(|m| m.samples.len()).sum();

    let (mut training, check) = split(matches)?;
    let names = |set: &[Match]| set.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
    let (training_names, check_names) = (names(&training), names(&check));
    let join = |set: Vec<Match>| set.into_iter().flat_map(|m| m.samples).collect::<Vec<_>>();
    let (train, judge_on) = settings.enough;
    let inconclusive = if !people {
        Some("only scripted clients: this says nothing about people".into())
    } else if training.len() < train || check.len() < judge_on {
        Some(format!(
            "{} + {} whole matches, {train} to train and {judge_on} to check are needed",
            training.len(),
            check.len()
        ))
    } else {
        None
    };
    // One match alone is a matter of luck.
    let kept = if training.len() >= 6 { 2 } else { 1 };
    let aside = training.split_off(training.len() - kept);
    let stopping: Vec<Sample> = aside.into_iter().flat_map(|m| m.samples).collect();
    let (learning, check) = (join(training), join(check));

    // Seeds share nothing and each keeps to one core, so they go side by side with the same
    // result; one kind of network after another, to leave cores to others.
    let train = |blind: Blind| {
        let (learning, stopping) = (blind.hide(&learning), blind.hide(&stopping));
        std::thread::scope(|scope| {
            let runs: Vec<_> = settings
                .seeds
                .iter()
                .map(|seed| scope.spawn(|| fit(*seed, &learning, &stopping, settings)))
                .collect();
            runs.into_iter()
                .map(|run| run.join().expect("training panicked"))
                .collect::<io::Result<Vec<_>>>()
        })
    };
    // All training is over before the check set is looked at.
    let trained = train(Blind::Goal)?;
    let others = [Blind::Nothing, Blind::Role, Blind::Memory]
        .into_iter()
        .filter(|&blind| settings.compare || blind == Blind::Nothing)
        .map(|blind| Ok((blind, train(blind)?)))
        .collect::<io::Result<Vec<_>>>()?;
    let best = others[0]
        .1
        .iter()
        .min_by(|a, b| a.loss.total_cmp(&b.loss))
        .ok_or_else(|| bad("no seeds to train with"))?;

    let epochs = |batches: usize| batches as f64 / learning.len().div_ceil(BATCH) as f64;
    let blind_check = Blind::Goal.hide(&check);
    let mut seeds = Vec::new();
    for run in &trained {
        let score = |network: &Network| Score::new(&check, &network.predict(&blind_check));
        let report = SeedReport {
            seed: run.seed,
            epochs: epochs(run.batches_best),
            epochs_run: epochs(run.batches),
            batches_run: run.batches,
            train_seconds: run.seconds,
            stopping_loss: run.loss,
            untrained: score(&run.untrained),
            trained: score(&run.network),
        };
        if !report.trained.is_finite() {
            return Err(bad(format!(
                "seed {}: predictions are not numbers, nothing saved",
                run.seed
            )));
        }
        seeds.push(report);
    }
    let known = (others.iter())
        .map(|(blind, runs)| {
            let check = blind.hide(&check);
            let scores: Vec<Score> = (runs.iter())
                .map(|run| Score::new(&check, &run.network.predict(&check)))
                .collect();
            let mean = |of: &dyn Fn(&Score) -> f64| {
                scores.iter().map(of).sum::<f64>() / scores.len() as f64
            };
            Worth {
                without: *blind,
                stopping_loss: runs.iter().map(|run| run.loss).sum::<f64>() / runs.len() as f64,
                walk: mean(&|s| s.walk.cross_entropy),
                run: mean(&|s| s.run.cross_entropy),
                turn_degrees: mean(&|s| s.turn_degrees),
            }
        })
        .collect();

    let training = || learning.iter().chain(&stopping);
    let table = Table::count(training());
    let rule = |rule: &dyn Fn(&Sample) -> Prediction| {
        Score::new(&check, &check.iter().map(rule).collect::<Vec<_>>())
    };
    let as_before = rule(&judge::as_before);
    let table = rule(&|s| table.predict(s));
    let turn_before_cut = rule(&|s| Prediction {
        turn: s.before.turn,
        ..judge::as_before(s)
    });
    let turn_before_cut_degrees = turn_before_cut.turn_degrees;
    let check_counts = Counts::new(check.iter());
    let judge = |error: fn(&Score) -> f64, rule: f64, changes: usize| {
        let ours: Vec<f64> = seeds.iter().map(|s| error(&s.trained)).collect();
        // Nothing that changes means nothing to decide.
        let changes = if inconclusive.is_some() { 0 } else { changes };
        verdict(&ours, rule, changes)
    };
    let verdict = Verdicts {
        walk: judge(
            |s| s.walk.cross_entropy,
            table.walk.cross_entropy,
            check_counts.walk_changes,
        ),
        run: judge(
            |s| s.run.cross_entropy,
            table.run.cross_entropy,
            check_counts.run_changes,
        ),
        turn: judge(
            |s| s.turn_degrees,
            as_before
                .turn_degrees
                .min(turn_before_cut_degrees)
                .min(table.turn_degrees),
            check_counts.turn_changes,
        ),
    };
    let report = Report {
        schema: SCHEMA,
        source,
        debug_build: cfg!(debug_assertions),
        bots_left_out,
        empty,
        short,
        inconclusive,
        training: training_names,
        check: check_names,
        steps_learned: learning.len(),
        steps_stopping: stopping.len(),
        steps_check: check.len(),
        usable_share: usable as f64 / recorded as f64,
        training_counts: Counts::new(training()),
        check_counts,
        as_before,
        turn_before_cut_degrees,
        table,
        seeds,
        verdict,
        known,
        start: (Network::start().transpose()?)
            .map(|network| Score::new(&check, &network.predict(&check))),
        parameters: best.network.num_params(),
        saved_seed: best.seed,
        decision: time_decisions(&best.network, &check),
    };
    Ok((report, best.network.clone()))
}

struct Trained {
    seed: u64,
    untrained: Network,
    network: Network,
    /// On the stopping episode.
    loss: f64,
    batches: usize,
    batches_best: usize,
    seconds: f64,
}

/// What training minimises, from a score.
fn loss(score: &Score) -> f64 {
    let turn = score.turn_degrees.to_radians() / f64::from(TURN_SCALE);
    score.walk.cross_entropy + score.run.cross_entropy + TURN_WEIGHT * turn
}

/// Trains until the stopping episode is predicted no better; the result is the best on it. The
/// features are already within [-1, 1], so nothing is normalised.
fn fit(
    seed: u64,
    learning: &[Sample],
    stopping: &[Sample],
    settings: &Settings,
) -> io::Result<Trained> {
    let started = Instant::now();
    let mut learner = Learner::new(seed);
    let mut rng = StdRng::seed_from_u64(seed);
    let untrained = learner.snapshot();
    let mut order: Vec<&Sample> = Vec::new();
    let mut taken = 0;
    let mut best = (f64::INFINITY, 0, untrained.clone());
    let (mut batches, mut stale) = (0, 0);
    for round in 1..=settings.rounds {
        for _ in 0..settings.round.min(learning.len().div_ceil(BATCH)) {
            if taken >= order.len() {
                order.clear();
                let own = |s: &&Sample| s.features[at::ROLE] == 0.0;
                order
                    .extend((learning.iter()).filter(|s| own(s) || rng.random_bool(FOREIGN_SHARE)));
                order.shuffle(&mut rng);
                taken = 0;
                if order.is_empty() {
                    break;
                }
            }
            let end = order.len().min(taken + BATCH);
            if learner.step(&order[taken..end]).is_none() {
                // Recorded numbers are checked on reading, so this is a fault, not bad luck.
                return Err(bad(format!(
                    "seed {seed}: the loss or a gradient is not a number after {batches} batches; \
                     training stopped, nothing saved"
                )));
            }
            taken = end;
            batches += 1;
        }
        let network = learner.snapshot();
        let now = loss(&Score::new(stopping, &network.predict(stopping)));
        // Takes minutes in a debug build: show that it is alive.
        if round % 10 == 0 {
            let seconds = started.elapsed().as_secs_f64();
            eprintln!("seed {seed}: round {round}, loss {now:.4}, {seconds:.0} s");
        }
        if now < best.0 {
            best = (now, batches, network);
            stale = 0;
        } else {
            stale += 1;
            // Smaller steps when nothing gets better.
            if stale % 3 == 0 {
                learner.rate *= 0.5;
            }
            if stale >= settings.patience {
                break;
            }
        }
    }
    let (loss, batches_best, network) = best;
    if !loss.is_finite() || !network.is_finite() {
        return Err(bad(format!("seed {seed}: training gave no usable network")));
    }
    if network.weights() == untrained.weights() {
        return Err(bad(format!("seed {seed}: training changed nothing")));
    }
    Ok(Trained {
        seed,
        untrained,
        network,
        loss,
        batches,
        batches_best,
        seconds: started.elapsed().as_secs_f64(),
    })
}

/// One step at a time, from the features to the numbers.
fn time_decisions(network: &Network, samples: &[Sample]) -> Decision {
    let one = |sample: &Sample| {
        let started = Instant::now();
        std::hint::black_box(network.predict(std::slice::from_ref(sample)));
        started.elapsed().as_secs_f64() * 1000.0
    };
    let mut endless = samples.iter().cycle();
    // The first ones pay for waking things up.
    endless.by_ref().take(20).for_each(|s| _ = one(s));
    let mut times: Vec<f64> = endless.take(DECISIONS_TIMED).map(one).collect();
    let spread = Spread::of(&mut times);
    Decision {
        mean_ms: spread.mean,
        p95_ms: spread.p95,
        max_ms: spread.max,
        limit_ms: DECISION_LIMIT,
        fast_enough: spread.p95 <= DECISION_LIMIT,
    }
}

impl Report {
    fn print(&self) {
        println!(
            "source {:?}, schema {SCHEMA}, {} build, {} weights",
            self.source,
            if self.debug_build { "debug" } else { "release" },
            self.parameters,
        );
        if !self.bots_left_out.is_empty() {
            println!(
                "both people and bots found: judged on people only, left out {:?}",
                self.bots_left_out
            );
        }
        if !self.empty.is_empty() {
            println!("no usable steps in {:?}", self.empty);
        }
        if !self.short.is_empty() {
            println!("left out as too short: {:?}", self.short);
        }
        println!(
            "training {:?}, the last one (of six or more, two) only for stopping",
            self.training
        );
        println!("check {:?}", self.check);
        println!(
            "steps: {} learned from, {} for stopping, {} to check; {:.1} % of recorded usable",
            self.steps_learned,
            self.steps_stopping,
            self.steps_check,
            self.usable_share * 100.0
        );
        for (set, c) in [
            ("training", &self.training_counts),
            ("check", &self.check_counts),
        ] {
            println!(
                "{set}: walk {:?}, changes {}; run {:?}, changes {}; turn changes {}",
                c.walk, c.walk_changes, c.run, c.run_changes, c.turn_changes
            );
        }
        println!(
            "{:<18}{:>9}{:>8}{:>10}{:>9}{:>8}{:>10}{:>8}",
            "", "walk CE", "acc %", "changes %", "run CE", "acc %", "changes %", "turn °"
        );
        let row = |name: &str, score: &Score| {
            let cells = |h: &judge::Head| {
                let changes = h.accuracy_on_changes;
                format!(
                    "{:>9.4}{:>8.1}{:>10}",
                    h.cross_entropy,
                    h.accuracy * 100.0,
                    changes.map_or("-".into(), |a| format!("{:.1}", a * 100.0))
                )
            };
            let (walk, run) = (cells(&score.walk), cells(&score.run));
            println!("{name:<18}{walk}{run}{:>8.3}", score.turn_degrees);
        };
        row("as before", &self.as_before);
        row("table, no turn", &self.table);
        for s in &self.seeds {
            row(&format!("seed {} untrained", s.seed), &s.untrained);
            row(&format!("seed {}", s.seed), &s.trained);
        }
        for s in &self.seeds {
            println!(
                "seed {}: {:.1} epochs chosen of {:.1}, {} batches in {:.1} s",
                s.seed, s.epochs, s.epochs_run, s.batches_run, s.train_seconds
            );
        }
        for w in &self.known {
            println!(
                "told the goal, without {:?}: stopping loss {:.4}, walk {:.4}, run {:.4}, turn {:.3}",
                w.without, w.stopping_loss, w.walk, w.run, w.turn_degrees
            );
        }
        let d = &self.decision;
        println!(
            "decision: mean {:.3} ms, p95 {:.3} ms, max {:.3} ms, limit {} ms p95",
            d.mean_ms, d.p95_ms, d.max_ms, d.limit_ms
        );
        println!("{:?}", self.verdict);
        if let Some(reason) = &self.inconclusive {
            println!("no verdict: {reason}");
        }
    }
}
