//! Stage 6.5: finished models of the workplaces, things and signs (models/library/kit and the
//! large crate), built into the client: a kit can neither lose them nor get other ones.
//!
//! [`Models`] turns every GLB into [`Piece`]s once, before the first scene is furnished.
//! `work` spawns them, moves levers and gives colours. A model that does not load is missing
//! here, and `work` draws the plain shapes of stage 5 in its place.

use std::collections::HashMap;

use bevy::asset::LoadState;
use bevy::asset::io::embedded::EmbeddedAssetRegistry;
use bevy::gltf::{Gltf, GltfMaterial, GltfMesh, GltfNode};
use bevy::pbr::gltf::standard_material_from_gltf_material;
use doppely::map::stations::{StationKind, room};
use doppely::map::world::DecorKind;
use doppely::work::ItemKind;
use doppely::*;

/// Name, group (its models share one atlas) and contents.
macro_rules! files {
    ($($group:literal: $($name:literal)+;)+) => {
        [$($((
            $name,
            $group,
            include_bytes!(concat!("../../assets/models/", $name, ".glb")).as_slice(),
        ),)+)+]
    };
}

const FILES: [(&str, &str, &[u8]); 93] = files! {
    "generator_room": "prp_generator" "prp_electrical_panel" "itm_fuel_canister";
    "delivery": "itm_package" "prp_shelf_metal" "prp_drop_zone";
    "sorting": "prp_medicine_shelf" "prp_sorting_table" "prp_sorting_bin" "itm_medicine_vial";
    "common": "prp_crate_large";
    "week": "prp_capsule" "prp_radio_desk" "prp_mix_table";
    "serum": "prp_serum_rack" "prp_centrifuge" "prp_injector_stand" "itm_injector";
    "laboratory": "prp_analyzer" "prp_lab_table";
    "furniture_a": "fur_bunk" "fur_lockers" "fur_mess_table" "fur_sofa" "fur_vending" "fur_kitchen" "fur_desk" "fur_cabinet" "fur_med_bed" "fur_suit_rack" "fur_suit_rack_potato";
    "furniture_b": "fur_barrels" "fur_crates" "fur_crate_island" "fur_workbench" "fur_server" "fur_monitor_wall" "fur_gas" "fur_tank" "fur_lab_bench" "fur_lab_island" "fur_fume_hood";
    "fixtures": "fix_lamp" "fix_extinguisher" "fix_fuse_box" "fix_vent" "fix_poster_a" "fix_poster_b" "fix_hose";
    "wall_pipes": "pip_riser_a" "pip_riser_b" "pip_valves" "pip_cables" "pip_duct" "pip_radiator" "pip_gauges" "pip_alarm" "pip_shelf" "flo_grate" "flo_cables" "flo_drain" "cei_duct";
    "room_details": "wal_whiteboard" "wal_med_cabinet" "wal_eye_chart" "wal_xray" "wal_tv" "wal_darts" "wal_coats" "wal_coats_potato" "wal_tools" "wal_keys" "wal_speaker" "wal_rules" "wal_samples" "flo_papers" "cei_fan";
    "doors": "dor_exit" "dor_room" "dor_section" "dor_toilet";
    "signs": "env_sign_main_exit" "env_sign_main_laboratory" "env_sign_main_laboratory_storage"
        "env_sign_barracks" "env_sign_medical_office" "env_sign_containment" "env_sign_warehouse"
        "env_sign_engineering" "env_sign_generator_room" "env_sign_communications_room"
        "env_sign_security_room" "env_sign_recreation_room";
};

pub const BIN: &str = "prp_sorting_bin";

pub fn of_station(kind: StationKind) -> Option<&'static str> {
    use StationKind::*;
    match kind {
        Shelf | FuelShelf => Some("prp_shelf_metal"),
        MedicineShelf => Some("prp_medicine_shelf"),
        SortingTable => Some("prp_sorting_table"),
        Generator => Some("prp_generator"),
        Panel => Some("prp_electrical_panel"),
        DropZone => Some("prp_drop_zone"),
        Capsule => Some("prp_capsule"),
        Console => Some("prp_radio_desk"),
        MixTable => Some("prp_mix_table"),
        SerumRack => Some("prp_serum_rack"),
        Centrifuge => Some("prp_centrifuge"),
        InjectorStand => Some("prp_injector_stand"),
        Analyzer => Some("prp_analyzer"),
        LabTable => Some("prp_lab_table"),
        CrateSpot => None,
        Bunk => Some("fur_bunk"),
        Lockers => Some("fur_lockers"),
        MessTable => Some("fur_mess_table"),
        Sofa => Some("fur_sofa"),
        Vending => Some("fur_vending"),
        Kitchen => Some("fur_kitchen"),
        Desk => Some("fur_desk"),
        Cabinet => Some("fur_cabinet"),
        MedBed => Some("fur_med_bed"),
        SuitRack => Some("fur_suit_rack"),
        Barrels => Some("fur_barrels"),
        Crates => Some("fur_crates"),
        CrateIsland => Some("fur_crate_island"),
        Workbench => Some("fur_workbench"),
        Servers => Some("fur_server"),
        MonitorWall => Some("fur_monitor_wall"),
        GasRack => Some("fur_gas"),
        Tank => Some("fur_tank"),
        LabBench => Some("fur_lab_bench"),
        LabIsland => Some("fur_lab_island"),
        FumeHood => Some("fur_fume_hood"),
    }
}

pub fn of_item(kind: ItemKind) -> Option<&'static str> {
    match kind {
        ItemKind::Parcel => Some("itm_package"),
        ItemKind::Crate => Some("prp_crate_large"),
        ItemKind::Canister => Some("itm_fuel_canister"),
        ItemKind::Vial(_) => Some("itm_medicine_vial"),
        ItemKind::Injector(_) => Some("itm_injector"),
        ItemKind::Sample | ItemKind::Reagent(_) | ItemKind::Probe => None,
    }
}

/// Its leaves are `leaf_l` and `leaf_r`, for an opening 1.2 m wide.
pub const EXIT_DOOR: &str = "dor_exit";

/// Doors that never open.
pub fn of_door(kind: DecorKind) -> &'static str {
    match kind {
        DecorKind::RoomDoor => "dor_room",
        DecorKind::SectionDoor => "dor_section",
        DecorKind::ToiletDoor => "dor_toilet",
    }
}

pub fn of_sign(id: u8) -> Option<&'static str> {
    Some(match id {
        room::EXIT => "env_sign_main_exit",
        room::LABORATORY => "env_sign_main_laboratory",
        room::STORAGE => "env_sign_main_laboratory_storage",
        room::BARRACKS => "env_sign_barracks",
        room::MEDICAL => "env_sign_medical_office",
        room::CONTAINMENT => "env_sign_containment",
        room::WAREHOUSE => "env_sign_warehouse",
        room::ENGINEERING => "env_sign_engineering",
        room::GENERATOR => "env_sign_generator_room",
        room::COMMS => "env_sign_communications_room",
        room::SECURITY => "env_sign_security_room",
        room::RECREATION => "env_sign_recreation_room",
        _ => return None,
    })
}

/// What has one mesh and one material.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Object of the model: `lever_1`, `gauge`, `mark_circle` and the like.
    pub node: String,
    /// `atlas`, `tint`, `lamp` and the like.
    pub paint: String,
    pub at: Transform,
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
}

#[derive(Resource, Default)]
pub struct Models {
    waiting: Vec<(&'static str, &'static str, Handle<Gltf>)>,
    ready: HashMap<&'static str, Vec<Piece>>,
}

/// Only these clothing props have an original, cheaper mesh in Potato.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClothingDetail {
    Detailed,
    Potato,
}

impl ClothingDetail {
    pub fn visibility(self, potato: bool) -> Visibility {
        if (self == Self::Potato) == potato {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    }
}

fn potato_clothing(name: &str) -> Option<&'static str> {
    match name {
        "fur_suit_rack" => Some("fur_suit_rack_potato"),
        "wal_coats" => Some("wal_coats_potato"),
        _ => None,
    }
}

impl Models {
    pub fn get(&self, name: &str) -> Option<&[Piece]> {
        self.ready.get(name).map(Vec::as_slice)
    }

    /// Keep a normal fallback if either variant failed to load; otherwise expose both
    /// variants with complementary visibility. The same parent keeps portal culling intact.
    pub fn visual_pieces<'a>(
        &'a self,
        name: &str,
    ) -> Option<impl Iterator<Item = (&'a Piece, Option<ClothingDetail>)> + use<'a>> {
        let detailed = self.get(name);
        let potato = potato_clothing(name).and_then(|name| self.get(name));
        let primary = detailed.or(potato)?;
        let alternate = if detailed.is_some() {
            potato.unwrap_or_default()
        } else {
            &[]
        };
        let swap = !alternate.is_empty();
        Some(
            primary
                .iter()
                .map(move |piece| (piece, swap.then_some(ClothingDetail::Detailed)))
                .chain(
                    alternate
                        .iter()
                        .map(|piece| (piece, Some(ClothingDetail::Potato))),
                ),
        )
    }
}

fn apply_clothing_detail(
    settings: Option<Res<super::graphics::GraphicsSettings>>,
    mut pieces: Query<(&ClothingDetail, &mut Visibility)>,
) {
    let potato = settings.as_ref().is_some_and(|settings| settings.potato);
    for (detail, mut visible) in &mut pieces {
        visible.set_if_neq(detail.visibility(potato));
    }
}

/// Nothing is furnished before it is known which models there are.
pub fn settled(models: Res<Models>) -> bool {
    models.waiting.is_empty()
}

pub struct ModelsPlugin;

impl Plugin for ModelsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Models>()
            .add_systems(Update, unpack.run_if(not(settled)))
            .add_systems(
                PostUpdate,
                apply_clothing_detail
                    .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
            );
        // Measurement runs can draw the shapes of stage 5 instead, to compare.
        if doppely::perf::enabled() && std::env::args_os().any(|arg| arg == "--perf-shapes") {
            return;
        }
        let registry = app.world().resource::<EmbeddedAssetRegistry>();
        for (name, _, bytes) in FILES {
            let path = format!("models/{name}.glb");
            registry.insert_asset(path.clone().into(), path.as_ref(), bytes);
        }
        app.add_systems(
            Startup,
            |server: Res<AssetServer>, mut models: ResMut<Models>| {
                models.waiting = FILES
                    .map(|(name, group, _)| {
                        (
                            name,
                            group,
                            server.load(format!("embedded://models/{name}.glb")),
                        )
                    })
                    .into();
            },
        );
    }
}

// Only replace the colour map. Unlisted groups keep the texture embedded in the GLB.
macro_rules! selected_atlases {
    ($($group:literal => $wear:literal),* $(,)?) => {
        fn selected_atlas(group: &str) -> Option<&'static [u8]> {
            match group {
                $($group => Some(include_bytes!(concat!(
                    "../../assets/models/variants/", $wear, "/", $group, ".png"
                ))),)*
                _ => None,
            }
        }
    };
}

selected_atlases! {
    "wall_pipes" => "moderate",
    "room_details" => "moderate",
    "doors" => "light",
    "signs" => "light",
    "furniture_b" => "clean",
    "furniture_a" => "clean",
    "generator_room" => "moderate",
    "serum" => "clean",
    "sorting" => "light",
    "delivery" => "moderate",
    "laboratory" => "clean",
    "week" => "moderate",
    "common" => "clean",
}

/// Waits for every file to be loaded or to fail, then keeps only meshes and materials.
#[allow(clippy::too_many_arguments)]
fn unpack(
    server: Res<AssetServer>,
    files: Res<Assets<Gltf>>,
    nodes: Res<Assets<GltfNode>>,
    forms: Res<Assets<GltfMesh>>,
    paints: Res<Assets<GltfMaterial>>,
    mut models: ResMut<Models>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let done = |file: &Handle<Gltf>| {
        server.is_loaded_with_dependencies(file)
            || matches!(server.load_state(file), LoadState::Failed(_))
            || (server.get_recursive_dependency_load_state(file))
                .is_some_and(|state| state.is_failed())
    };
    if !models.waiting.iter().all(|(_, _, file)| done(file)) {
        return;
    }
    let mut shared = HashMap::new();
    let mut atlases = HashMap::new();
    for (name, group, file) in std::mem::take(&mut models.waiting) {
        let pieces = (files.get(&file))
            .filter(|_| server.is_loaded_with_dependencies(&file))
            .and_then(|file| {
                pieces(file, &nodes, &forms, |paint, handle| {
                    let key = (group, paint.to_string());
                    if let Some(known) = shared.get(&key) {
                        return Some(Handle::clone(known));
                    }
                    let mut material = standard_material_from_gltf_material(paints.get(handle)?);
                    if paint == "atlas"
                        && let (Some(bytes), Some(original)) =
                            (selected_atlas(group), material.base_color_texture.as_mut())
                    {
                        let replacement = atlases.entry(group).or_insert_with(|| {
                            let sampler = images
                                .get(&*original)
                                .map(|image| image.sampler.clone())
                                .unwrap_or_default();
                            let image = Image::from_buffer(
                                bytes,
                                bevy::image::ImageType::Extension("png"),
                                bevy::image::CompressedImageFormats::NONE,
                                true,
                                sampler,
                                bevy::asset::RenderAssetUsages::RENDER_WORLD,
                            )
                            .expect("invalid selected model atlas");
                            images.add(image)
                        });
                        *original = replacement.clone();
                    }
                    let made = materials.add(material);
                    shared.insert(key, made.clone());
                    Some(made)
                })
            });
        match pieces {
            Some(pieces) => {
                models.ready.insert(name, pieces);
            }
            None => warn!("Model {name} did not load, its plain shape is drawn"),
        }
    }
    info!("Models ready: {} of {}", models.ready.len(), FILES.len());
}

/// The files are flat: every object is at the root, see models/kit.
fn pieces(
    file: &Gltf,
    nodes: &Assets<GltfNode>,
    forms: &Assets<GltfMesh>,
    mut material: impl FnMut(&str, &Handle<GltfMaterial>) -> Option<Handle<StandardMaterial>>,
) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    for node in &file.nodes {
        let node = nodes.get(node)?;
        let Some(form) = &node.mesh else {
            continue;
        };
        for part in &forms.get(form)?.primitives {
            let source = part.material.as_ref()?;
            let (paint, _) = file.named_materials.iter().find(|(_, m)| *m == source)?;
            out.push(Piece {
                node: node.name.clone(),
                paint: paint.to_string(),
                at: node.transform,
                mesh: part.mesh.clone(),
                material: material(paint, source)?,
            });
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::map::stations::Station;
    use doppely::work::Sign;

    /// Loads all models as the window does.
    fn loaded() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::mesh::MeshPlugin,
            bevy::world_serialization::WorldSerializationPlugin,
            bevy::gltf::GltfPlugin::default(),
            ModelsPlugin,
        ))
        .init_asset::<StandardMaterial>();
        app.finish();
        app.cleanup();
        for _ in 0..3000 {
            app.update();
            if app.world().resource::<Models>().waiting.is_empty() {
                return app;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("models are still loading");
    }

    #[test]
    fn every_model_loads_with_the_parts_the_game_moves_and_paints() {
        let app = loaded();
        let models = app.world().resource::<Models>();
        assert_eq!(models.ready.len(), FILES.len());
        let has = |name: &str, node: &str, paint: &str| {
            assert!(
                (models.get(name).unwrap().iter()).any(|p| p.node == node && p.paint == paint),
                "{name}: {node} {paint}"
            );
        };
        for i in 1..=4 {
            has("prp_electrical_panel", &format!("lever_{i}"), "atlas");
            has("prp_electrical_panel", &format!("lamp_{i}"), "lamp");
        }
        has("prp_generator", "lamp", "lamp");
        for node in ["whole_glass", "broken_glass"] {
            has("prp_capsule", node, "glass");
        }
        has("prp_capsule", "whole_body", "atlas");
        has("prp_capsule", "broken_hose", "atlas");
        has("prp_radio_desk", "hand", "atlas");
        has("prp_radio_desk", "mark", "atlas");
        has("prp_generator", "gauge", "gauge");
        for i in 1..=4 {
            has("prp_serum_rack", &format!("flask_{i}"), "atlas");
            has("prp_centrifuge", &format!("flask_{i}"), "atlas");
        }
        for name in ["prp_serum_rack", "prp_centrifuge"] {
            has(name, "lamp", "lamp");
        }
        for name in ["prp_centrifuge", "itm_injector"] {
            has(name, "dose", "atlas");
        }
        has(BIN, BIN, "tint");
        has("itm_medicine_vial", "liquid", "tint");
        for mark in ["mark_circle", "mark_triangle", "mark_square"] {
            has(BIN, mark, "atlas");
            has("itm_medicine_vial", mark, "atlas");
        }
        for id in room::EXIT..=room::RECREATION {
            assert!(models.get(of_sign(id).unwrap()).is_some());
        }
    }

    #[test]
    fn original_clothing_meshes_are_cheaper_and_switch_immediately() {
        let mut app = loaded();
        let models = app.world().resource::<Models>();
        let meshes = app.world().resource::<Assets<Mesh>>();
        for name in ["fur_suit_rack", "wal_coats"] {
            let triangles = |pieces: &[Piece]| -> usize {
                pieces
                    .iter()
                    .map(|piece| {
                        let mesh = meshes.get(&piece.mesh).unwrap();
                        mesh.indices()
                            .map_or_else(|| mesh.count_vertices(), |i| i.len())
                            / 3
                    })
                    .sum()
            };
            let old = potato_clothing(name).unwrap();
            let detailed = triangles(models.get(name).unwrap());
            let potato = triangles(models.get(old).unwrap());
            assert!(potato < detailed, "{name}: {potato} vs {detailed}");
            let pieces = models.visual_pieces(name).unwrap().collect::<Vec<_>>();
            assert!(
                pieces
                    .iter()
                    .any(|(_, detail)| *detail == Some(ClothingDetail::Detailed))
            );
            assert!(
                pieces
                    .iter()
                    .any(|(_, detail)| *detail == Some(ClothingDetail::Potato))
            );
            assert!(pieces.iter().all(|(_, detail)| detail.is_some()));
            println!("{name}: {detailed} -> {potato} triangles");
        }
        assert!(
            models
                .visual_pieces("fur_bunk")
                .unwrap()
                .all(|(_, detail)| detail.is_none())
        );
        let detailed = app
            .world_mut()
            .spawn((ClothingDetail::Detailed, Visibility::Inherited))
            .id();
        let potato = app
            .world_mut()
            .spawn((ClothingDetail::Potato, Visibility::Hidden))
            .id();
        app.insert_resource(super::super::graphics::GraphicsSettings::default());
        for enabled in [false, true, false] {
            app.world_mut()
                .resource_mut::<super::super::graphics::GraphicsSettings>()
                .potato = enabled;
            app.update();
            assert_eq!(
                app.world().get::<Visibility>(detailed),
                Some(&ClothingDetail::Detailed.visibility(enabled))
            );
            assert_eq!(
                app.world().get::<Visibility>(potato),
                Some(&ClothingDetail::Potato.visibility(enabled))
            );
        }
    }

    /// Rules and collisions know only the sizes of the plain shapes.
    #[test]
    fn models_have_the_sizes_of_the_rules() {
        let app = loaded();
        let models = app.world().resource::<Models>();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let check = |name: &str, size: Vec3| {
            let (mut low, mut high) = (Vec3::MAX, Vec3::MIN);
            for piece in models.get(name).unwrap() {
                let mesh = meshes.get(&piece.mesh).unwrap();
                for &p in (mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap())
                    .as_float3()
                    .unwrap()
                {
                    let p = piece.at.transform_point(p.into());
                    (low, high) = (low.min(p), high.max(p));
                }
            }
            let wanted = Vec3::new(-size.x / 2.0, 0.0, -size.z / 2.0);
            // Levers of the panel stick out a little.
            assert!((low - wanted).abs().max_element() < 0.02, "{name}: {low}");
            assert!(
                (high - wanted - size).abs().max_element() < 0.05,
                "{name}: {high}"
            );
        };
        use StationKind::*;
        for kind in [
            Shelf,
            FuelShelf,
            MedicineShelf,
            SortingTable,
            Generator,
            Panel,
            DropZone,
            SerumRack,
            Centrifuge,
            InjectorStand,
            Analyzer,
            LabTable,
            Bunk,
            Lockers,
            MessTable,
            Sofa,
            Vending,
            Kitchen,
            Desk,
            Cabinet,
            MedBed,
            SuitRack,
            Barrels,
            Crates,
            CrateIsland,
            Workbench,
            Servers,
            MonitorWall,
            GasRack,
            Tank,
            LabBench,
            LabIsland,
            FumeHood,
        ] {
            let [x, z, y] = kind.size().map(|mm| mm as f32 / 1000.0);
            check(of_station(kind).unwrap(), Vec3::new(x, y, z));
        }
        use ItemKind::*;
        for kind in [Parcel, Crate, Canister, Vial(Sign::Red), Injector(true)] {
            check(of_item(kind).unwrap(), kind.size());
        }
        // The bins stand in the thirds of the table, on top of it.
        let table = Station {
            kind: SortingTable,
            room: room::STORAGE,
            x: 30_000,
            y: 30_000,
            facing: doppely::map::Side::MaxY,
        };
        let spots = table.spots();
        assert!(spots[0].distance(spots[1]) > 0.45);
        check(BIN, Vec3::new(0.45, 0.15, 0.35));
        use doppely::map::world::{DECOR_HEIGHT_MM, DECOR_WIDTH_MM, DecorKind};
        let [width, height] = [DECOR_WIDTH_MM, DECOR_HEIGHT_MM].map(|mm| mm as f32 / 1000.0);
        for kind in [
            DecorKind::RoomDoor,
            DecorKind::SectionDoor,
            DecorKind::ToiletDoor,
        ] {
            check(of_door(kind), Vec3::new(width, height, 0.08));
        }
        check(EXIT_DOOR, Vec3::new(1.6, 2.4, 0.2));
        let leaves = |piece: &&Piece| piece.node.starts_with("leaf_");
        assert!(models.get(EXIT_DOOR).unwrap().iter().filter(leaves).count() >= 2);
    }
}
