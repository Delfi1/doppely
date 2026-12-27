//! Stage 10: the common work on the serum, the centrifuge, the injector and what it does (D29).
//! Numbers and texts are in [`doppely::serum`].

use doppely::serum::*;

use super::*;

/// Owner of what belongs to all: players are numbered from 1.
pub(super) const TEAM: u32 = 0;

/// What is kept of it from day to day.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Serum {
    /// Flasks filled,
    done: u8,
    /// and already put into the centrifuge.
    loaded: u8,
    /// How long that one has run, ticks.
    spun: u32,
    dose: Dose,
    /// Whether it hit the doppelganger.
    hit: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Dose {
    #[default]
    None,
    Centrifuge,
    Injector,
    Spent,
}

impl Serum {
    /// It hit the doppelganger.
    pub fn cured(&self) -> bool {
        self.hit == Some(true)
    }
}

/// The rack on one day.
#[derive(Default)]
pub(super) struct Bench {
    /// Of the base, per cent.
    level: f32,
    pub(super) line: u8,
    needle: f32,
    mark: u8,
    /// Ticks the needle has been on the mark.
    steady: u32,
    /// A flask was emptied on purpose today.
    spilled: bool,
    pub(super) injector: u16,
}

impl Shift {
    /// The state of the week, for the next day.
    pub fn serum(&self) -> Option<Serum> {
        self.serum
    }

    pub(super) fn open_serum(&mut self, serum: Serum) {
        self.serum = Some(serum);
        self.bench.line = self.rng.random_range(55..=85);
        self.bench.mark = self.rng.random_range(35..=65);
        if let Some(&stand) = self.all(StationKind::InjectorStand).first() {
            let s = self.stations[stand];
            let place = Place::Shelf {
                at: s.spots()[0],
                yaw: s.yaw(),
            };
            let kind = ItemKind::Injector(serum.dose == Dose::Injector);
            self.bench.injector = self.create(kind, TEAM, place);
        }
        self.show_serum();
    }

    /// Rack and centrifuge show everybody how far it is.
    pub(super) fn show_serum(&mut self) {
        let Some(serum) = self.serum else {
            return;
        };
        for m in 0..self.machines.len() {
            let shows = match self.kind_of(m) {
                StationKind::SerumRack => Shows::Flasks(serum.done - serum.loaded),
                StationKind::Centrifuge if serum.dose == Dose::Centrifuge => Shows::Ready,
                StationKind::Centrifuge if serum.dose != Dose::None => Shows::Idle,
                StationKind::Centrifuge if serum.loaded < STEPS => Shows::Loading(serum.loaded),
                StationKind::Centrifuge if self.dark.is_some() => Shows::Loading(STEPS),
                StationKind::Centrifuge => Shows::Spinning,
                _ => continue,
            };
            self.machines[m].shows = shows;
        }
    }

    /// One tick of the centrifuge.
    pub(super) fn run_serum(&mut self) {
        let dark = self.dark.is_some();
        if let Some(serum) = &mut self.serum
            && serum.loaded == STEPS
            && serum.dose == Dose::None
            && self.day <= LAST_DAY
            && !dark
        {
            serum.spun += 1;
            if serum.spun >= SPIN_TICKS {
                serum.dose = Dose::Centrifuge;
                self.tell_team("The serum is ready: fill the injector at the centrifuge");
            }
        }
        self.show_serum();
    }

    fn tell_team(&mut self, text: &str) {
        for w in 0..self.workers.len() {
            if self.workers[w].rights.employee() && !self.workers[w].lost() {
                self.tell(w, text.into());
            }
        }
    }

    // ---- What E does -------------------------------------------------------------------------

    /// Which step this is, if one is open now.
    pub(super) fn next_step(&self) -> Result<u8, Refused> {
        let serum = self.serum.ok_or("The serum is made only in a week")?;
        if self.day > LAST_DAY {
            return Err("It is too late to make the serum".into());
        }
        if serum.done >= STEPS {
            return Err("All four flasks are done: the centrifuge is next".into());
        }
        if serum.done >= open(self.day) {
            return Err("Serum rack: the next step is tomorrow".into());
        }
        Ok(serum.done)
    }

    fn has_probe(&self, w: usize) -> bool {
        self.own(w, |kind| kind == ItemKind::Probe)
            .any(|thing| self.holds(w, thing.id))
    }

    /// The analyser with the probe of all.
    fn analysis(&self) -> Option<Shows> {
        self.busy_desk().map(|m| m.shows)
    }

    /// The one that needs somebody first.
    fn busy_desk(&self) -> Option<&Machine> {
        (self.machines.iter())
            .filter(|machine| machine.user == Some(TEAM))
            .max_by_key(|machine| matches!(machine.shows, Shows::Wants(_)))
    }

    /// The reagent the probe of all waits for.
    pub(super) fn team_wants(&self) -> bool {
        matches!(self.analysis(), Some(Shows::Wants(_)))
    }

    /// At the capsule, whole or broken.
    pub(super) fn check_probe(&self, w: usize) -> Option<Result<Deed, Refused>> {
        if !self.workers[w].rights.employee() || self.next_step() != Ok(0) {
            return None;
        }
        if self.has_probe(w) {
            return Some(Err("You have a probe: bring it to the serum rack".into()));
        }
        Some(self.free_slot(w).map(|_| Deed::TakeProbe))
    }

    pub(super) fn check_rack(
        &self,
        w: usize,
        s: usize,
        held: Option<ItemKind>,
        tick: u32,
    ) -> Result<Deed, Refused> {
        if !self.workers[w].rights.employee() {
            return self.check_spill(w, tick);
        }
        let m = self.machine(s)?;
        match self.next_step()? {
            0 if held == Some(ItemKind::Probe) => Ok(Deed::PutProbe),
            0 => Err(format!(
                "Serum rack: a probe from {} is needed",
                room::name(room::CONTAINMENT)
            )),
            1 if self.analysis().is_some() => Err("The probe is in an analyser".into()),
            1 if self.has_probe(w) => Err("Put the probe into a free analyser".into()),
            1 => self.free_slot(w).map(|_| Deed::TakeProbe),
            2 => self.free_for(w, m).map(|()| Deed::Fill(m)),
            _ => self.free_for(w, m).map(|()| Deed::Steady(m)),
        }
    }

    /// The doppelganger empties the last flask, once a day. What is in the centrifuge is safe.
    fn check_spill(&self, w: usize, tick: u32) -> Result<Deed, Refused> {
        let full = self.serum.is_some_and(|s| s.done > 0 && s.loaded == 0);
        if !self.workers[w].rights.may(2) || !full {
            return Err("Serum rack".into());
        }
        if self.bench.spilled {
            return Err("One flask a day is enough".into());
        }
        self.may_spoil(w, tick).map(|()| Deed::Spill)
    }

    pub(super) fn check_centrifuge(
        &self,
        w: usize,
        s: usize,
        held: Option<ItemKind>,
    ) -> Result<Deed, Refused> {
        let Some(serum) = self.serum.filter(|_| self.workers[w].rights.employee()) else {
            return Err("Centrifuge".into());
        };
        let m = self.machine(s)?;
        match serum.dose {
            Dose::Spent => Err("The serum has been used".into()),
            Dose::Injector => Err("The serum is in the injector".into()),
            Dose::Centrifuge if held == Some(ItemKind::Injector(false)) => Ok(Deed::Draw),
            Dose::Centrifuge => Err("The serum is ready: bring the injector".into()),
            Dose::None if self.day > LAST_DAY => Err("It is too late to make the serum".into()),
            Dose::None if serum.done < STEPS => Err(format!(
                "Centrifuge: {} of {STEPS} flasks are ready",
                serum.done
            )),
            Dose::None if serum.loaded < STEPS => self.free_for(w, m).map(|()| Deed::Load(m)),
            Dose::None => {
                self.powered()?;
                let left = SPIN_TICKS.saturating_sub(serum.spun);
                Err(format!("Centrifuge: {} s", left.div_ceil(TICKS_PER_SECOND)))
            }
        }
    }

    pub(super) fn perform_serum(&mut self, w: usize, deed: Deed, tick: u32) {
        let id = self.workers[w].id;
        match deed {
            Deed::TakeProbe => {
                self.discard(w, |kind| kind == ItemKind::Probe);
                let item = self.create(ItemKind::Probe, id, Place::Carried);
                self.take(w, item);
            }
            Deed::PutProbe => self.step_done(w),
            Deed::Fill(m) | Deed::Load(m) => self.machines[m].user = Some(id),
            Deed::Steady(m) => {
                self.machines[m].user = Some(id);
                (self.bench.needle, self.bench.steady) = (0.0, 0);
            }
            Deed::Draw => {
                if let Some(serum) = &mut self.serum {
                    serum.dose = Dose::Injector;
                }
                self.fill_injector(true);
                self.tell(
                    w,
                    "The injector is full. There is only this one dose".into(),
                );
            }
            Deed::Spill => {
                if let Some(serum) = &mut self.serum {
                    serum.done = serum.done.saturating_sub(1);
                }
                // Whatever somebody was doing for the next step is over.
                self.clear_bench();
                self.bench.spilled = true;
                let worker = &mut self.workers[w];
                worker.spoils += 1;
                worker.put = Some(tick);
                self.tell(w, "Spoiled. Better be gone".into());
            }
            _ => {}
        }
        self.show_serum();
    }

    fn fill_injector(&mut self, full: bool) {
        let id = self.bench.injector;
        if let Some(thing) = self.things.iter_mut().find(|thing| thing.id == id) {
            thing.kind = ItemKind::Injector(full);
        }
    }

    /// One more flask is full: probes left over are of no use, analysers are free again.
    fn step_done(&mut self, w: usize) {
        let Some(serum) = &mut self.serum else {
            return;
        };
        serum.done += 1;
        let done = serum.done;
        self.clear_bench();
        self.workers[w].repairs += 1;
        self.tell_team(&format!("Serum: flask {done} of {STEPS} is done"));
        let paid = day::REPAIR_FUNDS;
        self.tell(
            w,
            format!("Serum: flask {done} of {STEPS} is done, +{paid} LF"),
        );
    }

    fn clear_bench(&mut self) {
        let probes: Vec<u16> = (self.things.iter())
            .filter(|thing| thing.kind == ItemKind::Probe)
            .map(|thing| thing.id)
            .collect();
        for item in probes {
            self.destroy(item);
        }
        for m in 0..self.machines.len() {
            if self.machines[m].user == Some(TEAM) || self.kind_of(m) == StationKind::SerumRack {
                self.release(m);
            }
        }
        for worker in &mut self.workers {
            let at_rack = |deed: Deed| matches!(deed, Deed::Fill(_) | Deed::Steady(_));
            worker.hold.take_if(|(deed, _)| at_rack(*deed));
        }
        (self.bench.level, self.bench.needle, self.bench.steady) = (0.0, 0.0, 0);
    }

    /// The probe of all in an analyser.
    pub(super) fn run_analysis(&mut self, m: usize, tick: u32) {
        let waited = tick.wrapping_sub(self.machines[m].since);
        match self.machines[m].shows {
            Shows::Busy if waited >= ANALYSIS_TICKS => {
                let sign = *Sign::ALL.choose(&mut self.rng).expect("three signs");
                self.machines[m].shows = Shows::Wants(sign);
                self.machines[m].since = tick;
                self.tell_team(&format!("The probe needs the {} reagent", sign.text()));
            }
            Shows::Wants(_) if waited >= ABANDONED_TICKS => {
                self.release(m);
                self.tell_team("The probe is back in the serum rack: nobody came");
            }
            _ => {}
        }
    }

    /// A reagent for the probe of all.
    pub(super) fn give_team(&mut self, w: usize, m: usize, sign: Sign) {
        let right = self.machines[m].shows == Shows::Wants(sign);
        self.discard(w, |kind| matches!(kind, ItemKind::Reagent(_)));
        self.release(m);
        if right {
            self.step_done(w);
        } else {
            self.tell(
                w,
                "Wrong reagent: take the probe from the rack again".into(),
            );
        }
    }

    /// E is or was held at the rack or the centrifuge. `on` — the same thing is still under the
    /// sight, and `held` — so is E.
    pub(super) fn go_on_serum(&mut self, w: usize, deed: Deed, on: bool, held: bool) {
        let speed = |of: f32| of / TICKS_PER_SECOND as f32;
        match deed {
            Deed::Fill(m) if on && held => {
                self.bench.level += 100.0 / POUR_TICKS as f32;
                if self.bench.level > f32::from(self.bench.line + POUR_MARGIN) {
                    self.bench.level = 0.0;
                    self.stop(w, m, "Too much: the flask is empty again");
                }
            }
            Deed::Fill(m) => {
                if self.bench.level >= f32::from(self.bench.line) {
                    self.stop(w, m, "");
                    self.step_done(w);
                } else {
                    self.stop(w, m, "Not up to the line yet: hold E again");
                }
            }
            Deed::Steady(_) if on => {
                let way = if held { NEEDLE_SPEED } else { -NEEDLE_SPEED };
                let bench = &mut self.bench;
                bench.needle = (bench.needle + speed(way)).clamp(0.0, 100.0);
                let off = (bench.needle - f32::from(bench.mark)).abs();
                bench.steady += u32::from(off <= f32::from(NEEDLE_MARGIN));
                if bench.steady >= STEADY_TICKS {
                    self.step_done(w);
                }
            }
            Deed::Steady(m) => self.stop(w, m, "You let go of it: begin anew"),
            Deed::Load(m) if on && held => {
                let Some(serum) = &mut self.serum else {
                    return;
                };
                // Until the flasks are in, the same counter measures one of them.
                serum.spun += 1;
                if serum.spun < LOAD_TICKS {
                    return;
                }
                (serum.spun, serum.loaded) = (0, serum.loaded + 1);
                if serum.loaded == STEPS {
                    self.stop(w, m, "");
                    self.tell_team("The centrifuge is running");
                }
            }
            Deed::Load(m) => {
                if let Some(serum) = &mut self.serum {
                    serum.spun = 0;
                }
                self.stop(w, m, "Hold E until all four flasks are in");
            }
            _ => {}
        }
    }

    fn stop(&mut self, w: usize, m: usize, why: &str) {
        self.workers[w].hold = None;
        self.release(m);
        if !why.is_empty() {
            self.tell(w, why.into());
        }
    }

    /// Progress of what E is held for, and the line on the same scale.
    pub(super) fn serum_progress(&self, deed: Deed) -> Option<(u8, Option<u8>)> {
        let serum = self.serum?;
        match deed {
            Deed::Fill(_) => Some((self.bench.level as u8, Some(self.bench.line))),
            Deed::Steady(_) => Some((self.bench.needle as u8, Some(self.bench.mark))),
            Deed::Load(_) => {
                let one = serum.spun * 100 / LOAD_TICKS;
                Some((
                    ((u32::from(serum.loaded) * 100 + one) / u32::from(STEPS)) as u8,
                    None,
                ))
            }
            _ => None,
        }
    }

    pub(super) fn describe_serum(&self, w: usize, deed: Deed) -> String {
        match deed {
            Deed::TakeProbe => "E: take a probe for the serum".into(),
            Deed::PutProbe => "E: put the probe into the rack".into(),
            Deed::Fill(_) => "Hold E: pour the base up to the line".into(),
            Deed::Steady(m) if self.machines[m].user == Some(self.workers[w].id) => {
                let part = self.bench.steady * 100 / STEADY_TICKS;
                format!("E up, let go down: keep it on the mark ({part}%)")
            }
            Deed::Steady(_) => "E: start and keep the needle on the mark".into(),
            Deed::Load(_) => "Hold E: put the flasks into the centrifuge".into(),
            Deed::Draw => "E: fill the injector".into(),
            Deed::Spill => "E: empty the last flask of the serum".into(),
            _ => String::new(),
        }
    }

    /// The common work as this employee sees it.
    pub(super) fn chain(&self, w: usize) -> Option<Chain> {
        let serum = self.serum.filter(|_| self.workers[w].rights.employee())?;
        let mine = self.holds(w, self.bench.injector);
        let room = match self.thing(self.bench.injector).map(|thing| thing.place) {
            Some(Place::Shelf { .. }) => room::MEDICAL,
            Some(Place::Floor { at, .. }) => self.room_at(at),
            _ => 0,
        };
        let step = match serum.dose {
            Dose::Spent => ChainStep::Spent,
            Dose::Injector if mine => ChainStep::Inject,
            Dose::Injector => ChainStep::Loaded { room },
            Dose::Centrifuge if mine => ChainStep::Draw,
            Dose::Centrifuge => ChainStep::Injector { room },
            Dose::None if self.day == 1 => ChainStep::Goal,
            Dose::None if self.day > LAST_DAY => ChainStep::Late,
            Dose::None if serum.loaded == STEPS => ChainStep::Spin,
            Dose::None if serum.done == STEPS => ChainStep::Load,
            Dose::None if serum.done >= open(self.day) => ChainStep::Tomorrow,
            Dose::None => match (serum.done, self.busy_desk()) {
                (0, _) if self.has_probe(w) => ChainStep::BringProbe,
                (0, _) => ChainStep::TakeProbe,
                (1, Some(desk)) => match desk.shows {
                    Shows::Wants(sign) => ChainStep::Reagent {
                        sign,
                        desk: desk.station as u8,
                    },
                    _ => ChainStep::Analysing,
                },
                (1, None) if self.has_probe(w) => ChainStep::Analyse,
                (1, None) => ChainStep::TakeFlask,
                (2, _) => ChainStep::Fill,
                _ => ChainStep::Steady,
            },
        };
        Some(Chain {
            done: serum.done,
            step,
        })
    }

    // ---- The injector ------------------------------------------------------------------------

    /// Whom the injector in these hands would hit.
    pub(super) fn patient(&self, w: usize, person: &Person) -> Option<usize> {
        let full = self.held(w).map(|thing| thing.kind) == Some(ItemKind::Injector(true));
        (full && self.workers[w].rights.employee())
            .then(|| self.closest(person, |_| true))
            .flatten()
    }

    /// The dose is spent here and nowhere else. Nothing that others see depends on whom it hit.
    pub(super) fn inject(&mut self, w: usize, victim: usize, person: &Person) {
        let Some(serum) = (self.serum.as_mut()).filter(|serum| serum.dose == Dose::Injector) else {
            return;
        };
        serum.dose = Dose::Spent;
        serum.hit = Some(!self.workers[victim].rights.employee());
        self.fill_injector(false);
        self.tell(
            w,
            "It is done. In the evening you will know who it was".into(),
        );
        let id = self.workers[victim].id;
        for m in 0..self.machines.len() {
            // What works by itself goes on and is given up in its time, as when somebody does not
            // come back: only an employee has a sample in an analyser.
            let alone = matches!(
                self.kind_of(m),
                StationKind::Analyzer | StationKind::Panel | StationKind::Console
            );
            if self.machines[m].user == Some(id) && !alone {
                self.release(m);
            }
        }
        let lies = (self.people.iter()).find(|other| other.id == id).copied();
        let lies = lies.unwrap_or(*person);
        let worker = &mut self.workers[victim];
        worker.dead = true;
        worker.screen = false;
        worker.hold = None;
        worker.carry = None;
        worker.hint.clear();
        worker.progress = None;
        let things: Vec<u16> = (worker.slots.iter().copied().flatten())
            .chain(worker.arms)
            .collect();
        for item in things {
            self.put_down(victim, item, &lies);
        }
        self.downs.push(id);
    }

    /// Hit by the serum since the last call.
    pub fn take_downs(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.downs)
    }

    /// Seconds in which nobody can be struck yet.
    pub fn truce(&self) -> Option<u8> {
        let left = TRUCE_TICKS.saturating_sub(self.age);
        (self.day >= day::DAYS && left > 0).then(|| left.div_ceil(TICKS_PER_SECOND) as u8)
    }

    /// It hit an employee today.
    pub fn mistaken(&self) -> bool {
        let dead = |worker: &Worker| worker.dead && worker.rights.employee();
        self.workers.iter().any(dead)
    }

    pub fn cured(&self) -> bool {
        self.serum.is_some_and(|serum| serum.cured())
    }
}
