//! Stage 3.8 measurements: per-update timing behind the `--perf` flag.
//!
//! Nothing here runs in a normal game session. Each binary adds [`PerfPlugin`] only when
//! started with `--perf` and prints its own `PERF …` line from [`PerfStats::take`].

use std::time::{Duration, Instant};

use bevy::prelude::*;

/// Seconds between two `PERF` lines.
pub const REPORT_EVERY: Duration = Duration::from_secs(10);

/// True when the process was started with `--perf`.
pub fn enabled() -> bool {
    std::env::args_os().any(|arg| arg == "--perf")
}

/// Width, height and optional top-left position of a window, in physical pixels.
pub type Geometry = (u32, u32, Option<(i32, i32)>);

/// Value of `--window WxH[+X+Y]`, used by measurement runs to fix the window size.
pub fn window_geometry() -> Option<Geometry> {
    let mut args = std::env::args().skip_while(|arg| arg != "--window").skip(1);
    parse_geometry(&args.next()?)
}

fn parse_geometry(text: &str) -> Option<Geometry> {
    let (size, pos) = match text.split_once('+') {
        Some((size, pos)) => (size, Some(pos)),
        None => (text, None),
    };
    let (w, h) = size.split_once('x')?;
    let pos = match pos {
        Some(pos) => {
            let (x, y) = pos.split_once('+')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        }
        None => None,
    };
    Some((w.parse().ok()?, h.parse().ok()?, pos))
}

/// Durations collected since the last report.
#[derive(Resource)]
pub struct PerfStats {
    /// Work inside one update: from `First` to `Last`.
    work: Vec<f64>,
    /// Time between the starts of two updates (frame time for a window).
    period: Vec<f64>,
    started: Option<Instant>,
    previous: Option<Instant>,
    since: Instant,
}

impl Default for PerfStats {
    fn default() -> Self {
        Self {
            work: Vec::new(),
            period: Vec::new(),
            started: None,
            previous: None,
            since: Instant::now(),
        }
    }
}

/// mean, p95 and max in milliseconds plus the sample count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spread {
    pub mean: f64,
    pub p95: f64,
    pub max: f64,
    pub count: usize,
}

impl Spread {
    pub fn of(samples: &mut [f64]) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        samples.sort_by(f64::total_cmp);
        let count = samples.len();
        let mean = samples.iter().sum::<f64>() / count as f64;
        // Nearest-rank p95.
        let rank = ((count as f64 * 0.95).ceil() as usize).clamp(1, count);
        Self {
            mean,
            p95: samples[rank - 1],
            max: samples[count - 1],
            count,
        }
    }
}

impl PerfStats {
    /// Work and period spreads once [`REPORT_EVERY`] has passed, then starts a new window.
    pub fn take(&mut self) -> Option<(Spread, Spread)> {
        if self.since.elapsed() < REPORT_EVERY {
            return None;
        }
        let out = (Spread::of(&mut self.work), Spread::of(&mut self.period));
        self.work.clear();
        self.period.clear();
        self.since = Instant::now();
        Some(out)
    }

    /// Drops what was collected so far (warm-up).
    pub fn restart(&mut self) {
        self.work.clear();
        self.period.clear();
        self.since = Instant::now();
    }
}

fn begin(mut stats: ResMut<PerfStats>) {
    let now = Instant::now();
    if let Some(previous) = stats.previous {
        let ms = (now - previous).as_secs_f64() * 1000.0;
        stats.period.push(ms);
    }
    stats.previous = Some(now);
    stats.started = Some(now);
}

fn end(mut stats: ResMut<PerfStats>) {
    if let Some(started) = stats.started.take() {
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        stats.work.push(ms);
    }
}

/// Collects [`PerfStats`]; add only with `--perf`.
pub struct PerfPlugin;

impl Plugin for PerfPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PerfStats>()
            .add_systems(First, begin)
            .add_systems(Last, end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_uses_nearest_rank() {
        let mut samples: Vec<f64> = (1..=100).map(f64::from).collect();
        let s = Spread::of(&mut samples);
        assert_eq!((s.p95, s.max, s.count), (95.0, 100.0, 100));
        assert!((s.mean - 50.5).abs() < 1e-9);
        assert_eq!(Spread::of(&mut []), Spread::default());
    }

    #[test]
    fn geometry_parses_size_and_position() {
        assert_eq!(parse_geometry("1920x1080"), Some((1920, 1080, None)));
        assert_eq!(
            parse_geometry("1360x768+0+40"),
            Some((1360, 768, Some((0, 40))))
        );
        assert_eq!(parse_geometry("1920"), None);
    }
}
