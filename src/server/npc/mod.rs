//! Stage 4.5 experiment: can a small network predict what a player does next?
//!
//! [`demo`] is the contract between the parts: what one demonstration is and how it is stored.
//! [`observe`] shows the world as the player sees it, [`record`] pairs that with the input really
//! applied, [`learn`] trains on the pairs and compares the result with simple rules. Nothing here
//! moves a character, and nothing runs without one of the flags below (D19).
//!
//! - `--record people|bots` writes every match to `cache/npc` (or `--record-to DIR`).
//! - `--learn` trains on the running match in a thread of its own; only for load measurements.
//! - `--train DIR` trains on recorded matches, prints a `LEARN {…}` report and exits.

pub mod brain;
pub mod demo;
pub mod learn;
pub mod observe;
pub mod record;

use super::*;

pub struct NpcPlugin;

impl Plugin for NpcPlugin {
    fn build(&self, app: &mut App) {
        record::build(app);
        brain::build(app);
    }
}

/// Value after `flag` on the command line.
pub fn argument(flag: &str) -> Option<String> {
    std::env::args().skip_while(|arg| arg != flag).nth(1)
}

pub fn has(flag: &str) -> bool {
    std::env::args_os().any(|arg| arg == flag)
}
