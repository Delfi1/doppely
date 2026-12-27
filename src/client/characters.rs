//! Stage 4: characters on a client, with or without a window.
//!
//! The own body is predicted: every tick the wish of the player is sent to the server and at
//! once applied here by the server's own code ([`character::walk`]) against the same map
//! colliders; a differing answer of the server is corrected by Lightyear, which repeats the
//! ticks since. Other bodies are only interpolated between the positions received.

use avian3d::prelude::*;
use doppely::character::{self, Character, Intent};
use doppely::map::physics::{collider_components, static_boxes};
use leafwing_input_manager::prelude::{ActionState, InputMap};
use lightyear::prelude::client::input::InputSystems;

use super::*;

/// What the player wants now: set by the window's controls or by a script, sent every tick.
#[derive(Resource, Default)]
pub struct Wish(pub Intent);

/// A collider of the assembled map, as on the server.
#[derive(Component)]
pub struct MapStatic;

/// The player's own body.
pub type Own = (With<Character>, With<Predicted>);

/// Everybody else's bodies.
pub type Others = (With<Character>, With<Interpolated>);

/// Bodies whose input this client sends.
type Steered = (With<Character>, With<InputMap<PlayerAction>>);

type NewOwn = (Own, Without<InputMap<PlayerAction>>);

/// Writes [`Wish`]es for the next tick; skipped while ticks are repeated.
#[derive(SystemSet, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct WishSystems;

pub struct CharactersPlugin;

impl Plugin for CharactersPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(PredictionManager::default())
            .init_resource::<Wish>()
            .configure_sets(
                FixedPreUpdate,
                WishSystems
                    .in_set(InputSystems::WriteClientInputs)
                    .run_if(not(is_in_rollback)),
            )
            .add_systems(Update, (build_colliders, adopt).after(assemble_map))
            .add_systems(FixedPreUpdate, write.in_set(WishSystems))
            .add_systems(FixedUpdate, character::walk::<With<Predicted>>);
    }
}

/// Keeps the colliders of exactly the assembled map; none without one.
fn build_colliders(
    assembly: Res<Assembly>,
    old: Query<Entity, With<MapStatic>>,
    mut shown: Local<Option<(u32, doppely::map::wire::MapDigest)>>,
    mut commands: Commands,
) {
    if !assembly.is_changed() {
        return;
    }
    let ready = assembly.ready();
    let key = ready.map(|map| (map.generation, map.digest));
    if *shown == key {
        return;
    }
    *shown = key;
    for entity in &old {
        commands.entity(entity).despawn();
    }
    if let Some(map) = ready {
        for b in static_boxes(&map.world) {
            commands.spawn((collider_components(&b), MapStatic));
        }
    }
}

/// Completes the own body when it arrives: what moves it and the mark that sends its input.
fn adopt(
    bodies: Query<(Entity, &Rotation), NewOwn>,
    mut wish: ResMut<Wish>,
    mut commands: Commands,
) {
    for (entity, rotation) in &bodies {
        let (yaw, pitch) = character::look_angles(rotation.0);
        wish.0 = Intent::new(Vec2::ZERO, yaw, pitch, false);
        commands.entity(entity).insert((
            character::body(),
            // Empty on purpose: the keys are read by `play`, this only marks local input.
            InputMap::<PlayerAction>::default(),
            // Smooth between ticks for the camera.
            FrameInterpolate,
        ));
        info!("Own character received");
    }
}

pub fn write(
    wish: Res<Wish>,
    map: Query<(), With<MapStatic>>,
    mut inputs: Query<&mut ActionState<PlayerAction>, Steered>,
) {
    let mut intent = wish.0;
    if map.is_empty() {
        // Nothing to collide with yet: walking now would only be corrected later.
        intent.walk = Vec2::ZERO;
    }
    for mut input in &mut inputs {
        intent.write(&mut input);
    }
}
