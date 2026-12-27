//! Обучение нейросети и сбор батчей.
use std::collections::HashMap;

use avian3d::prelude::LinearVelocity;
use burn::{nn::*, prelude::*};
use doppely::*;

#[derive(Resource, Deref, DerefMut)]
pub struct ComputeDevice(pub Device);

impl FromWorld for ComputeDevice {
    fn from_world(_: &mut World) -> Self {
        #[cfg(not(feature = "cuda"))]
        let device = Device::flex();
        #[cfg(feature = "cuda")]
        let device = Device::cuda(0);

        Self(device.autodiff())
    }
}

pub const MAX_VISIBLE_OBJECTS: usize = 16;
const HIDDEN_SIZE: usize = 128;
/// Move (2), Rotation (2), Interact (1), Shift (1).
const ACTION_OUTPUT_SIZE: usize = 6;

const VIEW_RADIUS: f32 = 32.0;

/// Закодированные наблюдения, собранные для каждого игрока.
#[derive(Resource, Default)]
pub struct NpcObservations(pub HashMap<Entity, [f32; OBSERVATION_SIZE]>);

pub struct NpcPlugin;

impl Plugin for NpcPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ComputeDevice>()
            .init_resource::<Npc>()
            .init_resource::<NpcObservations>()
            .add_systems(Update, collect_nearby_objects);
    }
}

// Типы объектов которые видит нейронка
const PLAYER_FEATURE_COUNT: usize = 5;
const OBJECT_FEATURE_COUNT: usize = OBJECT_KIND_COUNT + 3 + 1;

pub const OBSERVATION_SIZE: usize =
    PLAYER_FEATURE_COUNT + MAX_VISIBLE_OBJECTS * OBJECT_FEATURE_COUNT;

/// Снимок объекта, уже преобразованный в локальные координаты игрока.
pub struct ObjectObservation {
    pub kind: GameObject,
    /// Положение относительно игрока в его локальных координатах.
    pub relative_position: Vec3,
    pub is_grabbed: bool,
}

/// Добавляется объектам, удерживаемым игроком.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct Grabbed;

/// Данные игрока до применения действия текущего тика.
pub struct NpcObservation {
    /// Локальная горизонтальная скорость: x — вбок, y — вперёд.
    /// Значения в игровых единицах в секунду.
    pub velocity_local: Vec2,
    /// Текущие углы в радианах.
    pub pitch: f32,
    pub yaw: f32,
    /// Игровые объекты в радиусе восприятия (без проверки препятствий).
    pub visible_objects: Vec<ObjectObservation>,
}

impl NpcObservation {
    pub fn encode(&self) -> [f32; OBSERVATION_SIZE] {
        let mut features = [0.0; OBSERVATION_SIZE];

        features[0] = (self.velocity_local.x / MAX_SPEED).clamp(-1.0, 1.0);
        features[1] = (self.velocity_local.y / MAX_SPEED).clamp(-1.0, 1.0);
        features[2] = (self.pitch / MAX_PITCH).clamp(-1.0, 1.0);
        features[3] = self.yaw.sin();
        features[4] = self.yaw.cos();

        let mut objects: Vec<&ObjectObservation> = self.visible_objects.iter().collect();
        objects.sort_by(|left, right| {
            left.relative_position
                .length_squared()
                .total_cmp(&right.relative_position.length_squared())
                .then_with(|| left.kind.index().cmp(&right.kind.index()))
                .then_with(|| {
                    left.relative_position
                        .x
                        .total_cmp(&right.relative_position.x)
                })
                .then_with(|| {
                    left.relative_position
                        .y
                        .total_cmp(&right.relative_position.y)
                })
                .then_with(|| {
                    left.relative_position
                        .z
                        .total_cmp(&right.relative_position.z)
                })
        });

        for (slot, object) in objects.into_iter().take(MAX_VISIBLE_OBJECTS).enumerate() {
            let start = PLAYER_FEATURE_COUNT + slot * OBJECT_FEATURE_COUNT;
            let kind_index = object.kind.index();
            features[start + kind_index] = 1.0;

            let position = object.relative_position / VIEW_RADIUS;
            features[start + OBJECT_KIND_COUNT] = position.x.clamp(-1.0, 1.0);
            features[start + OBJECT_KIND_COUNT + 1] = position.y.clamp(-1.0, 1.0);
            features[start + OBJECT_KIND_COUNT + 2] = position.z.clamp(-1.0, 1.0);
            features[start + OBJECT_KIND_COUNT + 3] = if object.is_grabbed { 1.0 } else { 0.0 };
        }

        features
    }
}

#[derive(Module, Debug)]
pub struct NpcModel {
    linear_inner: Linear,
    linear_outer: Linear,
    dropout: Dropout,
    gelu: Gelu,
}

#[derive(Resource)]
pub struct Npc {
    pub model: NpcModel,
}

impl NpcModel {
    pub fn forward(&self, input: Tensor<2>) -> Tensor<2> {
        let hidden = self.linear_inner.forward(input);
        let hidden = self.gelu.forward(hidden);
        let hidden = self.dropout.forward(hidden);
        self.linear_outer.forward(hidden)
    }
}

impl FromWorld for Npc {
    fn from_world(world: &mut World) -> Self {
        let device = world.get_resource_or_init::<ComputeDevice>().0.clone();

        Self {
            model: NpcModel {
                linear_inner: LinearConfig::new(OBSERVATION_SIZE, HIDDEN_SIZE).init(&device),
                linear_outer: LinearConfig::new(HIDDEN_SIZE, ACTION_OUTPUT_SIZE).init(&device),
                dropout: DropoutConfig::new(0.1).init().freeze(),
                gelu: Gelu::new(),
            },
        }
    }
}

fn collect_nearby_objects(
    mut observations: ResMut<NpcObservations>,
    objects: Query<(
        Entity,
        &GameObject,
        &Transform,
        Option<&LinearVelocity>,
        Option<&Grabbed>,
    )>,
) {
    let objects: Vec<_> = objects
        .iter()
        .map(|(entity, kind, transform, velocity, grabbed)| {
            (
                entity,
                *kind,
                transform.translation,
                transform.rotation,
                velocity.map(|velocity| velocity.0),
                grabbed.is_some(),
            )
        })
        .collect();

    observations.0.clear();
    let radius_squared = VIEW_RADIUS.max(0.0).powi(2);

    for &(player_entity, kind, position, rotation, velocity, _) in &objects {
        if !matches!(kind, GameObject::Player) {
            continue;
        }

        let (yaw, pitch, _) = rotation.to_euler(EulerRot::YXZ);
        let inverse_rotation = rotation.inverse();
        let velocity_local = velocity
            .map(|velocity| inverse_rotation * velocity)
            .unwrap_or(Vec3::ZERO);

        let visible_objects = objects
            .iter()
            .filter_map(
                |&(entity, object_kind, object_position, _, _, is_grabbed)| {
                    if entity == player_entity {
                        return None;
                    }

                    let relative_position = inverse_rotation * (object_position - position);
                    (relative_position.length_squared() <= radius_squared).then_some(
                        ObjectObservation {
                            kind: object_kind,
                            relative_position,
                            is_grabbed,
                        },
                    )
                },
            )
            .collect();

        let observation = NpcObservation {
            velocity_local: Vec2::new(velocity_local.x, -velocity_local.z),
            pitch,
            yaw,
            visible_objects,
        };
        observations.0.insert(player_entity, observation.encode());
    }
}
