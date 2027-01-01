use avian3d::prelude::*;
pub use bevy::prelude::*;
use lightyear::avian3d::plugin::*;

pub mod character;
pub mod day;
pub mod fall;
pub mod gesture;
pub mod link;
pub mod manner;
pub mod map;
pub mod nature;
pub mod perf;
mod protocol;
pub mod serum;
pub mod suit;
pub use map::{MAP_CHUNK_COUNT, MAP_CHUNK_SIZE, MAP_CHUNKS_PER_AXIS, MAP_SIZE};
pub use protocol::*;
pub mod work;

// Version 2 changes LobbyInfo and adds reliable, per-connection lobby messages.
// Version 4 (stage 4) replicates characters and takes movement input.
// Version 5 (stage 5) adds workplaces, items and personal task lists.
// Version 6 (stage 6) adds the working day: its clock, the screen on the arm and the results.
// Version 11 (stage 10) adds the serum, the injector and the ends of a match.
// Version 13: dev-only authenticated spectator request/reply and capability.
pub const PROTOCOL_ID: u64 = 15;
/// A connection is given up after this long without a packet. The client puts it into its token,
/// so both sides keep to it; the library's own 3 s are less than a busy computer may freeze for.
pub const SILENCE_SECS: i32 = 15;
pub const NETCODE_PRIVATE_KEY: [u8; 32] = [0; 32];

pub struct SharedPlugin;

impl Plugin for SharedPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(ProtocolPlugin);

        app.add_plugins(lightyear::avian3d::plugin::LightyearAvianPlugin {
            replication_mode: AvianReplicationMode::Position {
                sync_to_transform: false,
            },
            ..default()
        });

        app.add_plugins(physics_plugins());
    }
}

/// The project's Avian set: transform sync, interpolation, islands and sleeping off.
/// Positions are set explicitly (`Position`/`Rotation`); see `map::physics`.
pub fn physics_plugins() -> bevy::app::PluginGroupBuilder {
    PhysicsPlugins::default()
        .build()
        .disable::<PhysicsTransformPlugin>()
        .disable::<PhysicsInterpolationPlugin>()
        .disable::<IslandPlugin>()
        .disable::<IslandSleepingPlugin>()
}
