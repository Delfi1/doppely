//! Stage 10: the serum — the common work of a week — and how a match ends (D29).
//!
//! The serum is made in four steps, one more on every day from the second to the fifth. Any
//! employee may do them; each fills a flask in the rack in the laboratory, which everybody sees.
//! The centrifuge makes the only dose of the week out of the four. The injector carries it.
//!
//! Every rule is the server's (src/server/work/shift/serum.rs). Whom the serum hit is known to
//! nobody until the evening, and who the doppelganger was until the match is over.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::day::{DAYS, FATAL_FINE};
use crate::map::stations::room;
use crate::work::{Sign, TICKS_PER_SECOND};

/// Steps before the centrifuge, a flask for each.
pub const STEPS: u8 = 4;
/// The last day on which anything of it can be made.
pub const LAST_DAY: u8 = DAYS - 1;
/// Putting one flask into the centrifuge: E is held.
pub const LOAD_TICKS: u32 = TICKS_PER_SECOND;
/// The centrifuge runs this long. It stands without electricity, nothing is lost.
pub const SPIN_TICKS: u32 = 45 * TICKS_PER_SECOND;
/// The needle has to be on the mark this long in all,
pub const STEADY_TICKS: u32 = 8 * TICKS_PER_SECOND;
/// climbs this much a second while E is held and falls as fast when it is not, per cent,
pub const NEEDLE_SPEED: f32 = 24.0;
/// and may be this far from the middle of the mark.
pub const NEEDLE_MARGIN: u8 = 12;
/// E is held this long to inject the serum.
pub const INJECT_TICKS: u32 = 3 * TICKS_PER_SECOND / 2;
/// Nobody can be struck for this long in the morning of the last day.
pub const TRUCE_TICKS: u32 = 30 * TICKS_PER_SECOND;

/// How many steps may have been done by the evening of this day.
pub const fn open(day: u8) -> u8 {
    if day == 0 {
        return 0;
    }
    if day - 1 < STEPS { day - 1 } else { STEPS }
}

/// How far the common work is, for the employees.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chain {
    /// Flasks filled so far.
    pub done: u8,
    pub step: ChainStep,
}

/// What comes next in it. Seen from one employee: only the things in the own hands differ.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainStep {
    /// The first day: what the week is about.
    Goal,
    /// Everything of today is done.
    Tomorrow,
    TakeProbe,
    BringProbe,
    /// The second step: from the rack into an analyser.
    TakeFlask,
    Analyse,
    Analysing,
    /// The analyser at this station waits for it.
    Reagent {
        sign: Sign,
        desk: u8,
    },
    Fill,
    Steady,
    Load,
    /// Runs, or waits for electricity.
    Spin,
    /// The dose waits for the injector; the room it lies in, 0 — somebody carries it.
    Injector {
        room: u8,
    },
    /// The injector is in the own hands and has to be filled.
    Draw,
    /// The injector is full.
    Loaded {
        room: u8,
    },
    /// It is full and in the own hands.
    Inject,
    Spent,
    /// Not made in time.
    Late,
}

impl ChainStep {
    pub fn text(self) -> String {
        let name = room::name;
        let place = |room: u8| match room {
            0 => "somebody carries it".into(),
            room => format!("it lies in {}", name(room)),
        };
        match self {
            Self::Goal => {
                "One creature is held here. On day 3 it will escape and look like one of \
                you. Make the serum together: a step a day from tomorrow on, then find the \
                creature and inject it by the end of day 6"
                    .into()
            }
            Self::Tomorrow => "Everything for today is done, the next step is tomorrow".into(),
            Self::TakeProbe => format!(
                "Take a probe at the capsule in {} and bring it to the serum rack",
                name(room::CONTAINMENT)
            ),
            Self::BringProbe => {
                format!(
                    "Put the probe into the serum rack in {}",
                    name(room::LABORATORY)
                )
            }
            Self::TakeFlask => {
                format!(
                    "Take the probe from the serum rack in {}",
                    name(room::LABORATORY)
                )
            }
            Self::Analyse => "Put the probe into a free analyser".into(),
            Self::Analysing => "The probe is being analysed".into(),
            Self::Reagent { sign, .. } => {
                format!(
                    "Put the {} reagent into the analyser with the probe",
                    sign.text()
                )
            }
            Self::Fill => "Serum rack: hold E to pour the base up to the line, not over it".into(),
            Self::Steady => {
                "Serum rack: press E, then hold and release it to keep the needle on the mark"
                    .into()
            }
            Self::Load => "Put the four flasks into the centrifuge: hold E".into(),
            Self::Spin => "The centrifuge is at work, it needs electricity".into(),
            Self::Injector { room } => {
                format!(
                    "The dose is ready. Bring the injector to the centrifuge: {}",
                    place(room)
                )
            }
            Self::Draw => "Fill the injector at the centrifuge".into(),
            Self::Loaded { room } => {
                format!(
                    "The injector is full: {}. Find the doppelganger",
                    place(room)
                )
            }
            Self::Inject => {
                "Find the doppelganger, come close and hold E. A mistake kills a colleague".into()
            }
            Self::Spent => "The serum has been used, there is no more of it".into(),
            Self::Late => "It is too late to make the serum".into(),
        }
    }
}

/// How a match ended.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
pub enum Outcome {
    /// The doppelganger is dead, the door of the bunker is open.
    Victory,
    /// Killed on the last day: the people are saved, the creature got out.
    Escaped,
    /// The fine reached its limit: the bunker was blown up.
    Exploded,
    /// Nobody is left of the employees.
    Perished,
    /// The last day ended without the serum.
    Overrun,
}

/// All that decides about the end of a match.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    pub day: u8,
    /// It is 21:00.
    pub evening: bool,
    /// The serum hit the doppelganger.
    pub cured: bool,
    /// Some employee is alive and here.
    pub employees: bool,
    /// Of all days together.
    pub fine: u16,
}

impl Outcome {
    /// `None` while the match goes on. Victory comes before the explosion: a bunker is blown up
    /// because the creature lives.
    pub fn of(facts: Facts) -> Option<Self> {
        let Facts {
            day,
            evening,
            cured,
            employees,
            fine,
        } = facts;
        if cured && day >= DAYS {
            return Some(Self::Escaped);
        }
        if cured {
            return (evening || !employees).then_some(Self::Victory);
        }
        if !employees {
            return Some(Self::Perished);
        }
        if !evening {
            return None;
        }
        if fine >= FATAL_FINE {
            Some(Self::Exploded)
        } else {
            (day >= DAYS).then_some(Self::Overrun)
        }
    }

    pub fn won(self) -> bool {
        self == Self::Victory
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Victory => "You got out",
            Self::Escaped => "The creature is gone",
            Self::Exploded => "The bunker is blown up",
            Self::Perished => "Nobody is left",
            Self::Overrun => "The serum never came",
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Victory => "The serum hit the doppelganger. The main door is open.",
            Self::Escaped => {
                "The serum came on the last day. You are saved, but the creature got out: a defeat."
            }
            Self::Exploded => {
                "The fine reached the limit, and the control centre pushed the button."
            }
            Self::Perished => {
                "Every employee is dead or gone. The creature is alone in the bunker."
            }
            Self::Overrun => {
                "The last day is over and the creature lives. It does not leave anybody alive."
            }
        }
    }
}

/// Told to everybody when the match is over, and not a moment earlier.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub struct Ending {
    pub outcome: Outcome,
    pub doppelganger: Option<Unmasked>,
}

/// Which of the suits the doppelganger wore today.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub struct Unmasked {
    /// Number on the back, ASCII.
    pub serial: [u8; crate::suit::LENGTH + 1],
    pub colour: u8,
    /// Nobody played it (D25).
    pub ai: bool,
}

impl Unmasked {
    pub fn new(suit: &crate::suit::Suit, ai: bool) -> Self {
        let mut serial = [b' '; crate::suit::LENGTH + 1];
        for (to, from) in serial.iter_mut().zip(suit.serial.bytes()) {
            *to = from;
        }
        Self {
            serial,
            colour: suit.colour,
            ai,
        }
    }

    pub fn serial(&self) -> String {
        self.serial.iter().map(|&byte| byte as char).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_a_day() {
        assert_eq!((1..=7).map(open).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 4, 4]);
    }

    #[test]
    fn conflicts_have_one_answer() {
        let day = |day| Facts {
            day,
            employees: true,
            ..default()
        };
        let evening = |day| Facts {
            evening: true,
            ..self::Facts {
                day,
                employees: true,
                ..default()
            }
        };
        assert_eq!(Outcome::of(day(5)), None);
        assert_eq!(Outcome::of(evening(5)), None);
        assert_eq!(Outcome::of(evening(7)), Some(Outcome::Overrun));
        // Killed: the evening brings the victory, whatever the fine.
        let cured = |facts| Facts {
            cured: true,
            ..facts
        };
        assert_eq!(Outcome::of(cured(day(6))), None);
        let rich = Facts {
            fine: 300,
            ..cured(evening(6))
        };
        assert_eq!(Outcome::of(rich), Some(Outcome::Victory));
        let alone = Facts {
            employees: false,
            ..cured(day(6))
        };
        assert_eq!(Outcome::of(alone), Some(Outcome::Victory));
        assert_eq!(Outcome::of(cured(day(7))), Some(Outcome::Escaped));
        let fined = Facts {
            fine: 100,
            ..evening(4)
        };
        assert_eq!(Outcome::of(fined), Some(Outcome::Exploded));
        let dead = Facts {
            employees: false,
            fine: 100,
            ..evening(7)
        };
        assert_eq!(Outcome::of(dead), Some(Outcome::Perished));
    }
}
