use super::*;
use doppely::day::{DAYS, ESCAPE_DAY, SINGLE_DAY};

/// Both kinds of messages to somebody struck down.
pub(super) type Leaving = (
    &'static mut MessageSender<LobbyReply>,
    &'static mut MessageSender<doppely::work::Worklist>,
);

#[derive(Resource, Default)]
pub(super) struct Session {
    members: Vec<(Entity, u32)>,
    next_id: u32,
    host: Option<u32>,
    /// A match is running, the pauses between its days included.
    playing: bool,
    /// The doppelganger, from the morning of [`ESCAPE_DAY`] on.
    chosen: Option<u32>,
    mode: Mode,
    /// A match is a week.
    week: bool,
    /// Present day of it, and the one that begins as soon as the last one is cleared away.
    day: u8,
    dawn: Option<u8>,
    /// Decides the temper of the AI for the whole match.
    seed: u64,
    /// Development only: this day comes next.
    tomorrow: Option<u8>,
    /// Number of the doppelganger nobody plays (D25); it is no member.
    ai: Option<u32>,
    /// The day is over, the host may lead everybody on.
    over: bool,
    /// It was the last one: on means back to the lobby.
    last: bool,
    /// Map generation the started match is bound to; never changes afterwards.
    generation: Option<u32>,
}

impl Session {
    pub(super) fn new(week: bool) -> Self {
        Self { week, ..default() }
    }

    pub(super) fn is_doppelganger(&self, id: u32) -> bool {
        self.chosen == Some(id)
    }

    pub(super) fn is_playing(&self) -> bool {
        self.playing
    }

    #[cfg(test)]
    pub(super) fn with_doppelganger(id: u32) -> Self {
        Self {
            chosen: Some(id),
            playing: true,
            ..default()
        }
    }

    /// Authorization is based on the actual connection, not a claimed player number.
    pub(super) fn spectator_host(&self, dev: bool, entity: Entity) -> Option<u32> {
        if !dev || !self.playing || self.over || self.dawn.is_some() {
            return None;
        }
        self.members
            .iter()
            .find_map(|&(e, id)| (e == entity && Some(id) == self.host).then_some(id))
    }

    fn join(&mut self, entity: Entity) -> Result<u32, Refusal> {
        if self.playing {
            return Err(Refusal::InProgress);
        }
        if self.members.len() >= MAX_PLAYERS {
            return Err(Refusal::Full);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.members.push((entity, id));
        self.host.get_or_insert(id);
        Ok(id)
    }

    fn prune(&mut self, connected: impl Fn(Entity) -> bool) {
        self.members.retain(|(e, _)| connected(*e));
        if !self.playing {
            self.host = self.members.first().map(|&(_, id)| id);
            if self.members.is_empty() {
                self.mode = Mode::default();
            }
        } else if !self.members.iter().any(|&(_, id)| Some(id) == self.host) {
            self.host = None;
            self.inherit();
        }
    }

    /// The day is over.
    fn next(&mut self) -> u8 {
        let next = self.tomorrow.take().unwrap_or(self.day + 1);
        next.min(DAYS)
    }

    fn end(&mut self, last: bool) {
        self.over = true;
        self.last = last;
        self.inherit();
    }

    /// After the day somebody has to be able to begin the next match.
    fn inherit(&mut self) {
        if self.over && self.host.is_none() {
            self.host = self.members.first().map(|&(_, id)| id);
        }
    }

    /// Morning of a day. The doppelganger is drawn when it comes out of its capsule; should it
    /// have left since, the AI takes its place.
    fn morning(&mut self, day: u8, rng: &mut impl rand::Rng) {
        self.day = day;
        self.dawn = None;
        self.over = false;
        if day < ESCAPE_DAY {
            return;
        }
        let here = |id| self.ai == Some(id) || self.members.iter().any(|&(_, m)| m == id);
        let gone = self.chosen.is_some_and(|id| !here(id));
        if gone || (self.chosen.is_none() && self.mode == Mode::Model) {
            self.next_id += 1;
            self.ai = Some(self.next_id);
            self.chosen = self.ai;
        } else if self.chosen.is_none() && !self.members.is_empty() {
            self.chosen = Some(self.members[rng.random_range(0..self.members.len())].1);
        }
    }

    /// Back to the lobby with everybody who is here. Nothing of the match stays.
    fn reopen(&mut self) {
        self.playing = false;
        self.chosen = None;
        self.dawn = None;
        self.tomorrow = None;
        self.ai = None;
        self.generation = None;
        self.over = false;
        self.last = false;
        self.host = self.members.first().map(|&(_, id)| id);
        if self.members.is_empty() {
            self.mode = Mode::default();
        }
    }

    fn apply(
        &mut self,
        actor: Entity,
        cmd: LobbyCommand,
        ready: Option<u32>,
        rng: &mut impl rand::Rng,
    ) -> Result<(), Refusal> {
        let host = self.host.is_some()
            && self
                .members
                .iter()
                .any(|&(e, id)| e == actor && Some(id) == self.host);
        if self.playing {
            if !(self.over && cmd == LobbyCommand::Again) {
                return Err(Refusal::InProgress);
            }
            if !host {
                return Err(Refusal::HostOnly);
            }
            if self.last {
                self.reopen();
            } else {
                self.dawn = Some(self.next());
            }
            return Ok(());
        }
        if !host {
            return Err(Refusal::HostOnly);
        }
        match cmd {
            // Everybody is there already.
            LobbyCommand::Again => {}
            LobbyCommand::Select(mode) => self.mode = mode,
            LobbyCommand::Week(week) => self.week = week,
            LobbyCommand::Start => {
                // The AI takes a place of its own.
                let bodies = self.members.len() + usize::from(self.mode == Mode::Model);
                if bodies < MIN_PLAYERS {
                    return Err(Refusal::NotEnoughPlayers);
                }
                if bodies > MAX_PLAYERS {
                    return Err(Refusal::Full);
                }
                let Some(generation) = ready else {
                    return Err(Refusal::MapPending);
                };
                self.generation = Some(generation);
                self.playing = true;
                self.seed = rng.random();
                self.dawn = Some(if self.week { 1 } else { SINGLE_DAY });
            }
        }
        Ok(())
    }
}

#[derive(Resource, Default)]
pub(super) struct Admissions(Vec<Entity>);

pub(super) fn connected(
    trigger: On<Add<Connected>>,
    links: Query<(), With<ClientOf>>,
    mut waiting: ResMut<Admissions>,
) {
    if links.contains(trigger.entity) {
        waiting.0.push(trigger.entity);
    }
}

#[derive(Component)]
pub(super) struct Rejected(Timer);

type ActivePeer = (With<ClientOf>, With<Connected>);

pub(super) fn maintain(
    mut session: ResMut<Session>,
    mut waiting: ResMut<Admissions>,
    mut commands: Commands,
    mut links: Query<&mut MessageSender<LobbyReply>, ActivePeer>,
    mut rejected: Query<(Entity, &mut Rejected)>,
    time: Res<Time>,
) {
    if session.members.iter().any(|m| !links.contains(m.0)) {
        session.prune(|e| links.contains(e));
    }
    for e in waiting.0.drain(..) {
        let Ok(mut sender) = links.get_mut(e) else {
            continue;
        };
        let reply = match session.join(e) {
            Ok(id) => {
                commands.entity(e).insert(ReplicationSender);
                LobbyReply::Welcome(id)
            }
            Err(reason) => {
                commands
                    .entity(e)
                    .insert(Rejected(Timer::from_seconds(2., TimerMode::Once)));
                LobbyReply::Denied(reason)
            }
        };
        sender.send::<LobbyChannel>(reply);
    }
    for (entity, mut deadline) in &mut rejected {
        if deadline.0.tick(time.delta()).just_finished() {
            commands.entity(entity).despawn();
        }
    }
}

/// Lives as long as the match: bodies, things, the clock.
#[derive(Component)]
pub(super) struct MatchThing;

#[derive(Resource)]
pub(super) struct Console {
    pub dev: bool,
    pub start: bool,
    /// Where to move the clock of the day, minutes since its start.
    pub clock: Option<u16>,
    /// Day of the week to go to.
    pub day: Option<u8>,
    /// No fine ends a week.
    pub endless: bool,
}

#[allow(
    clippy::too_many_arguments,
    reason = "the whole match begins and ends here"
)]
pub(super) fn update(
    mut session: ResMut<Session>,
    mut console: ResMut<Console>,
    map: Res<map::MatchMap>,
    mut requests: Query<(Entity, &mut MessageReceiver<LobbyCommand>), ActivePeer>,
    mut senders: Query<&mut MessageSender<LobbyReply>, With<ClientOf>>,
    mut lobby: Single<(&mut LobbyInfo, &mut ServerState)>,
    mut work: ResMut<work::Work>,
    things: Query<Entity, With<MatchThing>>,
    mut commands: Commands,
) {
    let mut ready = map.ready_generation();
    let mut status = map.status();
    let mut rng = rand::rng();
    for (e, mut rx) in &mut requests {
        if !session.members.iter().any(|m| m.0 == e) {
            continue;
        }
        for command in rx.receive() {
            let reply = match session.apply(e, command, ready, &mut rng) {
                Ok(()) => {
                    if command == LobbyCommand::Again {
                        // The next match waits for a map of its own.
                        ready = None;
                    }
                    LobbyReply::Accepted
                }
                Err(reason) => LobbyReply::Refused(reason),
            };
            if let Ok(mut tx) = senders.get_mut(e) {
                tx.send::<LobbyChannel>(reply);
            }
        }
    }
    if std::mem::take(&mut console.start) && console.dev {
        let result = session
            .members
            .first()
            .map(|m| m.0)
            .ok_or(Refusal::NotEnoughPlayers)
            .and_then(|host| session.apply(host, LobbyCommand::Start, ready, &mut rng));
        println!("DEV start: {result:?}");
    }
    let (info, state) = &mut *lobby;
    // Everybody has left: the next ones find an open lobby.
    if session.playing && session.members.is_empty() {
        session.reopen();
    }
    if !session.playing && **state != ServerState::Lobby {
        for thing in &things {
            commands.entity(thing).despawn();
        }
        *work = default();
        commands.queue(map::dispose_match_map);
        status = MapStatus::Pending;
        **state = ServerState::Lobby;
        info!("The lobby is open again");
    }
    if console.dev
        && let Some(day) = console.bypass_change_detection().day.take()
    {
        println!("DEV day: {}", session.playing && session.week);
        if session.playing && session.week {
            work.skip_day();
            session.tomorrow = Some(day);
        }
    }
    if session.dawn.is_none() && !session.last && work.rested() {
        session.dawn = Some(session.next());
    }
    if session.dawn.is_some() && !things.is_empty() {
        // First everything of the last day goes, in the next update the new one comes: bodies
        // that leave must not take anybody out of the new shift.
        for thing in &things {
            commands.entity(thing).despawn();
        }
        work.clear();
    } else if let Some(day) = session.dawn {
        if **state == ServerState::Lobby {
            *work = work::Work::new_week(!session.week, console.dev && console.endless);
        }
        session.morning(day, &mut rng);
        let chosen = session.chosen;
        for &(entity, id) in &session.members {
            let role = if work.lost(id) {
                Role::Observer
            } else if Some(id) == chosen {
                Role::Doppelganger
            } else {
                Role::Employee
            };
            if let Ok(mut tx) = senders.get_mut(entity) {
                tx.send::<LobbyChannel>(LobbyReply::Assigned(role));
            }
        }
        if let Some(map) = map.published() {
            characters::spawn(
                &mut commands,
                &map.world,
                &session.members,
                session.ai,
                |id| work.lost(id),
                |yaw, pitch| npc::brain::Brain::of_day(session.seed, day, yaw, pitch),
                &mut rng,
            );
            let employees: Vec<u32> = (session.members.iter())
                .map(|&(_, id)| id)
                .filter(|&id| Some(id) != chosen && !work.lost(id))
                .collect();
            work.begin(&mut commands, &map.world, day, &employees, chosen, &mut rng);
        }
        **state = ServerState::InGame { day };
        info!(
            "Day {day} begins: map generation={}",
            session.generation.unwrap_or_default()
        );
    }
    if console.dev
        && let Some(minute) = console.bypass_change_detection().clock.take()
    {
        println!("DEV clock: {}", work.skip_to(minute));
    }
    if matches!(**state, ServerState::InGame { .. }) && work.over() {
        **state = ServerState::Ended;
        session.end(work.last());
    }
    if session.is_changed() || info.map != status || info.dev_spectator != console.dev {
        info.set_if_neq(LobbyInfo {
            dev_spectator: console.dev,
            players: session.members.iter().map(|m| m.1).collect(),
            host: session.host,
            mode: session.mode,
            week: session.week,
            map: status,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};
    fn lobby(n: u32) -> Session {
        let mut s = Session::default();
        for i in 1..=n {
            assert_eq!(s.join(Entity::from_bits(i.into())), Ok(i));
        }
        s
    }
    #[test]
    fn roster_contains_only_public_fields() {
        let info = LobbyInfo {
            dev_spectator: false,
            players: vec![7, 11, 13, 14],
            host: Some(7),
            mode: Mode::Human,
            week: true,
            map: MapStatus::Ready,
        };
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            serde_json::json!({
                 "players":[7,11,13,14],"host":7,"mode":"Human","week":true,"map":"Ready","dev_spectator":false
            })
        );
    }

    #[test]
    fn spectator_is_only_the_active_dev_host() {
        let mut s = lobby(4);
        let host = s.members[0].0;
        let other = s.members[1].0;
        assert_eq!(s.spectator_host(true, host), None);
        s.playing = true;
        assert_eq!(s.spectator_host(true, host), Some(1));
        assert_eq!(s.spectator_host(false, host), None);
        assert_eq!(s.spectator_host(true, other), None);
        s.over = true;
        assert_eq!(s.spectator_host(true, host), None);
    }

    #[test]
    fn admission_and_permissions() {
        let mut rng = StdRng::seed_from_u64(42);
        let mut s = lobby(8);
        let host = s.members[0].0;
        let other = s.members[1].0;
        assert_eq!(s.join(Entity::from_bits(9)), Err(Refusal::Full));
        assert_eq!(
            s.apply(other, LobbyCommand::Start, Some(1), &mut rng),
            Err(Refusal::HostOnly)
        );
        // Eight people leave no place for the AI.
        assert_eq!(
            s.apply(host, LobbyCommand::Select(Mode::Model), Some(1), &mut rng),
            Ok(())
        );
        assert_eq!(
            s.apply(host, LobbyCommand::Start, Some(1), &mut rng),
            Err(Refusal::Full)
        );
        s.apply(host, LobbyCommand::Select(Mode::Human), Some(1), &mut rng)
            .unwrap();
        assert_eq!(
            s.apply(host, LobbyCommand::Start, None, &mut rng),
            Err(Refusal::MapPending)
        );
        assert!(!s.playing);
        s.prune(|e| e != host);
        assert_eq!(s.host, Some(2));
        s.prune(|_| false);
        assert_eq!(s.host, None);
    }
    #[test]
    fn minimum_and_departure_before_start() {
        let mut rng = StdRng::seed_from_u64(0);
        let mut s = lobby(4);
        let host = s.members[0].0;
        for n in (1..=3).rev() {
            let removed = s.members[n].0;
            s.prune(|e| e != removed);
            assert_eq!(
                s.apply(host, LobbyCommand::Start, Some(1), &mut rng),
                Err(Refusal::NotEnoughPlayers)
            );
        }
    }
    #[test]
    fn one_draw_including_host() {
        let mut rng = StdRng::seed_from_u64(49);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..128 {
            let mut s = lobby(4);
            let host = s.members[0].0;
            s.apply(host, LobbyCommand::Start, Some(1), &mut rng)
                .unwrap();
            s.morning(s.dawn.unwrap(), &mut rng);
            let chosen = s.chosen.unwrap();
            seen.insert(chosen);
            assert_eq!(
                s.apply(host, LobbyCommand::Start, Some(1), &mut rng),
                Err(Refusal::InProgress)
            );
            s.prune(|e| e != host);
            assert_eq!(s.chosen, Some(chosen));
            assert_eq!(s.host, None);
            assert_eq!(s.join(host), Err(Refusal::InProgress));
        }
        assert_eq!(seen, std::collections::HashSet::from([1, 2, 3, 4]));
    }

    #[test]
    fn the_ai_takes_a_place_of_its_own() {
        let mut rng = StdRng::seed_from_u64(1);
        for people in 1..=8 {
            let mut s = lobby(people);
            let host = s.members[0].0;
            s.apply(host, LobbyCommand::Select(Mode::Model), Some(1), &mut rng)
                .unwrap();
            let started = s.apply(host, LobbyCommand::Start, Some(1), &mut rng);
            let expected = match people {
                ..3 => Err(Refusal::NotEnoughPlayers),
                3..=7 => Ok(()),
                _ => Err(Refusal::Full),
            };
            assert_eq!(started, expected, "{people} people");
            if started.is_ok() {
                s.morning(SINGLE_DAY, &mut rng);
                assert_eq!((s.ai, s.chosen), (Some(people + 1), Some(people + 1)));
                assert!(s.members.iter().all(|&(_, id)| !s.is_doppelganger(id)));
            }
        }
    }

    #[test]
    fn a_rematch_begins_with_nothing_of_the_match_before() {
        let mut rng = StdRng::seed_from_u64(1);
        let mut s = lobby(6);
        let (host, other, third) = (s.members[0].0, s.members[1].0, s.members[2].0);
        s.apply(host, LobbyCommand::Select(Mode::Model), Some(1), &mut rng)
            .unwrap();
        s.apply(host, LobbyCommand::Start, Some(1), &mut rng)
            .unwrap();
        s.morning(SINGLE_DAY, &mut rng);
        let mut again = |s: &mut Session, by| s.apply(by, LobbyCommand::Again, Some(1), &mut rng);
        assert_eq!(again(&mut s, host), Err(Refusal::InProgress));
        s.prune(|e| e != host);
        assert_eq!(s.host, None);
        s.end(true);
        // The host left during the match: the next one leads.
        assert_eq!(s.host, Some(2));
        assert_eq!(again(&mut s, third), Err(Refusal::HostOnly));
        s.prune(|e| e != other);
        assert_eq!(s.host, Some(3));
        assert_eq!(again(&mut s, third), Ok(()));
        assert_eq!(
            (s.playing, s.chosen, s.ai, s.generation, s.over),
            (false, None, None, None, false)
        );
        assert_eq!((s.mode, s.members.len()), (Mode::Model, 4));
        assert_eq!(
            s.join(Entity::from_bits(20)),
            Ok(8),
            "numbers are not used twice"
        );
    }

    #[test]
    fn nobody_is_the_doppelganger_before_the_third_day() {
        for seed in 0..32 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut s = lobby(5);
            s.week = true;
            let host = s.members[0].0;
            s.apply(host, LobbyCommand::Start, Some(1), &mut rng)
                .unwrap();
            assert_eq!(s.dawn, Some(1));
            for day in 1..ESCAPE_DAY {
                s.morning(day, &mut rng);
                assert_eq!((s.chosen, s.ai), (None, None));
                s.end(false);
                s.apply(host, LobbyCommand::Again, Some(1), &mut rng)
                    .unwrap();
                assert_eq!((s.playing, s.dawn), (true, Some(day + 1)));
            }
            s.morning(3, &mut rng);
            let first = s.chosen.unwrap();
            assert!(s.ai.is_none() && (1..=5).contains(&first));
            s.morning(4, &mut rng);
            assert_eq!(s.chosen, Some(first), "one for the whole week");
            // It leaves: the AI goes on from the next morning, for the rest of the week.
            let link = s.members.iter().find(|m| m.1 == first).unwrap().0;
            s.prune(|e| e != link);
            assert_eq!((s.chosen, s.ai), (Some(first), None));
            for day in 5..=7 {
                s.morning(day, &mut rng);
                assert_eq!((s.chosen, s.ai), (Some(6), Some(6)));
            }
        }
    }

    #[test]
    fn the_ai_waits_in_its_capsule() {
        let mut rng = StdRng::seed_from_u64(2);
        let mut s = lobby(3);
        (s.week, s.mode) = (true, Mode::Model);
        let host = s.members[0].0;
        s.apply(host, LobbyCommand::Start, Some(1), &mut rng)
            .unwrap();
        for day in 1..=7 {
            s.morning(day, &mut rng);
            assert_eq!(s.ai, (day >= ESCAPE_DAY).then_some(4));
        }
    }

    #[test]
    fn start_binds_the_ready_map_generation() {
        let mut rng = StdRng::seed_from_u64(3);
        let mut s = lobby(4);
        let host = s.members[0].0;
        assert_eq!(
            s.apply(host, LobbyCommand::Start, None, &mut rng),
            Err(Refusal::MapPending)
        );
        assert_eq!(s.generation, None);
        s.apply(host, LobbyCommand::Start, Some(5), &mut rng)
            .unwrap();
        assert_eq!(s.generation, Some(5));
        // Later departures and a repeated start leave the binding alone.
        s.prune(|e| e != host);
        assert_eq!(
            s.apply(s.members[0].0, LobbyCommand::Start, Some(6), &mut rng),
            Err(Refusal::InProgress)
        );
        assert_eq!(s.generation, Some(5));
    }
}
