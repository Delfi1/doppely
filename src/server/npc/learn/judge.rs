//! Simple rules, scores of predictions and the verdict.
use serde::Serialize;

use super::demo::{Action, WALKS, wrap};
use super::{Prediction, Sample, Vec2};

/// How much lower than the best simple rule an error has to be to count as learned.
pub const MARGIN: f64 = 0.10;

/// "Goes on as before", turn included. Sure of itself, so only its accuracy means anything: its
/// cross-entropy is infinite after the first change.
pub fn as_before(sample: &Sample) -> Prediction {
    let before = &sample.before;
    let mut prediction = Prediction {
        turn: sample.turned,
        ..Default::default()
    };
    prediction.walk[before.walk] = 1.0;
    prediction.run[usize::from(before.run)] = 1.0;
    prediction
}

/// How often each action followed each other one: `P(next | before)`. Does not turn.
pub struct Table {
    walk: [[f64; WALKS]; WALKS],
    run: [[f64; 2]; 2],
}

impl Table {
    pub fn count<'a>(samples: impl Iterator<Item = &'a Sample>) -> Self {
        // One is added everywhere: what never happened in training is rare, not impossible.
        let mut table = Self {
            walk: [[1.0; WALKS]; WALKS],
            run: [[1.0; 2]; 2],
        };
        for Sample { before, target, .. } in samples {
            table.walk[before.walk][target.walk] += 1.0;
            table.run[usize::from(before.run)][usize::from(target.run)] += 1.0;
        }
        fn shares<const N: usize>(row: &mut [f64; N]) {
            let sum: f64 = row.iter().sum();
            *row = row.map(|n| n / sum);
        }
        table.walk.iter_mut().for_each(shares);
        table.run.iter_mut().for_each(shares);
        table
    }

    pub fn predict(&self, sample: &Sample) -> Prediction {
        Prediction {
            walk: self.walk[sample.before.walk],
            run: self.run[usize::from(sample.before.run)],
            turn: Vec2::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Head {
    /// Mean, nats. Infinite (`null` in JSON) for a rule that was sure and wrong.
    pub cross_entropy: f64,
    pub accuracy: f64,
    /// On the steps where the action changes; `None` — there are none.
    pub accuracy_on_changes: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Score {
    pub walk: Head,
    pub run: Head,
    /// Mean absolute error of the yaw and the pitch change, averaged over both, degrees.
    pub turn_degrees: f64,
}

impl Score {
    pub fn new(samples: &[Sample], predictions: &[Prediction]) -> Self {
        assert_eq!(samples.len(), predictions.len());
        let pairs = || samples.iter().zip(predictions);
        let turn = pairs().map(|(s, p)| {
            let miss = s.target.turn - p.turn;
            f64::from(wrap(miss.x).abs() + miss.y.abs()) / 2.0
        });
        Self {
            walk: head(pairs().map(|(s, p)| (&p.walk[..], s.before.walk, s.target.walk))),
            run: head(pairs().map(|(s, p)| (&p.run[..], s.before.run.into(), s.target.run.into()))),
            turn_degrees: (turn.sum::<f64>() / samples.len() as f64).to_degrees(),
        }
    }

    pub fn is_finite(&self) -> bool {
        self.walk.cross_entropy.is_finite()
            && self.run.cross_entropy.is_finite()
            && self.turn_degrees.is_finite()
    }
}

/// `(probabilities, class before, class that came)` of every step.
fn head<'a>(steps: impl Iterator<Item = (&'a [f64], usize, usize)>) -> Head {
    let (mut loss, mut count, mut right) = (0.0, 0, 0);
    let (mut changes, mut right_changes) = (0, 0);
    for (shares, before, target) in steps {
        loss -= shares[target].ln();
        let guess = (0..shares.len())
            .max_by(|a, b| shares[*a].total_cmp(&shares[*b]))
            .unwrap();
        let hit = u32::from(guess == target);
        count += 1;
        right += hit;
        if before != target {
            changes += 1;
            right_changes += hit;
        }
    }
    let share = |part: u32, whole: u32| f64::from(part) / f64::from(whole);
    Head {
        cross_entropy: loss / f64::from(count),
        accuracy: share(right, count),
        accuracy_on_changes: (changes > 0).then(|| share(right_changes, changes)),
    }
}

/// How many steps have each action, and in how many it differs from the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Counts {
    pub steps: usize,
    pub walk: [usize; WALKS],
    pub run: [usize; 2],
    pub walk_changes: usize,
    pub run_changes: usize,
    /// Steps with another turn than the step before.
    pub turn_changes: usize,
}

impl Counts {
    pub fn new<'a>(samples: impl Iterator<Item = &'a Sample>) -> Self {
        let mut counts = Self::default();
        for Sample { before, target, .. } in samples {
            counts.steps += 1;
            counts.walk[target.walk] += 1;
            counts.run[usize::from(target.run)] += 1;
            counts.walk_changes += usize::from(before.walk != target.walk);
            counts.run_changes += usize::from(before.run != target.run);
            counts.turn_changes += usize::from(turns_otherwise(before, target));
        }
        counts
    }
}

/// Turns are differences of floats, so equal ones differ in the last digits.
fn turns_otherwise(before: &Action, target: &Action) -> bool {
    (target.turn - before.turn).abs().max_element() > 1e-3
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Learned,
    NotLearned,
    /// Nothing happened in the check set that could tell.
    NotDecidable,
}

/// `ours` — error of each seed, `rule` — of the best simple rule, `changes` — in the check set.
pub fn verdict(ours: &[f64], rule: f64, changes: usize) -> Verdict {
    if ours.is_empty() || changes == 0 || rule <= 0.0 || !rule.is_finite() {
        Verdict::NotDecidable
    } else if ours.iter().all(|error| *error <= rule * (1.0 - MARGIN)) {
        Verdict::Learned
    } else {
        Verdict::NotLearned
    }
}
