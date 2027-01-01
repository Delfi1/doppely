use bevy::prelude::*;
use leafwing_input_manager::*;
use lightyear::{
    input::config::InputConfig,
    prelude::{
        AppChannelExt, AppComponentExt, AppMessageExt, ChannelMode, ChannelSettings,
        NetworkDirection, PredictionBuilderExt, input::leafwing::InputPlugin,
    },
};
use serde::{Deserialize, Serialize};
use strum::EnumCount;

use crate::day::{Day, Stance};
use crate::gesture::{Gesture, GestureRequest};
use crate::suit::Suit;
use crate::work::{Acts, Desk, Hands, Item, SLOTS, Worklist};

#[derive(Component, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Reflect)]
pub enum ServerState {
    Lobby,
    InGame {
        day: u8,
    },
    /// The day is over, its results are known. The next one begins by itself; after the last
    /// one [`LobbyCommand::Again`] leads back to the lobby.
    Ended,
}

pub const MIN_PLAYERS: usize = 4;
pub const MAX_PLAYERS: usize = 8;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Reflect)]
pub enum Mode {
    #[default]
    Human,
    Model,
}

/// Server-side readiness of the upcoming match's map. Not the client's own assembly state.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Reflect)]
pub enum MapStatus {
    #[default]
    Pending,
    Ready,
    Failed,
}

#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Reflect, Default)]
pub struct LobbyInfo {
    /// A development server allows its host to use the diagnostic camera.
    pub dev_spectator: bool,
    pub players: Vec<u32>,
    pub host: Option<u32>,
    pub mode: Mode,
    /// A match is a week, not one day.
    pub week: bool,
    pub map: MapStatus,
}

pub struct LobbyChannel;

/// Diagnostic-only query. No entity IDs or task lists are broadcast.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct SpectatorRequest {
    pub sequence: u32,
    pub eye: [f32; 3],
    /// After selecting the nearest character, refresh the same target until Tab closes.
    pub target: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SpectatorTarget {
    pub id: u32,
    pub suit: String,
    pub tasks: Vec<crate::work::TaskLine>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SpectatorReply {
    pub sequence: u32,
    pub target: Option<SpectatorTarget>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LobbyCommand {
    Select(Mode),
    /// A week or one day.
    Week(bool),
    Start,
    /// After a day: do not wait for the next one. After the last day: everybody back to the
    /// lobby, with a new map.
    Again,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Full,
    InProgress,
    HostOnly,
    Unavailable,
    NotEnoughPlayers,
    MapPending,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Employee,
    Observer,
    Doppelganger,
}

// Only delivered on the recipient connection, never a replicated component.
#[derive(Serialize, Deserialize, Clone, Copy)]
pub enum LobbyReply {
    Welcome(u32),
    Denied(Refusal),
    Accepted,
    Refused(Refusal),
    Assigned(Role),
}

/// Everything about the upcoming match's map that the cells do not carry, replicated from
/// server to clients next to the 16 [`MapChunk`]s of the same generation.
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Reflect)]
pub struct MapHeader {
    /// Identifies this prepared map within the server process; not content.
    pub generation: u32,
    /// [`crate::map::wire::MAP_SCHEMA_VERSION`].
    pub schema: u16,
    pub algorithm: u16,
    pub size: u8,
    pub chunk_size: u8,
    pub chunk_count: u16,
    /// Diagnostics only: clients never regenerate a map from it.
    pub seed: u64,
    /// SHA-256 of the content, see [`crate::map::wire::map_digest`].
    pub digest: [u8; 32],
    /// Canonical layout bytes, see [`crate::map::wire::encode_layout`].
    pub layout: Vec<u8>,
}

impl MapHeader {
    /// Upper bound of the header's postcard encoding (varints at their widest).
    pub fn max_encoded_len(&self) -> usize {
        5 + 3 + 3 + 1 + 1 + 3 + 10 + 32 + 3 + self.layout.len()
    }
}

/// One 16×16 tile of the generated map, replicated from server to clients.
#[derive(Component, Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Reflect)]
pub struct MapChunk {
    /// Same as the [`MapHeader::generation`] it belongs to.
    pub generation: u32,
    /// `cy * 4 + cx`, see [`crate::map::Cell::chunk_index`].
    pub index: u16,
    /// `ly * 16 + lx`, see [`crate::map::Cell::local_index`].
    pub cells: Vec<u8>,
}

pub struct ProtocolPlugin;

impl Plugin for ProtocolPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(InputPlugin::<PlayerAction> {
            config: InputConfig {
                // Other players are interpolated from the server's state, never predicted from
                // their input, so nobody receives somebody else's input (stage 4).
                rebroadcast_inputs: false,
                ..default()
            },
        });
        app.add_channel::<LobbyChannel>(ChannelSettings {
            mode: ChannelMode::OrderedReliable(Default::default()),
            ..default()
        })
        .add_direction(NetworkDirection::Bidirectional);
        app.register_message::<LobbyCommand>()
            .add_direction(NetworkDirection::ClientToServer);
        app.register_message::<LobbyReply>()
            .add_direction(NetworkDirection::ServerToClient);
        app.register_message::<Worklist>()
            .add_direction(NetworkDirection::ServerToClient);
        app.register_message::<SpectatorRequest>()
            .add_direction(NetworkDirection::ClientToServer);
        app.register_message::<SpectatorReply>()
            .add_direction(NetworkDirection::ServerToClient);
        app.register_message::<GestureRequest>()
            .add_direction(NetworkDirection::ClientToServer);
        app.component::<LobbyInfo>().replicate();
        app.component::<ServerState>().replicate();
        app.component::<MapHeader>().replicate();
        app.component::<MapChunk>().replicate();
        // Position, rotation and velocity are registered by `LightyearAvianPlugin`.
        app.component::<crate::character::Character>().replicate();
        app.component::<Item>().replicate();
        app.component::<Desk>().replicate();
        // Predicted, because a crate in the hands slows its carrier down from a certain tick on.
        app.component::<Hands>().replicate().predict();
        // So does the raised screen, and the end of the day stops everybody.
        app.component::<Stance>().replicate().predict();
        app.component::<Day>().replicate();
        app.component::<Gesture>().replicate();
        app.component::<Suit>().replicate();
    }
}

#[repr(u8)]
#[derive(EnumCount, Component, Clone, Copy)]
pub enum GameObject {
    None = 0,
    Static = 1,
    Player = 2,

    // Dynamic
    Crate = 3,

    // Objects for interactions
    Generator = 4,
    LabStation = 5,

    // Pickable objects
    FuelCan = 6,
    Parcel = 7,
    Vial = 8,
    Sample = 9,
    Reagent = 10,

    // Workplaces
    Shelf = 11,
    Panel = 12,
    SortingTable = 13,
    LabTable = 14,
    DropZone = 15,
}

impl GameObject {
    pub fn index(&self) -> usize {
        (*self as u8) as usize
    }
}

pub const OBJECT_KIND_COUNT: usize = GameObject::COUNT;
pub const MAX_SPEED: f32 = 8.0;
pub const MAX_PITCH: f32 = std::f32::consts::FRAC_PI_2;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone, Copy, Hash, Reflect)]
#[repr(u8)]
pub enum PlayerAction {
    /// x — right, y — forward, up to 1.
    Move = 1,
    /// Absolute yaw (x) and pitch (y) in radians, see [`crate::character::Intent`].
    Rotation = 2,
    Interact = 3,
    Shift = 4,
    Drop = 5,
    Slot1 = 6,
    Slot2 = 7,
    Slot3 = 8,
    /// Raises and lowers the screen of the device on the arm (MID).
    Screen = 9,
}

/// Keys of [`Acts`].
pub const ACT_KEYS: [(PlayerAction, Acts); 3 + SLOTS] = [
    (PlayerAction::Interact, Acts::INTERACT),
    (PlayerAction::Drop, Acts::DROP),
    (PlayerAction::Slot1, Acts::SLOT[0]),
    (PlayerAction::Slot2, Acts::SLOT[1]),
    (PlayerAction::Slot3, Acts::SLOT[2]),
    (PlayerAction::Screen, Acts::SCREEN),
];

impl Actionlike for PlayerAction {
    fn input_control_kind(&self) -> InputControlKind {
        match self {
            Self::Move | Self::Rotation => InputControlKind::DualAxis,
            _ => InputControlKind::Button,
        }
    }
}
