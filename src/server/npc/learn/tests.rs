use std::path::PathBuf;
use std::sync::mpsc;

use burn::tensor::Device;
use doppely::character::Intent;

use super::demo::{FEATURES, Header, STEP_TICKS};
use super::*;
use std::time::Duration;

/// A player who obeys a rule the transition table cannot know, or does anything at all.
#[derive(Clone, Copy, PartialEq)]
enum Player {
    /// Turns away from a wall ahead, stops at a near object, runs where it is open on the left.
    Sensible,
    Random,
}

fn episode(name: &str, source: Source, player: Player, seed: u64, count: u32) -> Episode {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut previous = Intent::default();
    let mut earlier_look = Vec2::ZERO;
    let steps = (0..count).map(|i| {
        let mut features = [0.0; FEATURES];
        for ray in &mut features[at::RAYS..at::PREVIOUS] {
            *ray = rng.random();
        }
        features[at::OBJECTS] = 1.0;
        let near = rng.random_bool(0.3);
        features[at::OBJECTS + at::OBJECT - 2] = if near { 0.05 } else { 0.6 };
        let look = Vec2::new(previous.yaw, previous.pitch);
        Action::new(&previous, earlier_look).encode(&mut features);

        let (walk, run, turn) = match player {
            Player::Sensible => (
                if near { Vec2::ZERO } else { Vec2::Y },
                features[at::RAYS + 4] > 0.5,
                if features[at::RAYS] < 0.4 { 0.3 } else { 0.0 },
            ),
            Player::Random => (
                Action::direction(rng.random_range(0..WALKS)),
                rng.random(),
                rng.random_range(-0.3..0.3),
            ),
        };
        let after = Intent::new(walk, look.x + turn, 0.0, run);
        let step = Step {
            tick: i * STEP_TICKS as u32,
            body: 0,
            features,
            previous,
            earlier_look,
            applied: [after; STEP_TICKS],
            real: Step::ALL_REAL,
            at: Vec2::new(i as f32 * 0.4, 0.0),
            gesture: 0,
        };
        (previous, earlier_look) = (after, look);
        step
    });
    // `usable` looks for movement inside a step.
    let mut steps: Vec<_> = steps.collect();
    steps[0].applied[0].walk = Vec2::X;
    Episode {
        path: PathBuf::from(format!("{name}.episode")),
        header: Header::new(source),
        steps,
    }
}

fn episodes(player: Player, count: u64, steps: u32) -> Vec<Episode> {
    (0..count)
        .map(|i| episode(&i.to_string(), Source::People, player, i, steps))
        .collect()
}

fn samples(player: Player, count: u32) -> Vec<Sample> {
    let episode = episode("0", Source::People, player, 9, count);
    episode.usable().map(|s| Sample::new(s).unwrap()).collect()
}

fn quick(seeds: &[u64], rounds: usize) -> Settings {
    Settings {
        seeds: seeds.into(),
        rounds,
        whole: 1,
        enough: (0, 0),
        compare: false,
        ..Settings::default()
    }
}

#[test]
fn learns_what_the_table_cannot_know() {
    let (report, _) = study(episodes(Player::Sensible, 4, 1500), &quick(&[1, 2], 30)).unwrap();
    report.print();
    let learned = Verdicts {
        walk: Verdict::Learned,
        run: Verdict::Learned,
        turn: Verdict::Learned,
    };
    assert_eq!(report.verdict, learned);
    assert_eq!(report.training, ["0.episode", "1.episode"]);
    assert_eq!(report.check, ["2.episode", "3.episode"]);
    let steps = (
        report.steps_learned,
        report.steps_stopping,
        report.steps_check,
    );
    assert_eq!(steps, (1500, 1500, 3000));
}

#[test]
fn claims_nothing_about_noise_and_repeats_itself() {
    let run = || study(episodes(Player::Random, 3, 600), &quick(&[1], 8)).unwrap();
    let (first, network) = run();
    let (second, same) = run();
    assert_ne!(first.verdict.walk, Verdict::Learned);
    assert_ne!(first.verdict.run, Verdict::Learned);
    assert_ne!(first.verdict.turn, Verdict::Learned);
    assert_eq!(first.seeds[0].trained, second.seeds[0].trained);
    assert_eq!(first.seeds[0].untrained, second.seeds[0].untrained);
    assert_eq!(first.table, second.table);
    assert_eq!(network.weights(), same.weights());
}

#[test]
fn episodes_stay_whole() {
    let sample = samples(Player::Sensible, 1).remove(0);
    for count in 3..=20usize {
        // Every episode marks its samples; names come in any order.
        let matches = (0..count).rev().map(|i| {
            let mut sample = sample.clone();
            sample.features[0] = i as f32;
            Match {
                name: format!("{i:02}"),
                samples: vec![sample; i + 1],
            }
        });
        let (training, check) = split(matches.collect()).unwrap();
        assert_eq!(check.len(), (count as f64 * 0.3).ceil() as usize);
        assert!(training.len() >= 2);
        for (i, part) in training.iter().chain(&check).enumerate() {
            assert_eq!(
                (&part.name, part.samples.len()),
                (&format!("{i:02}"), i + 1)
            );
            assert!(part.samples.iter().all(|s| s.features[0] == i as f32));
        }
    }
}

#[test]
fn too_few_episodes_are_an_error() {
    for count in 0..3 {
        let error = study(episodes(Player::Sensible, count, 5), &quick(&[1], 1));
        let error = error.err().unwrap().to_string();
        assert!(error.contains("at least 3"), "{error}");
    }
}

#[test]
fn people_and_bots_are_not_mixed() {
    let mut mixed = episodes(Player::Sensible, 3, 40);
    for name in ["00", "9"] {
        mixed.push(episode(name, Source::Bots, Player::Random, 5, 40));
    }
    let (report, _) = study(mixed, &quick(&[1], 1)).unwrap();
    assert_eq!(report.source, Source::People);
    assert_eq!(report.bots_left_out, ["00.episode", "9.episode"]);
    assert_eq!((report.training.len(), report.check.len()), (2, 1));
    assert_eq!(report.training_counts.steps + report.steps_check, 120);

    // Bots do not make up for missing people.
    let mut few = episodes(Player::Sensible, 2, 5);
    few.push(episode("9", Source::Bots, Player::Random, 5, 5));
    assert!(study(few, &quick(&[1], 1)).is_err());
}

#[test]
fn no_verdict_without_enough_whole_matches_of_people() {
    let settings = |whole, enough| Settings {
        whole,
        enough,
        ..quick(&[1], 1)
    };
    let none = Verdicts {
        walk: Verdict::NotDecidable,
        run: Verdict::NotDecidable,
        turn: Verdict::NotDecidable,
    };
    let ours = || episodes(Player::Sensible, 4, 60);
    let (report, _) = study(ours(), &settings(60, (2, 2))).unwrap();
    assert!(report.inconclusive.is_none());
    assert_ne!(report.verdict, none);
    let (report, _) = study(ours(), &settings(60, (3, 2))).unwrap();
    assert!(report.inconclusive.is_some());
    assert_eq!(report.verdict, none);

    // The window was closed early.
    let mut cut = ours();
    cut.push(episode("9", Source::People, Player::Sensible, 9, 59));
    let (report, _) = study(cut, &settings(60, (2, 2))).unwrap();
    assert_eq!(report.short, ["9.episode"]);
    assert_eq!(report.check, ["2.episode", "3.episode"]);

    let mut bots = ours();
    bots.iter_mut()
        .for_each(|e| e.header = Header::new(Source::Bots));
    let (report, _) = study(bots, &settings(1000, (0, 0))).unwrap();
    assert_eq!(report.verdict, none);
}

#[test]
fn a_silent_seat_is_not_a_player() {
    let mut silent = episode("0", Source::People, Player::Sensible, 1, 300);
    for step in &mut silent.steps {
        step.applied = [Intent::default(); STEP_TICKS];
    }
    assert_eq!(silent.usable().count(), 0);
    // The look jumps once, with the first packet or without one.
    for real in [0, Step::ALL_REAL] {
        silent.steps[0].applied[3].yaw = 1.5;
        silent.steps[0].real = real;
        assert_eq!(silent.usable().count(), 0);
    }
    // Noise of floats is not turning.
    for step in &mut silent.steps {
        step.applied[3].yaw = 1e-6;
    }
    assert_eq!(silent.usable().count(), 0);
}

#[test]
fn bad_numbers_stop_training_and_leave_the_weights() {
    let good = samples(Player::Sensible, 8);
    let good: Vec<_> = good.iter().collect();
    let mut learner = Learner::new(1);
    let before = learner.snapshot().weights();
    // Not a number at once, and a finite one whose gradients overflow.
    for value in [f32::NAN, f32::INFINITY, 1e30] {
        let mut wrong = good[0].clone();
        wrong.features[7] = value;
        assert_eq!(learner.step(&[good[1], &wrong]), None, "{value}");
        assert_eq!(learner.snapshot().weights(), before);
    }
    assert!(learner.step(&good).is_some());
    assert_ne!(learner.snapshot().weights(), before);

    let mut spoiled = episodes(Player::Sensible, 3, 40);
    spoiled[0].steps[3].features[7] = f32::NAN;
    let error = study(spoiled, &quick(&[1], 1)).err().unwrap().to_string();
    assert!(error.contains("not a number"), "{error}");
}

#[test]
fn features_have_to_hold_what_the_rules_know() {
    let mut lying = episodes(Player::Sensible, 3, 20);
    lying[0].steps[3].features[at::PREVIOUS + WALKS] = 0.5;
    let error = study(lying, &quick(&[1], 1)).err().unwrap().to_string();
    assert!(error.contains("disagree"), "{error}");

    // A very fast turn is cut in the features and for the rules alike.
    let mut step = episode("0", Source::People, Player::Sensible, 1, 1)
        .steps
        .remove(0);
    step.earlier_look = Vec2::new(2.0, 0.0);
    step.before().encode(&mut step.features);
    let sample = Sample::new(&step).unwrap();
    assert_eq!(sample.before.turn.x, -TURN_SCALE);
    assert_eq!(judge::as_before(&sample).turn.x, -2.0);
}

#[test]
fn rules_and_scores_are_counted_right() {
    let mut steps = samples(Player::Sensible, 4);
    for (i, (before, after)) in [(1, 1), (1, 1), (1, 0), (0, 1)].into_iter().enumerate() {
        let action = |walk, turn| Action {
            walk,
            run: false,
            turn: Vec2::new(turn, 0.0),
        };
        steps[i].before = action(before, 0.2);
        steps[i].turned = steps[i].before.turn;
        steps[i].target = action(after, 0.1);
    }
    let table = Table::count(steps.iter());
    let shares = table.predict(&steps[0]).walk;
    // Two of three times 1 → 1, with one added to each of nine.
    assert!((shares[1] - 3.0 / 12.0).abs() < 1e-12);
    assert!((shares[0] - 2.0 / 12.0).abs() < 1e-12);
    assert!((shares.iter().sum::<f64>() - 1.0).abs() < 1e-12);

    let score = |rule: &dyn Fn(&Sample) -> Prediction| {
        Score::new(&steps, &steps.iter().map(rule).collect::<Vec<_>>())
    };
    let before = score(&judge::as_before);
    assert_eq!(before.walk.accuracy, 0.5);
    assert_eq!(before.walk.accuracy_on_changes, Some(0.0));
    assert!(before.walk.cross_entropy.is_infinite());
    assert_eq!(before.run.accuracy_on_changes, None);
    let table = score(&|s| table.predict(s));
    let expected = -(2.0 * (3.0f64 / 12.0).ln() + (2.0f64 / 12.0).ln() + (2.0f64 / 10.0).ln());
    assert!((table.walk.cross_entropy - expected / 4.0).abs() < 1e-12);
    // 0.1 rad of yaw, nothing of pitch.
    assert!((table.turn_degrees - 0.05f64.to_degrees()).abs() < 1e-5);

    let counts = Counts::new(steps.iter());
    assert_eq!((counts.walk[0], counts.walk[1]), (1, 3));
    assert_eq!((counts.walk_changes, counts.run_changes), (2, 0));
}

#[test]
fn verdict_needs_every_seed_and_something_to_decide() {
    assert_eq!(verdict(&[0.8, 0.9], 1.0, 5), Verdict::Learned);
    assert_eq!(verdict(&[0.5, 0.91], 1.0, 5), Verdict::NotLearned);
    assert_eq!(verdict(&[0.5, f64::NAN], 1.0, 5), Verdict::NotLearned);
    assert_eq!(verdict(&[0.5], 1.0, 0), Verdict::NotDecidable);
    assert_eq!(verdict(&[0.0], 0.0, 5), Verdict::NotDecidable);
}

#[test]
fn saved_network_comes_back_and_another_schema_is_refused() {
    let folder = std::env::temp_dir().join(format!("doppely-learn-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("network.bin");
    let steps = samples(Player::Sensible, 5);
    let network = Learner::new(5).snapshot();
    assert_ne!(network.weights(), Learner::new(6).snapshot().weights());
    network.save(&path).unwrap();
    let loaded = Network::load(&path).unwrap();
    assert_eq!(loaded.predict(&steps), network.predict(&steps));

    let bytes = std::fs::read(&path).unwrap();
    let end = bytes.iter().position(|b| *b == b'\n').unwrap();
    let line = String::from_utf8(bytes[..end].into()).unwrap();
    let ours = format!("\"schema\":{SCHEMA}");
    let other = line.replace(&ours, &format!("\"schema\":{}", SCHEMA + 1));
    assert_ne!(line, other);
    std::fs::write(&path, [other.as_bytes(), &bytes[end..]].concat()).unwrap();
    let error = Network::load(&path).unwrap_err().to_string();
    assert!(error.contains("another network"), "{error}");
    // Cut off in the middle.
    std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    assert!(Network::load(&path).is_err());
    std::fs::remove_dir_all(&folder).unwrap();
    // The device is only a place to count on: weights are the same everywhere.
    assert_eq!(
        Network::new(5, &Device::flex()).weights(),
        network.weights()
    );
}

#[test]
fn live_learning_survives_bad_steps_and_ends_with_the_match() {
    let (sender, receiver) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        live(receiver, None, Teacher::default(), true);
        done.send(()).unwrap();
    });
    let mut steps = episode("0", Source::People, Player::Sensible, 1, 300).steps;
    steps[7].features[0] = f32::NAN;
    steps[8].features[0] = f32::MAX;
    assert!(live::sound(&steps[6]).is_some());
    assert!(live::sound(&steps[7]).is_none() && live::sound(&steps[8]).is_none());
    // Only the player's own input teaches anything.
    let mut invented = steps[6].clone();
    invented.real = 1;
    assert!(live::sound(&invented).is_none());
    for step in steps {
        sender.send(Lesson::Step(Box::new(step))).unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(finished.try_recv().is_err(), "ended before the match");
    drop(sender);
    finished.recv_timeout(Duration::from_secs(20)).unwrap();
}

/// Weights change only for the better, a match cannot spoil them, and the next one starts anew.
#[test]
fn a_match_improves_the_network_and_leaves_nothing() {
    let (start, teacher) = (Learner::new(3).snapshot(), Teacher::default());
    let (sender, receiver) = mpsc::channel();
    let (network, board) = (Some(start.clone()), teacher.clone());
    let thread = std::thread::spawn(move || live(receiver, network, board, true));
    let mut seen = 0;
    let news = |seen: &mut u64, long: u64| {
        let until = Instant::now() + Duration::from_secs(long);
        loop {
            if let Some(news) = teacher.news(seen) {
                return news;
            }
            assert!(Instant::now() < until, "no news");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let steps = episode("0", Source::People, Player::Sensible, 1, 4000).steps;
    let mut more = steps.into_iter();
    for step in more.by_ref().take(3500) {
        sender.send(Lesson::Step(Box::new(step))).unwrap();
    }
    // Keeps the thread awake until it compares.
    let feed = std::thread::spawn(move || {
        for step in more {
            std::thread::sleep(Duration::from_millis(8));
            sender.send(Lesson::Step(Box::new(step))).unwrap();
        }
        sender.send(Lesson::Over).unwrap();
        sender
    });
    let better = news(&mut seen, 25).expect("weights");
    let aside = samples(Player::Sensible, 1000);
    let score = |network: &Network| loss(&Score::new(&aside, &network.predict(&aside)));
    assert!(score(&better) < score(&start) * 0.9);
    let sender = feed.join().unwrap();
    let mut last = better;
    while last.weights() != start.weights() {
        last = news(&mut seen, 25).expect("weights");
    }
    drop(sender);
    thread.join().unwrap();
}

/// The weights inside the server are of this schema and shape.
#[test]
fn the_server_has_weights_to_begin_with() {
    if let Some(network) = Network::start() {
        assert!(network.unwrap().is_finite());
    }
}
