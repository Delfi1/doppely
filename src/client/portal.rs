//! Conservative portal visibility for the indoor map. A sector missed by portal traversal
//! is only a candidate: a solid, static wall must additionally cover the entire mesh AABB.
use super::{
    scene::{SceneItem, SceneSource, WorldCamera},
    *,
};
use bevy::camera::{
    primitives::Aabb,
    visibility::{NoFrustumCulling, RenderLayers, VisibilitySystems},
};
use doppely::map::{
    physics::{BoxKind, static_boxes},
    world::{Level, WorldDescription, world_point},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    f32::consts::TAU,
};

const EPS: f32 = 0.015;
#[derive(Clone, Copy, Debug)]
struct Bounds {
    lo: Vec3,
    hi: Vec3,
}
#[derive(Clone, Copy)]
struct Wall {
    b: Bounds,
    axis: usize,
}
#[derive(Clone, Copy)]
struct Portal {
    to: usize,
    a: Vec2,
    b: Vec2,
}
#[derive(Default)]
struct Map {
    sectors: Vec<Bounds>,
    walls: Vec<Wall>,
    edges: Vec<Vec<Portal>>,
}
type Arc2 = [f32; 2];

fn overlap(a: [f32; 2], b: [f32; 2]) -> Option<[f32; 2]> {
    let lo = a[0].max(b[0]);
    let hi = a[1].min(b[1]);
    (lo < hi).then_some([lo, hi])
}
fn contains(b: Bounds, p: Vec3) -> bool {
    p.x >= b.lo.x - EPS && p.x <= b.hi.x + EPS && p.z >= b.lo.z - EPS && p.z <= b.hi.z + EPS
}
fn subtract(ranges: &mut Vec<Arc2>, cut: Arc2) {
    let mut next = Vec::new();
    for r in ranges.drain(..) {
        if let Some(i) = overlap(r, cut) {
            if r[0] < i[0] {
                next.push([r[0], i[0]]);
            }
            if i[1] < r[1] {
                next.push([i[1], r[1]]);
            }
        } else {
            next.push(r);
        }
    }
    *ranges = next;
}
impl Map {
    fn new(world: &WorldDescription) -> Self {
        let sectors: Vec<_> = world
            .slabs
            .iter()
            .filter(|s| s.level == Level::Floor)
            .map(|s| Bounds {
                lo: world_point(s.x0 as i64, 0, s.y0 as i64),
                hi: world_point(s.x1 as i64, 3000, s.y1 as i64),
            })
            .collect();
        let walls: Vec<_> = static_boxes(world)
            .into_iter()
            .filter(|b| {
                b.corner.is_none()
                    && matches!(b.kind, BoxKind::Wall | BoxKind::Partition | BoxKind::Jamb)
                    && b.min[1] <= 0
                    && b.max[1] >= 3000
            })
            .map(|b| {
                let b = Bounds {
                    lo: b.world_min(),
                    hi: b.world_max(),
                };
                let axis = if b.hi.x - b.lo.x < b.hi.z - b.lo.z {
                    0
                } else {
                    2
                };
                Wall { b, axis }
            })
            .collect();
        let mut edges = vec![vec![]; sectors.len()];
        for (i, &a) in sectors.iter().enumerate() {
            for j in i + 1..sectors.len() {
                let b = sectors[j];
                for axis in [0, 2] {
                    let other = 2 - axis;
                    let plane = if (a.hi[axis] - b.lo[axis]).abs() < EPS {
                        a.hi[axis]
                    } else if (b.hi[axis] - a.lo[axis]).abs() < EPS {
                        b.hi[axis]
                    } else {
                        continue;
                    };
                    let Some(range) =
                        overlap([a.lo[other], a.hi[other]], [b.lo[other], b.hi[other]])
                    else {
                        continue;
                    };
                    let mut ranges = vec![range];
                    for w in &walls {
                        if w.axis == axis
                            && plane >= w.b.lo[axis] - EPS
                            && plane <= w.b.hi[axis] + EPS
                        {
                            // Shrink blockage: tiny cracks and jambs remain open conservatively.
                            let cut = [w.b.lo[other] + EPS, w.b.hi[other] - EPS];
                            if cut[0] < cut[1] {
                                subtract(&mut ranges, cut);
                            }
                        }
                    }
                    for r in ranges {
                        let point = |v| {
                            if axis == 0 {
                                Vec2::new(plane, v)
                            } else {
                                Vec2::new(v, plane)
                            }
                        };
                        let (p, q) = (point(r[0]), point(r[1]));
                        edges[i].push(Portal { to: j, a: p, b: q });
                        edges[j].push(Portal { to: i, a: p, b: q });
                    }
                }
            }
        }
        Self {
            sectors,
            walls,
            edges,
        }
    }
    fn visible(&self, eye: Vec3) -> Vec<bool> {
        let mut seen: Vec<Vec<Arc2>> = vec![vec![]; self.sectors.len()];
        let mut queue = VecDeque::new();
        if !(0.05..2.95).contains(&eye.y) {
            return vec![true; self.sectors.len()];
        }
        for (i, &s) in self.sectors.iter().enumerate() {
            if contains(s, eye) {
                seen[i].push([0., TAU]);
                queue.push_back((i, [0., TAU]));
            }
        }
        if queue.is_empty() {
            return vec![true; self.sectors.len()];
        }
        let mut steps = 0;
        while let Some((from, clip)) = queue.pop_front() {
            steps += 1;
            if steps > 4096 {
                return vec![true; self.sectors.len()];
            }
            for p in &self.edges[from] {
                for arc in portal_arcs(Vec2::new(eye.x, eye.z), p.a, p.b) {
                    let Some(next) = overlap(clip, arc) else {
                        continue;
                    };
                    if seen[p.to]
                        .iter()
                        .any(|r| r[0] <= next[0] && r[1] >= next[1])
                    {
                        continue;
                    }
                    seen[p.to].push(next);
                    queue.push_back((p.to, next));
                }
            }
        }
        seen.iter().map(|r| !r.is_empty()).collect()
    }
    fn hidden(&self, eye: Bounds, b: Bounds, visible: &[bool]) -> bool {
        // Only objects completely inside a hidden sector; large mesh batches and boundaries stay.
        let candidate = self.sectors.iter().enumerate().any(|(i, s)| {
            !visible[i]
                && b.lo.x > s.lo.x + EPS
                && b.hi.x < s.hi.x - EPS
                && b.lo.z > s.lo.z + EPS
                && b.hi.z < s.hi.z - EPS
        });
        if !candidate {
            return false;
        }
        // Graph may overestimate blockage at complex corners. This independent proof is required.
        self.walls.iter().any(|w| wall_covers_range(*w, eye, b))
    }
}
fn portal_arcs(eye: Vec2, a: Vec2, b: Vec2) -> Vec<Arc2> {
    let v = a - eye;
    let w = b - eye;
    if v.length_squared() < EPS * EPS
        || w.length_squared() < EPS * EPS
        || v.perp_dot(w).abs() < EPS * EPS
    {
        return vec![[0., TAU]];
    }
    let mut x = v.y.atan2(v.x).rem_euclid(TAU);
    let mut y = w.y.atan2(w.x).rem_euclid(TAU);
    if (y - x).rem_euclid(TAU) > std::f32::consts::PI {
        std::mem::swap(&mut x, &mut y);
    }
    let length = (y - x).rem_euclid(TAU);
    let start = x - 0.002;
    let end = x + length + 0.002;
    if start < 0. {
        vec![[0., end.min(TAU)], [start + TAU, TAU]]
    } else if end > TAU {
        vec![[start, TAU], [0., end - TAU]]
    } else {
        vec![[start, end]]
    }
}
fn wall_covers_range(w: Wall, eye: Bounds, b: Bounds) -> bool {
    let axis = w.axis;
    let side = 2 - axis;
    let plane = (w.b.lo[axis] + w.b.hi[axis]) * 0.5;
    if !((eye.hi[axis] < plane - EPS && b.lo[axis] > plane + EPS)
        || (eye.lo[axis] > plane + EPS && b.hi[axis] < plane - EPS))
    {
        return false;
    }
    let ts = [
        (plane - eye.lo[axis]) / (b.lo[axis] - eye.lo[axis]),
        (plane - eye.lo[axis]) / (b.hi[axis] - eye.lo[axis]),
        (plane - eye.hi[axis]) / (b.lo[axis] - eye.hi[axis]),
        (plane - eye.hi[axis]) / (b.hi[axis] - eye.hi[axis]),
    ];
    let a = ts.into_iter().fold(f32::INFINITY, f32::min);
    let c = ts.into_iter().fold(f32::NEG_INFINITY, f32::max);
    if a <= 0. || c >= 1. {
        return false;
    }
    for k in [side, 1] {
        let lo = (eye.lo[k] + a * (b.lo[k] - eye.lo[k])).min(eye.lo[k] + c * (b.lo[k] - eye.lo[k]));
        let hi = (eye.hi[k] + a * (b.hi[k] - eye.hi[k])).max(eye.hi[k] + c * (b.hi[k] - eye.hi[k]));
        if lo <= w.b.lo[k] + EPS || hi >= w.b.hi[k] - EPS {
            return false;
        }
    }
    true
}
#[cfg(test)]
fn wall_covers(w: Wall, eye: Vec3, b: Bounds) -> bool {
    wall_covers_range(w, Bounds { lo: eye, hi: eye }, b)
}

#[derive(Default)]
struct State {
    key: Option<(u32, doppely::map::wire::MapDigest)>,
    map: Map,
    cell: Option<IVec3>,
    known: HashSet<Entity>,
    visible: Vec<bool>,
    hidden: HashMap<Entity, Option<RenderLayers>>,
    last_report: f64,
}
pub struct PortalPlugin;
impl Plugin for PortalPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            cull.after(TransformSystems::Propagate)
                .before(VisibilitySystems::CheckVisibility),
        );
    }
}
fn cull(
    source: Res<SceneSource>,
    settings: Res<super::graphics::GraphicsSettings>,
    time: Res<Time<Real>>,
    cameras: Query<&GlobalTransform, With<WorldCamera>>,
    meshes: Query<
        (
            Entity,
            Ref<GlobalTransform>,
            Ref<Aabb>,
            Option<&RenderLayers>,
            Option<&ChildOf>,
            Has<SceneItem>,
        ),
        (With<Mesh3d>, Without<NoFrustumCulling>),
    >,
    roots: Query<Has<SceneItem>>,
    mut state: Local<State>,
    mut commands: Commands,
) {
    if !settings.culling {
        for (entity, original) in state.hidden.drain() {
            if meshes.contains(entity) {
                if let Some(layer) = original {
                    commands.entity(entity).insert(layer);
                } else {
                    commands.entity(entity).remove::<RenderLayers>();
                }
            }
        }
        state.key = None;
        state.cell = None;
        state.known.clear();
        state.visible.clear();
        return;
    }
    let key = source.key;
    let changed = key != state.key;
    if changed {
        state.key = key;
        state.map = source.world.as_ref().map(Map::new).unwrap_or_default();
    }
    const STEP: f32 = 0.25;
    let eye = cameras.single().ok().map(GlobalTransform::translation);
    let cell = eye
        .filter(|e| (0.25..2.75).contains(&e.y))
        .map(|e| (e / STEP).floor().as_ivec3());
    let cell_changed =
        changed || cell != state.cell || state.visible.len() != state.map.sectors.len();
    let envelope = cell.map(|v| {
        let lo = v.as_vec3() * STEP;
        Bounds {
            lo,
            hi: lo + Vec3::splat(STEP),
        }
    });
    if cell_changed {
        state.cell = cell;
        state.visible = envelope
            .map(|b| state.map.visible((b.lo + b.hi) * 0.5))
            .unwrap_or_else(|| vec![true; state.map.sectors.len()]);
        state.known.clear();
        state.hidden.retain(|e, _| meshes.contains(*e));
    }
    state.hidden.retain(|e, _| meshes.contains(*e));
    let default = RenderLayers::layer(0);
    for (entity, global, aabb, layers, parent, tagged) in &meshes {
        if !cell_changed
            && !global.is_changed()
            && !aabb.is_changed()
            && state.known.contains(&entity)
        {
            continue;
        }
        let eligible = tagged || parent.is_some_and(|p| roots.get(p.parent()).unwrap_or(false));
        if !eligible && !state.hidden.contains_key(&entity) {
            continue;
        }
        state.known.insert(entity);
        if !state.hidden.contains_key(&entity) && layers.is_some_and(|l| *l != default) {
            continue;
        }
        let hidden = if eligible && let Some(eye) = envelope {
            let a = global.affine();
            let c = a.transform_point3(Vec3::from(aabb.center));
            let h = a.matrix3.x_axis.abs() * aabb.half_extents.x
                + a.matrix3.y_axis.abs() * aabb.half_extents.y
                + a.matrix3.z_axis.abs() * aabb.half_extents.z;
            let h = Vec3::from(h) + Vec3::splat(0.005);
            state.map.hidden(
                eye,
                Bounds {
                    lo: c - h,
                    hi: c + h,
                },
                &state.visible,
            )
        } else {
            false
        };
        if hidden {
            if let std::collections::hash_map::Entry::Vacant(entry) = state.hidden.entry(entity) {
                entry.insert(layers.cloned());
                commands.entity(entity).insert(RenderLayers::none());
            }
        } else if let Some(original) = state.hidden.remove(&entity) {
            if let Some(layer) = original {
                commands.entity(entity).insert(layer);
            } else {
                commands.entity(entity).remove::<RenderLayers>();
            }
        }
    }
    if doppely::perf::enabled() && time.elapsed_secs_f64() - state.last_report >= 10.0 {
        state.last_report = time.elapsed_secs_f64();
        println!(
            "PORTAL sectors={} visible={} culled={}",
            state.visible.len(),
            state.visible.iter().filter(|&&b| b).count(),
            state.hidden.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wall_proof_refuses_gap_and_edge() {
        let wall = Wall {
            axis: 0,
            b: Bounds {
                lo: Vec3::new(0., 0., -2.),
                hi: Vec3::new(0.1, 3., 2.),
            },
        };
        let eye = Vec3::new(-2., 1.5, 0.);
        assert!(wall_covers(
            wall,
            eye,
            Bounds {
                lo: Vec3::new(2., 0.5, -0.5),
                hi: Vec3::new(3., 2., 0.5)
            }
        ));
        assert!(!wall_covers(
            wall,
            eye,
            Bounds {
                lo: Vec3::new(2., 0.5, 4.),
                hi: Vec3::new(3., 2., 5.)
            }
        ));
        assert!(!wall_covers(
            wall,
            eye,
            Bounds {
                lo: Vec3::new(-1., 0.5, -0.5),
                hi: Vec3::new(3., 2., 0.5)
            }
        ));
    }
    #[test]
    fn portal_wraps_angle() {
        let arcs = portal_arcs(Vec2::ZERO, Vec2::new(1., -0.2), Vec2::new(1., 0.2));
        assert_eq!(arcs.len(), 2);
        assert!(arcs.iter().map(|r| r[1] - r[0]).sum::<f32>() < 0.5);
    }
    #[test]
    fn wall_splits_opening() {
        let mut r = vec![[0., 3.]];
        subtract(&mut r, [1., 2.]);
        assert_eq!(r, vec![[0., 1.], [2., 3.]]);
    }
}
