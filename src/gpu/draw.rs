//! The wgpu renderer: shadow map, HDR scene, bloom, interface. It needs only
//! the limits of WebGL 2, so it runs on Vulkan, DirectX 12, Metal and OpenGL,
//! including old integrated graphics.

use super::models::{self, Builder, Vertex};
use super::ui::{self, Ui};
use crate::game::{Game, Scene};
use crate::math::*;
use crate::render::{box_visible, Camera};
use crate::save::{Look, Quality};
use crate::scene::*;
use crate::term::{glyph_set, TextLayer};
use bytemuck::{bytes_of, cast_slice, Pod, Zeroable};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use wgpu::util::DeviceExt;

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MAX_LIGHTS: usize = 64;
const MAX_SPOTS: usize = 10;
const MAX_HIDDEN: usize = 64;
/// Side of the hash table texture with broken windows.
const BROKEN: u32 = 64;
/// Viewing distance on foot and in the car, metres.
const REACH: f32 = 230.0;

type V4 = [f32; 4];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuLight {
    pos: V4,
    col: V4,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuSpot {
    pos: V4,
    dir: V4,
    col: V4,
}

/// Mirrors `Globals` in shader.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    vp: [V4; 4],
    light_vp: [V4; 4],
    eye: V4,
    fwd: V4,
    right: V4,
    up: V4,
    sun_dir: V4,
    sun_col: V4,
    moon_dir: V4,
    moon_col: V4,
    ambient: V4,
    sky_top: V4,
    sky_hor: V4,
    misc: V4,
    counts: [u32; 4],
    map: V4,
    weather: V4,
    centre: V4,
    lights: [GpuLight; MAX_LIGHTS],
    spots: [GpuSpot; MAX_SPOTS],
    hidden: [[u32; 4]; MAX_HIDDEN / 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PointInstance {
    pos: [f32; 3],
    size: f32,
    col: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostUniform {
    texel: [f32; 2],
    bloom: f32,
    encode: f32,
    dim: f32,
    pad: [f32; 3],
}

/// Mirrors `Ascii` in ascii.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AsciiUniform {
    cell: [f32; 2],
    ortho: f32,
    encode: f32,
    dim: f32,
    pad: [f32; 3],
    lines: [u32; 4],
    sets: [[u32; 16]; 22],
}

fn v4(v: V3, w: f32) -> V4 {
    [v.x, v.y, v.z, w]
}

/// Column-major, with depth 0..1 instead of OpenGL's -1..1.
fn matrix(m: &M4) -> [V4; 4] {
    let m = &m.0;
    [0, 1, 2, 3].map(|c| [m[0][c], m[1][c], (m[2][c] + m[3][c]) * 0.5, m[3][c]])
}

/// What the quality setting means.
#[derive(Clone, Copy)]
struct Detail {
    scale: f32,
    msaa: u32,
    shadow: u32,
    bloom: bool,
    flakes: f32,
}

impl Detail {
    fn of(q: Quality, look: Look) -> Detail {
        let d = |scale, msaa, shadow, bloom, flakes| Detail {
            scale,
            msaa,
            shadow,
            bloom,
            flakes,
        };
        let mut d = match q {
            Quality::Low => d(0.7, 1, 1024, false, 0.5),
            Quality::Medium => d(1.0, 4, 2048, true, 1.0),
            Quality::High => d(1.0, 4, 4096, true, 1.6),
        };
        if look != Look::Normal {
            // One surface per sample; characters need no smoothing or glow.
            (d.msaa, d.bloom, d.flakes) = (1, false, 0.35);
        }
        d
    }
}

/// Character size of the ASCII looks in pixels.
fn ascii_cell(look: Look, window: (u32, u32)) -> Option<(u32, u32)> {
    // Larger windows on dense screens get larger characters.
    let k = (window.1 / 1100 + 1).min(3);
    match look {
        Look::Normal => None,
        Look::Ascii => Some((7 * k, 14 * k)),
        Look::AsciiSmall => Some((5 * k, 10 * k)),
    }
}

/// Mesh of a car or person, uploaded once.
struct MeshGpu {
    buf: wgpu::Buffer,
    n: u32,
}

/// The instances of one mesh in this frame's instance buffer.
struct Batch {
    mesh: models::Mesh,
    range: Range<u32>,
}

struct ChunkGpu {
    rev: u32,
    buf: wgpu::Buffer,
    n: u32,
    min: V3,
    max: V3,
}

/// Buffer that is refilled every frame and grows when needed.
struct Stream {
    buf: wgpu::Buffer,
    size: u64,
}

impl Stream {
    fn new(device: &wgpu::Device, size: u64) -> Stream {
        Stream {
            buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stream"),
                size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            size,
        }
    }
    fn fill(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) {
        if data.len() as u64 > self.size {
            *self = Stream::new(device, (data.len() as u64).next_power_of_two());
        }
        if !data.is_empty() {
            queue.write_buffer(&self.buf, 0, data);
        }
    }
}

struct Targets {
    color: wgpu::TextureView,
    resolved: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    bloom: [wgpu::TextureView; 2],
    size: (u32, u32),
    /// Bright pass, blur across, blur down, final.
    posts: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// ASCII look: the chosen characters, and the bind groups of both passes.
    ascii: Option<(wgpu::TextureView, [wgpu::BindGroup; 2])>,
}

struct Pipelines {
    shadow: wgpu::RenderPipeline,
    shadow_inst: wgpu::RenderPipeline,
    inst: wgpu::RenderPipeline,
    world: wgpu::RenderPipeline,
    dynamic: wgpu::RenderPipeline,
    contact: wgpu::RenderPipeline,
    xray: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    point: wgpu::RenderPipeline,
    weather: wgpu::RenderPipeline,
}

struct Layouts {
    globals: wgpu::BindGroupLayout,
    shadow: wgpu::BindGroupLayout,
    post: wgpu::BindGroupLayout,
    ascii: wgpu::BindGroupLayout,
}

/// Things the render targets refer to.
struct Shared {
    layouts: Layouts,
    linear: wgpu::Sampler,
    white: wgpu::TextureView,
    font: wgpu::TextureView,
    ascii_uniform: wgpu::Buffer,
}

/// Textures made from the current city.
struct CityTextures {
    /// `rev` of the first chunk when they were made.
    tiles: wgpu::TextureView,
    seasons: wgpu::TextureView,
    tracks: wgpu::Texture,
    broken: wgpu::Texture,
    broken_count: usize,
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    pub name: String,
    quality: Quality,
    look: Look,
    detail: Detail,
    shared: Shared,
    shader: wgpu::ShaderModule,
    pipes: Pipelines,
    post_pipes: [wgpu::RenderPipeline; 4],
    ui_pipe: wgpu::RenderPipeline,
    ascii_pipes: [wgpu::RenderPipeline; 2],
    globals: wgpu::Buffer,
    shadow_bind: wgpu::BindGroup,
    shadow_view: wgpu::TextureView,
    compare: wgpu::Sampler,
    bind: Option<wgpu::BindGroup>,
    city: Option<CityTextures>,
    /// The world the city textures belong to.
    city_id: u64,
    chunks: Vec<ChunkGpu>,
    /// Cars and people, each mesh uploaded when it is first needed.
    meshes: HashMap<models::Mesh, MeshGpu>,
    instances: Stream,
    vertices: Stream,
    points: Stream,
    ui_vertices: Stream,
    targets: Targets,
    map_texture: Option<wgpu::Texture>,
    ui_uniform: wgpu::Buffer,
    ui: Ui,
}

/// What to show on top of the scene.
pub struct Overlay<'a> {
    pub status: &'a str,
    pub menu: Option<&'a TextLayer>,
    pub minimap: bool,
}

fn texture(
    device: &wgpu::Device,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    samples: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// Write a rectangle of a texture. `data` holds full rows of `pitch` bytes.
fn write(
    queue: &wgpu::Queue,
    t: &wgpu::Texture,
    at: (u32, u32),
    size: (u32, u32),
    pitch: u32,
    offset: u64,
    data: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: t,
            mip_level: 0,
            origin: wgpu::Origin3d { x: at.0, y: at.1, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset,
            bytes_per_row: Some(pitch),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    pitch: u32,
    data: &[u8],
) -> wgpu::Texture {
    let t = texture(
        device,
        size,
        format,
        1,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    write(queue, &t, (0, 0), size, pitch, 0, data);
    t
}

fn view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&Default::default())
}

fn uniform_buffer(device: &wgpu::Device, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uniform"),
        size: size as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: Vec<wgpu::BindingResource>,
) -> wgpu::BindGroup {
    let entries: Vec<_> = resources
        .into_iter()
        .enumerate()
        .map(|(k, resource)| wgpu::BindGroupEntry {
            binding: k as u32,
            resource,
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &entries,
    })
}

fn layouts(device: &wgpu::Device) -> Layouts {
    use wgpu::{BindingType as B, SamplerBindingType as S, TextureSampleType as T};
    let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let uniform = B::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let tex = |sample_type| B::Texture {
        sample_type,
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let make = |types: &[B]| {
        let entries: Vec<_> = types
            .iter()
            .enumerate()
            .map(|(k, ty)| wgpu::BindGroupLayoutEntry {
                binding: k as u32,
                visibility: both,
                ty: *ty,
                count: None,
            })
            .collect();
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &entries,
        })
    };
    let float = T::Float { filterable: true };
    Layouts {
        globals: make(&[
            uniform,
            tex(T::Depth),
            B::Sampler(S::Comparison),
            tex(T::Uint),
            tex(T::Uint),
            tex(float),
            B::Sampler(S::Filtering),
            tex(T::Uint),
        ]),
        shadow: make(&[uniform]),
        post: make(&[uniform, tex(float), tex(float), B::Sampler(S::Filtering)]),
        ascii: make(&[
            uniform,
            tex(float),
            // Depth as plain numbers: OpenGL cannot load from depth textures.
            tex(T::Float { filterable: false }),
            tex(float),
            tex(float),
            B::Sampler(S::Filtering),
        ]),
    }
}

const VERTEX_ATTRS: [wgpu::VertexAttribute; 5] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4, 2 => Unorm8x4, 3 => Uint32, 4 => Float32];
const INSTANCE_ATTRS: [wgpu::VertexAttribute; 5] =
    wgpu::vertex_attr_array![5 => Float32x3, 6 => Float32x3, 7 => Float32x3, 8 => Unorm8x4, 9 => Unorm8x4];
const POINT_ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Unorm8x4];
const UI_ATTRS: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4, 3 => Uint32];

fn buffer_layout(
    size: usize,
    step_mode: wgpu::VertexStepMode,
    attributes: &[wgpu::VertexAttribute],
) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: size as u64,
        step_mode,
        attributes,
    }
}

struct Pipe<'a> {
    module: &'a wgpu::ShaderModule,
    layout: &'a wgpu::BindGroupLayout,
    vs: &'a str,
    fs: Option<&'a str>,
    buffers: Vec<wgpu::VertexBufferLayout<'a>>,
    target: Option<wgpu::TextureFormat>,
    blend: bool,
    cull: bool,
    /// Depth test, whether to write depth, and the bias for shadows.
    depth: Option<(wgpu::CompareFunction, bool, f32)>,
    msaa: u32,
}

fn pipeline(device: &wgpu::Device, p: Pipe) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(p.layout)],
        immediate_size: 0,
    });
    let buffers: Vec<_> = p.buffers.into_iter().map(Some).collect();
    let targets = [p.target.map(|format| wgpu::ColorTargetState {
        format,
        blend: p.blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
        // See-through things leave the surface class in alpha alone.
        write_mask: if p.blend && format == HDR {
            wgpu::ColorWrites::COLOR
        } else {
            wgpu::ColorWrites::ALL
        },
    })];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(p.vs),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: p.module,
            entry_point: Some(p.vs),
            compilation_options: Default::default(),
            buffers: &buffers,
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: p.cull.then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: p.depth.map(|(compare, write, slope_scale)| wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(write),
            depth_compare: Some(compare),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState {
                constant: 0,
                slope_scale,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState {
            count: p.msaa,
            ..Default::default()
        },
        fragment: p.fs.map(|fs| wgpu::FragmentState {
            module: p.module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn pipelines(device: &wgpu::Device, module: &wgpu::ShaderModule, l: &Layouts, msaa: u32) -> Pipelines {
    use wgpu::{CompareFunction as C, VertexStepMode as Step};
    let mesh = || buffer_layout(size_of::<Vertex>(), Step::Vertex, &VERTEX_ATTRS);
    let position = || buffer_layout(size_of::<Vertex>(), Step::Vertex, &VERTEX_ATTRS[..1]);
    let inst = || buffer_layout(size_of::<models::Instance>(), Step::Instance, &INSTANCE_ATTRS);
    let place = || buffer_layout(size_of::<models::Instance>(), Step::Instance, &INSTANCE_ATTRS[..3]);
    let points = buffer_layout(size_of::<PointInstance>(), Step::Instance, &POINT_ATTRS);
    let base = |vs, fs, buffers, blend, cull, depth| {
        pipeline(
            device,
            Pipe {
                module,
                layout: &l.globals,
                vs,
                fs: Some(fs),
                buffers,
                target: Some(HDR),
                blend,
                cull,
                depth: Some(depth),
                msaa,
            },
        )
    };
    let shadow = |vs, buffers| {
        pipeline(
            device,
            Pipe {
                module,
                layout: &l.shadow,
                vs,
                fs: None,
                buffers,
                target: None,
                blend: false,
                cull: false,
                depth: Some((C::Less, true, 1.5)),
                msaa: 1,
            },
        )
    };
    let (solid, over) = ((C::Less, true, 0.0), (C::Less, false, 0.0));
    Pipelines {
        shadow: shadow("vs_shadow", vec![position()]),
        shadow_inst: shadow("vs_shadow_inst", vec![position(), place()]),
        world: base("vs_static", "fs_main", vec![mesh()], false, true, solid),
        dynamic: base("vs_dynamic", "fs_main", vec![mesh()], false, true, solid),
        inst: base("vs_inst", "fs_main", vec![mesh(), inst()], false, true, solid),
        contact: base("vs_dynamic", "fs_contact", vec![mesh()], true, false, over),
        xray: base(
            "vs_inst",
            "fs_xray",
            vec![mesh(), inst()],
            true,
            true,
            (C::Greater, false, 0.0),
        ),
        sky: base("vs_sky", "fs_sky", vec![], false, false, (C::LessEqual, false, 0.0)),
        point: base("vs_point", "fs_point", vec![points], true, false, over),
        weather: base("vs_weather", "fs_point", vec![], true, false, over),
    }
}

impl Gpu {
    /// `window` is `None` for drawing to image files.
    pub fn new(
        window: Option<std::sync::Arc<winit::window::Window>>,
        size: (u32, u32),
        quality: Quality,
        look: Look,
    ) -> Result<Gpu, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all()),
            flags: wgpu::InstanceFlags::from_env_or_default(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            display: window.clone().map(|w| Box::new(w) as Box<_>),
        });
        let surface = window
            .map(|w| instance.create_surface(w))
            .transpose()
            .map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface.as_ref(),
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("no usable graphics adapter ({e})"))?;
        let info = adapter.get_info();
        // The window is only for real graphics hardware. Some systems offer a
        // renderer that runs on the processor (llvmpipe, WARP): too slow.
        if is_software(&info) {
            return Err(format!("no 3D graphics hardware (only {})", info.name));
        }
        let (device, queue) = pollster::block_on(
            adapter.request_device(&wgpu::DeviceDescriptor {
                label: None,
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits())
                    .using_alignment(adapter.limits()),
                experimental_features: Default::default(),
                memory_hints: Default::default(),
                trace: Default::default(),
            }),
        )
        .map_err(|e| e.to_string())?;

        let mut format = wgpu::TextureFormat::Rgba8Unorm;
        let surface = match surface {
            None => None,
            Some(s) => {
                let formats = s.get_capabilities(&adapter).formats;
                // 8 bits per channel, without conversion if there is a choice.
                use wgpu::TextureFormat as F;
                format = [F::Bgra8Unorm, F::Rgba8Unorm, F::Bgra8UnormSrgb, F::Rgba8UnormSrgb]
                    .into_iter()
                    .find(|f| formats.contains(f))
                    .or(formats.first().copied())
                    .ok_or("the window has no pixel format")?;
                let mut c = s
                    .get_default_config(&adapter, size.0.max(1), size.1.max(1))
                    .ok_or("the graphics adapter cannot draw to this window")?;
                c.format = format;
                c.present_mode = wgpu::PresentMode::Fifo;
                Some((s, c))
            }
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let post = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });
        let detail = Detail::of(quality, look);
        let layouts = layouts(&device);
        let pipes = pipelines(&device, &shader, &layouts, detail.msaa);
        let flat = |vs, fs, buffers, target, blend| {
            pipeline(
                &device,
                Pipe {
                    module: &post,
                    layout: &layouts.post,
                    vs,
                    fs: Some(fs),
                    buffers,
                    target: Some(target),
                    blend,
                    cull: false,
                    depth: None,
                    msaa: 1,
                },
            )
        };
        let post_pipes = [
            ("fs_bright", HDR),
            ("fs_blur_x", HDR),
            ("fs_blur_y", HDR),
            ("fs_final", format),
        ]
        .map(|(fs, target)| flat("vs", fs, vec![], target, false));
        let ui_buffer = buffer_layout(size_of::<ui::UiVertex>(), wgpu::VertexStepMode::Vertex, &UI_ATTRS);
        let ui_pipe = flat("vs_ui", "fs_ui", vec![ui_buffer], format, true);

        let ascii_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ascii"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ascii.wgsl").into()),
        });
        let ascii_pipes = [("fs_pick", wgpu::TextureFormat::Rgba8Unorm), ("fs_text", format)].map(|(fs, target)| {
            pipeline(
                &device,
                Pipe {
                    module: &ascii_shader,
                    layout: &layouts.ascii,
                    vs: "vs",
                    fs: Some(fs),
                    buffers: vec![],
                    target: Some(target),
                    blend: false,
                    cull: false,
                    depth: None,
                    msaa: 1,
                },
            )
        });
        let ascii_uniform = uniform_buffer(&device, size_of::<AsciiUniform>());

        let filter = wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        };
        let linear = device.create_sampler(&filter);
        let compare = device.create_sampler(&wgpu::SamplerDescriptor {
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..filter
        });
        let globals = uniform_buffer(&device, size_of::<Globals>());
        let shadow_bind = bind_group(&device, &layouts.shadow, vec![globals.as_entire_binding()]);
        let r8 = wgpu::TextureFormat::R8Unorm;
        let font = view(&upload(&device, &queue, ui::ATLAS, r8, ui::ATLAS.0, ui::FONT));
        let white = view(&upload(
            &device,
            &queue,
            (1, 1),
            wgpu::TextureFormat::Rgba8Unorm,
            4,
            &[0, 0, 0, 0],
        ));
        let shadow_view = Self::shadow_map(&device, detail.shadow);
        let shared = Shared {
            layouts,
            linear,
            white,
            font,
            ascii_uniform,
        };
        let targets = Self::targets(&device, &shared, size, &detail, look);
        let mut gpu = Gpu {
            look,
            ascii_pipes,
            meshes: HashMap::new(),
            instances: Stream::new(&device, 1 << 14),
            vertices: Stream::new(&device, 1 << 20),
            points: Stream::new(&device, 1 << 16),
            ui_vertices: Stream::new(&device, 1 << 18),
            ui_uniform: uniform_buffer(&device, size_of::<PostUniform>()),
            name: format!("{} ({:?})", info.name, info.backend),
            device,
            queue,
            surface,
            format,
            size,
            quality,
            detail,
            shared,
            shader,
            pipes,
            post_pipes,
            ui_pipe,
            globals,
            shadow_bind,
            shadow_view,
            compare,
            bind: None,
            city: None,
            city_id: 0,
            chunks: Vec::new(),
            targets,
            map_texture: None,
            ui: Ui::new(),
        };
        gpu.configure();
        Ok(gpu)
    }

    fn shadow_map(device: &wgpu::Device, size: u32) -> wgpu::TextureView {
        let size = size.min(device.limits().max_texture_dimension_2d);
        view(&texture(
            device,
            (size, size),
            DEPTH,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        ))
    }

    fn targets(device: &wgpu::Device, shared: &Shared, window: (u32, u32), d: &Detail, look: Look) -> Targets {
        let limit = device.limits().max_texture_dimension_2d;
        let cells = ascii_cell(look, window).map(|(w, h)| (window.0.div_ceil(w).max(1), window.1.div_ceil(h).max(1)));
        let s = |v: u32| ((v as f32 * d.scale) as u32).clamp(16, limit);
        // ASCII: 2 x 2 samples per character.
        let size = cells.map_or((s(window.0), s(window.1)), |(w, h)| (w * 2, h * 2));
        let (layout, linear, white) = (&shared.layouts.post, &shared.linear, &shared.white);
        let small = ((size.0 / 4).max(1), (size.1 / 4).max(1));
        let draw = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let read = draw | wgpu::TextureUsages::TEXTURE_BINDING;
        let make = |size, format, samples, usage| view(&texture(device, size, format, samples, usage));
        let color = make(size, HDR, d.msaa, if d.msaa > 1 { draw } else { read });
        let resolved = (d.msaa > 1).then(|| make(size, HDR, 1, read));
        let depth = make(size, DEPTH, d.msaa, if d.msaa > 1 { draw } else { read });
        let bloom = [make(small, HDR, 1, read), make(small, HDR, 1, read)];
        let scene = resolved.as_ref().unwrap_or(&color);
        let posts = [
            (scene, white),
            (&bloom[0], white),
            (&bloom[1], white),
            (scene, &bloom[0]),
        ]
        .into_iter()
        .map(|(src, glow)| {
            let b = uniform_buffer(device, size_of::<PostUniform>());
            let g = bind_group(
                device,
                layout,
                vec![
                    b.as_entire_binding(),
                    wgpu::BindingResource::TextureView(src),
                    wgpu::BindingResource::TextureView(glow),
                    wgpu::BindingResource::Sampler(linear),
                ],
            );
            (b, g)
        })
        .collect();
        let ascii = cells.map(|cells| {
            use wgpu::BindingResource::{Sampler, TextureView};
            let chosen = make(cells, wgpu::TextureFormat::Rgba8Unorm, 1, read);
            // The first pass writes `chosen`, the second reads it.
            let binds = [white, &chosen].map(|input| {
                bind_group(
                    device,
                    &shared.layouts.ascii,
                    vec![
                        shared.ascii_uniform.as_entire_binding(),
                        TextureView(&color),
                        TextureView(&depth),
                        TextureView(input),
                        TextureView(&shared.font),
                        Sampler(linear),
                    ],
                )
            });
            (chosen, binds)
        });
        Targets {
            ascii,
            color,
            resolved,
            depth,
            bloom,
            size,
            posts,
        }
    }

    fn configure(&mut self) {
        if let Some((s, c)) = &mut self.surface {
            (c.width, c.height) = (self.size.0.max(1), self.size.1.max(1));
            s.configure(&self.device, c);
        }
    }

    pub fn resize(&mut self, size: (u32, u32)) {
        if size.0 == 0 || size.1 == 0 {
            return; // minimised
        }
        self.size = size;
        self.configure();
        self.rebuild_targets();
    }

    fn rebuild_targets(&mut self) {
        self.targets = Self::targets(&self.device, &self.shared, self.size, &self.detail, self.look);
    }

    pub fn set_style(&mut self, q: Quality, look: Look) {
        if (q, look) == (self.quality, self.look) {
            return;
        }
        (self.quality, self.look) = (q, look);
        self.detail = Detail::of(q, look);
        self.pipes = pipelines(&self.device, &self.shader, &self.shared.layouts, self.detail.msaa);
        self.shadow_view = Self::shadow_map(&self.device, self.detail.shadow);
        self.bind = None;
        self.rebuild_targets();
    }

    /// Bring the copy of the city on the graphics card up to date.
    fn sync_city(&mut self, game: &Game) {
        let world = &game.world;
        if self.city_id != game.id || self.city.is_none() {
            self.city_id = game.id;
            self.chunks.clear();
            let (w, h) = (world.w as u32, world.h as u32);
            let tiles: Vec<u8> = (0..world.h)
                .flat_map(|j| (0..world.w).map(move |i| (i, j)))
                .map(|(i, j)| {
                    let (sx, sz) = world.road_sub(i, j);
                    world.tile(i, j) as u8 | sx << 4 | sz << 5
                })
                .collect();
            let (seasons, sw, sh) = world.season_map();
            let seasons: Vec<u8> = seasons.iter().map(|&s| s as u8).collect();
            let t = &game.tracks;
            let (d, q) = (&self.device, &self.queue);
            let r8 = wgpu::TextureFormat::R8Uint;
            self.city = Some(CityTextures {
                tiles: view(&upload(d, q, (w, h), r8, w, &tiles)),
                seasons: view(&upload(d, q, (sw as u32, sh as u32), r8, sw as u32, &seasons)),
                tracks: upload(
                    d,
                    q,
                    (t.w as u32, t.h as u32),
                    wgpu::TextureFormat::R8Unorm,
                    t.w as u32,
                    &t.data,
                ),
                broken: upload(
                    d,
                    q,
                    (BROKEN, BROKEN),
                    wgpu::TextureFormat::Rg32Uint,
                    BROKEN * 8,
                    &vec![0; (BROKEN * BROKEN * 8) as usize],
                ),
                broken_count: 0,
            });
            self.bind = None;
        }
        let stale: Vec<usize> = (0..game.chunks.len())
            .filter(|&k| self.chunks.get(k).is_none_or(|c| c.rev != game.chunks[k].rev))
            .collect();
        for (&k, mesh) in stale.iter().zip(models::chunks(world, &game.grid, &stale)) {
            let mut min = v3(f32::MAX, f32::MAX, f32::MAX);
            let mut max = -min;
            for v in &mesh {
                let p = v.pos;
                min = v3(min.x.min(p[0]), min.y.min(p[1]), min.z.min(p[2]));
                max = v3(max.x.max(p[0]), max.y.max(p[1]), max.z.max(p[2]));
            }
            let c = ChunkGpu {
                rev: game.chunks[k].rev,
                n: mesh.len() as u32,
                buf: self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("chunk"),
                    contents: cast_slice(&mesh),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
                min,
                max,
            };
            // `stale` is in order, so missing chunks are appended one by one.
            if k < self.chunks.len() {
                self.chunks[k] = c;
            } else {
                self.chunks.push(c);
            }
        }

        let city = self.city.as_mut().expect("made above");
        // Tracks only change near the player; the rest just fades.
        let t = &game.tracks;
        let p = game.player_pos();
        let span = |c: f32, n: usize| {
            let c = (c / t.cell) as i64;
            let r = (45.0 / t.cell) as i64;
            let lo = (c - r).clamp(0, n as i64) as usize;
            (lo, (c + r).clamp(lo as i64, n as i64) as usize - lo)
        };
        let ((x, w), (y, h)) = (span(p.x, t.w), span(p.z, t.h));
        if w > 0 && h > 0 {
            write(
                &self.queue,
                &city.tracks,
                (x as u32, y as u32),
                (w as u32, h as u32),
                t.w as u32,
                (y * t.w + x) as u64,
                &t.data,
            );
        }
        if city.broken_count != game.broken_windows.len() {
            city.broken_count = game.broken_windows.len();
            let n = (BROKEN * BROKEN) as usize;
            let mut table = vec![[0u32; 2]; n];
            // Leave room, so the search in the shader stays short.
            for &key in game.broken_windows.iter().take(n * 3 / 4) {
                let k = [key as u32, (key >> 32) as u32];
                let mut at = hash_u32(k[0] ^ hash_u32(k[1])) as usize % n;
                while table[at][1] != 0 {
                    at = (at + 1) % n;
                }
                table[at] = k;
            }
            write(
                &self.queue,
                &city.broken,
                (0, 0),
                (BROKEN, BROKEN),
                BROKEN * 8,
                0,
                cast_slice(&table),
            );
        }
        if self.bind.is_none() {
            use wgpu::BindingResource::{Sampler, TextureView};
            self.bind = Some(bind_group(
                &self.device,
                &self.shared.layouts.globals,
                vec![
                    self.globals.as_entire_binding(),
                    TextureView(&self.shadow_view),
                    Sampler(&self.compare),
                    TextureView(&city.tiles),
                    TextureView(&city.seasons),
                    TextureView(&view(&city.tracks)),
                    Sampler(&self.shared.linear),
                    TextureView(&view(&city.broken)),
                ],
            ));
        }
    }

    /// The light's view of the scene: an area around what the camera shows.
    fn shadow_camera(&self, s: &Scene, game: &Game, by_sun: bool) -> Camera {
        let sun = s.env.sun_dir;
        let dir = if by_sun { sun } else { moon_dir(sun) };
        let (centre, half) = if s.cam.ortho {
            (
                game.world.above(game.focus, 0.0),
                game.zoom * s.cam.aspect.max(1.0) * 1.25 + 6.0,
            )
        } else {
            let ahead = v2(s.cam.fwd.x, s.cam.fwd.z).norm();
            ((s.cam.eye.xz() + ahead * 45.0).at(s.cam.eye.y), 72.0)
        };
        let c = Camera::ortho(centre, -dir, half, 1.0);
        // Move in whole texels, so shadow edges don't crawl.
        let texel = 2.0 * half / self.detail.shadow as f32;
        let snap = |v: f32| (v / texel).round() * texel - v;
        let centre = centre + c.right * snap(centre.dot(c.right)) + c.up * snap(centre.dot(c.up));
        Camera::ortho(centre, -dir, half, 1.0)
    }

    fn globals(&self, game: &Game, s: &Scene, light: &Camera, by_sun: bool) -> Globals {
        let (cam, env) = (&s.cam, &s.env);
        let mut g = Globals::zeroed();
        g.vp = matrix(&cam.vp);
        g.light_vp = matrix(&light.vp);
        g.eye = v4(cam.eye, cam.ortho as u32 as f32);
        g.fwd = v4(cam.fwd, cam.tan_half);
        g.right = v4(cam.right, cam.aspect);
        g.up = v4(cam.up, game.t);
        g.sun_dir = v4(env.sun_dir, 0.0);
        g.sun_col = v4(env.sun_col, 0.0);
        g.moon_dir = v4(moon_dir(env.sun_dir), 0.0);
        g.moon_col = v4(env.moon_col, 0.0);
        g.ambient = v4(env.ambient, env.night);
        g.sky_top = v4(env.sky_top, env.fog_density);
        g.sky_hor = v4(env.sky_horizon, env.lit_windows);
        g.misc = [
            env.haze,
            game.storm,
            1.0 / self.detail.shadow as f32,
            by_sun as u32 as f32,
        ];
        let lamps = env.lamps_on() as u32 | (!game.broken_windows.is_empty() as u32) << 1;
        // Short-lived flashes are at the end of the list: keep them.
        let skip = s.lights.len().saturating_sub(MAX_LIGHTS);
        for (o, l) in g.lights.iter_mut().zip(&s.lights[skip..]) {
            *o = GpuLight {
                pos: v4(l.pos, l.radius),
                col: v4(l.col, 0.0),
            };
        }
        for (o, l) in g.spots.iter_mut().zip(&s.spots) {
            *o = GpuSpot {
                pos: v4(l.pos, l.range),
                dir: v4(l.dir, l.cos_in),
                col: v4(l.col, l.cos_out),
            };
        }
        for (k, &id) in s.hidden.iter().take(MAX_HIDDEN).enumerate() {
            g.hidden[k / 4][k % 4] = id as u32;
        }
        g.counts = [
            s.lights.len().min(MAX_LIGHTS) as u32,
            s.spots.len().min(MAX_SPOTS) as u32,
            s.hidden.len().min(MAX_HIDDEN) as u32,
            lamps,
        ];
        g.map = [
            game.world.w as f32,
            game.world.h as f32,
            crate::world::SEASON_PAD as f32,
            game.tracks.cell,
        ];
        let (centre, half) = if cam.ortho {
            (game.focus, game.zoom * cam.aspect.max(1.0) * 1.3)
        } else {
            (cam.eye.xz() + v2(cam.fwd.x, cam.fwd.z) * 14.0, 22.0)
        };
        g.weather = [game.drift.x, game.drift.z, half, s.cockpit.is_some() as u32 as f32];
        g.centre = v4(game.world.above(centre, 0.0), 0.0);
        g
    }

    fn draw(&mut self, target: &wgpu::TextureView, game: &Game, over: &Overlay) {
        self.sync_city(game);
        let s = game.scene(self.size.0 as f32 / self.size.1.max(1) as f32, REACH);

        // Models of everything that moves, in one buffer.
        let mut b = Builder::new();
        for e in &s.entities {
            models::contact(&mut b, &game.world, e);
        }
        let contacts = 0..b.v.len() as u32;
        // Cars and people: group equal meshes, the player's own comes last.
        let is_player = |e: &Entity| {
            matches!(
                e,
                Entity::Car { player: true, .. } | Entity::Person { player: true, .. }
            )
        };
        let mut groups: BTreeMap<(bool, models::Mesh), Vec<models::Instance>> = BTreeMap::new();
        for e in &s.entities {
            let me = is_player(e);
            let (mesh, inst) = models::instance(&game.world, e, me);
            groups.entry((me, mesh)).or_default().push(inst);
        }
        let mut instances = Vec::new();
        let (mut others, mut player) = (Vec::new(), Vec::new());
        for ((me, mesh), mut list) in groups {
            let start = instances.len() as u32;
            instances.append(&mut list);
            let batch = Batch {
                mesh,
                range: start..instances.len() as u32,
            };
            if me { &mut player } else { &mut others }.push(batch);
            self.meshes.entry(mesh).or_insert_with(|| {
                let v = models::mesh(mesh);
                MeshGpu {
                    n: v.len() as u32,
                    buf: self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("mesh"),
                        contents: cast_slice(&v),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                }
            });
        }
        self.instances.fill(&self.device, &self.queue, cast_slice(&instances));
        // Not part of the shadow pass: markers and cut buildings.
        let mut tris = Vec::new();
        if let Some((p, radius)) = s.ring {
            ring(&mut tris, &game.world, p, radius, v3(0.6, 0.48, 0.1));
        }
        b.add_tris(&tris);
        for &id in &s.hidden {
            models::stub(&mut b, &game.world, id);
        }
        if let Some(look) = &s.cockpit {
            let stand = game.world.stand(game.car.pos, game.car.yaw, 1.4, 0.8);
            models::cockpit(&mut b, &stand, look, game.car.steer);
        }
        let extras = contacts.end..b.v.len() as u32;
        self.vertices.fill(&self.device, &self.queue, cast_slice(&b.v));

        let points: Vec<PointInstance> = s
            .points
            .iter()
            .map(|p| {
                let q = |v: f32| (clamp(v, 0.0, 1.0) * 255.0) as u8;
                PointInstance {
                    pos: [p.pos.x, p.pos.y, p.pos.z],
                    size: if p.big { 0.13 } else { 0.055 },
                    col: [q(p.col.x), q(p.col.y), q(p.col.z), if p.emissive { 255 } else { 0 }],
                }
            })
            .collect();
        self.points.fill(&self.device, &self.queue, cast_slice(&points));

        let len = |c: V3| c.dot(v3(1.0, 1.0, 1.0));
        let by_sun = len(s.env.sun_col) > len(s.env.moon_col);
        let light = self.shadow_camera(&s, game, by_sun);
        let g = self.globals(game, &s, &light, by_sun);
        self.queue.write_buffer(&self.globals, 0, bytes_of(&g));

        let mut enc = self.device.create_command_encoder(&Default::default());
        let depth = |view, store| {
            Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store,
                }),
                stencil_ops: None,
            })
        };
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow"),
                color_attachments: &[],
                depth_stencil_attachment: depth(&self.shadow_view, wgpu::StoreOp::Store),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipes.shadow);
            pass.set_bind_group(0, &self.shadow_bind, &[]);
            for c in self.chunks.iter().filter(|c| box_visible(&light, c.min, c.max)) {
                pass.set_vertex_buffer(0, c.buf.slice(..));
                pass.draw(0..c.n, 0..1);
            }
            self.draw_batches(&mut pass, &self.pipes.shadow_inst, &others);
            self.draw_batches(&mut pass, &self.pipes.shadow_inst, &player);
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.color,
                    depth_slice: None,
                    resolve_target: self.targets.resolved.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: if self.targets.resolved.is_some() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: depth(&self.targets.depth, wgpu::StoreOp::Store),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, self.bind.as_ref().expect("made in sync_city"), &[]);
            // Near chunks first, so hidden pixels are not shaded.
            let mut seen: Vec<(f32, &ChunkGpu)> = self
                .chunks
                .iter()
                .filter(|c| box_visible(&s.cam, c.min, c.max))
                .map(|c| (((c.min + c.max) * 0.5 - s.cam.eye).len(), c))
                .collect();
            seen.sort_by(|a, b| a.0.total_cmp(&b.0));
            let stream = |pass: &mut wgpu::RenderPass, pipe: &wgpu::RenderPipeline, r: &Range<u32>| {
                if !r.is_empty() {
                    pass.set_pipeline(pipe);
                    pass.set_vertex_buffer(0, self.vertices.buf.slice(..));
                    pass.draw(r.clone(), 0..1);
                }
            };
            stream(&mut pass, &self.pipes.dynamic, &extras);
            self.draw_batches(&mut pass, &self.pipes.inst, &others);
            pass.set_pipeline(&self.pipes.world);
            for (_, c) in &seen {
                pass.set_vertex_buffer(0, c.buf.slice(..));
                pass.draw(0..c.n, 0..1);
            }
            stream(&mut pass, &self.pipes.contact, &contacts);
            // The player's outline shows through; what is visible is then
            // painted over by the player's own model.
            if s.cam.ortho {
                self.draw_batches(&mut pass, &self.pipes.xray, &player);
            }
            self.draw_batches(&mut pass, &self.pipes.inst, &player);
            pass.set_pipeline(&self.pipes.sky);
            pass.draw(0..3, 0..1);
            if !points.is_empty() {
                pass.set_pipeline(&self.pipes.point);
                pass.set_vertex_buffer(0, self.points.buf.slice(..));
                pass.draw(0..6, 0..points.len() as u32);
            }
            let flakes = lerp(2600.0, 13000.0, game.storm) * self.detail.flakes;
            pass.set_pipeline(&self.pipes.weather);
            pass.draw(0..6, 0..flakes as u32);
        }

        // Bloom at a quarter of the size, then the final picture.
        let small = (self.targets.size.0 as f32 / 4.0, self.targets.size.1 as f32 / 4.0);
        let full = (self.targets.size.0 as f32, self.targets.size.1 as f32);
        let post = PostUniform {
            texel: [0.0; 2],
            bloom: if self.detail.bloom { 0.55 } else { 0.0 },
            encode: self.format.is_srgb() as u32 as f32,
            dim: if s.knocked_out {
                0.33
            } else if over.menu.is_some() {
                0.45
            } else {
                1.0
            },
            pad: [0.0; 3],
        };
        let views = [
            &self.targets.bloom[0],
            &self.targets.bloom[1],
            &self.targets.bloom[0],
            target,
        ];
        if let Some((chosen, binds)) = &self.targets.ascii {
            let cell = ascii_cell(self.look, self.size).expect("the look has characters");
            let u = AsciiUniform {
                cell: [cell.0 as f32, cell.1 as f32],
                ortho: s.cam.ortho as u32 as f32,
                encode: post.encode,
                dim: post.dim,
                pad: [0.0; 3],
                lines: ['|', '/', '\\', '_'].map(ui::font_index),
                sets: std::array::from_fn(|c| glyph_set(c as u16).map(ui::font_index)),
            };
            self.queue.write_buffer(&self.shared.ascii_uniform, 0, bytes_of(&u));
            for (k, view) in [chosen, target].into_iter().enumerate() {
                let mut pass = Self::flat_pass(&mut enc, view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
                pass.set_pipeline(&self.ascii_pipes[k]);
                pass.set_bind_group(0, &binds[k], &[]);
                pass.draw(0..3, 0..1);
            }
        }
        for (k, view) in views.into_iter().enumerate() {
            if self.targets.ascii.is_some() || k < 3 && !self.detail.bloom {
                continue;
            }
            let size = if k == 0 || k == 3 { full } else { small };
            let u = PostUniform {
                texel: [1.0 / size.0, 1.0 / size.1],
                ..post
            };
            self.queue.write_buffer(&self.targets.posts[k].0, 0, bytes_of(&u));
            let mut pass = Self::flat_pass(&mut enc, view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            pass.set_pipeline(&self.post_pipes[k]);
            pass.set_bind_group(0, &self.targets.posts[k].1, &[]);
            pass.draw(0..3, 0..1);
        }

        // Interface.
        self.ui.begin(self.size.0, self.size.1);
        if s.crosshair && over.menu.is_none() {
            self.ui.crosshair();
        }
        if over.minimap && over.menu.is_none() {
            self.draw_minimap(game);
        }
        if let Some(l) = over.menu {
            self.ui.layer(l);
        }
        self.ui.status(over.status);
        self.ui_vertices.fill(&self.device, &self.queue, cast_slice(&self.ui.v));
        self.queue.write_buffer(&self.ui_uniform, 0, bytes_of(&post));
        let map = self.map_texture.as_ref().map(view);
        let bind = bind_group(
            &self.device,
            &self.shared.layouts.post,
            vec![
                self.ui_uniform.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.shared.font),
                wgpu::BindingResource::TextureView(map.as_ref().unwrap_or(&self.shared.white)),
                wgpu::BindingResource::Sampler(&self.shared.linear),
            ],
        );
        {
            let mut pass = Self::flat_pass(&mut enc, target, wgpu::LoadOp::Load);
            pass.set_pipeline(&self.ui_pipe);
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(0, self.ui_vertices.buf.slice(..));
            pass.draw(0..self.ui.v.len() as u32, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }

    fn draw_batches(&self, pass: &mut wgpu::RenderPass, pipe: &wgpu::RenderPipeline, batches: &[Batch]) {
        if batches.is_empty() {
            return;
        }
        pass.set_pipeline(pipe);
        pass.set_vertex_buffer(1, self.instances.buf.slice(..));
        for b in batches {
            let m = &self.meshes[&b.mesh];
            pass.set_vertex_buffer(0, m.buf.slice(..));
            pass.draw(0..m.n, b.range.clone());
        }
    }

    /// The minimap in the top right corner, in a dark frame.
    fn draw_minimap(&mut self, game: &Game) {
        const N: usize = 100;
        let dots = crate::minimap::draw(game, N, 2.4);
        let data: Vec<u8> = dots.iter().flat_map(|d| [d.col[0], d.col[1], d.col[2], 235]).collect();
        let n = N as u32;
        let t = self.map_texture.get_or_insert_with(|| {
            texture(
                &self.device,
                (n, n),
                wgpu::TextureFormat::Rgba8Unorm,
                1,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            )
        });
        write(&self.queue, t, (0, 0), (n, n), n * 4, 0, &data);
        let side = (self.size.1 as f32 * 0.27).round();
        let x = self.size.0 as f32 - side - 14.0;
        self.ui.rect(x - 3.0, 11.0, side + 6.0, side + 6.0, [14, 18, 28, 200]);
        self.ui.picture(x, 14.0, side, side);
    }

    fn flat_pass<'a>(
        enc: &'a mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPass<'a> {
        enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("flat"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    /// Character grid of the window (the menu is laid out on it).
    pub fn grid(&self) -> ui::Grid {
        ui::Grid::new(self.size.0, self.size.1)
    }

    /// Draw a frame to the window. False when it had to be skipped.
    pub fn present(&mut self, game: &Game, over: &Overlay) -> bool {
        use wgpu::CurrentSurfaceTexture::*;
        let Some((s, _)) = &self.surface else { return false };
        let tex = match s.get_current_texture() {
            Success(t) | Suboptimal(t) => t,
            Outdated | Lost => {
                self.configure();
                return false;
            }
            _ => return false,
        };
        self.draw(&view(&tex.texture), game, over);
        self.queue.present(tex);
        true
    }

    /// Average time per frame in ms: on the processor, and in total until the
    /// graphics card is done. Nothing is read back.
    pub fn bench(&mut self, game: &Game, over: &Overlay, frames: u32) -> Result<(f64, f64), String> {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let target = view(&texture(&self.device, self.size, self.format, 1, usage));
        let mut cpu = 0.0;
        let start = std::time::Instant::now();
        for _ in 0..frames {
            let t = std::time::Instant::now();
            self.draw(&target, game, over);
            cpu += t.elapsed().as_secs_f64();
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: None,
                })
                .map_err(|e| e.to_string())?;
        }
        let k = 1000.0 / frames as f64;
        Ok((cpu * k, start.elapsed().as_secs_f64() * k))
    }

    /// Draw a frame and read it back as RGB rows.
    pub fn capture(&mut self, game: &Game, over: &Overlay) -> Result<Vec<u8>, String> {
        let (w, h) = self.size;
        let t = texture(
            &self.device,
            self.size,
            self.format,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        self.draw(&view(&t), game, over);
        let row = (w * 4).next_multiple_of(256);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            t.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| drop(tx.send(r)));
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let data = buf.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for px in data[(y * row) as usize..][..(w * 4) as usize].as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[..3]);
            }
        }
        Ok(rgb)
    }
}

fn is_software(info: &wgpu::AdapterInfo) -> bool {
    let name = info.name.to_lowercase();
    info.device_type == wgpu::DeviceType::Cpu
        || ["llvmpipe", "softpipe", "swiftshader", "lavapipe", "basic render"]
            .iter()
            .any(|s| name.contains(s))
}

/// The moon stands opposite the sun, but never too low.
fn moon_dir(sun: V3) -> V3 {
    v3(-sun.x, (-sun.y).max(0.25), -sun.z).norm()
}

#[cfg(test)]
mod tests {
    use wgpu::naga;

    /// Mistakes in the shaders would otherwise only show when a window opens.
    #[test]
    fn shaders_are_valid() {
        for (name, source) in [
            ("shader", include_str!("shader.wgsl")),
            ("post", include_str!("post.wgsl")),
            ("ascii", include_str!("ascii.wgsl")),
        ] {
            let module =
                naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
        }
    }
}
