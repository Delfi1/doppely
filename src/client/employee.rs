//! Stage 6A: the body that others are drawn with, built into the client like [`super::models`].
//!
//! The model brings the bones and the clips `idle`, `walk` and `run`. The clips follow the
//! visible speed of the body alone; the look, the turned legs and the arms that hold something
//! are put over them every frame. Nothing here is sent or received, and all employees look and
//! move the same (D05). Without the model `play` draws its capsules.
//!
//! Stage 7: gestures. The server says which one a body shows ([`Gesture`]); the pose of the arm
//! is made here ([`signal`]). The hand of the model has two thick fingers in one bone and a
//! thumb; [`split`] gives each finger a joint of its own. One hand counts to three, two to five.
//!
//! Work, blows and what is lifted have clips of their own ([`Deed`]), played over the steps when
//! the server says so ([`Stance`]).
//!
//! The number on the back and the bands on the shoulders ([`Suit`]) are what tells one employee
//! from another; they are fixed to the bones.

use std::f32::consts::PI;

use avian3d::prelude::{Position, Rotation};

use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::animation::{AnimatedBy, AnimationPlayer, AnimationTargetId};
use bevy::app::AnimationSystems;
use bevy::asset::LoadState;
use bevy::asset::io::embedded::EmbeddedAssetRegistry;
use bevy::camera::primitives::Aabb;
use bevy::gltf::{Gltf, GltfMaterial, GltfMesh, GltfNode, GltfSkin};
use bevy::mesh::VertexAttributeValues;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::pbr::gltf::standard_material_from_gltf_material;
use doppely::character::{self, HEIGHT};
use doppely::day::{Doing, Stance};
use doppely::gesture::{Gesture, GestureKind};
use doppely::suit::{COLOURS, Suit};
use doppely::work::{Hands, ItemKind};

use super::play::Avatar;
use super::work::lettering;
use super::*;

const FILE: &[u8] = include_bytes!("../../assets/models/chr_employee.glb");
const PATH: &str = "models/chr_employee.glb";
const CLIPS: [&str; 3] = ["idle", "walk", "run"];
/// Hit by the serum: on the back and on the face.
const FALLS: [&str; 2] = ["death", "death_front"];
/// The steps give way to the fall in this long, seconds.
const GIVE_WAY: f32 = 0.15;
/// Speeds the steps of `walk` and `run` are made for, m/s, and the way of one cycle, m.
const WALK: (f32, f32) = (1.5, 1.5);
const RUN: (f32, f32) = (4.0, 4.0 * 2.0 / 3.0);
/// The left foot comes down this much later in `run`, in cycles.
const RUN_LAG: f32 = 0.88;
/// Faster than anybody runs: the body was moved, it did not walk.
const JUMP: f32 = 15.0;
/// How fast the speed, the legs and the arms follow, seconds.
const SPEED_LAG: f32 = 0.08;
const TURN_LAG: f32 = 0.1;
const ARM_LAG: f32 = 0.12;
/// The head does not bend further up or down.
const NOD: f32 = 1.1;
/// A gesture comes and goes in this long, seconds; between two the wrist follows with a lag.
const FADE: f32 = 0.18;
const SIGN_LAG: f32 = 0.06;
/// A deed comes and goes in this long, seconds.
const ACT_FADE: f32 = 0.1;
/// Clips of deeds leave the bones of this mask group to the steps.
const LEGS: u32 = 0;
const LEG_BONES: [&str; 8] = [
    "root", "hips", "thigh.L", "shin.L", "foot.L", "thigh.R", "shin.R", "foot.R",
];
/// The hand touches the floor in `pick_up`: what is lifted is in the hands from here on.
const LIFTED: f32 = 11.0 / 30.0;
/// The needle is in the suit in `inject` from here to there.
const INJECTED: (f32, f32) = (12.0 / 30.0, 38.0 / 30.0);
/// Between the two fingers of a hand, metres to the thumb's side of its middle.
const GAP: f32 = 0.0035;
/// The number on the back, in the space of the model: its size and middle, just off the vest.
const PLATE: Vec2 = Vec2::new(0.3, 0.11);
const PLATE_AT: Vec3 = Vec3::new(0.0, 1.341, -0.169);
/// A band around each upper arm, close to the shoulder: where its middle is (the right arm is
/// at -X) and its half height, length and half depth.
const BAND_AT: Vec3 = Vec3::new(0.29, 1.353, 0.0);
const BAND: Vec3 = Vec3::new(0.092, 0.055, 0.106);

#[derive(Clone)]
struct Bone {
    name: String,
    parent: Option<usize>,
    at: Transform,
    target: AnimationTargetId,
}

/// What every avatar is spawned from.
struct Rig {
    /// Parents first; the first one is the model itself.
    bones: Vec<Bone>,
    joints: Vec<usize>,
    binds: Handle<SkinnedMeshInverseBindposes>,
    mesh: Handle<Mesh>,
    preview_material: Handle<StandardMaterial>,
    material: Handle<StandardMaterial>,
    graph: Handle<AnimationGraph>,
    clips: [AnimationNodeIndex; 3],
    falls: [AnimationNodeIndex; 2],
    /// Of [`Deed::ALL`], with their lengths in seconds.
    deeds: [(AnimationNodeIndex, f32); 6],
    /// Seconds.
    lengths: [f32; 3],
    parts: Parts,
    plate: Handle<Mesh>,
    /// What shows through a torn suit, see [`tears`].
    tears: Option<Handle<Mesh>>,
    under: Handle<StandardMaterial>,
    band: Handle<Mesh>,
    /// One for every colour of [`COLOURS`].
    paints: Vec<Handle<StandardMaterial>>,
}

impl Rig {
    /// Where a bone stands in the rest pose, relative to the model.
    fn rest(&self, bone: usize) -> Transform {
        match self.bones[bone].parent {
            None => Transform::IDENTITY,
            Some(parent) => self.rest(parent) * self.bones[bone].at,
        }
    }
}

/// Bones moved by the code.
struct Parts {
    root: usize,
    spine: usize,
    chest: usize,
    neck: usize,
    head: usize,
    /// Upper arm, forearm, hand; left, right.
    arms: [[usize; 3]; 2],
    /// The finger next to the thumb, the other one and the thumb.
    fingers: [[usize; 3]; 2],
}

#[derive(Resource, Default)]
pub struct Employee {
    waiting: Option<Handle<Gltf>>,
    rig: Option<Rig>,
}

/// Nobody is dressed before it is known whether there is a model.
pub fn settled(employee: Option<Res<Employee>>) -> bool {
    employee.is_none_or(|employee| employee.waiting.is_none())
}

pub struct EmployeePlugin;

impl Plugin for EmployeePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Employee>()
            .add_systems(Update, unpack.run_if(not(settled)))
            .add_systems(
                PostUpdate,
                (
                    stride
                        .after(super::play::pose_avatars)
                        .before(AnimationSystems),
                    (pose, wear, tear)
                        .after(AnimationSystems)
                        .before(TransformSystems::Propagate),
                ),
            );
        // Measurement runs can draw the capsules instead, to compare.
        let plain = |arg: &str| arg == "--perf-shapes" || arg == "--perf-capsules";
        if doppely::perf::enabled() && std::env::args().any(|arg| plain(arg.as_str())) {
            return;
        }
        let registry = app.world().resource::<EmbeddedAssetRegistry>();
        registry.insert_asset(PATH.into(), PATH.as_ref(), FILE);
        app.add_systems(
            Startup,
            |server: Res<AssetServer>, mut employee: ResMut<Employee>| {
                employee.waiting = Some(server.load(format!("embedded://{PATH}")));
            },
        );
    }
}

/// Everything the model is read from.
#[derive(bevy::ecs::system::SystemParam)]
struct Files<'w> {
    files: Res<'w, Assets<Gltf>>,
    nodes: Res<'w, Assets<GltfNode>>,
    forms: Res<'w, Assets<GltfMesh>>,
    skins: Res<'w, Assets<GltfSkin>>,
    paints: Res<'w, Assets<GltfMaterial>>,
    clips: Res<'w, Assets<AnimationClip>>,
}

fn unpack(
    server: Res<AssetServer>,
    files: Files,
    mut employee: ResMut<Employee>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut binds: ResMut<Assets<SkinnedMeshInverseBindposes>>,
) {
    let Some(file) = &employee.waiting else {
        return;
    };
    let loaded = server.is_loaded_with_dependencies(file);
    let failed = matches!(server.load_state(file), LoadState::Failed(_))
        || (server.get_recursive_dependency_load_state(file)).is_some_and(|s| s.is_failed());
    if !loaded && !failed {
        return;
    }
    let rig = (files.files.get(file).filter(|_| loaded)).and_then(|file| {
        rig(
            file,
            &files,
            &mut materials,
            &mut graphs,
            &mut meshes,
            &mut binds,
        )
    });
    match &rig {
        Some(rig) => info!("Employee model ready: {} bones", rig.joints.len()),
        None => warn!("The employee model did not load, capsules are drawn"),
    }
    *employee = Employee { waiting: None, rig };
}

fn rig(
    file: &Gltf,
    files: &Files,
    materials: &mut Assets<StandardMaterial>,
    graphs: &mut Assets<AnimationGraph>,
    meshes: &mut Assets<Mesh>,
    binds: &mut Assets<SkinnedMeshInverseBindposes>,
) -> Option<Rig> {
    let mut bones = Vec::new();
    let mut handles = Vec::new();
    let mut body = None;
    let mut queue = vec![(
        file.named_nodes.get("employee_rig")?.clone(),
        None,
        Vec::new(),
    )];
    while let Some((handle, parent, mut path)) = queue.pop() {
        let node = files.nodes.get(&handle)?;
        if let (Some(form), Some(skin)) = (&node.mesh, &node.skin) {
            body = Some((files.forms.get(form)?, files.skins.get(skin)?));
            continue;
        }
        path.push(Name::new(node.name.clone()));
        let index = bones.len();
        bones.push(Bone {
            name: node.name.clone(),
            parent,
            at: node.transform,
            target: AnimationTargetId::from_names(path.iter()),
        });
        handles.push(handle);
        let children = node.children.iter();
        queue.extend(children.map(|child| (child.clone(), Some(index), path.clone())));
    }
    let (form, skin) = body?;
    let mut joints = (skin.joints.iter())
        .map(|joint| handles.iter().position(|handle| handle == joint))
        .collect::<Option<Vec<_>>>()?;
    let part = form.primitives.first()?;
    let paint = files.paints.get(part.material.as_ref()?)?;
    let find = |name: &str| bones.iter().position(|bone| bone.name == name);
    let arm = |side: &str| -> Option<[usize; 3]> {
        Some([
            find(&format!("upper_arm.{side}"))?,
            find(&format!("forearm.{side}"))?,
            find(&format!("hand.{side}"))?,
        ])
    };
    let fingers = |side: &str| -> Option<[usize; 3]> {
        let both = find(&format!("fingers.{side}"))?;
        Some([both, both, find(&format!("thumb.{side}"))?])
    };
    let mut parts = Parts {
        root: find("root")?,
        spine: find("spine")?,
        chest: find("chest")?,
        neck: find("neck")?,
        head: find("head")?,
        arms: [arm("L")?, arm("R")?],
        fingers: [fingers("L")?, fingers("R")?],
    };
    let mut mesh = meshes.get(&part.mesh)?.clone();
    let mut poses = binds.get(&skin.inverse_bind_matrices)?.to_vec();
    for arm in 0..2 {
        let [both, _, _] = parts.fingers[arm];
        let joint = |bone: usize| joints.iter().position(|&joint| joint == bone);
        let (old, hand) = (joint(both)?, joint(parts.arms[arm][2])?);
        split(&mut mesh, old, joints.len(), poses[hand], thumb_side(arm))?;
        // The same place and the same clips as the bone it comes from.
        let first = Bone {
            name: format!("{}.first", bones[both].name),
            ..bones[both].clone()
        };
        parts.fingers[arm][0] = bones.len();
        joints.push(bones.len());
        poses.push(poses[old]);
        bones.push(first);
    }
    let torn = tears(&mesh);
    // The local preview shows the entire mesh, so there are no open cut surfaces.
    // Its camera does not use the lighting of the map.
    let mut preview_paint = standard_material_from_gltf_material(paint);
    preview_paint.unlit = true;
    let mut graph = AnimationGraph::new();
    let mut clips = [AnimationNodeIndex::default(); 3];
    let mut falls = [AnimationNodeIndex::default(); 2];
    let mut lengths = [0.0; 3];
    for (i, name) in CLIPS.into_iter().enumerate() {
        let clip = file.named_animations.get(name)?;
        lengths[i] = files.clips.get(clip)?.duration();
        clips[i] = graph.add_clip(clip.clone(), 1.0, graph.root);
    }
    for (i, name) in FALLS.into_iter().enumerate() {
        falls[i] = graph.add_clip(file.named_animations.get(name)?.clone(), 1.0, graph.root);
    }
    for bone in (bones.iter()).filter(|bone| LEG_BONES.contains(&bone.name.as_str())) {
        graph.add_target_to_mask_group(bone.target, LEGS);
    }
    let mut deeds = [(AnimationNodeIndex::default(), 0.0); 6];
    for (deed, to) in Deed::ALL.into_iter().zip(&mut deeds) {
        let clip = file.named_animations.get(deed.clip())?;
        // Nobody squats without the legs.
        let mask = if deed == Deed::Lift { 0 } else { 1 << LEGS };
        let node = graph.add_clip_with_mask(clip.clone(), mask, 1.0, graph.root);
        *to = (node, files.clips.get(clip)?.duration());
    }
    Some(Rig {
        joints,
        binds: binds.add(SkinnedMeshInverseBindposes::from(poses)),
        mesh: meshes.add(mesh),
        preview_material: materials.add(preview_paint),
        material: materials.add(standard_material_from_gltf_material(paint)),
        graph: graphs.add(graph),
        clips,
        falls,
        deeds,
        lengths,
        parts,
        bones,
        plate: meshes.add(Rectangle::from_size(PLATE)),
        tears: torn.map(|mesh| meshes.add(mesh)),
        under: materials.add(StandardMaterial {
            base_color: Color::srgb(0.02, 0.02, 0.025),
            perceptual_roughness: 1.0,
            ..default()
        }),
        // Along the arm, which lies along X in the rest pose.
        band: meshes.add(
            Cylinder::new(1.0, 1.0)
                .mesh()
                .resolution(12)
                .build()
                .scaled_by(BAND)
                .rotated_by(Quat::from_rotation_z(-PI / 2.0)),
        ),
        paints: (COLOURS.iter())
            .map(|&(_, [r, g, b])| {
                materials.add(StandardMaterial {
                    base_color: Color::srgb(r, g, b),
                    // To be told apart in a dim room too.
                    emissive: LinearRgba::from(Color::srgb(r, g, b)) * 0.12,
                    perceptual_roughness: 0.7,
                    ..default()
                })
            })
            .collect(),
    })
}

/// Hands the finger next to the thumb over from the joint `old` to the joint `new`. `to_hand`
/// brings a point of the mesh into the space of the hand.
fn split(mesh: &mut Mesh, old: usize, new: usize, to_hand: Mat4, side: f32) -> Option<()> {
    let places = (mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?).to_vec();
    let Some(VertexAttributeValues::Uint16x4(joints)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_JOINT_INDEX)
    else {
        return None;
    };
    for (joints, place) in joints.iter_mut().zip(places) {
        if to_hand.transform_point3(place.into()).x * side > GAP {
            for joint in joints.iter_mut().filter(|joint| **joint == old as u16) {
                *joint = new as u16;
            }
        }
    }
    Some(())
}

/// Three slits across the suit, seen from the front as (x, y) of the model in the rest pose:
/// upper end, lower end and half width in the middle, metres.
const SLITS: [(Vec2, Vec2, f32); 3] = [
    (Vec2::new(-0.19, 1.42), Vec2::new(0.08, 1.1), 0.017),
    (Vec2::new(-0.11, 1.45), Vec2::new(0.17, 1.12), 0.024),
    (Vec2::new(-0.02, 1.46), Vec2::new(0.21, 1.2), 0.015),
];

const UNDER_PLATE: f32 = 0.24;

#[derive(Clone, Copy)]
struct Corner {
    at: Vec3,
    normal: Vec3,
    /// Joints and their weights.
    by: [(u16, f32); 4],
}

impl Corner {
    /// Between two corners of the same surface.
    fn between(self, other: Self, part: f32) -> Self {
        let mut by: Vec<(u16, f32)> = Vec::new();
        for (corner, share) in [(self, 1.0 - part), (other, part)] {
            for (joint, weight) in corner.by {
                match by.iter_mut().find(|(known, _)| *known == joint) {
                    Some((_, sum)) => *sum += weight * share,
                    None => by.push((joint, weight * share)),
                }
            }
        }
        by.sort_by(|a, b| b.1.total_cmp(&a.1));
        by.resize(4, (0, 0.0));
        let all: f32 = by.iter().map(|(_, weight)| weight).sum();
        Self {
            at: self.at.lerp(other.at, part),
            normal: self
                .normal
                .lerp(other.normal, part)
                .normalize_or(self.normal),
            by: std::array::from_fn(|i| (by[i].0, by[i].1 / all)),
        }
    }
}

/// The parts of the suit under the [`SLITS`], cut out of its own surface front and back and
/// lifted off it a little: they move with the body like the suit itself.
fn tears(mesh: &Mesh) -> Option<Mesh> {
    let places = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
    let normals = mesh.attribute(Mesh::ATTRIBUTE_NORMAL)?.as_float3()?;
    let Some(VertexAttributeValues::Uint16x4(joints)) = mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
    else {
        return None;
    };
    let Some(VertexAttributeValues::Float32x4(weights)) =
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)
    else {
        return None;
    };
    let corner = |i: usize| Corner {
        at: places[i].into(),
        normal: normals[i].into(),
        by: std::array::from_fn(|n| (joints[i][n], weights[i][n])),
    };
    let indices: Vec<usize> = match mesh.indices() {
        Some(indices) => indices.iter().collect(),
        None => (0..places.len()).collect(),
    };
    let mut cut: Vec<Corner> = Vec::new();
    for triangle in indices.chunks_exact(3) {
        // The model looks along +Z. On the back they are under the plate: the number stays legible.
        let back = triangle.iter().map(|&i| normals[i][2]).sum::<f32>() < 0.0;
        let down = Vec2::NEG_Y * if back { UNDER_PLATE } else { 0.0 };
        for (top, end, half) in SLITS {
            let (top, end) = (top + down, end + down);
            let along = (end - top).normalize();
            let aside = along.perp() * half;
            let middle = (top + end) / 2.0;
            // A long rhombus, its corners in order.
            let edge = [top, middle + aside, end, middle - aside];
            let mut shape: Vec<Corner> = triangle.iter().map(|&i| corner(i)).collect();
            for (i, from) in edge.into_iter().enumerate() {
                let way = edge[(i + 1) % 4] - from;
                let inside = way.perp().dot(middle - from).signum();
                let depth = |c: &Corner| inside * way.perp().dot(c.at.xy() - from);
                let mut kept = Vec::new();
                for (n, one) in shape.iter().enumerate() {
                    let two = &shape[(n + 1) % shape.len()];
                    let (a, b) = (depth(one), depth(two));
                    if a >= 0.0 {
                        kept.push(*one);
                    }
                    if (a >= 0.0) != (b >= 0.0) {
                        kept.push(one.between(*two, a / (a - b)));
                    }
                }
                shape = kept;
            }
            for n in 1..shape.len().saturating_sub(1) {
                cut.extend([shape[0], shape[n], shape[n + 1]]);
            }
        }
    }
    if cut.is_empty() {
        return None;
    }
    let list = |of: &dyn Fn(&Corner) -> Vec3| -> Vec<[f32; 3]> {
        cut.iter().map(|corner| of(corner).to_array()).collect()
    };
    let mut out = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    out.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        list(&|corner| corner.at + corner.normal * 0.004),
    );
    out.insert_attribute(Mesh::ATTRIBUTE_NORMAL, list(&|corner| corner.normal));
    out.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32, 0.0]; cut.len()]);
    out.insert_attribute(
        Mesh::ATTRIBUTE_JOINT_INDEX,
        VertexAttributeValues::Uint16x4(cut.iter().map(|c| c.by.map(|(joint, _)| joint)).collect()),
    );
    out.insert_attribute(
        Mesh::ATTRIBUTE_JOINT_WEIGHT,
        cut.iter()
            .map(|c| c.by.map(|(_, weight)| weight))
            .collect::<Vec<[f32; 4]>>(),
    );
    Some(out)
}

/// Whoever was struck shows it.
fn tear(
    employee: Res<Employee>,
    avatars: Query<&Avatar>,
    stances: Query<&Stance>,
    mut figures: Query<(Entity, &mut Figure)>,
    mut commands: Commands,
) {
    let Some(rig) = &employee.rig else {
        return;
    };
    let Some(mesh) = &rig.tears else {
        return;
    };
    for (model, mut figure) in &mut figures {
        let torn = (avatars.get(figure.avatar))
            .and_then(|avatar| stances.get(avatar.of))
            .is_ok_and(|stance| stance.torn)
            && avatars.get(figure.avatar).is_ok_and(|a| !a.gesture_preview);
        if !torn || figure.torn {
            continue;
        }
        figure.torn = true;
        commands.entity(model).with_child((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(rig.under.clone()),
            SkinnedMesh {
                inverse_bindposes: rig.binds.clone(),
                joints: (rig.joints.iter())
                    .map(|&joint| figure.bones[joint])
                    .collect(),
            },
            Aabb {
                center: Vec3::new(0.0, HEIGHT / 2.0, 0.0).into(),
                half_extents: Vec3::new(0.8, 1.1, 0.8).into(),
            },
        ));
    }
}

/// The moving model inside an avatar.
#[derive(Component)]
pub struct Figure {
    pub avatar: Entity,
    bones: Vec<Entity>,
    last: Option<Vec3>,
    /// Visible velocity in world space, smoothed.
    velocity: Vec3,
    /// Of the steps, cycles.
    phase: f32,
    idle: f32,
    /// Of the legs, to the left of where the body faces.
    turn: f32,
    /// 1 when stepping forward, -1 back.
    step: f32,
    /// Where the wrists are held, relative to the model, and how much; left, right.
    arms: [(Vec3, f32); 2],
    /// Where what the hands hold and the screen are now, relative to the middle of the avatar:
    /// they go with the hands.
    pub load: Transform,
    pub screen: Transform,
    showing: Option<Showing>,
    /// Whether the number and the bands are on.
    worn: bool,
    /// Whether the slits are cut.
    torn: bool,
    /// The deed shown, its time and how much of it is on, 0 to 1.
    act: Option<(Deed, f32, f32)>,
    /// What the deeds are told by, as last seen.
    seen: Option<Stance>,
}

/// What a body does with a clip of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Deed {
    Strike,
    Hit,
    Inject,
    Work,
    Press,
    Lift,
}

impl Deed {
    const ALL: [Self; 6] = [
        Self::Strike,
        Self::Hit,
        Self::Inject,
        Self::Work,
        Self::Press,
        Self::Lift,
    ];

    fn clip(self) -> &'static str {
        match self {
            Self::Strike => "strike",
            Self::Hit => "hit",
            Self::Inject => "inject",
            Self::Work => "work",
            Self::Press => "press",
            Self::Lift => "pick_up",
        }
    }

    /// Whether E is still held for it.
    fn goes_on(self, stance: &Stance) -> bool {
        match self {
            Self::Work => stance.doing == Doing::Work,
            Self::Inject => stance.doing == Doing::Inject,
            _ => false,
        }
    }

    /// What has begun between two states of a body and where in the clip, seconds. The blow
    /// received goes before everything else.
    fn begun(was: &Stance, now: &Stance, full: bool) -> Option<(Self, f32)> {
        if now.torn && !was.torn {
            Some((Self::Hit, 0.0))
        } else if now.blows != was.blows {
            Some((Self::Strike, 0.0))
        } else if now.doing != was.doing && now.doing != Doing::Nothing {
            let inject = now.doing == Doing::Inject;
            Some((if inject { Self::Inject } else { Self::Work }, 0.0))
        } else if now.grabs != was.grabs {
            Some((Self::Lift, if full { LIFTED } else { 0.0 }))
        } else if now.presses != was.presses {
            Some((Self::Press, 0.0))
        } else {
            None
        }
    }

    /// How much of the arms it takes from what they hold.
    fn arms(self, held: Option<ItemKind>) -> f32 {
        let both = matches!(held, Some(ItemKind::Crate | ItemKind::Parcel));
        let takes = match self {
            Self::Strike | Self::Inject | Self::Press => !both,
            Self::Hit | Self::Work | Self::Lift => held.is_none(),
        };
        f32::from(takes)
    }
}

/// A gesture as far as this window has drawn it.
struct Showing {
    what: Gesture,
    /// Seconds since it was first seen.
    age: f32,
    /// How much of the pose is on, 0 to 1.
    weight: f32,
    /// Where the wrists are heading now, relative to the model.
    wrists: [Option<Vec3>; 2],
}

impl Employee {
    /// Puts the model into `avatar`; `false` without one.
    pub fn dress(&self, avatar: Entity, gesture_preview: bool, commands: &mut Commands) -> bool {
        let Some(rig) = &self.rig else {
            return false;
        };
        let mut player = AnimationPlayer::default();
        for clip in rig.clips {
            // `stride` sets the time itself.
            player.play(clip).pause().set_weight(0.0);
        }
        for (clip, _) in rig.deeds {
            player.play(clip).pause().set_weight(0.0);
        }
        let mut bones: Vec<Entity> = Vec::new();
        for bone in &rig.bones {
            let entity = commands
                .spawn((bone.at, Visibility::default(), bone.target))
                .id();
            let parent = bone.parent.map_or(avatar, |parent| bones[parent]);
            commands.entity(parent).add_child(entity);
            bones.push(entity);
        }
        let model = bones[0];
        for bone in &bones {
            commands.entity(*bone).insert(AnimatedBy(model));
        }
        commands.entity(model).with_child((
            Mesh3d(rig.mesh.clone()),
            MeshMaterial3d(if gesture_preview {
                rig.preview_material.clone()
            } else {
                rig.material.clone()
            }),
            if gesture_preview {
                bevy::camera::visibility::RenderLayers::layer(super::mid::LAYER)
            } else {
                bevy::camera::visibility::RenderLayers::default()
            },
            SkinnedMesh {
                inverse_bindposes: rig.binds.clone(),
                joints: rig.joints.iter().map(|&joint| bones[joint]).collect(),
            },
            // Arms and legs stay inside of it in every clip.
            Aabb {
                center: Vec3::new(0.0, HEIGHT / 2.0, 0.0).into(),
                half_extents: Vec3::new(0.8, 1.1, 0.8).into(),
            },
        ));
        commands.entity(model).insert((
            Transform::from_isometry(model_place()),
            player,
            AnimationGraphHandle(rig.graph.clone()),
            Figure {
                avatar,
                last: None,
                velocity: Vec3::ZERO,
                phase: 0.0,
                // Not all in step.
                idle: avatar.index_u32() as f32 * 0.7,
                turn: 0.0,
                step: 1.0,
                arms: default(),
                load: default(),
                screen: default(),
                showing: None,
                worn: false,
                torn: false,
                act: None,
                seen: None,
                bones,
            },
        ));
        true
    }

    pub fn drawn(&self) -> bool {
        self.rig.is_some()
    }
}

/// Weights of [`CLIPS`] at a speed and the way one cycle of steps takes.
fn gait(speed: f32) -> ([f32; 3], f32) {
    let run = ((speed - WALK.0) / (RUN.0 - WALK.0)).clamp(0.0, 1.0);
    let going = (speed / WALK.0).clamp(0.0, 1.0);
    ([1.0 - going, going - run, run], WALK.1.lerp(RUN.1, run))
}

/// Where the legs point when going `way` (the model looks along +Z) and whether they step
/// forward (1) or back (-1); `step` is what they do now.
fn legs(way: Vec3, step: f32) -> (f32, f32) {
    let angle = f32::atan2(way.x, way.z);
    // Straight to the side both are right: keep the one in use.
    let edge = PI / 2.0 + 0.15 * step;
    if angle.abs() <= edge {
        (angle, 1.0)
    } else {
        (angle - PI * angle.signum(), -1.0)
    }
}

/// Part of the way covered in `dt` by something that lags behind by about `lag`.
fn follow(dt: f32, lag: f32) -> f32 {
    1.0 - (-dt / lag).exp()
}

/// Steps as long as the way: clips, their weights and times from how the body moves.
fn stride(
    time: Res<Time>,
    employee: Res<Employee>,
    avatars: Query<(&Transform, &Avatar)>,
    bodies: Query<(
        &Stance,
        Option<&Hands>,
        Option<&Position>,
        Option<&Rotation>,
    )>,
    mut figures: Query<(&mut Figure, &mut AnimationPlayer, &Children)>,
    mut boxes: Query<&mut Aabb, With<SkinnedMesh>>,
) {
    let (dt, Some(rig)) = (time.delta_secs(), &employee.rig) else {
        return;
    };
    if dt <= 0.0 {
        return;
    }
    for (mut figure, mut player, parts) in &mut figures {
        let Ok((place, avatar)) = avatars.get(figure.avatar) else {
            continue;
        };
        // Nobody walks while falling.
        let mut standing = 1.0;
        if let Some((fall, age)) = avatar.fall {
            standing = (1.0 - age / GIVE_WAY).max(0.0);
            let clip = rig.falls[usize::from(fall.front)];
            if !player.is_playing_animation(clip) {
                player.play(clip).pause();
                // It lies far out of the box of somebody who stands.
                for &part in parts {
                    if let Ok(mut aabb) = boxes.get_mut(part) {
                        aabb.half_extents = Vec3::new(1.9, 1.1, 1.9).into();
                    }
                }
            }
            if let Some(clip) = player.animation_mut(clip) {
                clip.set_weight(1.0 - standing).set_seek_time(age);
            }
        }
        // For the preview, the camera-space doll stands on screen while the actual
        // employee walks; use the body's movement and yaw for the walking clip.
        let network_body = bodies.get(avatar.of).ok();
        let now = if avatar.fall.is_some() {
            figure.last.unwrap_or(place.translation)
        } else if avatar.gesture_preview {
            network_body
                .and_then(|(_, _, at, _)| at)
                .map_or(place.translation, |at| at.0)
        } else {
            place.translation
        };
        let mut velocity = (now - figure.last.unwrap_or(now)).with_y(0.0) / dt;
        if velocity.length() > JUMP {
            velocity = Vec3::ZERO;
        }
        figure.last = Some(now);
        figure.velocity = figure.velocity.lerp(velocity, follow(dt, SPEED_LAG));
        let speed = figure.velocity.length();
        let (weights, cycle) = gait(speed);

        let facing = if avatar.gesture_preview {
            network_body
                .and_then(|(_, _, _, look)| look)
                .map_or(place.rotation, |look| {
                    Quat::from_rotation_y(character::look_angles(look.0).0)
                })
        } else {
            place.rotation
        };
        let way = (facing * Quat::from_rotation_y(PI)).inverse() * figure.velocity;
        let mut turn = 0.0;
        if speed > 0.3 {
            (turn, figure.step) = legs(way, figure.step);
        }
        figure.turn += (turn - figure.turn) * follow(dt, TURN_LAG);
        figure.phase = (figure.phase + figure.step * speed * dt / cycle).rem_euclid(1.0);
        figure.idle = (figure.idle + dt).rem_euclid(rig.lengths[0]);
        let phases = [
            figure.idle / rig.lengths[0],
            figure.phase,
            (figure.phase + RUN_LAG).fract(),
        ];
        if let Some((stance, hands, _, _)) = network_body {
            let full = hands.is_some_and(|hands| hands.0.is_some());
            act(&mut figure, rig, stance, full, speed, dt);
        }
        for (deed, (clip, _)) in Deed::ALL.into_iter().zip(rig.deeds) {
            let Some(clip) = player.animation_mut(clip) else {
                continue;
            };
            match figure.act {
                Some((shown, age, on)) if shown == deed => {
                    // Weights are shares of their sum, and the steps bring one.
                    let on = on.min(0.98);
                    clip.set_weight(standing * on / (1.0 - on))
                        .set_seek_time(age);
                }
                _ => {
                    clip.set_weight(0.0);
                }
            }
        }
        for i in 0..CLIPS.len() {
            if let Some(clip) = player.animation_mut(rig.clips[i]) {
                clip.set_weight(standing * weights[i])
                    .set_seek_time(phases[i] * rig.lengths[i]);
            }
        }
    }
}

/// Moves the deed of a body on by one frame, or begins the next one.
fn act(figure: &mut Figure, rig: &Rig, stance: &Stance, full: bool, speed: f32, dt: f32) {
    let was = figure.seen.replace(*stance).unwrap_or(*stance);
    if let Some((deed, from)) = Deed::begun(&was, stance, full) {
        let on = figure.act.map_or(0.0, |(_, _, on)| on);
        figure.act = Some((deed, from, on));
    }
    let Some((deed, age, on)) = &mut figure.act else {
        return;
    };
    let length = rig.deeds[*deed as usize].1;
    let holds = deed.goes_on(stance);
    *age += dt;
    match deed {
        // Until E is let go.
        Deed::Work => *age = age.rem_euclid(length),
        Deed::Inject if holds => *age = age.min(INJECTED.1),
        // Broken off: the arm goes back from wherever it was.
        Deed::Inject => *age = age.max(INJECTED.1.min(*age + INJECTED.0)),
        _ => {}
    }
    let mut to = f32::from(holds || (*deed != Deed::Work && *age < length - ACT_FADE));
    if *deed == Deed::Lift {
        // Whoever walks on straightens up.
        to *= (1.5 - speed).clamp(0.0, 1.0);
    }
    *age = age.min(length);
    let step = dt / ACT_FADE;
    *on += (to - *on).clamp(-step, step);
    if *on <= 0.0 && to == 0.0 {
        figure.act = None;
    }
}

/// Where others hold a thing while they stand: its bottom relative to the middle of the avatar.
pub fn grip(kind: ItemKind) -> Transform {
    match kind {
        ItemKind::Crate => Transform::from_xyz(0.0, -0.14, -0.53),
        ItemKind::Parcel => Transform::from_xyz(0.0, 0.06, -0.4),
        // Along the leg, by the handle.
        ItemKind::Canister => {
            Transform::from_xyz(0.3, -0.4, -0.04).with_rotation(Quat::from_rotation_y(PI / 2.0))
        }
        // Its needle away from the body.
        ItemKind::Injector(_) => {
            Transform::from_xyz(0.13, 0.15, -0.41).with_rotation(Quat::from_rotation_y(-PI / 2.0))
        }
        _ => Transform::from_xyz(0.13, 0.15, -0.41),
    }
}

/// The raised screen (MID) floats over the left forearm.
pub const SCREEN: Vec3 = Vec3::new(-0.1, 0.44, -0.45);

/// Where the wrists are for that, left and right, relative to the middle of the avatar.
fn wrists(hands: Option<ItemKind>, screen: bool) -> [Option<Vec3>; 2] {
    let both = |x: f32, y: f32, z: f32| [Some(Vec3::new(-x, y, z)), Some(Vec3::new(x, y, z))];
    let mut wrists = match hands {
        None => [None; 2],
        Some(ItemKind::Crate) => both(0.44, 0.2, -0.25),
        Some(ItemKind::Parcel) => both(0.195, 0.12, -0.31),
        Some(ItemKind::Canister) => [None, Some(Vec3::new(0.36, 0.03, -0.04))],
        Some(_) => [None, Some(Vec3::new(0.2, 0.2, -0.33))],
    };
    if screen {
        wrists[0] = Some(Vec3::new(-0.08, 0.2, -0.33));
    }
    wrists
}

/// One arm showing a gesture. Everything is relative to the middle of the avatar, which looks
/// along -Z, and is given for the right arm.
#[derive(Clone, Copy)]
struct Signal {
    wrist: Vec3,
    /// The side the elbow points to.
    elbow: Vec3,
    /// Where the fingers and the palm look.
    along: Vec3,
    palm: Vec3,
    /// Of the two fingers and the thumb, radians.
    curl: [f32; 3],
    /// How much the thumb sticks out, 0 to 1.
    thumb: f32,
}

const FIST: [f32; 3] = [1.75, 1.75, 1.0];
const OPEN: [f32; 3] = [0.0; 3];
/// The finger next to the thumb alone.
const INDEX: [f32; 3] = [0.0, 1.75, 1.0];

/// How many fingers a hand shows for a number, the thumb is the third: the right one first, or
/// a single free one as two sums, one after the other.
fn shares(count: u32) -> [u32; 2] {
    match count {
        4 => [2, 2],
        5 => [3, 2],
        _ => [count, 0],
    }
}

/// `count` short moves one after another, leaving the arm time to get there: 0 to 1 and back.
fn beats(t: f32, duration: f32, count: f32) -> f32 {
    let (from, to) = (0.35, duration - 0.35);
    if t <= from || t >= to {
        return 0.0;
    }
    (((t - from) / (to - from) * count).fract() * PI).sin()
}

/// The pose of a gesture `t` seconds after it began; `pitch` is where the player looks, `way`
/// is -1 for the other arm where both move together, `alone` is for the only free arm,
/// also of a gesture that takes two.
fn signal(kind: GestureKind, t: f32, pitch: f32, way: f32, alone: bool) -> Signal {
    use GestureKind::*;
    let v = Vec3::new;
    let duration = kind.seconds();
    let mut pose = Signal {
        wrist: v(0.3, 0.45, -0.3),
        elbow: v(0.3, -0.5, 1.0),
        along: Vec3::NEG_Z,
        palm: Vec3::NEG_Y,
        curl: FIST,
        thumb: 0.0,
    };
    match kind {
        Point => {
            let (sin, cos) = pitch.clamp(-1.2, 1.2).sin_cos();
            pose.along = v(0.0, sin, -cos);
            pose.palm = v(0.0, -cos, -sin);
            pose.wrist = v(0.22, 0.455, 0.0) + pose.along * 0.45;
            pose.curl = INDEX;
        }
        ThumbUp => {
            let b = beats(t, duration, 2.0);
            pose.wrist = v(0.34, 0.42 + 0.09 * b, -0.33);
            pose.along = v(0.15, 0.0, -1.0);
            pose.palm = Vec3::NEG_X;
            pose.thumb = 1.0;
        }
        ThumbDown => {
            let b = beats(t, duration, 2.0);
            pose.wrist = v(0.27, 0.32 - 0.07 * b, -0.37);
            pose.elbow = v(0.30, -0.25, 0.85);
            pose.along = v(0.10, -0.12, -1.0);
            pose.palm = Vec3::X;
            pose.thumb = 1.0;
        }
        GoAhead => {
            // From the shoulder forward.
            let b = beats(t, duration, 2.0);
            pose.wrist = v(0.32, 0.63, -0.08).lerp(v(0.22, 0.44, -0.44), b);
            pose.along = v(0.0, 1.0, 0.15).lerp(v(0.0, 0.1, -1.0), b);
            pose.palm = v(0.0, 0.0, -1.0).lerp(v(0.0, -1.0, 0.0), b);
            pose.curl = OPEN;
        }
        Repeat => {
            let around = t * std::f32::consts::TAU * 1.5;
            pose.wrist = v(
                0.15 + 0.11 * around.cos(),
                0.27 + 0.11 * around.sin(),
                -0.31,
            );
            pose.elbow = v(1.0, -0.15, 0.5);
            pose.along = v(-1.0, 0.1, -0.35);
            pose.palm = Vec3::Z;
            pose.curl = [0.3, 0.3, 0.2];
        }
        ComeHere => {
            let b = beats(t, duration, 2.0);
            let (sin, cos) = (0.2 + 1.7 * b).sin_cos();
            pose.wrist = v(0.27, 0.45 + 0.05 * b, -0.38 + 0.1 * b);
            pose.along = v(0.0, sin, -cos);
            pose.palm = v(0.0, cos, sin);
            pose.curl = [0.2 + 0.9 * b, 0.2 + 0.9 * b, 0.2];
        }
        Stop => {
            pose.wrist = v(0.2, 0.48, -0.44);
            pose.along = v(0.0, 1.0, -0.05);
            pose.palm = Vec3::NEG_Z;
            pose.curl = OPEN;
        }
        Help => {
            let swing = (t * std::f32::consts::TAU * 1.1).sin() * way;
            pose.wrist = v(0.27 + 0.2 * swing, 0.84, -0.03);
            pose.elbow = v(1.0, -0.3, 0.4);
            pose.along = v(0.5 * swing, 1.0, 0.0);
            pose.palm = Vec3::NEG_Z;
            pose.curl = OPEN;
        }
        YourNumber => {
            // Over the shoulder, pointing down the own back.
            let b = beats(t, duration, 2.0);
            pose.wrist = v(0.33, 0.6, -0.08).lerp(v(0.24, 0.63, 0.04), b);
            pose.elbow = v(0.8, 0.0, -0.6);
            pose.along = v(-0.2, -0.45, 1.0);
            pose.palm = v(-0.2, -1.0, -0.45);
            pose.curl = INDEX;
        }
        One | Two | Three | Four | Five => {
            let count = kind.digit();
            let b = beats(t, duration, count as f32);
            pose.wrist = v(0.32, 0.79 + 0.08 * b, -0.1);
            pose.elbow = v(0.8, -0.5, 0.6);
            pose.along = Vec3::Y;
            pose.palm = Vec3::NEG_Z;
            let [first, second] = shares(count);
            let mut shown = if way < 0.0 && !alone { second } else { first };
            let mut open = 1.0;
            if alone && second > 0 {
                // A fist between the two.
                let from_half = t - duration / 2.0;
                if from_half > 0.0 {
                    shown = second;
                }
                open = ((from_half.abs() - 0.1) / 0.15).clamp(0.0, 1.0);
            }
            for (finger, curl) in pose.curl.iter_mut().take(2).enumerate() {
                if (finger as u32) < shown {
                    *curl *= 1.0 - open;
                }
            }
            if shown == 3 {
                pose.thumb = open;
            }
        }
    }
    pose
}

impl Signal {
    /// The same with the left arm.
    fn mirrored(mut self) -> Self {
        for part in [
            &mut self.wrist,
            &mut self.elbow,
            &mut self.along,
            &mut self.palm,
        ] {
            part.x = -part.x;
        }
        self
    }
}

/// -1 where the thumb of the right hand is, 1 for the left one, along X of the hand.
fn thumb_side(arm: usize) -> f32 {
    if arm == 1 { -1.0 } else { 1.0 }
}

/// Where the thumb sticks out to, in the space of the hand.
fn thumb_out(arm: usize) -> Vec3 {
    Vec3::new(thumb_side(arm), 0.3, 0.0).normalize()
}

/// How a thing lies in one hand.
struct Fist {
    /// The point of the thing the hand closes around.
    by: Vec3,
    /// The same point in the space of the hand: +Y to the fingers, -Z to the palm.
    palm: Vec3,
    /// Of the swing of the arm in the clip, how much is left.
    swing: f32,
    /// Of the tilt of the forearm, how much the thing takes over.
    tilt: f32,
    /// How heavy it is: the body leans away from it and the other arm swings less, 0 to 1.
    weight: f32,
}

fn fist(kind: ItemKind) -> Option<Fist> {
    match kind {
        ItemKind::Crate | ItemKind::Parcel => None,
        // Hangs by its handle on the bent fingers.
        ItemKind::Canister => Some(Fist {
            by: Vec3::new(0.0, 0.372, 0.0),
            palm: Vec3::new(0.0, 0.05, -0.058),
            swing: 0.22,
            tilt: 0.6,
            weight: 1.0,
        }),
        _ => Some(Fist {
            // By the bottom: the rest is seen above the fingers.
            by: Vec3::new(0.0, 0.01, 0.0),
            palm: Vec3::new(0.0, 0.09, -0.065),
            swing: 0.12,
            tilt: 0.0,
            weight: 0.0,
        }),
    }
}

/// How far the fingers and the thumb are bent, radians.
const RUN_CURL: [f32; 3] = [1.3, 1.3, 0.6];

fn curl(kind: ItemKind) -> [f32; 3] {
    match kind {
        ItemKind::Canister => FIST,
        ItemKind::Crate | ItemKind::Parcel => [0.1; 3],
        _ => [1.1, 1.1, 0.5],
    }
}

/// How far back something that hangs along `way` is swung, around X of the model.
fn swung(way: Vec3) -> f32 {
    f32::atan2(-way.z, -way.y)
}

/// From the middle of the avatar to the feet of the model, which faces it.
fn to_model(at: Vec3) -> Vec3 {
    Vec3::new(-at.x, at.y + HEIGHT / 2.0, -at.z)
}

/// The model inside an avatar, which is placed by the middle of its height and looks along -Z.
fn model_place() -> Isometry3d {
    Isometry3d::new(Vec3::NEG_Y * HEIGHT / 2.0, Quat::from_rotation_y(PI))
}

/// The bones of one figure, relative to the model.
struct Bones<'a> {
    rig: &'a Rig,
    at: Vec<Transform>,
}

impl Bones<'_> {
    fn place(&self, bone: usize) -> Transform {
        match self.rig.bones[bone].parent {
            // The model itself is the origin.
            None => Transform::IDENTITY,
            Some(parent) => self.place(parent) * self.at[bone],
        }
    }

    fn rest(&self, bone: usize) -> Transform {
        self.rig.rest(bone)
    }

    /// How the chest has moved from the rest pose; of its turn only a quarter, so that a lean of
    /// the body does not dip what is held far in front of it.
    fn sway(&self, chest: usize) -> Isometry3d {
        let rest = self.rest(chest);
        let now = self.place(chest);
        let turn = Quat::IDENTITY.slerp(now.rotation * rest.rotation.inverse(), 0.25);
        Isometry3d::new(now.translation - turn * rest.translation, turn)
    }

    /// Turns a bone, and all that hangs on it, around its joint.
    fn turn(&mut self, bone: usize, by: Quat) {
        let Some(parent) = self.rig.bones[bone].parent else {
            return;
        };
        let parent = self.place(parent).rotation;
        let turned = parent.inverse() * by * parent * self.at[bone].rotation;
        self.at[bone].rotation = turned.normalize();
    }

    /// Turns a bone of an arm: the next joint `along`, what looks ahead in the rest pose to
    /// `front`.
    fn aim(&mut self, bone: usize, next: usize, along: Vec3, front: Vec3, weight: f32) {
        let frame = |along: Vec3, front: Vec3| {
            let along = along.normalize_or(Vec3::NEG_Y);
            let front =
                (front.reject_from_normalized(along)).normalize_or(along.any_orthonormal_vector());
            Quat::from_mat3(&Mat3::from_cols(along, front, along.cross(front)))
        };
        let Some(parent) = self.rig.bones[bone].parent else {
            return;
        };
        let rest = self.rest(bone);
        let before = frame(self.rest(next).translation - rest.translation, Vec3::Z);
        let wanted = frame(along, front) * before.inverse() * rest.rotation;
        let local = (self.place(parent).rotation.inverse() * wanted).normalize();
        let now = &mut self.at[bone].rotation;
        *now = now.slerp(local, weight);
    }

    /// Bends an arm so that the wrist comes to `to`. The elbow stays behind the line from the
    /// shoulder to the wrist: arms do not bend the other way.
    fn reach(&mut self, arm: [usize; 3], to: Vec3, weight: f32) {
        let shoulder = self.place(arm[0]).translation;
        let behind = Vec3::new(0.3 * shoulder.x.signum(), -0.5, -1.0);
        self.reach_by(arm, to, behind, weight);
    }

    /// The same with the elbow to the side of `behind`.
    fn reach_by(&mut self, [upper, fore, hand]: [usize; 3], to: Vec3, behind: Vec3, weight: f32) {
        let [shoulder, elbow, wrist] = [upper, fore, hand].map(|b| self.place(b).translation);
        let (long, short) = (shoulder.distance(elbow), elbow.distance(wrist));
        let way = to - shoulder;
        let Some(ahead) = way.try_normalize() else {
            return;
        };
        let reach = way
            .length()
            .clamp((long - short).abs() + 1e-3, 0.995 * (long + short));
        let Some(side) = behind.reject_from_normalized(ahead).try_normalize() else {
            return;
        };
        let cos = (long * long + reach * reach - short * short) / (2.0 * long * reach);
        let sin = (1.0 - cos * cos).max(0.0).sqrt();
        let bent = (ahead * cos + side * sin) * long;
        self.aim(upper, fore, bent, -side, weight);
        self.aim(fore, hand, ahead * reach - bent, -side, weight);
    }

    /// The hand goes on along the forearm, its palm to the body.
    fn straighten(&mut self, arm: [usize; 3], weight: f32) {
        let [shoulder, elbow, wrist] = arm.map(|bone| self.place(bone));
        let along = (wrist.translation - elbow.translation).normalize_or(Vec3::NEG_Y);
        let out = Vec3::X * shoulder.translation.x.signum();
        let Some(back) = out.reject_from_normalized(along).try_normalize() else {
            return;
        };
        let wanted = Quat::from_mat3(&Mat3::from_cols(along.cross(back), along, back));
        let local = (elbow.rotation.inverse() * wanted).normalize();
        let hand = &mut self.at[arm[2]].rotation;
        *hand = hand.slerp(local, weight);
    }

    /// Fingers of the hand to `along`, its palm to `palm`.
    fn orient(
        &mut self,
        arm: [usize; 3],
        along: Vec3,
        palm: Vec3,
        weight: f32,
        distribute_roll: bool,
    ) {
        let elbow = self.place(arm[1]);
        let along = along.normalize_or(Vec3::NEG_Y);
        let Some(back) = (-palm).reject_from_normalized(along).try_normalize() else {
            return;
        };
        let wanted = Quat::from_mat3(&Mat3::from_cols(along.cross(back), along, back));
        let mut local = (elbow.rotation.inverse() * wanted).normalize();
        if distribute_roll {
            // The inverted thumb pose is forearm pronation, not a 180-degree wrist bend.
            // Swing/twist decomposition about the forearm's local elbow-to-wrist axis:
            // turning that bone keeps both joint centres fixed and shares the roll across the skin.
            let axis = self.at[arm[2]].translation.normalize_or(Vec3::Y);
            let relative = (local * self.rig.bones[arm[2]].at.rotation.inverse()).normalize();
            let projected = axis * Vec3::new(relative.x, relative.y, relative.z).dot(axis);
            let twist = Quat::from_xyzw(projected.x, projected.y, projected.z, relative.w);
            if twist.length_squared() > 0.00001 {
                let twist = Quat::IDENTITY.slerp(twist.normalize(), 0.82 * weight);
                self.at[arm[1]].rotation = (self.at[arm[1]].rotation * twist).normalize();
                local = (self.place(arm[1]).rotation.inverse() * wanted).normalize();
            }
        }
        let hand = &mut self.at[arm[2]].rotation;
        *hand = hand.slerp(local, weight);
    }

    /// The thumb out to `way`, in the space of the hand.
    fn stick_out(&mut self, thumb: usize, side: f32, way: Vec3, weight: f32) {
        // Where the thumb of the model points in its rest pose.
        let rest = Vec3::new(0.042 * side, 0.07, -0.033).normalize();
        let out = Quat::from_rotation_arc(rest, way) * self.rig.bones[thumb].at.rotation;
        let now = &mut self.at[thumb].rotation;
        *now = now.slerp(out, weight);
    }

    /// A pointing hand folds the thumb diagonally into the palm, not straight down
    /// on the finger hinge. Rotate its true rest axis toward the curled finger.
    fn tuck_point_thumb(&mut self, thumb: usize, side: f32, weight: f32) {
        let rest = self.rig.bones[thumb].at.rotation;
        let axis = rest * Vec3::Y;
        let tucked = Vec3::new(-side * 0.015, 0.070, -0.035).normalize();
        let wanted = Quat::from_rotation_arc(axis, tucked) * rest;
        let now = &mut self.at[thumb].rotation;
        *now = now.slerp(wanted, weight);
    }

    fn bend<const N: usize>(&mut self, fingers: [usize; N], curl: [f32; N], weight: f32) {
        for (bone, curl) in fingers.into_iter().zip(curl) {
            let bent = Quat::from_rotation_x(-curl) * self.rig.bones[bone].at.rotation;
            let now = &mut self.at[bone].rotation;
            *now = now.slerp(bent, weight);
        }
    }
}

/// Moves the drawn gesture on by one frame: the pose, place of the wrist relative to the model
/// and weight of each arm that shows it, left and right. A hand that holds something leaves it
/// to the left one; calling for help, four and five take both when both are free.
fn signals(
    showing: &mut Option<Showing>,
    gesture: Option<Gesture>,
    held: Option<ItemKind>,
    pitch: f32,
    dt: f32,
) -> [Option<(Signal, Vec3, f32)>; 2] {
    if let Some(what) = gesture
        && showing.as_ref().is_none_or(|shown| shown.what != what)
    {
        // One after another the arm goes over without going down.
        let (weight, wrists) = showing
            .as_ref()
            .map_or((0.0, [None; 2]), |shown| (shown.weight, shown.wrists));
        *showing = Some(Showing {
            what,
            age: 0.0,
            weight,
            wrists,
        });
    }
    let Some(shown) = showing else {
        return [None; 2];
    };
    shown.age += dt;
    let going = gesture.is_some() && shown.age < shown.what.kind.seconds() - FADE;
    let step = dt / FADE;
    shown.weight = (shown.weight + if going { step } else { -step }).clamp(0.0, 1.0);
    if shown.weight == 0.0 && !going {
        // A gesture that has run out stays until the server takes it off the body.
        if gesture.is_none() {
            *showing = None;
        }
        return [None; 2];
    }
    let kind = shown.what.kind;
    let two = kind == GestureKind::Help || shares(kind.digit())[1] > 0;
    let (both, alone) = (two && held.is_none(), held.is_some());
    let uses = [both || held.is_some(), both || held.is_none()];
    let eased = shown.weight * shown.weight * (3.0 - 2.0 * shown.weight);
    let mut out = [None; 2];
    for (i, used) in uses.into_iter().enumerate() {
        if !used {
            shown.wrists[i] = None;
            continue;
        }
        let pose = if i == 1 {
            signal(kind, shown.age, pitch, 1.0, alone)
        } else {
            signal(kind, shown.age, pitch, -1.0, alone).mirrored()
        };
        let to = to_model(pose.wrist);
        let wrist = shown.wrists[i].map_or(to, |now| now.lerp(to, follow(dt, SIGN_LAG)));
        shown.wrists[i] = Some(wrist);
        out[i] = Some((pose, wrist, eased));
    }
    out
}

/// Puts the number on the back and the bands on the shoulders, once the suit is known.
fn wear(
    employee: Res<Employee>,
    avatars: Query<&Avatar>,
    suits: Query<&Suit>,
    lobby: Query<&LobbyInfo>,
    mut figures: Query<&mut Figure>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    let Some(rig) = &employee.rig else {
        return;
    };
    for mut figure in &mut figures {
        if figure.worn {
            continue;
        }
        let Ok(avatar) = avatars.get(figure.avatar) else {
            continue;
        };
        if avatar.gesture_preview {
            figure.worn = true;
            continue;
        }
        let Ok(suit) = suits.get(avatar.of) else {
            continue;
        };
        figure.worn = true;
        commands.spawn(super::contact::Under(figure.bones[rig.parts.chest]));
        // Fixed to a bone at this place of the model in the rest pose.
        let mut fix = |bone: usize, at: Transform, mesh: &Handle<Mesh>, paint| {
            let local = rig.rest(bone).to_matrix().inverse() * at.to_matrix();
            commands.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(paint),
                Transform::from_matrix(local),
                ChildOf(figure.bones[bone]),
            ));
        };
        let number = materials.add(StandardMaterial {
            base_color_texture: Some(images.add(lettering(&suit.serial))),
            unlit: true,
            ..default()
        });
        let back = Transform::from_translation(PLATE_AT).with_rotation(Quat::from_rotation_y(PI));
        fix(rig.parts.chest, back, &rig.plate, number);
        // Colour bands are useful only on explicitly development/test servers.
        if lobby.iter().any(|info| info.dev_spectator) {
            let paint = &rig.paints[usize::from(suit.colour) % rig.paints.len()];
            for (i, side) in [1.0, -1.0].into_iter().enumerate() {
                let at = Transform::from_translation(BAND_AT * Vec3::new(side, 1.0, 1.0));
                fix(rig.parts.arms[i][0], at, &rig.band, paint.clone());
            }
        }
    }
}

/// Over the clips: legs along the way, the head along the look, arms around what is held.
pub fn pose(
    time: Res<Time>,
    employee: Res<Employee>,
    avatars: Query<&Avatar>,
    bodies: Query<(&Rotation, Option<&Hands>, Option<&Stance>, Option<&Gesture>)>,
    mut figures: Query<&mut Figure>,
    mut transforms: Query<&mut Transform>,
) {
    let Some(rig) = &employee.rig else {
        return;
    };
    for mut figure in &mut figures {
        let Ok(avatar) = avatars.get(figure.avatar) else {
            continue;
        };
        let Ok((rotation, hands, stance, gesture)) = bodies.get(avatar.of) else {
            continue;
        };
        // The dead look nowhere, hold nothing and wave at nobody: the clip has the whole body.
        let dead = avatar.fall.is_some();
        let alive = (avatar.fall).map_or(1.0, |(_, age)| (1.0 - age / GIVE_WAY).max(0.0));
        let mut bones = Bones {
            rig,
            at: (figure.bones.iter())
                .map(|&bone| transforms.get(bone).copied().unwrap_or_default())
                .collect(),
        };
        let parts = &rig.parts;
        let turn = figure.turn;
        bones.turn(parts.root, Quat::from_rotation_y(turn));
        bones.turn(parts.spine, Quat::from_rotation_y(-0.5 * turn));
        bones.turn(parts.chest, Quat::from_rotation_y(-0.4 * turn));

        let (_, pitch) = character::look_angles(rotation.0);

        let nod = Quat::from_rotation_x(-pitch.clamp(-NOD, NOD));
        for (bone, part) in [(parts.neck, 0.4), (parts.head, 1.0)] {
            // Both stand straight in the rest pose.
            let now = bones.place(bone).rotation;
            let look = Quat::IDENTITY.slerp(nod, part);
            bones.turn(bone, now.slerp(look, alive) * now.inverse());
        }

        let screen = stance.is_some_and(|stance| stance.screen) && !dead;
        let held = hands.and_then(|hands| hands.0).filter(|_| !dead);
        let fist = held.and_then(fist);
        let wanted = wrists(held, screen);
        if let Some(fist) = &fist {
            let load = fist.weight * figure.arms[1].1;
            bones.turn(parts.spine, Quat::from_rotation_z(-0.07 * load));
            let [shoulder, elbow] = [parts.arms[0][0], parts.arms[0][1]].map(|b| bones.place(b));
            let swing = swung(elbow.translation - shoulder.translation);
            bones.turn(parts.arms[0][0], Quat::from_rotation_x(-0.5 * load * swing));
        }
        // What the deed takes from the arms.
        let free = 1.0 - (figure.act).map_or(0.0, |(deed, _, on)| on * deed.arms(held)) * alive;
        let sway = bones.sway(parts.chest);
        let run = gait(figure.velocity.length()).0[2];
        // Of each wrist: how far it is from its place.
        let mut off = [Vec3::ZERO; 2];
        let part = follow(time.delta_secs(), ARM_LAG);
        for (i, wanted) in wanted.into_iter().enumerate() {
            let arm = parts.arms[i];
            let (at, weight) = &mut figure.arms[i];
            if let Some(to) = wanted {
                let to = to_model(to);
                *at = if *weight < 0.01 {
                    to
                } else {
                    at.lerp(to, part)
                };
            }
            *weight += (f32::from(wanted.is_some()) - *weight) * part;
            let (mut at, weight) = (sway * *at, *weight);
            // Nobody runs with open palms.
            bones.bend(parts.fingers[i], RUN_CURL, run * (1.0 - weight));
            if let (1, Some(fist)) = (i, &fist) {
                let [shoulder, elbow] = [arm[0], arm[1]].map(|bone| bones.place(bone).translation);
                let swing = Quat::from_rotation_x(fist.swing * swung(elbow - shoulder));
                at = shoulder + swing * (at - shoulder);
            }
            if weight > 0.01 {
                bones.reach(arm, at, weight * free);
                if let (Some(kind), false) = (held, i == 0 && screen) {
                    bones.straighten(arm, weight * free);
                    bones.bend(parts.fingers[i], curl(kind), weight);
                }
            }
            if let Some(to) = wanted {
                let wrist = bones.place(arm[2]).translation;
                // While the arm is still on its way the thing waits where it will be held.
                off[i] = (wrist - sway * to_model(to)) * weight;
            }
        }
        // The place for somebody who stands, moved along with the chest and the hands.
        let carried = |place: Transform, off: Vec3| {
            let moved =
                model_place() * Isometry3d::from_translation(off) * sway * model_place().inverse();
            Transform::from_isometry(moved) * place
        };
        figure.screen = carried(Transform::from_translation(SCREEN), off[0]);
        if let Some(kind) = held {
            figure.load = match fist {
                Some(fist) => {
                    let [elbow, hand] =
                        [parts.arms[1][1], parts.arms[1][2]].map(|b| bones.place(b));
                    let tilt = fist.tilt * swung(hand.translation - elbow.translation);
                    let turned = model_place().rotation
                        * Quat::from_rotation_x(tilt)
                        * model_place().rotation.inverse()
                        * grip(kind).rotation;
                    let palm = model_place() * (hand * fist.palm);
                    Transform::from_translation(palm - turned * fist.by).with_rotation(turned)
                }
                // With the screen up only the right hand is left.
                None if screen => carried(grip(kind), off[1]),
                None => carried(grip(kind), (off[0] + off[1]) / 2.0),
            };
        }
        let dt = time.delta_secs();
        let gesture = gesture.copied().filter(|_| !dead);
        let shown = signals(&mut figure.showing, gesture, held, pitch, dt);
        for (i, arm) in parts.arms.into_iter().enumerate() {
            if let Some((signal, wrist, weight)) = shown[i] {
                let turned = |way: Vec3| sway.rotation * (model_place().rotation * way);
                bones.reach_by(arm, sway * wrist, turned(signal.elbow), weight);
                let kind = figure.showing.as_ref().map(|shown| shown.what.kind);
                let roll = kind == Some(GestureKind::ThumbDown);
                bones.orient(arm, turned(signal.along), turned(signal.palm), weight, roll);
                let [index, other, thumb] = parts.fingers[i];
                if kind == Some(GestureKind::Point) {
                    // Keep the index open and curl the other finger as before.
                    // Thumb has its own angled joint; bending it like a finger kinks the glove.
                    bones.bend([index, other], [signal.curl[0], signal.curl[1]], weight);
                    bones.tuck_point_thumb(thumb, thumb_side(i), weight);
                } else {
                    bones.bend(parts.fingers[i], signal.curl, weight);
                    bones.stick_out(thumb, thumb_side(i), thumb_out(i), weight * signal.thumb);
                }
            }
        }
        for (&bone, at) in figure.bones.iter().zip(&bones.at).skip(1) {
            if let Ok(mut transform) = transforms.get_mut(bone) {
                *transform = *at;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::play;
    use super::*;
    use avian3d::prelude::Position;
    use doppely::character::Character;
    use std::time::Duration;

    const FRAME: Duration = Duration::from_millis(10);

    #[test]
    fn clips_follow_the_speed() {
        assert_eq!(gait(0.0), ([1.0, 0.0, 0.0], WALK.1));
        assert_eq!(gait(WALK.0), ([0.0, 1.0, 0.0], WALK.1));
        assert_eq!(gait(character::WALK_SPEED), ([0.0, 0.0, 1.0], RUN.1));
        assert_eq!(gait(character::RUN_SPEED), ([0.0, 0.0, 1.0], RUN.1));
        for i in 0..60 {
            let (weights, _) = gait(i as f32 / 10.0);
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            assert!(weights.iter().all(|weight| *weight >= 0.0));
        }
    }

    #[test]
    fn legs_turn_at_most_aside() {
        assert_eq!(legs(Vec3::Z, 1.0), (0.0, 1.0));
        let (turn, step) = legs(Vec3::NEG_Z, 1.0);
        assert!(turn.abs() < 1e-5 && step == -1.0);
        for step in [1.0, -1.0] {
            // To the side they go on as they went.
            assert_eq!(legs(Vec3::X, step).1, step);
            assert_eq!(legs(Vec3::NEG_X, step).1, step);
        }
    }

    struct Scene {
        app: App,
        body: Entity,
    }

    impl Scene {
        fn new(with_model: bool) -> Self {
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                AssetPlugin::default(),
                bevy::image::ImagePlugin::default(),
                bevy::mesh::MeshPlugin,
                bevy::world_serialization::WorldSerializationPlugin,
                bevy::gltf::GltfPlugin::default(),
                bevy::animation::AnimationPlugin,
            ))
            .init_asset::<StandardMaterial>()
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(FRAME))
            .add_systems(
                PostUpdate,
                (play::dress.run_if(settled), play::pose_avatars)
                    .chain()
                    .before(AnimationSystems),
            );
            if with_model {
                app.add_plugins(EmployeePlugin);
            } else {
                app.init_resource::<Employee>();
            }
            app.finish();
            app.cleanup();
            app.update();
            for _ in 0..3000 {
                if app.world().resource::<Employee>().waiting.is_none() {
                    break;
                }
                app.update();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(app.world().resource::<Employee>().drawn(), with_model);
            let body = (app.world_mut())
                .spawn((
                    Character,
                    Interpolated,
                    Position(Vec3::Y * character::CENTER_HEIGHT),
                    Rotation::default(),
                    Hands::default(),
                    Stance::default(),
                ))
                .id();
            app.update();
            Self { app, body }
        }

        fn go(&mut self, velocity: Vec3, frames: u32) {
            for _ in 0..frames {
                self.app
                    .world_mut()
                    .get_mut::<Position>(self.body)
                    .unwrap()
                    .0 += velocity * FRAME.as_secs_f32();
                self.app.update();
            }
        }

        /// In world space; avatars have no parents.
        fn bone(&mut self, name: &str) -> Transform {
            let world = self.app.world_mut();
            let figure = world.query::<&Figure>().single(world).unwrap();
            let rig = world.resource::<Employee>().rig.as_ref().unwrap();
            let mut index = rig.bones.iter().position(|bone| bone.name == name);
            let mut place = Transform::IDENTITY;
            while let Some(bone) = index {
                place = *world.get::<Transform>(figure.bones[bone]).unwrap() * place;
                index = rig.bones[bone].parent;
            }
            *world.get::<Transform>(figure.avatar).unwrap() * place
        }
    }

    /// The foot that carries the body stays where it is, whatever way the body goes.
    #[test]
    fn feet_do_not_slide() {
        let mut scene = Scene::new(true);
        for speed in [character::WALK_SPEED, character::RUN_SPEED] {
            for way in [Vec3::NEG_Z, Vec3::Z, Vec3::X, Vec3::new(-0.6, 0.0, -0.8)] {
                scene.go(way * speed, 100);
                let (mut slid, mut steps) = (0.0, 0);
                for _ in 0..100 {
                    let feet = ["foot.L", "foot.R"].map(|foot| scene.bone(foot).translation);
                    scene.go(way * speed, 1);
                    for (foot, was) in ["foot.L", "foot.R"].into_iter().zip(feet) {
                        let now = scene.bone(foot).translation;
                        if was.y.max(now.y) < 0.108 {
                            slid += (now - was).xz().length() / FRAME.as_secs_f32();
                            steps += 1;
                        }
                    }
                }
                let slid = slid / steps as f32;
                println!("{way} {speed} m/s: feet at {slid:.2} m/s in {steps} frames");
                assert!(steps > 15 && slid < 0.15 * speed, "{way} {speed}: {slid}");
            }
        }
    }

    #[test]
    fn the_head_looks_where_the_body_looks() {
        let mut scene = Scene::new(true);
        for (yaw, pitch) in [(0.0, 0.0), (1.0, 0.8), (-2.0, -0.8)] {
            let look = character::look_rotation(yaw, pitch);
            (scene.app.world_mut())
                .get_mut::<Rotation>(scene.body)
                .unwrap()
                .0 = look;
            scene.go(Vec3::ZERO, 30);
            // The face is on +Z of the model.
            let face = scene.bone("head").rotation * Vec3::Z;
            assert!(
                face.angle_between(look * Vec3::NEG_Z) < 0.02,
                "{yaw} {pitch}"
            );
            let head = scene.bone("head").translation;
            assert!((head.y - 1.5).abs() < 0.06, "{head}");
        }
    }

    /// Hit in the middle of a run with a thing in the hands: it lies on the floor and stays there.
    #[test]
    fn the_dead_lie_on_the_floor() {
        let mut scene = Scene::new(true);
        let mut body = scene.app.world_mut().entity_mut(scene.body);
        body.get_mut::<Hands>().unwrap().0 = Some(ItemKind::Parcel);
        scene.go(Vec3::NEG_Z * character::RUN_SPEED, 100);
        let mut body = scene.app.world_mut().entity_mut(scene.body);
        body.get_mut::<Hands>().unwrap().0 = None;
        body.get_mut::<Stance>().unwrap().down = true;
        let at = body.get::<Position>().unwrap().0.with_y(0.0);
        let bones = [
            "head", "chest", "hips", "hand.L", "hand.R", "foot.L", "foot.R",
        ];
        let mut last = bones.map(|bone| scene.bone(bone).translation);
        for _ in 0..130 {
            scene.go(Vec3::ZERO, 1);
            let now = bones.map(|bone| scene.bone(bone).translation);
            // No jump from one picture to the next.
            for ((bone, now), last) in bones.iter().zip(now).zip(last) {
                let step = now.distance(last);
                assert!(step < 0.13, "{bone}: {step}");
            }
            last = now;
        }
        for (bone, place) in bones.iter().zip(last) {
            assert!(place.y > -0.05 && place.y < 0.35, "{bone}: {place}");
        }
        // It looked along -Z and lies on its back.
        let head = last[0] - at;
        assert!(head.z > 1.0 && head.x.abs() < 0.4, "{head}");
        scene.go(Vec3::ZERO, 100);
        for (bone, was) in bones.iter().zip(last) {
            assert!(scene.bone(bone).translation.distance(was) < 0.005, "{bone}");
        }
    }

    #[test]
    fn hands_reach_what_they_hold() {
        use doppely::work::Sign;
        let mut scene = Scene::new(true);
        for kind in [
            ItemKind::Crate,
            ItemKind::Parcel,
            ItemKind::Canister,
            ItemKind::Vial(Sign::Red),
        ] {
            for screen in [false, true] {
                let mut body = scene.app.world_mut().entity_mut(scene.body);
                body.get_mut::<Hands>().unwrap().0 = Some(kind);
                body.get_mut::<Stance>().unwrap().screen = screen;
                scene.go(Vec3::NEG_Z * character::WALK_SPEED, 150);
                let body = scene.app.world().get::<Position>(scene.body).unwrap().0;
                for (wrist, hand) in wrists(Some(kind), screen).into_iter().zip(["L", "R"]) {
                    let Some(wrist) = wrist else {
                        continue;
                    };
                    let wanted = body.with_y(HEIGHT / 2.0) + wrist;
                    let hand = scene.bone(&format!("hand.{hand}")).translation;
                    assert!(hand.distance(wanted) < 0.25, "{kind:?}: {}", hand - wanted);
                }
            }
        }
    }

    /// The thing keeps its place in the hands while they and the body move.
    #[test]
    fn what_is_held_goes_with_the_hands() {
        use doppely::work::Sign;
        let mut scene = Scene::new(true);
        for kind in [
            ItemKind::Crate,
            ItemKind::Parcel,
            ItemKind::Canister,
            ItemKind::Vial(Sign::Red),
        ] {
            for speed in [0.0, character::WALK_SPEED, character::RUN_SPEED] {
                let mut body = scene.app.world_mut().entity_mut(scene.body);
                body.get_mut::<Hands>().unwrap().0 = Some(kind);
                scene.go(Vec3::NEG_Z * speed, 150);
                // Of every hand: the least and the greatest place relative to the thing.
                let mut seen = [(Vec3::MAX, Vec3::MIN); 2];
                let (mut low, mut high) = (f32::MAX, f32::MIN);
                for _ in 0..100 {
                    scene.go(Vec3::NEG_Z * speed, 1);
                    let world = scene.app.world_mut();
                    let figure = world.query::<&Figure>().single(world).unwrap();
                    let load = figure.load;
                    let place = *world.get::<Transform>(figure.avatar).unwrap() * load;
                    let hands = wrists(Some(kind), false).into_iter().zip(["L", "R"]);
                    for ((wrist, hand), (least, most)) in hands.zip(&mut seen) {
                        if wrist.is_some() {
                            let hand = scene.bone(&format!("hand.{hand}")).translation;
                            let hand = place.to_isometry().inverse() * hand;
                            (*least, *most) = (least.min(hand), most.max(hand));
                        }
                    }
                    for (side, wrist) in ["L", "R"].into_iter().zip(wrists(Some(kind), false)) {
                        let [shoulder, elbow, wrist] = [
                            format!("upper_arm.{side}"),
                            format!("forearm.{side}"),
                            format!("hand.{side}"),
                        ]
                        .map(|bone| (wrist.is_some(), scene.bone(&bone).translation))
                        .map(|(held, at)| if held { at } else { Vec3::ZERO });
                        // It looks along -Z: the forearm may only go to the front of the upper arm.
                        let bend = (elbow - shoulder).cross(wrist - elbow).x;
                        assert!(bend > -1e-3, "{kind:?} {speed}: elbow {side} {bend}");
                    }
                    let y = load.translation.y;
                    (low, high) = (low.min(y), high.max(y));
                }
                let slip = (seen.iter())
                    .filter(|(least, most)| least.x <= most.x)
                    .map(|(least, most)| (most - least).length())
                    .fold(0.0, f32::max);
                let nominal = grip(kind).translation.y;
                println!(
                    "{kind:?} {speed} m/s: slips {slip:.3} m in the hands, height {:+.3}..{:+.3}",
                    low - nominal,
                    high - nominal
                );
                assert!(slip < 0.06, "{kind:?} {speed}: {slip}");
                assert!(speed == 0.0 || high - low > 0.01, "{kind:?} {speed}");
                // The body itself goes lower when it runs.
                assert!(low > nominal - 0.2 && high < nominal + 0.15);
            }
        }
    }

    /// Every gesture with either arm: the wrist gets where the pose puts it, the elbow never
    /// bends against the joint and stays out of the body.
    #[test]
    fn gestures_move_the_arm_without_breaking_it() {
        use doppely::work::Sign;
        let mut scene = Scene::new(true);
        for held in [None, Some(ItemKind::Vial(Sign::Red))] {
            for (n, kind) in GestureKind::ALL.into_iter().enumerate() {
                let mut body = scene.app.world_mut().entity_mut(scene.body);
                body.get_mut::<Hands>().unwrap().0 = held;
                body.insert(Gesture {
                    kind,
                    begun: n as u32 + u32::from(held.is_some()) * 100,
                });
                let arms: &[(&str, f32, usize)] = match (held, kind) {
                    (None, GestureKind::Help | GestureKind::Four | GestureKind::Five) => {
                        &[("R", 1.0, 1), ("L", -1.0, 0)]
                    }
                    (None, _) => &[("R", 1.0, 1)],
                    _ => &[("L", -1.0, 0)],
                };
                let mut age = 0.0;
                scene.go(Vec3::ZERO, 40);
                age += 40.0 * FRAME.as_secs_f32();
                while age < kind.seconds() - 0.4 {
                    scene.go(Vec3::ZERO, 10);
                    age += 10.0 * FRAME.as_secs_f32();
                    let at = scene.app.world().get::<Position>(scene.body).unwrap().0;
                    for &(side, mirror, _) in arms {
                        let [shoulder, elbow, wrist] = ["upper_arm", "forearm", "hand"]
                            .map(|bone| scene.bone(&format!("{bone}.{side}")).translation);
                        let pose = signal(kind, age, 0.0, mirror, held.is_some());
                        let pose = if mirror < 0.0 { pose.mirrored() } else { pose };
                        let wanted = at.with_y(HEIGHT / 2.0) + pose.wrist;
                        assert!(
                            wrist.distance(wanted) < 0.2,
                            "{kind:?} {side} at {age:.2}: wrist off by {}",
                            wrist - wanted
                        );
                        let line = (wrist - shoulder).normalize();
                        let out = (elbow - shoulder).reject_from_normalized(line);
                        // The body looks along -Z. Only reaching over the shoulder, to point
                        // at the own back, puts the elbow forward.
                        assert!(
                            kind == GestureKind::YourNumber || out.z > -0.03,
                            "{kind:?} {side}: elbow forward of the arm {out}"
                        );
                        let aside = (elbow.x - at.x) * mirror;
                        assert!(aside > 0.17, "{kind:?} {side}: elbow in the body {aside}");
                    }
                }
                (scene.app.world_mut())
                    .entity_mut(scene.body)
                    .remove::<Gesture>();
                scene.go(Vec3::ZERO, 40);
            }
        }
    }

    #[test]
    fn point_thumb_folds_into_the_palm_on_either_hand() {
        let mut scene = Scene::new(true);
        for (i, held) in [None, Some(ItemKind::Vial(doppely::work::Sign::Red))]
            .into_iter()
            .enumerate()
        {
            let arm = if held.is_some() { 0 } else { 1 };
            let side = if arm == 0 { "L" } else { "R" };
            for (n, pitch) in [-0.8, 0.0, 0.8].into_iter().enumerate() {
                let mut body = scene.app.world_mut().entity_mut(scene.body);
                body.get_mut::<Hands>().unwrap().0 = held;
                body.get_mut::<Rotation>().unwrap().0 = character::look_rotation(0.0, pitch);
                body.insert(Gesture {
                    kind: GestureKind::Point,
                    begun: (i * 3 + n + 1) as u32,
                });
                scene.go(Vec3::ZERO, 50);
                let hand = scene.bone(&format!("hand.{side}"));
                let thumb = scene.bone(&format!("thumb.{side}"));
                let axis = hand.rotation.inverse() * thumb.rotation * Vec3::Y;
                assert!(
                    axis.y > 0.8 && axis.z < -0.35 && axis.x * thumb_side(arm) < -0.10,
                    "thumb points outside palm ({side}, {pitch}): {axis}"
                );
                let world = scene.app.world();
                let rig = world.resource::<Employee>().rig.as_ref().unwrap();
                let [index, other, t] = rig.parts.fingers[arm];
                let relative = hand.rotation.inverse() * thumb.rotation;
                assert!(relative.angle_between(rig.bones[t].at.rotation) < 0.85);
                let (index_name, index_rest) =
                    (rig.bones[index].name.clone(), rig.bones[index].at.rotation);
                let (other_name, other_rest) =
                    (rig.bones[other].name.clone(), rig.bones[other].at.rotation);
                let straight = hand.rotation.inverse() * scene.bone(&index_name).rotation;
                let bent = hand.rotation.inverse() * scene.bone(&other_name).rotation;
                assert!(straight.angle_between(index_rest) < 0.3);
                assert!(bent.angle_between(other_rest) > 1.4);
                scene
                    .app
                    .world_mut()
                    .entity_mut(scene.body)
                    .remove::<Gesture>();
                scene.go(Vec3::ZERO, 40);
            }
        }
    }

    #[test]
    fn inverted_thumb_roll_is_shared_with_the_forearm() {
        let mut scene = Scene::new(true);
        for (i, held) in [None, Some(ItemKind::Vial(doppely::work::Sign::Red))]
            .into_iter()
            .enumerate()
        {
            let mut body = scene.app.world_mut().entity_mut(scene.body);
            body.get_mut::<Hands>().unwrap().0 = held;
            body.insert(Gesture {
                kind: GestureKind::ThumbDown,
                begun: i as u32 + 10,
            });
            scene.go(Vec3::ZERO, 50);
            let side = if held.is_some() { "L" } else { "R" };
            let hand = scene.bone(&format!("hand.{side}"));
            let fore = scene.bone(&format!("forearm.{side}"));
            let rest = scene
                .app
                .world()
                .resource::<Employee>()
                .rig
                .as_ref()
                .unwrap()
                .bones
                .iter()
                .find(|b| b.name == format!("hand.{side}"))
                .unwrap()
                .at
                .rotation;
            let bend = (fore.rotation.inverse() * hand.rotation).angle_between(rest);
            assert!(bend < 1.65, "wrist {side} excessively rotated: {bend}");
            let down = hand.rotation * thumb_out(if held.is_some() { 0 } else { 1 });
            assert!(down.y < -0.5, "thumb {side} not pointing down: {down}");
            scene
                .app
                .world_mut()
                .entity_mut(scene.body)
                .remove::<Gesture>();
            scene.go(Vec3::ZERO, 40);
        }
    }

    /// The numbers are counted on the fingers of the model itself: one hand up to three, both
    /// hands four and five, and a single free hand one share after the other.
    #[test]
    fn numbers_are_shown_with_the_fingers_of_the_model() {
        use doppely::work::Sign;
        let mut scene = Scene::new(true);
        let digits = &GestureKind::ALL[GestureKind::SIGNS..];
        for (n, &kind) in digits.iter().enumerate() {
            for held in [None, Some(ItemKind::Vial(Sign::Red))] {
                let mut body = scene.app.world_mut().entity_mut(scene.body);
                body.get_mut::<Hands>().unwrap().0 = held;
                body.insert(Gesture {
                    kind,
                    begun: n as u32 * 2 + u32::from(held.is_some()),
                });
                // Straight fingers and thumb of one hand, against its rest pose.
                let straight = |scene: &mut Scene, side: &str| {
                    let hand = scene.bone(&format!("hand.{side}")).rotation;
                    let names = [
                        (format!("fingers.{side}.first"), 0.3),
                        (format!("fingers.{side}"), 0.3),
                        // Out is further to the side than at rest, a fist bends it by a radian.
                        (format!("thumb.{side}"), 0.9),
                    ];
                    let mut count = 0;
                    for (name, limit) in names {
                        let now = hand.inverse() * scene.bone(&name).rotation;
                        let rig = scene.app.world().resource::<Employee>().rig.as_ref();
                        let bone = rig.unwrap().bones.iter().find(|bone| bone.name == name);
                        let off = now.angle_between(bone.unwrap().at.rotation);
                        println!("{kind:?} {held:?} {name}: {off:.2}");
                        count += u32::from(off < limit);
                    }
                    count
                };
                let count = kind.digit();
                let half = kind.seconds() / 2.0;
                let frames = |seconds: f32| (seconds / FRAME.as_secs_f32()) as u32;
                scene.go(Vec3::ZERO, frames(half * 0.6));
                let first = ["R", "L"].map(|side| straight(&mut scene, side));
                scene.go(Vec3::ZERO, frames(half * 0.8));
                let second = ["R", "L"].map(|side| straight(&mut scene, side));
                let [one, other] = shares(count);
                if held.is_none() {
                    let left = if other > 0 { other } else { first[1] };
                    assert_eq!(first, [one, left], "{kind:?}");
                    assert_eq!(second, first, "{kind:?}");
                } else {
                    let then = if other > 0 { other } else { one };
                    assert_eq!([first[1], second[1]], [one, then], "{kind:?} with one hand");
                }
                (scene.app.world_mut())
                    .entity_mut(scene.body)
                    .remove::<Gesture>();
                scene.go(Vec3::ZERO, 40);
            }
        }
    }

    /// The number stays on the back and the bands on the arms, whatever the body does.
    #[test]
    fn the_suit_is_worn_once_and_goes_with_the_body() {
        let mut scene = Scene::new(true);
        scene.app.world_mut().entity_mut(scene.body).insert(Suit {
            serial: "#2345ABC".into(),
            colour: 3,
        });
        scene.go(Vec3::NEG_Z * character::WALK_SPEED, 100);
        let world = scene.app.world_mut();
        let mut meshes = world.query_filtered::<Entity, With<Mesh3d>>();
        let places: Vec<Vec3> = (meshes.iter(world))
            .map(|mut entity| {
                let mut place = Transform::IDENTITY;
                loop {
                    place = *world.get::<Transform>(entity).unwrap() * place;
                    let Some(parent) = world.get::<ChildOf>(entity) else {
                        return place.translation;
                    };
                    entity = parent.parent();
                }
            })
            .collect();
        // In ordinary play only the body and serial plate, no colour bands.
        assert_eq!(places.len(), 2);
        let at = world.get::<Position>(scene.body).unwrap().0;
        // The body looks along -Z: its back is at +Z, at the height of the chest.
        assert!(
            (places.iter()).any(|p| p.z - at.z > 0.05 && (p.x - at.x).abs() < 0.05 && p.y > 1.2),
            "{places:?}"
        );
    }

    #[test]
    fn own_gesture_gets_a_complete_foreground_model_only_while_active() {
        let mut scene = Scene::new(true);
        let mut local = play::Play::default();
        local.view = play::View::Body;
        local.captured = true;
        scene.app.world_mut().insert_resource(local);
        let own = scene
            .app
            .world_mut()
            .spawn((
                Character,
                Predicted,
                Position(Vec3::Y * character::CENTER_HEIGHT),
                Rotation::default(),
                Hands::default(),
                Stance::default(),
                Gesture {
                    kind: GestureKind::ThumbUp,
                    begun: 5,
                },
            ))
            .id();
        scene.go(Vec3::ZERO, 30);
        let world = scene.app.world_mut();
        let (preview, at) = world
            .query::<(Entity, &Avatar, &Transform)>()
            .iter(world)
            .find_map(|(id, a, at)| (a.of == own && a.gesture_preview).then_some((id, *at)))
            .expect("local preview");
        assert!(at.translation.x < 0.0 && at.translation.y > 0.0 && at.translation.z < -1.0);
        assert!(at.scale.x < 0.5 && (at.rotation * Vec3::NEG_Z).z > 0.8);
        let full_mesh = world
            .resource::<Employee>()
            .rig
            .as_ref()
            .unwrap()
            .mesh
            .clone();
        let model = world
            .query::<(Entity, &Figure)>()
            .iter(world)
            .find_map(|(id, f)| (f.avatar == preview).then_some(id))
            .unwrap();
        let children = world.get::<Children>(model).unwrap();
        let layer = bevy::camera::visibility::RenderLayers::layer(super::super::mid::LAYER);
        assert!(children.iter().any(|id| {
            world.get::<Mesh3d>(id).is_some_and(|m| m.0 == full_mesh)
                && world.get::<bevy::camera::visibility::RenderLayers>(id) == Some(&layer)
                && world.get::<SkinnedMesh>(id).is_some()
        }));
        // Turning the setting off despawns the local doll even mid-gesture.
        let mut settings = super::super::graphics::GraphicsSettings::default();
        settings.gesture_preview = false;
        world.insert_resource(settings);
        scene.go(Vec3::ZERO, 3);
        let world = scene.app.world_mut();
        assert!(!world.query::<&Avatar>().iter(world).any(|a| a.of == own));
        world
            .resource_mut::<super::super::graphics::GraphicsSettings>()
            .gesture_preview = true;
        scene.go(Vec3::ZERO, 3);
        let world = scene.app.world_mut();
        assert!(
            world
                .query::<&Avatar>()
                .iter(world)
                .any(|a| a.of == own && a.gesture_preview)
        );
        // A pause or a free camera must not reveal a floating preview.
        world.resource_mut::<play::Play>().captured = false;
        scene.go(Vec3::ZERO, 3);
        let world = scene.app.world_mut();
        assert!(!world.query::<&Avatar>().iter(world).any(|a| a.of == own));
        world.resource_mut::<play::Play>().captured = true;
        scene.go(Vec3::ZERO, 3);
        let world = scene.app.world_mut();
        assert!(
            world
                .query::<&Avatar>()
                .iter(world)
                .any(|a| a.of == own && a.gesture_preview)
        );
        world.resource_mut::<play::Play>().view = play::View::Spectator;
        scene.go(Vec3::ZERO, 3);
        let world = scene.app.world_mut();
        assert!(!world.query::<&Avatar>().iter(world).any(|a| a.of == own));
        world.resource_mut::<play::Play>().view = play::View::Body;
        world.entity_mut(own).remove::<Gesture>();
        scene.go(Vec3::ZERO, 3);
        let world = scene.app.world_mut();
        assert!(!world.query::<&Avatar>().iter(world).any(|a| a.of == own));
    }

    #[test]
    fn dev_server_can_show_colour_bands() {
        let mut scene = Scene::new(true);
        scene.app.world_mut().spawn(LobbyInfo {
            dev_spectator: true,
            ..default()
        });
        scene.app.world_mut().entity_mut(scene.body).insert(Suit {
            serial: "#2345ABC".into(),
            colour: 3,
        });
        scene.go(Vec3::ZERO, 10);
        let world = scene.app.world_mut();
        assert_eq!(world.query::<&Mesh3d>().iter(world).count(), 4);
    }

    #[test]
    fn deeds_begin_with_what_changes() {
        let was = Stance::default();
        let begun = |now: Stance, full| Deed::begun(&was, &now, full).map(|(deed, _)| deed);
        assert_eq!(begun(was, false), None);
        let torn = Stance {
            torn: true,
            blows: 1,
            ..was
        };
        assert_eq!(begun(torn, false), Some(Deed::Hit));
        assert_eq!(begun(Stance { blows: 1, ..was }, false), Some(Deed::Strike));
        assert_eq!(begun(Stance { grabs: 1, ..was }, true), Some(Deed::Lift));
        let doing = Doing::Work;
        assert_eq!(begun(Stance { doing, ..was }, true), Some(Deed::Work));
        assert_eq!(Deed::Lift.arms(Some(ItemKind::Crate)), 0.0);
    }

    /// Each clip moves the body and leaves it as it was, the legs too.
    #[test]
    fn deeds_come_and_go() {
        let mut scene = Scene::new(true);
        scene.go(Vec3::ZERO, 20);
        let set = |scene: &mut Scene, change: fn(&mut Stance)| {
            change(
                &mut (scene.app.world_mut())
                    .get_mut::<Stance>(scene.body)
                    .unwrap(),
            );
        };
        let ahead = |scene: &mut Scene| -scene.bone("hand.R").translation.z;
        let rest = ahead(&mut scene);
        let changes: [(fn(&mut Stance), u32); 3] = [
            (|stance| stance.blows += 1, 23),
            (|stance| stance.presses += 1, 23),
            (|stance| stance.doing = Doing::Inject, 80),
        ];
        for (change, frames) in changes {
            set(&mut scene, change);
            scene.go(Vec3::ZERO, frames);
            assert!(ahead(&mut scene) > rest + 0.35, "{}", ahead(&mut scene));
            set(&mut scene, |stance| stance.doing = Doing::Nothing);
            scene.go(Vec3::ZERO, 120);
            assert!((ahead(&mut scene) - rest).abs() < 0.05);
        }
        // Up and down again, with the feet where they were.
        let foot = scene.bone("foot.L").translation;
        let height = scene.bone("head").translation.y;
        set(&mut scene, |stance| stance.grabs += 1);
        scene.go(Vec3::ZERO, 37);
        assert!(scene.bone("head").translation.y < height - 0.5);
        assert!(scene.bone("foot.L").translation.distance(foot) < 0.05);
        scene.go(Vec3::ZERO, 100);
        assert!((scene.bone("head").translation.y - height).abs() < 0.03);
        // Work goes on as long as it is held.
        set(&mut scene, |stance| stance.doing = Doing::Work);
        scene.go(Vec3::ZERO, 450);
        assert!(ahead(&mut scene) > rest + 0.2);
    }

    /// The slits are cut out of the suit once, front and back, and lie on it.
    #[test]
    fn a_blow_tears_the_suit() {
        let mut scene = Scene::new(true);
        let drawn = |scene: &mut Scene| {
            let world = scene.app.world_mut();
            world.query::<&Mesh3d>().iter(world).count()
        };
        scene.go(Vec3::ZERO, 5);
        assert_eq!(drawn(&mut scene), 1);
        let mut stance = scene.app.world_mut().get_mut::<Stance>(scene.body).unwrap();
        stance.torn = true;
        scene.go(Vec3::ZERO, 5);
        assert_eq!(drawn(&mut scene), 2);
        let world = scene.app.world();
        let rig = world.resource::<Employee>().rig.as_ref().unwrap();
        let mesh = (world.resource::<Assets<Mesh>>())
            .get(rig.tears.as_ref().unwrap())
            .unwrap();
        let places = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let places = places.as_float3().unwrap();
        assert!(places.iter().any(|p| p[2] > 0.05) && places.iter().any(|p| p[2] < -0.05));
        for &[x, y, z] in places {
            assert!(
                (-0.25..0.27).contains(&x) && (0.8..1.5).contains(&y),
                "{x} {y} {z}"
            );
        }
    }

    #[test]
    fn avatars_come_and_go_with_and_without_the_model() {
        for with_model in [true, false] {
            let mut scene = Scene::new(with_model);
            scene.go(Vec3::X, 5);
            let count = |scene: &mut Scene| {
                let world = scene.app.world_mut();
                (
                    world.query::<&Avatar>().iter(world).count(),
                    world.query::<&Figure>().iter(world).count(),
                    world.query::<&Mesh3d>().iter(world).count(),
                )
            };
            let one = if with_model { (1, 1, 1) } else { (1, 0, 2) };
            assert_eq!(count(&mut scene), one);
            let another = (scene.app.world_mut())
                .spawn((
                    Character,
                    Interpolated,
                    Position::default(),
                    Rotation::default(),
                ))
                .id();
            scene.go(Vec3::X, 5);
            assert_eq!(count(&mut scene), (one.0 * 2, one.1 * 2, one.2 * 2));
            scene.app.world_mut().despawn(another);
            scene.app.world_mut().despawn(scene.body);
            scene.app.update();
            assert_eq!(count(&mut scene), (0, 0, 0));
        }
    }
}
