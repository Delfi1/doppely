//! Contact shadows: where things meet it is darker. Corners, the feet of furniture, pipes on
//! the walls, people on the floor.
//!
//! Most of the base has its light baked into the colours of its corners, so the ambient
//! occlusion of Bevy, which works on lit materials only, would not touch it. This one darkens the
//! whole picture of what is solid, before glass, rays and dust are drawn over it: one pass looks
//! around every pixel in the depth picture, the second one smooths that and multiplies.

use bevy::asset::uuid_handle;
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::core_3d::{main_opaque_pass_3d, main_transparent_pass_3d};
use bevy::core_pipeline::prepass::{DepthPrepass, ViewPrepassTextures};
use bevy::core_pipeline::schedule::Core3d;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_resource::binding_types::{
    texture_2d, texture_depth_2d, texture_depth_2d_multisampled, texture_storage_2d,
    uniform_buffer_sized,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{ExtractedView, Msaa, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;

use super::*;

/// For a depth with one and with several samples.
const SHADERS: [Handle<Shader>; 2] = [
    uuid_handle!("6f2c1f0e-6a55-4b0e-9a7d-0c9b3b1d5e21"),
    uuid_handle!("6f2c1f0e-6a55-4b0e-9a7d-0c9b3b1d5e22"),
];
const SHADE: TextureFormat = TextureFormat::R8Unorm;
const BLUR_SHADER: Handle<Shader> = uuid_handle!("6f2c1f0e-6a55-4b0e-9a7d-0c9b3b1d5e25");
fn gather_requested() -> bool {
    linear_contact_requested()
        && !compute_contact_requested()
        && !(doppely::perf::enabled()
            && std::env::args_os().any(|a| a == "--perf-contact-blend-reference"))
}
fn rays_requested() -> bool {
    linear_contact_requested()
        && doppely::perf::enabled()
        && std::env::args_os().any(|a| a == "--perf-contact-rays")
}
fn compute_contact_requested() -> bool {
    linear_contact_requested()
        && doppely::perf::enabled()
        && std::env::args_os().any(|a| a == "--perf-contact-compute")
}
const DEPTH_SHADERS: [Handle<Shader>; 2] = [
    uuid_handle!("6f2c1f0e-6a55-4b0e-9a7d-0c9b3b1d5e23"),
    uuid_handle!("6f2c1f0e-6a55-4b0e-9a7d-0c9b3b1d5e24"),
];

fn linear_contact_requested() -> bool {
    !(doppely::perf::enabled() && std::env::args_os().any(|arg| arg == "--perf-contact-reference"))
}

/// On the camera of the world.
#[derive(Component, ExtractComponent, Clone, Copy)]
#[extract_component_sync_target((Self, Shade))]
#[extract_app(RenderApp)]
#[require(DepthPrepass)]
pub struct ContactShadows {
    /// How far things shade each other, metres.
    pub radius: f32,
    pub strength: f32,
}

impl Default for ContactShadows {
    fn default() -> Self {
        Self {
            radius: 1.0,
            strength: 5.0,
        }
    }
}

#[derive(Resource)]
struct Layouts {
    /// Of the depth with one and with several samples.
    look: [BindGroupLayoutDescriptor; 2],
    blend: [BindGroupLayoutDescriptor; 2],
    linear: [BindGroupLayoutDescriptor; 2],
    use_linear: bool,
    blur: BindGroupLayoutDescriptor,
    use_compute: bool,
    use_gather: bool,
    sampler: Sampler,
    fullscreen: FullscreenShader,
}

#[derive(Component)]
pub struct Shade {
    texture: CachedTexture,
    linear_texture: Option<CachedTexture>,
    linear_pipeline: Option<CachedRenderPipelineId>,
    blurred: Option<CachedTexture>,
    blur_pipeline: Option<CachedComputePipelineId>,
    size: UVec2,
    look: CachedRenderPipelineId,
    blend: CachedRenderPipelineId,
    several: usize,
    eye: Buffer,
}

/// The depth is read with the number 0 behind the place: a sample of the one, a level of the other.
fn sources() -> [String; 2] {
    let one = include_str!("contact_reference.wgsl");
    let several = one.replace("texture_depth_2d", "texture_depth_multisampled_2d");
    [one.into(), several]
}

pub struct ContactPlugin;

impl Plugin for ContactPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            lie_under.after(bevy::transform::TransformSystems::Propagate),
        );
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        let mut shaders = app.world_mut().resource_mut::<Assets<Shader>>();
        let selected = if linear_contact_requested() {
            let mut source = include_str!("contact.wgsl").to_owned();
            if rays_requested() {
                source = source.replace(
                    "sum += fade * fade * above / sqrt(far + 0.0001);",
                    "if far < wide && above > 0.0 { sum += fade * fade * above * inverseSqrt(far + 0.0001); }",
                );
            }
            if gather_requested() {
                source.push_str(include_str!("contact_gather.wgsl"));
            }
            if compute_contact_requested() {
                source.push_str(include_str!("contact_filtered.wgsl"));
            }
            [source.clone(), source]
        } else {
            sources()
        };
        if compute_contact_requested() {
            shaders
                .insert(
                    &BLUR_SHADER,
                    Shader::from_wgsl(
                        include_str!("contact_blur.wgsl"),
                        "client/contact_blur.wgsl",
                    ),
                )
                .expect("compute shader");
        }
        for (shader, source) in SHADERS.iter().zip(selected) {
            shaders
                .insert(shader, Shader::from_wgsl(source, "client/contact.wgsl"))
                .expect("a shader of its own");
        }
        let one = include_str!("contact_depth.wgsl");
        let depth_sources = [
            one.to_owned(),
            one.replace("texture_depth_2d", "texture_depth_multisampled_2d"),
        ];
        for (shader, source) in DEPTH_SHADERS.iter().zip(depth_sources) {
            shaders
                .insert(
                    shader,
                    Shader::from_wgsl(source, "client/contact_depth.wgsl"),
                )
                .expect("a shader of its own");
        }
        app.add_plugins(ExtractComponentPlugin::<ContactShadows>::default());
        app.sub_app_mut(RenderApp)
            .add_systems(RenderStartup, layouts)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
            .add_systems(
                Core3d,
                shade
                    .after(main_opaque_pass_3d)
                    .before(main_transparent_pass_3d),
            );
    }
}

/// The soft shadow on the floor under this bone of somebody.
#[derive(Component)]
#[require(Transform, Visibility::Hidden)]
pub struct Under(pub Entity);

/// Middle, dense part and edge: how far, metres, and how dark.
const RINGS: [(f32, f32); 4] = [(0.0, 0.62), (0.2, 0.5), (0.36, 0.2), (0.56, 0.0)];
const SIDES: u32 = 20;

fn spot() -> Mesh {
    let mut positions = Vec::<[f32; 3]>::new();
    let mut colors = Vec::<[f32; 4]>::new();
    let mut indices = Vec::<u32>::new();
    for (ring, (far, dark)) in RINGS.into_iter().enumerate() {
        for i in 0..SIDES {
            let turn = std::f32::consts::TAU * i as f32 / SIDES as f32;
            positions.push([far * turn.cos(), 0.0, far * turn.sin()]);
            colors.push([0.0, 0.0, 0.0, dark]);
            if ring > 0 {
                let next = (i + 1) % SIDES;
                let (outer, inner) = (ring as u32 * SIDES, (ring as u32 - 1) * SIDES);
                indices.extend([inner + i, outer + next, outer + i]);
                indices.extend([inner + i, inner + next, outer + next]);
            }
        }
    }
    let usage = bevy::asset::RenderAssetUsages::default();
    Mesh::new(PrimitiveTopology::TriangleList, usage)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
        .with_inserted_indices(bevy::mesh::Indices::U32(indices))
}

#[allow(clippy::type_complexity)]
fn lie_under(
    bones: Query<(&GlobalTransform, &InheritedVisibility), Without<Under>>,
    mut spots: Query<(
        Entity,
        &Under,
        &mut Transform,
        &mut GlobalTransform,
        &mut Visibility,
        Has<Mesh3d>,
    )>,
    mut look: Local<Option<(Handle<Mesh>, Handle<StandardMaterial>)>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    for (entity, under, mut place, mut global, mut seen, drawn) in &mut spots {
        let Ok((bone, shown)) = bones.get(under.0) else {
            commands.entity(entity).despawn();
            continue;
        };
        if !drawn {
            let (mesh, material) = look.get_or_insert_with(|| {
                let look = StandardMaterial {
                    unlit: true,
                    fog_enabled: false,
                    alpha_mode: AlphaMode::Blend,
                    ..default()
                };
                (meshes.add(spot()), materials.add(look))
            });
            (commands.entity(entity))
                .insert((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone())));
        }
        *place = Transform::from_translation(bone.translation().with_y(0.022));
        *global = (*place).into();
        seen.set_if_neq(if shown.get() {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

fn layouts(mut commands: Commands, fullscreen: Res<FullscreenShader>, device: Res<RenderDevice>) {
    let depth = |several: bool| {
        if several {
            texture_depth_2d_multisampled()
        } else {
            texture_depth_2d()
        }
    };
    let use_linear = linear_contact_requested();
    let input = |several| {
        if use_linear {
            texture_2d(TextureSampleType::Float { filterable: false })
        } else {
            depth(several)
        }
    };
    let linear = |several| {
        BindGroupLayoutDescriptor::new(
            "contact linear depth",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (depth(several), uniform_buffer_sized(false, None)),
            ),
        )
    };
    let look = |several| {
        BindGroupLayoutDescriptor::new(
            "contact look",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (input(several), uniform_buffer_sized(false, None)),
            ),
        )
    };
    let blend = |several| {
        BindGroupLayoutDescriptor::new(
            "contact blend",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    input(several),
                    uniform_buffer_sized(false, None),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    bevy::render::render_resource::binding_types::sampler(
                        SamplerBindingType::NonFiltering,
                    ),
                ),
            ),
        )
    };
    commands.insert_resource(Layouts {
        look: [false, true].map(look),
        blend: [false, true].map(blend),
        linear: [false, true].map(linear),
        use_linear,
        blur: BindGroupLayoutDescriptor::new(
            "contact tiled blur",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    texture_storage_2d(TextureFormat::R32Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        ),
        use_compute: compute_contact_requested(),
        use_gather: gather_requested(),
        sampler: device.create_sampler(&SamplerDescriptor {
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            ..default()
        }),
        fullscreen: fullscreen.clone(),
    });
}

#[allow(clippy::type_complexity)]
fn prepare(
    views: Query<(
        Entity,
        &ExtractedCamera,
        &ExtractedView,
        &Msaa,
        &ContactShadows,
    )>,
    layouts: Res<Layouts>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    mut textures: ResMut<TextureCache>,
    // Of the two passes, for the format and the samples they were made for.
    mut made: Local<Option<(TextureFormat, u32, [CachedRenderPipelineId; 3])>>,
    mut made_compute: Local<Option<CachedComputePipelineId>>,
    mut commands: Commands,
) {
    for (entity, camera, view, msaa, wanted) in &views {
        let Some(size) = camera.physical_target_size else {
            continue;
        };
        let samples = msaa.samples();
        let several = usize::from(samples > 1);
        let key = (view.target_format, samples);
        let known = made.filter(|(format, samples, _)| (*format, *samples) == key);
        let [look, blend, linear] = match known {
            Some((.., ids)) => ids,
            None => {
                let pass = |entry: &'static str,
                            layout: &BindGroupLayoutDescriptor,
                            target,
                            count,
                            shader: Handle<Shader>| {
                    cache.queue_render_pipeline(RenderPipelineDescriptor {
                        label: Some(entry.into()),
                        layout: vec![layout.clone()],
                        vertex: layouts.fullscreen.to_vertex_state(),
                        multisample: MultisampleState { count, ..default() },
                        fragment: Some(FragmentState {
                            shader,
                            entry_point: Some(entry.into()),
                            targets: vec![Some(target)],
                            ..default()
                        }),
                        ..default()
                    })
                };
                // What is there times what comes.
                let times = BlendComponent {
                    src_factor: BlendFactor::Zero,
                    dst_factor: BlendFactor::Src,
                    operation: BlendOperation::Add,
                };
                let look = ColorTargetState {
                    format: SHADE,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                };
                let blend = ColorTargetState {
                    format: view.target_format,
                    blend: Some(BlendState {
                        color: times,
                        alpha: times,
                    }),
                    write_mask: ColorWrites::COLOR,
                };
                let ids = [
                    pass(
                        "look",
                        &layouts.look[several],
                        look,
                        1,
                        SHADERS[several].clone(),
                    ),
                    pass(
                        if layouts.use_compute {
                            "filtered_blend"
                        } else if layouts.use_gather {
                            "gather_blend"
                        } else {
                            "blend"
                        },
                        &layouts.blend[several],
                        blend,
                        samples,
                        SHADERS[several].clone(),
                    ),
                    pass(
                        "linearize",
                        &layouts.linear[several],
                        ColorTargetState {
                            format: TextureFormat::R32Float,
                            blend: None,
                            write_mask: ColorWrites::ALL,
                        },
                        1,
                        DEPTH_SHADERS[several].clone(),
                    ),
                ];
                *made = Some((key.0, key.1, ids));
                ids
            }
        };
        let texture = textures.get(
            &device,
            TextureDescriptor {
                label: Some("contact shadows"),
                size: Extent3d {
                    width: size.x.max(1),
                    height: size.y.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: SHADE,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        let linear_texture = layouts.use_linear.then(|| {
            textures.get(
                &device,
                TextureDescriptor {
                    label: Some("contact linear depth"),
                    size: Extent3d {
                        width: size.x.max(1),
                        height: size.y.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::R32Float,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        });
        let blur_pipeline = layouts.use_compute.then(|| {
            *made_compute.get_or_insert_with(|| {
                cache.queue_compute_pipeline(ComputePipelineDescriptor {
                    label: Some("contact tiled blur".into()),
                    layout: vec![layouts.blur.clone()],
                    shader: BLUR_SHADER.clone(),
                    entry_point: Some("blur".into()),
                    ..default()
                })
            })
        });
        let blurred = layouts.use_compute.then(|| {
            textures.get(
                &device,
                TextureDescriptor {
                    label: Some("contact filtered"),
                    size: Extent3d {
                        width: size.x.max(1),
                        height: size.y.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::R32Float,
                    usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        });
        let lens = view.clip_from_view;
        // `Eye` of the shader: half of the view one metre ahead, the near plane, the height of the
        // picture, and what is wanted; filled up to whole sixteen bytes.
        let eye: Vec<u8> = [
            1.0 / lens.x_axis.x,
            1.0 / lens.y_axis.y,
            lens.w_axis.z,
            size.y as f32,
            wanted.radius,
            wanted.strength,
            0.0,
            0.0,
        ]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
        let eye = device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("contact eye"),
            contents: &eye,
            usage: BufferUsages::UNIFORM,
        });
        commands.entity(entity).insert(Shade {
            texture,
            linear_texture,
            linear_pipeline: layouts.use_linear.then_some(linear),
            blurred,
            blur_pipeline,
            size,
            look,
            blend,
            several,
            eye,
        });
    }
}

fn shade(
    view: ViewQuery<(&ViewTarget, &ViewPrepassTextures, &Shade)>,
    layouts: Res<Layouts>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (target, prepass, shade) = view.into_inner();
    let (Some(look), Some(blend), Some(depth)) = (
        cache.get_render_pipeline(shade.look),
        cache.get_render_pipeline(shade.blend),
        prepass.depth_only_view(),
    ) else {
        return;
    };
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let eye = shade.eye.as_entire_binding();
    // Decode the very same depth sample once into an R32Float full-resolution target.
    // Both passes then reuse it instead of reading MSAA depth and dividing for every tap.
    let input_depth =
        if let (Some(texture), Some(pipeline)) = (&shade.linear_texture, shade.linear_pipeline) {
            let Some(pipeline) = cache.get_render_pipeline(pipeline) else {
                return;
            };
            let group = ctx.render_device().create_bind_group(
                "contact linear depth",
                &cache.get_bind_group_layout(&layouts.linear[shade.several]),
                &BindGroupEntries::sequential((depth, eye.clone())),
            );
            let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("contact linear depth"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &texture.default_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                ..default()
            });
            let span = diagnostics.pass_span(&mut pass, "doppely_contact_depth");
            pass.set_render_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
            span.end(&mut pass);
            drop(pass);
            &texture.default_view
        } else {
            depth
        };
    let around = ctx.render_device().create_bind_group(
        "contact look",
        &cache.get_bind_group_layout(&layouts.look[shade.several]),
        &BindGroupEntries::sequential((input_depth, eye.clone())),
    );
    let output = shade
        .blurred
        .as_ref()
        .map(|t| &t.default_view)
        .unwrap_or(&shade.texture.default_view);
    let smooth = ctx.render_device().create_bind_group(
        "contact blend",
        &cache.get_bind_group_layout(&layouts.blend[shade.several]),
        &BindGroupEntries::sequential((input_depth, eye, output, &layouts.sampler)),
    );
    {
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("contact look"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &shade.texture.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            ..default()
        });
        let span = diagnostics.pass_span(&mut pass, "doppely_contact_look");
        pass.set_render_pipeline(look);
        pass.set_bind_group(0, &around, &[]);
        pass.draw(0..3, 0..1);
        span.end(&mut pass);
    }
    if let (Some(filtered), Some(pipeline)) = (&shade.blurred, shade.blur_pipeline) {
        let Some(pipeline) = cache.get_compute_pipeline(pipeline) else {
            return;
        };
        let group = ctx.render_device().create_bind_group(
            "contact tiled blur",
            &cache.get_bind_group_layout(&layouts.blur),
            &BindGroupEntries::sequential((
                input_depth,
                &shade.texture.default_view,
                &filtered.default_view,
            )),
        );
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("contact tiled blur"),
                timestamp_writes: None,
            });
        let span = diagnostics.time_span(&mut pass, "doppely_contact_tiled");
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(shade.size.x.div_ceil(8), shade.size.y.div_ceil(8), 1);
        span.end(&mut pass);
    }
    let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("contact blend"),
        color_attachments: &[Some(target.get_color_attachment())],
        ..default()
    });
    let span = diagnostics.pass_span(&mut pass, "doppely_contact_blend");
    pass.set_render_pipeline(blend);
    pass.set_bind_group(0, &smooth, &[]);
    pass.draw(0..3, 0..1);
    span.end(&mut pass);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spot_looks_up_and_fades() {
        let spot = spot();
        let points = spot.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let points = points.as_float3().unwrap();
        let bevy::mesh::Indices::U32(indices) = spot.indices().unwrap() else {
            panic!("indices");
        };
        for three in indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from_array(points[three[i] as usize]));
            assert!((b - a).cross(c - a).y >= 0.0);
        }
        assert!(RINGS.is_sorted_by(|a, b| a.0 < b.0 && a.1 > b.1));
        assert_eq!(RINGS[3].1, 0.0);
    }

    #[test]
    fn linear_shader_has_identical_shading_math() {
        let reference = include_str!("contact_reference.wgsl");
        let expected = reference
            .replace(
                "var depth: texture_depth_2d;",
                "var depth: texture_2d<f32>;",
            )
            .replace(
                "return eye.near / max(textureLoad(depth, at, 0), 0.00001);",
                "return textureLoad(depth, at, 0).r;",
            );
        assert_eq!(include_str!("contact.wgsl"), expected);
        assert!(
            include_str!("contact_depth.wgsl")
                .contains("eye.near / max(textureLoad(depth, vec2<i32>(position.xy), 0), 0.00001)")
        );
    }

    #[test]
    fn both_shaders_differ_only_in_the_depth() {
        let [one, several] = sources();
        assert!(!one.contains("multisampled"));
        assert_eq!(several.matches("texture_depth_multisampled_2d;").count(), 1);
        assert_eq!(one.lines().count(), several.lines().count());
    }
}
