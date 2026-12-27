//! Stage 7: what tells one employee from another: a serial number on the back and a colour on
//! the shoulders. Both are drawn at random at the start of a match, apart from the roles, and
//! everybody sees them. There are no names.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Without 0, O, 1 and I: they look alike.
pub const ALPHABET: &str = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Characters of a serial after the `#`.
pub const LENGTH: usize = 7;
/// How far away a number on a back can be noted, metres.
pub const NOTE_REACH: f32 = 6.0;

/// One for every player of the largest match, none close to the blue of the overalls.
pub const COLOURS: [(&str, [f32; 3]); 8] = [
    ("red", [0.9, 0.08, 0.06]),
    ("orange", [1.0, 0.45, 0.0]),
    ("yellow", [1.0, 0.9, 0.05]),
    ("green", [0.1, 0.75, 0.15]),
    ("cyan", [0.15, 0.95, 0.95]),
    ("purple", [0.55, 0.15, 0.85]),
    ("pink", [1.0, 0.4, 0.7]),
    ("white", [0.95, 0.95, 0.95]),
];

#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Reflect)]
pub struct Suit {
    /// `#` and [`LENGTH`] characters of [`ALPHABET`].
    pub serial: String,
    /// Index into [`COLOURS`].
    pub colour: u8,
}

impl Suit {
    pub fn colour(&self) -> (&'static str, Color) {
        let (name, [r, g, b]) = COLOURS[usize::from(self.colour) % COLOURS.len()];
        (name, Color::srgb(r, g, b))
    }
}
