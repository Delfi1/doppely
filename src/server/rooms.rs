//! Room and task data loaded from `assets/server/rooms.json`.

use std::io;

use bevy::asset::{AssetApp, AssetLoader, LoadContext, io::Reader};
use doppely::map;
use doppely::*;
use serde::{Deserialize, Serialize};
use strum::EnumCount;

pub const ROOMS_ASSET_PATH: &str = "server/rooms.json";

/// Stable room identifiers. The JSON asset uses the snake_case variant names.
#[repr(u8)]
#[derive(Debug, EnumCount, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Room {
    Barracks = 0,
    MainLaboratory = 1,
    MedicalOffice = 2,
    Containment = 3,
    MainLaboratoryStorage = 4,
    Warehouse = 5,
    Engineering = 6,
    GeneratorRoom = 7,
    CommunicationsRoom = 8,
    SecurityRoom = 9,
    RecreationRoom = 10,
    MainCorridor = 11,
    MainExit = 12,
}

pub const ROOM_COUNT: usize = Room::COUNT;

/// Component identifying the room a player currently occupies.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentRoom(pub Room);

impl Room {
    pub fn task_definitions<'a>(
        self,
        tasks: &'a ServerTasks,
    ) -> impl Iterator<Item = &'a TaskDefinition> + 'a {
        tasks
            .definitions
            .iter()
            .filter(move |definition| definition.room == Some(self))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    DeliverItem,
    MoveLargeObject,
    RecordDoppelgangerActivity,
    RecordDoppelgangerBeforeEscape,
    ConfigureCommunications,
    CheckSecurityCameras,
    CompareCrewVitals,
    SortMedicineOrDocuments,
    CreateMedicineByMeasurements,
    SortPartsKeysAndProvisions,
    RepairEquipment,
    CheckSensors,
    RepairAndRefuelGenerator,
    ConductResearch,
    CreateMedicineAfterResearch,
    DayOneBunkerMaintenance,
    EmergencyGeneratorRepair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskCategory {
    Regular,
    Mandatory,
    Emergency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointRange {
    pub min: u8,
    pub max: u8,
}

impl PointRange {
    pub const fn new(min: u8, max: u8) -> Self {
        assert!(min <= max);
        Self { min, max }
    }

    pub const fn contains(self, points: u8) -> bool {
        self.min <= points && points <= self.max
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDefinition {
    pub kind: TaskKind,
    pub category: TaskCategory,
    pub difficulty: u8,
    pub points: Option<PointRange>,
    pub room: Option<Room>,
    pub counts_toward_quota: bool,
}

/// Room size on the X/Z plane, in meters.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RoomDimensions {
    pub width: f32,
    pub length: f32,
}

/// Configuration for a room that can be placed by the map generator.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RoomSpec {
    pub id: u8,
    pub room: Room,
    pub dimensions: RoomDimensions,
}

#[derive(Asset, TypePath, Debug, Clone)]
pub struct RoomsAsset {
    pub tasks: Vec<TaskDefinition>,
    pub rooms: Vec<RoomSpec>,
}

#[derive(Deserialize)]
struct RoomsFile {
    tasks: Vec<TaskDefinition>,
    rooms: Vec<RoomSpec>,
}

/// Rooms the map generator places. `MainCorridor` is part of the fixed core, not a room.
pub const PLACEABLE_ROOMS: [Room; 12] = [
    Room::MainExit,
    Room::MainLaboratory,
    Room::MainLaboratoryStorage,
    Room::Barracks,
    Room::MedicalOffice,
    Room::Containment,
    Room::Warehouse,
    Room::Engineering,
    Room::GeneratorRoom,
    Room::CommunicationsRoom,
    Room::SecurityRoom,
    Room::RecreationRoom,
];

/// Largest room side in metres: one map edge.
pub const MAX_ROOM_SIDE_M: f32 = map::MAP_SIZE as f32 * map::CELL_SIZE_M;

/// A room entry that passed [`validate_rooms`]: whole-cell size in the room's own frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidRoom {
    pub room: Room,
    pub id: u8,
    pub width: u8,
    pub length: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RoomConfigError {
    /// Size that is not a finite whole number of cells in `1..=64`.
    BadSize {
        room: Room,
        axis: &'static str,
        value: f32,
    },
    NotPlaceable(Room),
    DuplicateRoom(Room),
    DuplicateId(u8),
    /// ID outside 2–13 (0, 1 and 14 are void, corridor and door).
    BadId {
        room: Room,
        id: u8,
    },
    MissingRoom(Room),
}

impl std::fmt::Display for RoomConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSize { room, axis, value } => write!(
                f,
                "room {room:?}: {axis} {value} must be a whole number of metres from 1 to {MAX_ROOM_SIDE_M}"
            ),
            Self::NotPlaceable(room) => {
                write!(
                    f,
                    "room {room:?} is part of the fixed core and cannot be configured"
                )
            }
            Self::DuplicateRoom(room) => write!(f, "room {room:?} is configured twice"),
            Self::DuplicateId(id) => write!(f, "room ID {id} is used twice"),
            Self::BadId { room, id } => write!(
                f,
                "room {room:?}: ID {id} is outside {}..={}",
                map::code::ROOM_FIRST,
                map::code::ROOM_LAST
            ),
            Self::MissingRoom(room) => write!(f, "room {room:?} is missing"),
        }
    }
}

fn whole_cells(room: Room, axis: &'static str, value: f32) -> Result<u8, RoomConfigError> {
    if (1.0..=MAX_ROOM_SIDE_M).contains(&value) && value.fract() == 0.0 {
        Ok(value as u8)
    } else {
        Err(RoomConfigError::BadSize { room, axis, value })
    }
}

/// The single check of the room table, used by the asset loader, the generator and tests.
/// Returns the rooms in [`PLACEABLE_ROOMS`] order.
pub fn validate_rooms(specs: &[RoomSpec]) -> Result<Vec<ValidRoom>, RoomConfigError> {
    let mut valid: Vec<ValidRoom> = Vec::with_capacity(specs.len());
    for spec in specs {
        if !PLACEABLE_ROOMS.contains(&spec.room) {
            return Err(RoomConfigError::NotPlaceable(spec.room));
        }
        let width = whole_cells(spec.room, "width", spec.dimensions.width)?;
        let length = whole_cells(spec.room, "length", spec.dimensions.length)?;
        if !(map::code::ROOM_FIRST..=map::code::ROOM_LAST).contains(&spec.id) {
            return Err(RoomConfigError::BadId {
                room: spec.room,
                id: spec.id,
            });
        }
        if valid.iter().any(|room| room.room == spec.room) {
            return Err(RoomConfigError::DuplicateRoom(spec.room));
        }
        if valid.iter().any(|room| room.id == spec.id) {
            return Err(RoomConfigError::DuplicateId(spec.id));
        }
        valid.push(ValidRoom {
            room: spec.room,
            id: spec.id,
            width,
            length,
        });
    }
    PLACEABLE_ROOMS
        .iter()
        .map(|&room| {
            valid
                .iter()
                .find(|valid| valid.room == room)
                .copied()
                .ok_or(RoomConfigError::MissingRoom(room))
        })
        .collect()
}

/// Parses and validates the contents of rooms.json.
pub fn parse_rooms_file(bytes: &[u8]) -> Result<RoomsAsset, String> {
    let file: RoomsFile = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    validate_rooms(&file.rooms).map_err(|error| error.to_string())?;
    Ok(RoomsAsset {
        tasks: file.tasks,
        rooms: file.rooms,
    })
}

#[derive(Default, TypePath)]
struct RoomsAssetLoader;

impl AssetLoader for RoomsAssetLoader {
    type Asset = RoomsAsset;
    type Settings = ();
    type Error = io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;

        parse_rooms_file(&bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn extensions(&self) -> &[&str] {
        &["json"]
    }
}

/// Runtime copy of loaded task definitions.
#[derive(Resource, Clone, Default)]
pub struct ServerTasks {
    pub definitions: Vec<TaskDefinition>,
    pub loaded: bool,
}

impl ServerTasks {
    pub fn get(&self, kind: TaskKind) -> Option<&TaskDefinition> {
        self.definitions
            .iter()
            .find(|definition| definition.kind == kind)
    }
}

/// Runtime room settings used by the map generator.
#[derive(Resource, Clone, Default)]
pub struct MapSettings {
    pub rooms: Vec<RoomSpec>,
    pub loaded: bool,
}

impl MapSettings {
    pub fn room(&self, room: Room) -> Option<&RoomSpec> {
        self.rooms.iter().find(|spec| spec.room == room)
    }
}

#[derive(Resource)]
struct RoomsAssetHandle(Handle<RoomsAsset>);

pub struct RoomsPlugin;

impl Plugin for RoomsPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<RoomsAsset>()
            .register_asset_loader(RoomsAssetLoader)
            .init_resource::<ServerTasks>()
            .init_resource::<MapSettings>()
            .add_systems(Startup, request_rooms_asset)
            .add_systems(Update, sync_rooms_asset);
    }
}

fn request_rooms_asset(asset_server: Res<AssetServer>, mut commands: Commands) {
    commands.insert_resource(RoomsAssetHandle(asset_server.load(ROOMS_ASSET_PATH)));
}

fn sync_rooms_asset(
    asset_handle: Option<Res<RoomsAssetHandle>>,
    assets: Res<Assets<RoomsAsset>>,
    mut match_tasks: ResMut<ServerTasks>,
    mut map_settings: ResMut<MapSettings>,
) {
    if match_tasks.loaded && map_settings.loaded && !assets.is_changed() {
        return;
    }

    let Some(asset_handle) = asset_handle else {
        return;
    };
    let Some(asset) = assets.get(&asset_handle.0) else {
        return;
    };

    match_tasks.definitions.clone_from(&asset.tasks);
    match_tasks.loaded = true;

    map_settings.rooms.clone_from(&asset.rooms);
    map_settings.loaded = true;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaskStatus {
    #[default]
    Assigned,
    Submitted,
    Completed,
    Rejected,
}

/// An assigned task. Completion validation is not implemented yet.
#[derive(Debug, Clone, Copy)]
pub struct AssignedTask {
    pub kind: TaskKind,
    pub status: TaskStatus,
    pub points_awarded: Option<u8>,
}

impl AssignedTask {
    pub const fn new(kind: TaskKind) -> Self {
        Self {
            kind,
            status: TaskStatus::Assigned,
            points_awarded: None,
        }
    }
}

/// Per-player task list and quota.
#[derive(Component, Debug, Default)]
pub struct PlayerTasks {
    pub quota_points: u16,
    pub tasks: Vec<AssignedTask>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DailyTaskPlan {
    NoTasks,
    MandatoryMaintenance,
    RandomQuotaTasks { count: u8 },
}

/// Task assignment schedule; random task selection is not implemented yet.
pub const fn task_plan_for_day(day: u8) -> DailyTaskPlan {
    match day {
        1 => DailyTaskPlan::MandatoryMaintenance,
        2..=6 => DailyTaskPlan::RandomQuotaTasks { count: 5 },
        _ => DailyTaskPlan::NoTasks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room table from the design document ("Параметры планировки"), kept apart from the
    /// generator: ID, room, width × length in metres.
    const DESIGN_TABLE: [(u8, Room, u8, u8); 12] = [
        (2, Room::MainExit, 6, 5),
        (3, Room::MainLaboratory, 15, 15),
        (4, Room::MainLaboratoryStorage, 8, 5),
        (5, Room::Barracks, 15, 10),
        (6, Room::MedicalOffice, 8, 6),
        (7, Room::Containment, 7, 5),
        (8, Room::Warehouse, 10, 5),
        (9, Room::Engineering, 6, 6),
        (10, Room::GeneratorRoom, 7, 7),
        (11, Room::CommunicationsRoom, 5, 5),
        (12, Room::SecurityRoom, 5, 5),
        (13, Room::RecreationRoom, 5, 6),
    ];

    fn shipped_bytes() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/server/rooms.json"
        ))
        .expect("assets/server/rooms.json must be readable")
    }

    fn good_specs() -> Vec<RoomSpec> {
        DESIGN_TABLE
            .iter()
            .map(|&(id, room, width, length)| RoomSpec {
                id,
                room,
                dimensions: RoomDimensions {
                    width: width as f32,
                    length: length as f32,
                },
            })
            .collect()
    }

    #[test]
    fn shipped_rooms_json_matches_design_table() {
        let asset = parse_rooms_file(&shipped_bytes()).expect("shipped rooms.json is valid");
        let mut shipped: Vec<_> = validate_rooms(&asset.rooms)
            .unwrap()
            .into_iter()
            .map(|room| (room.id, room.room, room.width, room.length))
            .collect();
        shipped.sort_by_key(|room| room.0);
        assert_eq!(shipped, DESIGN_TABLE);
    }

    #[test]
    fn every_config_error_is_reported() {
        assert!(validate_rooms(&good_specs()).is_ok());

        let bad_size = |value: f32| {
            let mut specs = good_specs();
            specs[3].dimensions.width = value;
            validate_rooms(&specs)
        };
        for value in [7.5, 0.0, -3.0, 65.0, f32::NAN, f32::INFINITY, 0.5] {
            assert!(
                matches!(
                    bad_size(value),
                    Err(RoomConfigError::BadSize {
                        room: Room::Barracks,
                        axis: "width",
                        ..
                    })
                ),
                "{value}"
            );
        }
        assert!(bad_size(64.0).is_ok());
        let mut specs = good_specs();
        specs[0].dimensions.length = f32::NEG_INFINITY;
        assert!(matches!(
            validate_rooms(&specs),
            Err(RoomConfigError::BadSize { axis: "length", .. })
        ));

        let mut specs = good_specs();
        specs[5].room = Room::Barracks;
        assert_eq!(
            validate_rooms(&specs),
            Err(RoomConfigError::DuplicateRoom(Room::Barracks))
        );

        let mut specs = good_specs();
        specs[5].id = 5;
        assert_eq!(validate_rooms(&specs), Err(RoomConfigError::DuplicateId(5)));

        for id in [0, 1, 14, 15, 255] {
            let mut specs = good_specs();
            specs[0].id = id;
            assert_eq!(
                validate_rooms(&specs),
                Err(RoomConfigError::BadId {
                    room: Room::MainExit,
                    id
                })
            );
        }

        let mut specs = good_specs();
        specs.remove(6);
        assert_eq!(
            validate_rooms(&specs),
            Err(RoomConfigError::MissingRoom(Room::Warehouse))
        );

        let mut specs = good_specs();
        specs.push(RoomSpec {
            id: 13,
            room: Room::MainCorridor,
            dimensions: RoomDimensions {
                width: 15.0,
                length: 5.0,
            },
        });
        assert_eq!(
            validate_rooms(&specs),
            Err(RoomConfigError::NotPlaceable(Room::MainCorridor))
        );
    }

    #[test]
    fn rooms_file_rejects_unparsable_entries() {
        let text = String::from_utf8(shipped_bytes()).unwrap();
        assert!(parse_rooms_file(text.as_bytes()).is_ok());
        let cases = [
            ("\"main_exit\"", "\"main_hall\""),
            ("\"width\": 6.0", "\"width\": \"6\""),
            ("\"width\": 6.0", "\"width\": 6.5"),
            ("\"width\": 6.0", "\"width\": 0"),
        ];
        for (from, to) in cases {
            assert!(text.contains(from), "fixture text {from} not found");
            let changed = text.replacen(from, to, 1);
            assert!(parse_rooms_file(changed.as_bytes()).is_err(), "{to}");
        }
    }
}
