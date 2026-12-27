//! Stage 7: gestures. There is no chat: a player shows one of fourteen with the whole arm.
//!
//! A client only asks for one ([`GestureRequest`]); the server decides (src/server/gesture.rs)
//! and puts [`Gesture`] on the body, which everybody receives. The poses are the client's
//! (src/client/employee.rs). The doppelganger shows the same ones.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::day::Stance;
use crate::work::{Hands, ItemKind, TICKS_PER_SECOND};

/// Requests closer together than this are dropped, not queued.
pub const REPEAT_TICKS: u32 = TICKS_PER_SECOND * 7 / 10;
/// A digit lasts this long, and each count more this much longer.
const DIGIT_TICKS: (u32, u32) = (TICKS_PER_SECOND * 5 / 2, 22);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
pub enum GestureKind {
    Point,
    ThumbUp,
    ThumbDown,
    GoAhead,
    Repeat,
    ComeHere,
    Stop,
    Help,
    YourNumber,
    One,
    Two,
    Three,
    Four,
    Five,
}

impl GestureKind {
    /// The nine of the outer ring of the menu and the five digits of the inner one.
    pub const ALL: [Self; 14] = [
        Self::Point,
        Self::ThumbUp,
        Self::ThumbDown,
        Self::GoAhead,
        Self::Repeat,
        Self::ComeHere,
        Self::Stop,
        Self::Help,
        Self::YourNumber,
        Self::One,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Five,
    ];
    /// How many of [`Self::ALL`] are not digits.
    pub const SIGNS: usize = 9;

    pub fn name(self) -> &'static str {
        match self {
            Self::Point => "Point",
            Self::ThumbUp => "Thumb up",
            Self::ThumbDown => "Thumb down",
            Self::GoAhead => "Go ahead",
            Self::Repeat => "Repeat",
            Self::ComeHere => "Come here",
            Self::Stop => "Stop",
            Self::Help => "Help",
            Self::YourNumber => "Show your number",
            Self::One => "1",
            Self::Two => "2",
            Self::Three => "3",
            Self::Four => "4",
            Self::Five => "5",
        }
    }

    /// The name in commands of the test programs: `thumb-up`, `number`, `3`.
    pub fn code(self) -> String {
        match self {
            Self::YourNumber => "number".into(),
            _ => self.name().to_lowercase().replace(' ', "-"),
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }

    /// How many of a digit, 0 for the others.
    pub fn digit(self) -> u32 {
        Self::ALL[Self::SIGNS..]
            .iter()
            .position(|&kind| kind == self)
            .map_or(0, |i| i as u32 + 1)
    }

    /// How long it is shown.
    pub fn ticks(self) -> u32 {
        let seconds = |tenths: u32| TICKS_PER_SECOND * tenths / 10;
        match self {
            Self::Point | Self::ComeHere | Self::Stop | Self::YourNumber => seconds(30),
            Self::ThumbUp | Self::ThumbDown | Self::GoAhead | Self::Repeat => seconds(25),
            Self::Help => seconds(40),
            _ => DIGIT_TICKS.0 + (self.digit() - 1) * DIGIT_TICKS.1,
        }
    }

    pub fn seconds(self) -> f32 {
        self.ticks() as f32 / TICKS_PER_SECOND as f32
    }
}

/// Client to server: show this.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct GestureRequest(pub GestureKind);

/// What a body is showing now, seen by everybody.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub struct Gesture {
    pub kind: GestureKind,
    /// Server tick it began: the same gesture shown again is told apart.
    pub begun: u32,
}

/// Hands that are busy with something else show nothing: a crate takes both, the device on the
/// arm and the day's end stop everything.
pub fn may_gesture(hands: Hands, stance: Stance) -> bool {
    hands.0 != Some(ItemKind::Crate) && !stance.screen && !stance.still
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourteen_gestures_with_their_own_codes_and_times() {
        for (i, kind) in GestureKind::ALL.into_iter().enumerate() {
            assert_eq!(GestureKind::from_code(&kind.code()), Some(kind));
            assert_eq!(kind.digit() > 0, i >= GestureKind::SIGNS);
            assert!((2.5..=4.0).contains(&kind.seconds()), "{kind:?}");
            assert!(kind.ticks() > REPEAT_TICKS);
        }
        assert_eq!(GestureKind::Three.digit(), 3);
        assert_eq!(GestureKind::from_code("dance"), None);
    }

    #[test]
    fn busy_hands_show_nothing() {
        let still = Stance {
            still: true,
            ..default()
        };
        let screen = Stance {
            screen: true,
            ..default()
        };
        assert!(may_gesture(Hands::default(), Stance::default()));
        assert!(may_gesture(
            Hands(Some(ItemKind::Parcel)),
            Stance::default()
        ));
        assert!(!may_gesture(
            Hands(Some(ItemKind::Crate)),
            Stance::default()
        ));
        assert!(!may_gesture(Hands::default(), screen));
        assert!(!may_gesture(Hands::default(), still));
    }
}
