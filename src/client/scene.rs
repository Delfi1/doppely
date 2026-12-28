//! Stage 3.7: the temporary 3D scene of the match map in the window client.
//!
//! - One set of entities per map (generation and digest), built from the assembled world
//!   description by [`doppely::map::scene::scene_plan`]; a new map replaces it, a reset of
//!   the assembler (Leave, disconnect, error) removes it.
//! - Stage 3.8: blocks of one look inside one 16 × 16 m area are one mesh
//!   ([`doppely::map::scene::batches`]), made per generation and freed with its entities;
//!   one material per look, kept for the whole session. Measurement runs can draw the
//!   stage 3.7 blocks instead (`--perf --perf-blocks`) to compare.
//! - `Camera3d` (order 0) under the UI camera; without a scene the UI camera clears the
//!   screen again, as before stage 3.7.
//! - A fixed overview; F3 toggles the inspection mode, keys 1–8 pick a viewpoint. In a match
//!   F3 works only with `--dev`: from above one sees everybody (D05). During a
//!   match `play` moves the camera (stage 4).
//!
//! The headless client never adds this plugin.

use std::collections::HashMap;
use std::time::Instant;

use bevy::render::view::Tonemapping;
use doppely::map::scene::{Block, Look, Shape, Viewpoint, batches, scene_plan, viewpoints};
use doppely::map::wire::MapDigest;
use doppely::map::world::WorldDescription;
use doppely::*;

use super::Membership;
use super::surface::{self, Covering, Finish};

/// The world the scene should show: generation, digest and description of the assembled map.
#[derive(Resource, Default)]
pub struct SceneSource {
    pub key: Option<(u32, MapDigest)>,
    pub world: Option<WorldDescription>,
}

/// What is on screen now.
#[derive(Resource, Default)]
pub struct ShownScene {
    pub key: Option<(u32, MapDigest)>,
    pub views: Vec<Viewpoint>,
    pub view: usize,
    pub inspect: bool,
    /// Blocks of the plan (stage 3.7 meaning, also when they are merged).
    pub items: usize,
    /// Mesh entities drawn for the plan: one per block or one per batch.
    pub drawn: usize,
}

/// How the scene is drawn: merged batches (default) or one entity per block (stage 3.7,
/// only for comparison in measurement runs).
#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SceneMode {
    Merged,
    Blocks,
}

impl Default for SceneMode {
    fn default() -> Self {
        let blocks =
            doppely::perf::enabled() && std::env::args_os().any(|arg| arg == "--perf-blocks");
        if blocks { Self::Blocks } else { Self::Merged }
    }
}

impl ShownScene {
    /// Inspection line for the UI: empty outside the inspection mode.
    pub fn label(&self) -> String {
        match (self.inspect, self.views.get(self.view)) {
            (true, Some(v)) => format!("Inspection {} / 8: {} (F3 to exit)", self.view + 1, v.name),
            _ => String::new(),
        }
    }
}

/// Every entity of the scene carries the generation it was built for.
#[derive(Component, Clone, Copy, Debug)]
pub struct SceneItem {
    pub generation: u32,
}

#[derive(Component)]
pub struct WorldCamera;

#[derive(Component)]
pub struct SpawnMarker;

/// Shared meshes and materials, created once and reused by every generation.
#[derive(Resource)]
pub struct SceneAssets {
    meshes: HashMap<Shape, Handle<Mesh>>,
    materials: HashMap<Look, Handle<StandardMaterial>>,
    finishes: HashMap<Finish, Handle<StandardMaterial>>,
    coverings: HashMap<Covering, Handle<Image>>,
}

impl SceneAssets {
    /// Materials of what the lamps have lit, with their colours by full light.
    pub fn lit(&self) -> impl Iterator<Item = (&Handle<StandardMaterial>, Color)> {
        (self.finishes.iter()).map(|(finish, material)| (material, surface::color(*finish)))
    }

    fn mesh(&mut self, shape: Shape, meshes: &mut Assets<Mesh>) -> Handle<Mesh> {
        self.meshes
            .entry(shape)
            .or_insert_with(|| match shape {
                // Cut corners are only ever drawn in batches.
                Shape::Cube | Shape::Wedge(_) | Shape::Marker => {
                    meshes.add(Cuboid::new(1.0, 1.0, 1.0))
                }
                Shape::CeilingPlane => meshes.add(Plane3d::new(Vec3::NEG_Y, Vec2::splat(0.5))),
            })
            .clone()
    }

    fn material(
        &mut self,
        look: Look,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        self.materials
            .entry(look)
            .or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: look.color(),
                    alpha_mode: if look.transparent() {
                        AlphaMode::Blend
                    } else {
                        AlphaMode::Opaque
                    },
                    perceptual_roughness: 0.9,
                    ..default()
                })
            })
            .clone()
    }
}

const BACKGROUND: Color = Color::srgb(0.08, 0.085, 0.095);

pub struct ScenePlugin;

impl Plugin for ScenePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneSource>()
            .init_resource::<ShownScene>()
            .init_resource::<SceneMode>()
            .insert_resource(SceneAssets {
                meshes: HashMap::new(),
                materials: HashMap::new(),
                finishes: HashMap::new(),
                coverings: HashMap::new(),
            })
            .add_systems(Update, (sync_scene, inspect, place_camera).chain());
    }
}

/// Builds, replaces or removes the scene when the source changes.
#[allow(clippy::too_many_arguments)]
pub fn sync_scene(
    source: Res<SceneSource>,
    mode: Res<SceneMode>,
    mut shown: ResMut<ShownScene>,
    mut assets: ResMut<SceneAssets>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    items: Query<(Entity, &SceneItem)>,
    mut ui: Query<&mut Camera, (With<IsDefaultUiCamera>, Without<WorldCamera>)>,
    mut commands: Commands,
) {
    if !source.is_changed() || source.key == shown.key {
        return;
    }
    if let Some((generation, _)) = shown.key {
        // Everything goes, whatever generation it carries; the log says if anything was stale.
        let mut stale = 0;
        for (entity, item) in &items {
            stale += usize::from(item.generation != generation);
            commands.entity(entity).despawn();
        }
        info!("Scene cleared: generation={generation} stale={stale}");
    }
    *shown = ShownScene::default();
    let (Some(key), Some(world)) = (source.key, source.world.as_ref()) else {
        for mut camera in &mut ui {
            camera.order = 0;
            camera.clear_color = ClearColorConfig::Default;
            camera.output_mode = default();
        }
        return;
    };

    let started = Instant::now();
    let generation = key.0;
    let tag = SceneItem { generation };
    let mut plan = scene_plan(world);
    let items = plan.len();
    // `work` draws the workplaces that have models, with or without them.
    plan.retain(|block| {
        match block.look {
            Look::Furniture(kind) => super::models::of_station(kind).is_none(),
            // `exit` hangs them.
            Look::SectionDoor | Look::ToiletDoor | Look::RoomDoor => false,
            _ => true,
        }
    });
    let mut drawn = 0;
    match *mode {
        SceneMode::Blocks => {
            for block in &plan {
                spawn_block(
                    block,
                    tag,
                    &mut assets,
                    &mut meshes,
                    &mut materials,
                    &mut commands,
                );
            }
            drawn = plan.len();
        }
        SceneMode::Merged => {
            for (finish, skin) in surface::cover(world, &batches(&plan)) {
                let material = if let Some(material) = assets.finishes.get(&finish) {
                    material.clone()
                } else {
                    let material = materials.add(surface::material(
                        finish,
                        &mut images,
                        &mut assets.coverings,
                    ));
                    assets.finishes.insert(finish, material.clone());
                    material
                };
                commands.spawn((
                    Mesh3d(meshes.add(skin.mesh())),
                    MeshMaterial3d(material.clone()),
                    Transform::IDENTITY,
                    tag,
                ));
                drawn += 1;
            }
            // Markers stay separate: the inspection mode shows and hides them.
            for block in plan.iter().filter(|b| b.shape == Shape::Marker) {
                spawn_block(
                    block,
                    tag,
                    &mut assets,
                    &mut meshes,
                    &mut materials,
                    &mut commands,
                );
            }
        }
    }
    let views = viewpoints(world);
    let first = views[0];
    // Both cameras use the same intermediate target and MSAA. The later HUD can
    // write the complete composited image, eliminating the world's redundant blit.
    let fuse = doppely::perf::enabled()
        && std::env::args_os().any(|a| a == "--perf-fuse-output")
        && ui.iter().any(|camera| camera.is_active);
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 0,
            clear_color: ClearColorConfig::Custom(BACKGROUND),
            output_mode: if fuse {
                bevy::camera::CameraOutputMode::Skip
            } else {
                default()
            },
            ..default()
        },
        Tonemapping::Reinhard,
        Transform::from_translation(first.eye).looking_at(first.target, Vec3::Y),
        WorldCamera,
        super::air::lens(),
        tag,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: if super::light::dark_requested() {
                500.0
            } else {
                900.0
            },
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(15.0, 40.0, 25.0).looking_at(Vec3::ZERO, Vec3::Y),
        tag,
    ));
    for mut camera in &mut ui {
        camera.order = 2;
        camera.clear_color = ClearColorConfig::None;
        camera.output_mode = if fuse {
            bevy::camera::CameraOutputMode::Write {
                blend_state: Some(bevy::render::render_resource::BlendState::REPLACE),
                clear_color: ClearColorConfig::Default,
            }
        } else {
            default()
        };
    }
    *shown = ShownScene {
        key: Some(key),
        views,
        view: 0,
        inspect: false,
        items,
        drawn,
    };
    info!(
        "Scene built: generation={generation} items={items} drawn={drawn} mode={:?} elapsed_ms={:.1}",
        *mode,
        started.elapsed().as_secs_f64() * 1000.0
    );
}

fn spawn_block(
    block: &Block,
    tag: SceneItem,
    assets: &mut SceneAssets,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    commands: &mut Commands,
) {
    let mut entity = commands.spawn((
        Mesh3d(assets.mesh(block.shape, meshes)),
        MeshMaterial3d(assets.material(block.look, materials)),
        block.transform(),
        tag,
    ));
    if block.shape == Shape::Marker {
        entity.insert((SpawnMarker, Visibility::Hidden));
    }
}

/// F3 toggles the inspection mode, 1–8 pick a viewpoint while it is on. The match ends it and
/// does not let it start again.
pub fn inspect(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    member: Res<Membership>,
    mut shown: ResMut<ShownScene>,
    mut markers: Query<&mut Visibility, With<SpawnMarker>>,
    mut dev: Local<Option<bool>>,
) {
    let Some(keys) = keys else {
        return;
    };
    if shown.key.is_none() {
        return;
    }
    let dev = *dev.get_or_insert_with(|| std::env::args_os().any(|arg| arg == "--dev"));
    let allowed = member.role.is_none() || dev;
    let toggled = if allowed {
        keys.just_pressed(KeyCode::F3)
    } else {
        shown.inspect
    };
    if toggled {
        shown.inspect = !shown.inspect;
        shown.view = 0;
        let visible = if shown.inspect {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        for mut v in &mut markers {
            *v = visible;
        }
    }
    if !shown.inspect {
        return;
    }
    const DIGITS: [KeyCode; 8] = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
    ];
    if let Some(i) = DIGITS.iter().position(|k| keys.just_pressed(*k)) {
        shown.view = i.min(shown.views.len().saturating_sub(1));
    }
}

/// Puts the world camera at the current viewpoint (the overview outside the inspection mode).
pub fn place_camera(shown: Res<ShownScene>, mut camera: Query<&mut Transform, With<WorldCamera>>) {
    if !shown.is_changed() {
        return;
    }
    let Some(v) = shown.views.get(if shown.inspect { shown.view } else { 0 }) else {
        return;
    };
    for mut t in &mut camera {
        *t = Transform::from_translation(v.eye).looking_at(v.target, Vec3::Y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doppely::map::world::{Level, Owner, Slab};

    /// A tiny hand-made world: two floor slabs, a ceiling, no pieces.
    fn world(width: u32) -> WorldDescription {
        let slab = |level, x1| Slab {
            level,
            owner: Owner::Corridor,
            x0: 30_000,
            y0: 30_000,
            x1,
            y1: 34_000,
        };
        WorldDescription {
            slabs: vec![
                slab(Level::Floor, 30_000 + width),
                slab(Level::Floor, 31_000),
                slab(Level::Ceiling, 30_000 + width),
            ],
            ..Default::default()
        }
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
        ))
        .init_asset::<StandardMaterial>()
        .init_asset::<Image>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<Membership>()
        .add_plugins(ScenePlugin);
        app.world_mut().spawn((Camera2d, IsDefaultUiCamera));
        app.update();
        app
    }

    fn show(app: &mut App, key: Option<(u32, MapDigest)>, world: Option<WorldDescription>) {
        let mut source = app.world_mut().resource_mut::<SceneSource>();
        source.key = key;
        source.world = world;
        app.update();
        app.update();
    }

    fn count<F: bevy::ecs::query::QueryFilter>(app: &mut App) -> usize {
        let world = app.world_mut();
        world.query_filtered::<(), F>().iter(world).count()
    }

    fn ui_camera(app: &mut App) -> (isize, bool) {
        let world = app.world_mut();
        let c = world
            .query_filtered::<&Camera, With<IsDefaultUiCamera>>()
            .single(world)
            .unwrap();
        (c.order, matches!(c.clear_color, ClearColorConfig::None))
    }

    /// Entities that draw the plan in the given mode (no markers in these worlds).
    fn drawn(w: &WorldDescription, mode: SceneMode) -> usize {
        let plan = scene_plan(w);
        match mode {
            SceneMode::Blocks => plan.len(),
            SceneMode::Merged => batches(&plan).len(),
        }
    }

    #[test]
    fn one_scene_per_map_and_none_after_reset() {
        cycles(SceneMode::Merged);
        cycles(SceneMode::Blocks);
    }

    /// Ten maps in a row: the scene, its meshes and the materials do not grow (stage 3.8).
    fn cycles(mode: SceneMode) {
        let mut app = app();
        app.insert_resource(mode);
        assert_eq!(count::<With<SceneItem>>(&mut app), 0);
        assert_eq!(ui_camera(&mut app), (0, false));

        let mut sizes = Vec::new();
        for round in 0..10u32 {
            // A map arrives: blocks, one world camera, one light; UI over the scene.
            let w = world(2_000 + round * 100);
            let blocks = drawn(&w, mode);
            assert_eq!(scene_plan(&w).len(), 3);
            show(
                &mut app,
                Some((round + 1, [round as u8; 32])),
                Some(w.clone()),
            );
            assert_eq!(count::<With<SceneItem>>(&mut app), blocks + 2);
            let shown = app.world().resource::<ShownScene>();
            assert_eq!((shown.items, shown.drawn), (3, blocks));
            assert_eq!(count::<With<WorldCamera>>(&mut app), 1);
            assert_eq!(ui_camera(&mut app), (2, true));

            // The same map again (a repeated change, e.g. lobby updates or the match start
            // touching the assembler) keeps the very same entities.
            let ids = |app: &mut App| {
                let world = app.world_mut();
                let mut ids: Vec<Entity> = world
                    .query_filtered::<Entity, With<SceneItem>>()
                    .iter(world)
                    .collect();
                ids.sort();
                ids
            };
            let before = ids(&mut app);
            show(&mut app, Some((round + 1, [round as u8; 32])), Some(w));
            assert_eq!(ids(&mut app), before);

            // Leave / disconnect: nothing of the scene stays, the UI clears the screen again.
            show(&mut app, None, None);
            assert_eq!(count::<With<SceneItem>>(&mut app), 0);
            assert_eq!(ui_camera(&mut app), (0, false));

            let live = count::<()>(&mut app);
            let world = app.world();
            sizes.push((
                live,
                world.resource::<Assets<Mesh>>().len(),
                world.resource::<Assets<StandardMaterial>>().len(),
            ));
        }
        assert!(sizes.windows(2).all(|w| w[0] == w[1]), "{mode:?} {sizes:?}");
        // Blocks: two shared meshes (cube, ceiling plane); merged: the batches of a generation
        // go with it. Two looks (floor, ceiling) either way.
        let meshes = if mode == SceneMode::Blocks { 2 } else { 0 };
        assert_eq!((sizes[0].1, sizes[0].2), (meshes, 2), "{mode:?}");
    }

    #[test]
    fn a_new_map_replaces_the_old_one() {
        let mut app = app();
        show(&mut app, Some((1, [1; 32])), Some(world(2_000)));
        show(&mut app, Some((2, [2; 32])), Some(world(3_000)));
        let world = app.world_mut();
        let generations: Vec<u32> = world
            .query::<&SceneItem>()
            .iter(world)
            .map(|s| s.generation)
            .collect();
        assert!(!generations.is_empty() && generations.iter().all(|&g| g == 2));
    }

    #[test]
    fn f3_toggles_inspection_and_digits_pick_viewpoints() {
        let mut app = app();
        show(&mut app, Some((1, [1; 32])), Some(world(2_000)));
        let press = |app: &mut App, key: KeyCode| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release_all();
            keys.clear();
            keys.press(key);
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .clear();
        };
        // Digits do nothing outside the inspection mode.
        press(&mut app, KeyCode::Digit3);
        assert!(app.world().resource::<ShownScene>().label().is_empty());
        press(&mut app, KeyCode::F3);
        press(&mut app, KeyCode::Digit3);
        let shown = app.world().resource::<ShownScene>();
        assert!(shown.inspect && shown.view == 2);
        assert!(
            shown.label().starts_with("Inspection 3 / 8"),
            "{}",
            shown.label()
        );
        let v = shown.views[2];
        let world = app.world_mut();
        let t = *world
            .query_filtered::<&Transform, With<WorldCamera>>()
            .single(world)
            .unwrap();
        assert!((t.translation - v.eye).length() < 1e-4);
        press(&mut app, KeyCode::F3);
        assert!(app.world().resource::<ShownScene>().label().is_empty());

        // A match turns it off and keeps it off: nobody looks at the base from above.
        press(&mut app, KeyCode::F3);
        assert!(app.world().resource::<ShownScene>().inspect);
        app.world_mut().resource_mut::<Membership>().role = Some(Role::Employee);
        app.update();
        assert!(!app.world().resource::<ShownScene>().inspect);
        press(&mut app, KeyCode::F3);
        assert!(!app.world().resource::<ShownScene>().inspect);
    }
}
