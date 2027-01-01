//! Stages 5 and 6: things people work with — what the server tells and what clients show.
//!
//! Every rule is the server's (src/server/work.rs). A client sends only pressed keys
//! ([`Acts`], inside the ordinary input) and receives:
//! - to everybody: [`Item`]s lying about, what each character holds ([`Hands`]), what the
//!   machines show ([`Desk`]);
//! - to the owner alone: [`Worklist`] with their tasks, inventory and the hint under the sight.
//!
//! All numbers are temporary (D20) and live here.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::day::OwnResult;
use crate::map::stations::room;
use crate::serum::Chain;

/// How far a hand reaches: horizontally from the middle of the body, metres.
pub const REACH: f32 = 2.0;
pub const TICKS_PER_SECOND: u32 = 60;
/// Holding E while fuel runs into a generator.
pub const REFUEL_TICKS: u32 = 5 * TICKS_PER_SECOND;
/// One analysis of a sample.
pub const ANALYSIS_TICKS: u32 = 20 * TICKS_PER_SECOND;
/// A finished analysis nobody comes back to frees the analyser after this long.
pub const ABANDONED_TICKS: u32 = 90 * TICKS_PER_SECOND;
/// Farther from an electrical panel than this its switches go back.
pub const PANEL_LEAVE: f32 = 3.0;
/// So do they when the next one is not switched within this time: nobody can keep a panel.
pub const PANEL_IDLE_TICKS: u32 = 30 * TICKS_PER_SECOND;
pub const SLOTS: usize = 3;
const SLOTS_U8: u8 = SLOTS as u8;
pub const RESEARCH_ROUNDS: u8 = 3;
/// Vials of each of the three signs in one sorting task.
pub const VIALS_PER_SIGN: usize = 2;
/// A doppelganger holds somebody else's thing this long at most: then it is put down,
pub const CARRY_TICKS: u32 = 45 * TICKS_PER_SECOND;
/// the next one can be taken only after this long,
pub const REST_TICKS: u32 = 20 * TICKS_PER_SECOND;
/// and the same thing this many times a day.
pub const MOVES: usize = 3;
/// Reading what the capsule says of the creature in it: E is held.
pub const READ_TICKS: u32 = 8 * TICKS_PER_SECOND;
/// The dial of the communications desk has this many places.
pub const DIAL: u8 = 9;
/// An empty flask is full after this long,
pub const POUR_TICKS: u32 = 5 * TICKS_PER_SECOND;
/// and may be this much over its line, per cent of the flask.
pub const POUR_MARGIN: u8 = 9;
pub const FLASKS: usize = 3;
/// Work of one person that brings the electricity back; two need half the time.
pub const REPAIR_TICKS: u32 = 20 * TICKS_PER_SECOND;
/// Whoever worked on it for this long is paid for it.
pub const HELPED_TICKS: u32 = 3 * TICKS_PER_SECOND;
/// Doppelganger: E is held this long to break the generators,
pub const BREAK_TICKS: u32 = 3 * TICKS_PER_SECOND;
/// the work of others is spoiled this many times a day,
pub const SPOILS: usize = 4;
/// a blow reaches this far, metres, and the next one comes only after a while.
pub const BLOW_REACH: f32 = 1.6;
pub const BLOW_TICKS: u32 = 6 * TICKS_PER_SECOND;

/// Pressed keys of one tick, other than walking and looking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Acts(pub u8);

impl Acts {
    pub const INTERACT: Self = Self(1);
    pub const DROP: Self = Self(2);
    pub const SLOT: [Self; SLOTS] = [Self(4), Self(8), Self(16)];
    pub const SCREEN: Self = Self(32);
    const ALL: u8 = 63;

    pub fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL)
    }

    pub fn has(self, one: Self) -> bool {
        self.0 & one.0 != 0
    }

    pub fn with(self, one: Self, on: bool) -> Self {
        Self(if on { self.0 | one.0 } else { self.0 & !one.0 })
    }

    /// Those that were not down the tick before.
    pub fn since(self, before: Self) -> Self {
        Self(self.0 & !before.0)
    }
}

/// Colour that always comes with a shape, so it can be told without seeing colours.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
pub enum Sign {
    /// Circle.
    Red,
    /// Triangle.
    Yellow,
    /// Square.
    Blue,
}

impl Sign {
    /// In the order of trays and reagents, from the left.
    pub const ALL: [Self; 3] = [Self::Red, Self::Yellow, Self::Blue];

    pub fn text(self) -> &'static str {
        match self {
            Self::Red => "red circle",
            Self::Yellow => "yellow triangle",
            Self::Blue => "blue square",
        }
    }

    pub fn color(self) -> Color {
        match self {
            Self::Red => Color::srgb(0.85, 0.15, 0.12),
            Self::Yellow => Color::srgb(0.95, 0.8, 0.1),
            Self::Blue => Color::srgb(0.15, 0.35, 0.9),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
pub enum ItemKind {
    Parcel,
    /// Two hands, no running, no inventory.
    Crate,
    Canister,
    Vial(Sign),
    Sample,
    Reagent(Sign),
    /// Stage 10: what was taken at the capsule for the serum.
    Probe,
    /// The only injector; whether the dose is in it can be seen.
    Injector(bool),
}

impl ItemKind {
    /// Width, height and depth in metres.
    pub fn size(self) -> Vec3 {
        match self {
            Self::Parcel => Vec3::new(0.3, 0.15, 0.2),
            Self::Crate => Vec3::new(0.8, 0.6, 0.6),
            Self::Canister => Vec3::new(0.3, 0.4, 0.15),
            Self::Vial(_) => Vec3::new(0.06, 0.12, 0.06),
            Self::Sample => Vec3::new(0.05, 0.15, 0.05),
            Self::Reagent(_) => Vec3::new(0.08, 0.18, 0.08),
            Self::Probe => Vec3::new(0.07, 0.16, 0.07),
            Self::Injector(_) => Vec3::new(0.26, 0.12, 0.08),
        }
    }

    pub fn text(self) -> String {
        match self {
            Self::Parcel => "parcel".into(),
            Self::Crate => "crate".into(),
            Self::Canister => "fuel canister".into(),
            Self::Vial(sign) => format!("vial ({})", sign.text()),
            Self::Sample => "sample".into(),
            Self::Reagent(sign) => format!("reagent ({})", sign.text()),
            Self::Probe => "probe".into(),
            Self::Injector(false) => "empty injector".into(),
            Self::Injector(true) => "injector with the serum".into(),
        }
    }
}

/// A thing lying somewhere in sight. Whose task it belongs to is not told.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Item {
    /// Drawn at random: says nothing about the owner.
    pub id: u16,
    pub kind: ItemKind,
    /// Middle of the underside, world space.
    pub at: Vec3,
    pub yaw: f32,
}

/// What a character holds in its hands, seen by everybody.
#[derive(
    Component, Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect,
)]
pub struct Hands(pub Option<ItemKind>);

impl Hands {
    /// A crate is too heavy to run with.
    pub fn may_run(self) -> bool {
        self.0 != Some(ItemKind::Crate)
    }
}

/// What a generator, panel or analyser shows to everybody.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub struct Desk {
    /// Index into [`crate::map::world::WorldDescription::stations`].
    pub station: u8,
    pub shows: Shows,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Shows {
    #[default]
    Idle,
    /// Somebody is at it: fuel is running, a sample is being analysed.
    Busy,
    /// Switched levers, bit by bit from the left.
    Levers(u8),
    /// The analyser asks for this reagent.
    Wants(Sign),
    /// The communications desk: where the hand of the dial is and where it has to be.
    Dial { at: u8, mark: u8 },
    /// The capsule with the creature in it.
    Whole,
    /// The capsule after the escape, a generator without electricity.
    Broken,
    /// The serum rack: full flasks in it.
    Flasks(u8),
    /// The centrifuge: flasks in it.
    Loading(u8),
    /// It runs.
    Spinning,
    /// The dose is in it.
    Ready,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkKind {
    Deliver,
    Haul,
    Generator,
    Sort,
    Research,
    /// Take the readings of the creature in the capsule, before it escapes.
    Observe,
    Tune,
    Mix,
}

impl WorkKind {
    pub const ALL: [Self; 8] = [
        Self::Deliver,
        Self::Haul,
        Self::Generator,
        Self::Sort,
        Self::Research,
        Self::Observe,
        Self::Tune,
        Self::Mix,
    ];

    /// Within the ranges of assets/server/rooms.json.
    pub const fn points(self) -> u8 {
        match self {
            Self::Deliver | Self::Observe | Self::Tune => 10,
            Self::Haul | Self::Sort => 15,
            Self::Generator => 20,
            Self::Mix => 25,
            Self::Research => 30,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Deliver => "Deliver a parcel",
            Self::Haul => "Move a crate",
            Self::Generator => "Maintain the generators",
            Self::Sort => "Sort medicine",
            Self::Research => "Research samples",
            Self::Observe => "Read the capsule",
            Self::Tune => "Tune the radio",
            Self::Mix => "Mix a preparation",
        }
    }
}

/// What the owner of a task has to do next.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    TakeParcel {
        room: u8,
    },
    PutParcel {
        room: u8,
    },
    /// `to` is where it goes: with the crate in both hands the screen stays down.
    TakeCrate {
        room: u8,
        to: u8,
    },
    PutCrate {
        room: u8,
    },
    TakeFuel {
        room: u8,
    },
    Refuel,
    /// Switch all four in this order (0 is the leftmost); `on` of them are.
    Switches {
        order: [u8; 4],
        on: u8,
    },
    /// `carried` are in the inventory, `right` in their trays, `lost` is the room of one that lies
    /// on a floor.
    Sort {
        left: u8,
        carried: u8,
        right: u8,
        lost: Option<u8>,
    },
    TakeSample {
        round: u8,
    },
    InsertSample {
        round: u8,
    },
    Analysing {
        round: u8,
    },
    GiveReagent {
        round: u8,
        sign: Sign,
    },
    Observe,
    /// Places of the dial: where the hand is and where it has to be.
    Tune {
        at: u8,
        mark: u8,
    },
    /// Which flasks are filled to their line.
    Mix {
        done: [bool; FLASKS],
    },
    Done,
}

impl Step {
    pub fn text(self) -> String {
        let name = room::name;
        match self {
            Self::TakeParcel { room } => {
                format!("Take your parcel from the shelf in {}", name(room))
            }
            Self::PutParcel { room } => format!("Put it on the shelf in {}", name(room)),
            Self::TakeCrate { room, to } => format!(
                "Pick up your crate in {}, it goes to {}",
                name(room),
                name(to)
            ),
            Self::PutCrate { room } => format!("Put it on the marked floor in {}", name(room)),
            Self::TakeFuel { room } => format!("Take your fuel canister in {}", name(room)),
            Self::Refuel => format!("Refuel a generator in {}: hold E", name(room::GENERATOR)),
            Self::Switches { order, on } => {
                let [a, b, c, d] = order.map(|lever| lever + 1);
                format!(
                    "Panel in {}: switches {a}-{b}-{c}-{d} in this order ({on}/4)",
                    name(room::GENERATOR)
                )
            }
            Self::Sort {
                left,
                carried,
                right,
                lost,
            } => {
                let all = VIALS_PER_SIGN * Sign::ALL.len();
                let hint = match (left, carried, lost) {
                    (1.., 1..SLOTS_U8, _) => "take more from the shelf or fill the trays",
                    (_, 1.., _) => "put them into the trays of their colour",
                    (1.., ..) => "take vials from the shelf",
                    (.., Some(room)) => {
                        return format!("Pick up your vial in {}", name(room));
                    }
                    _ => "move the misplaced ones",
                };
                format!("{}: {hint} ({right}/{all})", name(room::STORAGE))
            }
            Self::TakeSample { round } => {
                format!(
                    "{}: take a sample from the table ({round}/{RESEARCH_ROUNDS})",
                    name(room::LABORATORY)
                )
            }
            Self::InsertSample { round } => {
                format!("Put the sample into a free analyser ({round}/{RESEARCH_ROUNDS})")
            }
            Self::Analysing { round } => {
                format!("Wait for the analysis ({round}/{RESEARCH_ROUNDS})")
            }
            Self::GiveReagent { round, sign } => format!(
                "Bring the analyser the {} reagent ({round}/{RESEARCH_ROUNDS})",
                sign.text()
            ),
            Self::Observe => format!(
                "Take the readings of the capsule in {}: hold E",
                name(room::CONTAINMENT)
            ),
            Self::Tune { at, mark } => format!(
                "Radio in {}: move the hand to the mark, {} to the {}",
                name(room::COMMS),
                at.abs_diff(mark),
                if mark < at { "left" } else { "right" }
            ),
            Self::Mix { done } => format!(
                "{}: hold E to fill each flask up to its line, not over it ({}/{FLASKS})",
                name(room::STORAGE),
                done.iter().filter(|&&done| done).count()
            ),
            Self::Done => "Done".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkState {
    #[default]
    Assigned,
    InProgress,
    /// Counts only after its owner confirms it on the screen.
    Done,
    Confirmed,
}

impl WorkState {
    /// Whether there is still something to do with the hands.
    pub fn open(self) -> bool {
        matches!(self, Self::Assigned | Self::InProgress)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskLine {
    pub kind: WorkKind,
    pub state: WorkState,
    pub step: Step,
}

/// Everything only its owner knows. Sent whole whenever something changes, and to nobody else.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Worklist {
    /// Actual personal quota, zero on days without quota and for the doppelganger.
    pub quota: u16,
    pub tasks: Vec<TaskLine>,
    /// IDs of the items of these tasks, in sight or not.
    pub items: Vec<u16>,
    pub slots: [Option<ItemKind>; SLOTS],
    pub selected: u8,
    /// What E would do with the thing in the middle of the view, or why it cannot.
    pub hint: String,
    /// Per cent of the action E is held for.
    pub progress: Option<u8>,
    /// The line of the flask that is being filled, on the same scale.
    pub mark: Option<u8>,
    /// The last thing that happened, with a number that grows with each.
    pub notice: (u32, String),
    /// The common work of the week.
    pub chain: Option<Chain>,
    /// After 21:00.
    pub result: Option<OwnResult>,
}

impl Worklist {
    /// Confirmed ones.
    pub fn points(&self) -> u16 {
        self.tasks
            .iter()
            .filter(|task| task.state == WorkState::Confirmed)
            .map(|task| task.kind.points() as u16)
            .sum()
    }
}

/// Where a ray enters a box, as a multiple of `way`; 0 when it starts inside.
pub fn ray_box(from: Vec3, way: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let (mut near, mut far) = (0.0f32, f32::INFINITY);
    for i in 0..3 {
        if way[i].abs() < 1e-6 {
            if from[i] < min[i] || from[i] > max[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((min[i] - from[i]) / way[i], (max[i] - from[i]) / way[i]);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some(near)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acts_are_told_apart() {
        let acts = Acts::default()
            .with(Acts::INTERACT, true)
            .with(Acts::SLOT[2], true);
        assert!(acts.has(Acts::INTERACT) && acts.has(Acts::SLOT[2]));
        assert!(!acts.has(Acts::DROP) && !acts.has(Acts::SLOT[0]));
        assert_eq!(acts.since(Acts::INTERACT), Acts::SLOT[2]);
        assert_eq!(acts.with(Acts::INTERACT, false), Acts::SLOT[2]);
        assert_eq!(Acts::from_bits(255), Acts(63));
    }

    #[test]
    fn texts_name_rooms_and_orders() {
        assert_eq!(
            Step::Switches {
                order: [2, 0, 3, 1],
                on: 1
            }
            .text(),
            "Panel in GENERATOR: switches 3-1-4-2 in this order (1/4)"
        );
        assert!(
            Step::TakeParcel { room: 8 }
                .text()
                .ends_with("in WAREHOUSE")
        );
        let points: u16 = WorkKind::ALL.iter().map(|k| k.points() as u16).sum();
        assert_eq!(points, 135);
        let tune = Step::Tune { at: 7, mark: 3 }.text();
        assert!(tune.ends_with("4 to the left"), "{tune}");
    }
}
