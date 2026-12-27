//! Stage 6: the working day — its clock, the quota and what comes of it.
//!
//! The server alone counts the time and the points. Everybody receives [`Day`]: the clock and
//! what the team has reached. What one employee has reached is told to that employee only, in
//! [`crate::work::Worklist`]: a table of names would lack the observer and give the role away.
//!
//! Since stage 9 a match is a week of such days (D28). What differs between them is one table:
//! [`quota`] and [`power`]. The fine of the team and everybody's funds are kept from day to day.
//!
//! Numbers are temporary (D07, D20, D21, D28) and live here.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::serum::Ending;
use crate::work::TICKS_PER_SECOND;

/// Days of a week.
pub const DAYS: u8 = 7;
/// The day a match of one day is.
pub const SINGLE_DAY: u8 = 4;
/// In the morning of this one the capsule is broken and the doppelganger is among the people.
pub const ESCAPE_DAY: u8 = 3;
/// The results stay for this long, then the next day begins, seconds.
pub const BREAK_SECONDS: u8 = 20;
/// Minutes after midnight when the clock starts.
pub const OPENS: u16 = 9 * 60;
/// Work until 20:30, counted from the start.
pub const WORK_MINUTES: u16 = 11 * 60 + 30;
/// 21:00.
pub const DAY_MINUTES: u16 = 12 * 60;
/// A minute of the game is a second of the player (D07).
pub const TICKS_PER_MINUTE: u32 = TICKS_PER_SECOND;

/// Points one employee has to reach on this day. The first and the last have no quota.
pub const fn quota(day: u8) -> u16 {
    match day {
        2 => 35,
        3 => 45,
        4 => 55,
        5 => 65,
        6 => 85,
        _ => 0,
    }
}

/// How much the doppelganger may do on this day: every level adds to those below.
/// 0 — small things off a shelf; 1 — everything that lies about; 2 — [`crate::work`] of others
/// is spoiled; 3 — the generators; 4 — people. `None` while it is in the capsule.
pub const fn power(day: u8) -> Option<u8> {
    if day < ESCAPE_DAY {
        None
    } else {
        Some(day - ESCAPE_DAY)
    }
}

/// Fine of the team for every compulsory task of the first day that is not confirmed.
pub const MISSED_FINE: u16 = 10;
/// Fine of the team for everybody who is not in the barracks at 21:00.
pub const LATE_FINE: u16 = 5;
/// A fine like this, of all days together, ends the week.
pub const FATAL_FINE: u16 = 100;
/// Lab funds for the own quota, and for every task confirmed after it.
pub const QUOTA_FUNDS: u16 = 5;
pub const EXTRA_FUNDS: u16 = 1;
/// For everybody who helped to bring the electricity back.
pub const REPAIR_FUNDS: u16 = 3;

/// The day as everybody knows it.
#[derive(
    Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect,
)]
pub struct Day {
    /// Day of the week, from 1.
    pub number: u8,
    /// Minutes since [`OPENS`].
    pub minute: u16,
    /// Confirmed points of all employees, those who left included.
    pub points: u16,
    pub quota: u16,
    /// Fine of the days before.
    pub fine: u16,
    /// There is no electricity; per cent of the repair done.
    pub repair: Option<u8>,
    /// Known from 21:00 on.
    pub result: Option<TeamResult>,
    /// Seconds until the next day; `None` after the last one and while a day is running.
    pub next: Option<u8>,
    /// Seconds until the doppelganger may strike, in the morning of the last day.
    pub truce: Option<u8>,
    /// The serum hit an employee today. Told in the evening.
    pub mistaken: bool,
    /// The match is over.
    pub ending: Option<Ending>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Work,
    /// The last half hour: time to come back.
    Return,
    Over,
}

impl Phase {
    pub fn of(minute: u16) -> Self {
        match minute {
            0..WORK_MINUTES => Self::Work,
            WORK_MINUTES..DAY_MINUTES => Self::Return,
            _ => Self::Over,
        }
    }
}

/// `HH:MM`.
pub fn clock(minute: u16) -> String {
    let now = OPENS + minute;
    format!("{:02}:{:02}", now / 60, now % 60)
}

/// Minutes since [`OPENS`] of a time like `20:30`, if it belongs to the day.
pub fn parse_clock(text: &str) -> Option<u16> {
    let (hours, minutes) = text.split_once(':')?;
    let (hours, minutes): (u16, u16) = (hours.parse().ok()?, minutes.parse().ok()?);
    let minute = (hours.checked_mul(60)?.checked_add(minutes)?).checked_sub(OPENS)?;
    (minutes < 60 && minute <= DAY_MINUTES).then_some(minute)
}

/// Time of the running day, on the server.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    ticks: u32,
}

impl Clock {
    pub fn minute(self) -> u16 {
        (self.ticks / TICKS_PER_MINUTE).min(DAY_MINUTES as u32) as u16
    }

    pub fn phase(self) -> Phase {
        Phase::of(self.minute())
    }

    /// One tick of the server. Nothing after the end.
    pub fn advance(&mut self) {
        if self.phase() != Phase::Over {
            self.ticks += 1;
        }
    }

    /// Development only: jumps forward, never back. The last tick before 21:00 at most, so the
    /// day ends the same way as always.
    pub fn skip_to(&mut self, minute: u16) -> bool {
        let last = DAY_MINUTES as u32 * TICKS_PER_MINUTE - 1;
        let ticks = (minute as u32 * TICKS_PER_MINUTE).min(last);
        let forward = ticks > self.ticks;
        if forward {
            self.ticks = ticks;
        }
        forward
    }
}

/// What the day came to, for everybody.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub struct TeamResult {
    pub quota: u16,
    pub points: u16,
    /// Points missing to the quota.
    pub short: u16,
    /// How many were not in the barracks. Never who.
    pub late: u16,
    /// Compulsory tasks nobody confirmed.
    pub missed: u16,
    pub fine: u16,
}

impl TeamResult {
    pub fn new(quota: u16, points: u16, late: u16, missed: u16) -> Self {
        let short = quota.saturating_sub(points);
        Self {
            quota,
            points,
            short,
            late,
            missed,
            fine: short + late * LATE_FINE + missed * MISSED_FINE,
        }
    }
}

/// What the day came to for one employee, told to nobody else.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnResult {
    pub points: u16,
    pub met: bool,
    pub in_time: bool,
    /// Of this day, and of the whole week so far.
    pub funds: u16,
    pub total: u16,
}

impl OwnResult {
    /// `extra` — tasks confirmed after the quota had been reached, `repairs` — times the
    /// electricity was brought back with this one's help, `before` — funds of the days before.
    /// A day without a quota pays nothing for it.
    pub fn new(
        points: u16,
        quota: u16,
        extra: u16,
        repairs: u16,
        in_time: bool,
        before: u16,
    ) -> Self {
        let met = quota > 0 && points >= quota;
        let work = if met {
            QUOTA_FUNDS + extra * EXTRA_FUNDS
        } else {
            0
        };
        let funds = work + repairs * REPAIR_FUNDS;
        Self {
            points,
            met,
            in_time,
            funds,
            total: before + funds,
        }
    }
}

/// What keeps a character from running or walking. Everybody sees it: the screen glows in front
/// of whoever looks at it. Predicted like [`crate::work::Hands`].
#[derive(
    Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect,
)]
pub struct Stance {
    /// The arm with the screen of the device (MID) is up.
    pub screen: bool,
    /// The day is over.
    pub still: bool,
    /// The suit is torn: another blow and its wearer is out.
    pub torn: bool,
    /// Hit by the serum: the body lies there until the evening. Whose it was nobody sees.
    pub down: bool,
    /// Grows with every blow this body strikes; the arm of the model follows it.
    pub blows: u8,
    /// What the hands are busy with while E is held.
    pub doing: Doing,
    /// Grow with every short use of a workplace and with everything taken off the floor or put
    /// on it: the model reaches out or squats once for each.
    pub presses: u8,
    pub grabs: u8,
}

/// Work with the hands that lasts. The same for everybody, whatever comes of it (D05).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Doing {
    #[default]
    Nothing,
    Work,
    Inject,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_takes_twelve_minutes() {
        let mut clock = Clock::default();
        assert_eq!(super::clock(clock.minute()), "09:00");
        let mut changes = Vec::new();
        let mut phase = clock.phase();
        for tick in 1..=50_000 {
            clock.advance();
            if clock.phase() != phase {
                phase = clock.phase();
                changes.push((tick, phase));
            }
        }
        // 20:30 and 21:00 to the tick, and the clock stays there.
        assert_eq!(
            changes,
            [(690 * 60, Phase::Return), (720 * 60, Phase::Over)]
        );
        assert_eq!(super::clock(clock.minute()), "21:00");
    }

    #[test]
    fn bounds_belong_to_the_later_phase() {
        let mut clock = Clock::default();
        assert!(clock.skip_to(689));
        assert_eq!(clock.phase(), Phase::Work);
        for _ in 0..59 {
            clock.advance();
        }
        assert_eq!(clock.phase(), Phase::Work);
        clock.advance();
        assert_eq!((clock.minute(), clock.phase()), (690, Phase::Return));
    }

    #[test]
    fn the_clock_only_jumps_forward_and_never_over_the_end() {
        let mut clock = Clock::default();
        assert!(clock.skip_to(600));
        assert!(!clock.skip_to(599));
        assert_eq!(clock.minute(), 600);
        assert!(clock.skip_to(DAY_MINUTES));
        assert_eq!(clock.phase(), Phase::Return);
        clock.advance();
        assert_eq!(clock.phase(), Phase::Over);
        assert!(!clock.skip_to(DAY_MINUTES));
    }

    #[test]
    fn times_are_read_strictly() {
        assert_eq!(parse_clock("09:00"), Some(0));
        assert_eq!(parse_clock("20:30"), Some(WORK_MINUTES));
        assert_eq!(parse_clock("21:00"), Some(DAY_MINUTES));
        for wrong in [
            "", "20", "21:01", "08:59", "20:60", "x:y", "-1:00", "9999:00",
        ] {
            assert_eq!(parse_clock(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_fine_is_the_missing_points_and_the_late() {
        let met = TeamResult::new(165, 180, 0, 0);
        assert_eq!((met.short, met.fine), (0, 0));
        let exact = TeamResult::new(165, 165, 0, 0);
        assert_eq!((exact.short, exact.fine), (0, 0));
        let failed = TeamResult::new(165, 100, 2, 0);
        assert_eq!((failed.short, failed.late, failed.fine), (65, 2, 75));
        // Points above the quota do not pay for the late.
        assert_eq!(TeamResult::new(55, 90, 1, 0).fine, LATE_FINE);
        assert_eq!(TeamResult::new(0, 0, 0, 0).fine, 0);
    }

    #[test]
    fn funds_are_for_the_own_quota() {
        assert_eq!(OwnResult::new(54, 55, 0, 0, true, 0).funds, 0);
        assert!(!OwnResult::new(54, 55, 0, 0, true, 0).met);
        assert_eq!(OwnResult::new(55, 55, 0, 0, false, 0).funds, 5);
        assert_eq!(OwnResult::new(90, 55, 2, 0, true, 0).funds, 7);
        // Repairs are paid whatever the quota, and everything adds up.
        let own = OwnResult::new(10, 55, 0, 2, true, 9);
        assert_eq!((own.met, own.funds, own.total), (false, 6, 15));
        assert_eq!(OwnResult::new(40, 0, 0, 0, true, 0).funds, 0);
    }

    #[test]
    fn a_week_grows_harder() {
        assert_eq!(
            (1..=DAYS).map(quota).collect::<Vec<_>>(),
            [0, 35, 45, 55, 65, 85, 0]
        );
        let powers: Vec<_> = (1..=DAYS).map(power).collect();
        assert_eq!(
            powers,
            [None, None, Some(0), Some(1), Some(2), Some(3), Some(4)]
        );
        assert_eq!(TeamResult::new(0, 40, 1, 3).fine, 35);
    }
}
