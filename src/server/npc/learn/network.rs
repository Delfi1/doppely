//! The network itself, one training step and its file.
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Mutex;

use burn::{
    module::{Module, ModuleVisitor, Param},
    nn::{
        Linear, LinearConfig,
        loss::{BinaryCrossEntropyLossConfig, CrossEntropyLossConfig, HuberLossConfig, Reduction},
    },
    optim::{AdamWConfig, GradientsParams, ModuleOptimizer},
    store::ModuleRecord,
    tensor::{Bytes, Device, Int, Tensor, TensorData, activation::gelu},
};
use serde::{Deserialize, Serialize};

use super::demo::{FEATURES, SCHEMA, TURN_SCALE, WALKS, at};
use super::{Prediction, Sample, Vec2, bad};

const WIDE: usize = 64;
const NARROW: usize = 64;

/// Steps in one batch. Flex spreads a matrix product of 192³ multiplications and more over all
/// cores, which would take them from the running match.
pub const BATCH: usize = 128;
const _: () = assert!(BATCH * FEATURES * WIDE < 192 * 192 * 192);

const LEARNING_RATE: f64 = 1e-3;
/// Keeps weights small: a few matches have few maps, and those should not be learned by heart.
const WEIGHT_DECAY: f32 = 0.1;

/// Loss = walk cross-entropy + run cross-entropy + `TURN_WEIGHT` × turn error in units of
/// `TURN_SCALE`: a mistake of 7° costs as much as one nat.
pub const TURN_WEIGHT: f64 = 4.0;
/// Below this (0.6°) the turn loss is quadratic. Small, because the result is judged by the mean
/// absolute error; a larger one would teach to turn a little always, as most steps do not turn.
const TURN_DELTA: f32 = 0.02;

/// What was seen → walking direction, running and turn of the next step.
#[derive(Module, Debug)]
pub struct Network {
    wide: Linear,
    narrow: Linear,
    walk: Linear,
    run: Linear,
    turn: Linear,
    /// From the action before the step straight to walking and running: most steps go on as
    /// before, and that should not have to be found among everything seen.
    habit: Linear,
}

const HABIT: usize = at::OBJECTS - at::PREVIOUS;

struct Heads {
    walk: Tensor<2>,
    run: Tensor<2>,
    turn: Tensor<2>,
}

/// First line of the weights file, JSON; a burnpack record follows.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct FileHeader {
    schema: u32,
    features: usize,
    hidden: [usize; 2],
}

impl FileHeader {
    const OURS: Self = Self {
        schema: SCHEMA,
        features: FEATURES,
        hidden: [WIDE, NARROW],
    };
}

impl Network {
    /// Same seed, same weights.
    pub fn new(seed: u64, device: &Device) -> Self {
        // The generator belongs to the whole process and weights are drawn on first use, so
        // seeding and drawing must not mix with another network being made.
        static GENERATOR: Mutex<()> = Mutex::new(());
        let _guard = GENERATOR.lock().unwrap_or_else(|e| e.into_inner());
        device.seed(seed);
        let network = Self {
            wide: LinearConfig::new(FEATURES, WIDE).init(device),
            narrow: LinearConfig::new(WIDE, NARROW).init(device),
            walk: LinearConfig::new(NARROW, WALKS).init(device),
            run: LinearConfig::new(NARROW, 1).init(device),
            turn: LinearConfig::new(NARROW, 2).init(device),
            habit: LinearConfig::new(HABIT, WALKS + 1).init(device),
        };
        network.weights();
        network
    }

    fn forward(&self, features: Tensor<2>) -> Heads {
        let before = features.clone().narrow(1, at::PREVIOUS, HABIT);
        let habit = self.habit.forward(before);
        let hidden = gelu(self.wide.forward(features));
        let hidden = gelu(self.narrow.forward(hidden));
        Heads {
            walk: self.walk.forward(hidden.clone()) + habit.clone().narrow(1, 0, WALKS),
            run: self.run.forward(hidden.clone()) + habit.narrow(1, WALKS, 1),
            turn: self.turn.forward(hidden),
        }
    }

    /// Call on a [`Learner::snapshot`]: nothing is recorded for training there.
    pub fn predict(&self, samples: &[Sample]) -> Vec<Prediction> {
        let device = Device::flex();
        let mut predictions = Vec::with_capacity(samples.len());
        for chunk in samples.chunks(BATCH) {
            let heads = self.forward(features(chunk.iter(), &device));
            let [walk, run, turn] = [heads.walk, heads.run, heads.turn].map(numbers);
            for ((walk, run), turn) in walk.chunks(WALKS).zip(&run).zip(turn.chunks(2)) {
                predictions.push(Prediction {
                    walk: softmax(walk.try_into().unwrap()),
                    run: softmax(&[0.0, *run]),
                    turn: Vec2::new(turn[0], turn[1]) * TURN_SCALE,
                });
            }
        }
        predictions
    }

    /// [`Self::predict`] of one step.
    pub fn advise(&self, features: &super::demo::Features) -> Prediction {
        let device = Device::flex();
        let row = TensorData::new(features.to_vec(), [1, FEATURES]);
        let heads = self.forward(Tensor::from_data(row, &device));
        let turn = numbers(heads.turn);
        Prediction {
            walk: softmax(numbers(heads.walk).as_slice().try_into().unwrap()),
            run: softmax(&[0.0, numbers(heads.run)[0]]),
            turn: Vec2::new(turn[0], turn[1]) * TURN_SCALE,
        }
    }

    pub fn weights(&self) -> Vec<f32> {
        struct Collect(Vec<f32>);
        impl ModuleVisitor for Collect {
            fn visit_float<const D: usize>(&mut self, param: &Param<Tensor<D>>) {
                self.0.extend(numbers(param.val()));
            }
        }
        let mut all = Collect(Vec::new());
        self.visit(&mut all);
        all.0
    }

    pub fn is_finite(&self) -> bool {
        self.weights().iter().all(|w| w.is_finite())
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if !self.is_finite() {
            return Err(bad(
                "the network has weights that are not numbers; not saved",
            ));
        }
        let record = self.clone().into_record().into_bytes();
        let record = record.map_err(io::Error::other)?;
        let mut file = std::fs::File::create(path)?;
        serde_json::to_writer(&mut file, &FileHeader::OURS)?;
        file.write_all(b"\n")?;
        file.write_all(&record)
    }

    /// Refuses weights of another schema or shape: they would read the features wrongly.
    pub fn load(path: &Path) -> io::Result<Self> {
        Self::read(&std::fs::read(path)?, &path.display().to_string())
    }

    /// The weights every match begins with. They are a part of the server: the updater knows
    /// the files of a kit by name and takes no others. `None` — there are none yet.
    pub fn start() -> Option<io::Result<Self>> {
        let bytes = include_bytes!("start.bin");
        (!bytes.is_empty()).then(|| Self::read(bytes, "start.bin"))
    }

    fn read(bytes: &[u8], path: &str) -> io::Result<Self> {
        let mut rest = bytes;
        let mut line = Vec::new();
        rest.read_until(b'\n', &mut line)?;
        let header: FileHeader = serde_json::from_slice(&line)?;
        if header != FileHeader::OURS {
            return Err(bad(format!(
                "{path}: weights of another network: {header:?}"
            )));
        }
        let record = ModuleRecord::from_bytes(Bytes::from_bytes_vec(rest.to_vec()));
        let network = Self::new(0, &Device::flex())
            .try_load_record(record.map_err(io::Error::other)?)
            .map_err(io::Error::other)?;
        if !network.is_finite() {
            return Err(bad(format!("{path}: weights that are not numbers")));
        }
        Ok(network)
    }
}

fn features<'a>(samples: impl ExactSizeIterator<Item = &'a Sample>, device: &Device) -> Tensor<2> {
    let shape = [samples.len(), FEATURES];
    let values: Vec<f32> = samples.flat_map(|s| s.features).collect();
    Tensor::from_data(TensorData::new(values, shape), device)
}

fn numbers<const D: usize>(tensor: Tensor<D>) -> Vec<f32> {
    tensor.into_data().try_to_vec().expect("Flex counts in f32")
}

fn softmax<const N: usize>(logits: &[f32; N]) -> [f64; N] {
    let top = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let powers = logits.map(|l| f64::from(l - top).exp());
    let sum: f64 = powers.iter().sum();
    powers.map(|p| p / sum)
}

/// A network being trained.
pub struct Learner {
    network: Network,
    optimizer: ModuleOptimizer,
    /// Learning rate now.
    pub rate: f64,
    device: Device,
}

impl From<&Network> for Learner {
    /// Goes on from these weights.
    fn from(network: &Network) -> Self {
        let mut learner = Self::new(0);
        let record = network.clone().into_record().into_bytes();
        let record = record.and_then(ModuleRecord::from_bytes);
        let own = learner.network.clone();
        match record
            .ok()
            .and_then(|record| own.try_load_record(record).ok())
        {
            Some(network) => learner.network = network,
            None => bevy::log::error!("The weights cannot be trained further, learning anew"),
        }
        learner
    }
}

impl Learner {
    pub fn new(seed: u64) -> Self {
        let device = Device::flex().autodiff();
        Self {
            network: Network::new(seed, &device),
            optimizer: AdamWConfig::new().with_weight_decay(WEIGHT_DECAY).init(),
            rate: LEARNING_RATE,
            device,
        }
    }

    /// For predictions; later steps do not change it.
    pub fn snapshot(&self) -> Network {
        self.network.valid()
    }

    /// One batch. `None` — the loss or a gradient is not a number, the weights stay as they were.
    pub fn step(&mut self, batch: &[&Sample]) -> Option<f32> {
        let loss = self.loss(batch);
        let value = loss.clone().into_scalar::<f32>();
        if !value.is_finite() {
            return None;
        }
        let gradients = GradientsParams::from_grads(loss.backward(), &self.network);
        if !self.squares(&gradients).is_finite() {
            return None;
        }
        self.network = self
            .optimizer
            .step(self.rate, self.network.clone(), gradients);
        Some(value)
    }

    /// Classes are not weighted: the result is judged by how true the probabilities are, and the
    /// table it competes with does not weight them either.
    fn loss(&self, batch: &[&Sample]) -> Tensor<1> {
        let device = &self.device;
        let count = batch.len();
        let heads = self
            .network
            .forward(features(batch.iter().copied(), device));
        let walk: Vec<i64> = batch.iter().map(|s| s.target.walk as i64).collect();
        let walk = CrossEntropyLossConfig::new().init(device).forward(
            heads.walk,
            Tensor::<1, Int>::from_data(TensorData::new(walk, [count]), device),
        );
        let run: Vec<i64> = batch.iter().map(|s| i64::from(s.target.run)).collect();
        let run = BinaryCrossEntropyLossConfig::new()
            .with_logits(true)
            .init(device)
            .forward(
                heads.run,
                Tensor::<2, Int>::from_data(TensorData::new(run, [count, 1]), device),
            );
        let turn: Vec<f32> = batch
            .iter()
            .flat_map(|s| (s.target.turn / TURN_SCALE).to_array())
            .collect();
        let turn = HuberLossConfig::new(TURN_DELTA).init().forward(
            heads.turn,
            Tensor::from_data(TensorData::new(turn, [count, 2]), device),
            Reduction::Mean,
        );
        // Huber grows by its delta per unit; divided by it, it is the error itself.
        walk + run + turn.mul_scalar(TURN_WEIGHT as f32 / TURN_DELTA)
    }

    /// Sum of squares of all gradients. Adam squares them too: it must not overflow there.
    fn squares(&self, gradients: &GradientsParams) -> f32 {
        struct Squares<'a>(&'a GradientsParams, f32);
        impl ModuleVisitor for Squares<'_> {
            fn visit_float<const D: usize>(&mut self, param: &Param<Tensor<D>>) {
                if let Some(gradient) = self.0.get::<D>(param.id) {
                    self.1 += gradient.square().sum().into_scalar::<f32>();
                }
            }
        }
        let mut squares = Squares(gradients, 0.0);
        self.network.visit(&mut squares);
        squares.1
    }
}
