//! 用 wgpu 在畫面外畫 Natasha，畫完讀回 RGBA（預乘 alpha）。桌面拿這張圖給 gpui；Android 之後改成直接畫在 Surface 上，
//! 畫的部分（pipeline、draw）共用。
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use super::model::{Alpha, Image, Model};
use super::pose;
use super::Frame;

#[derive(Debug)]
pub enum RenderError {
    NoAdapter(String),
    NoDevice(String),
    /// 寬或高是 0，或超過這張 GPU 能開的貼圖大小
    BadSize(u32, u32),
    /// 模型裡有貼圖超過這張 GPU 能開的大小
    BadTexture(u32, u32),
}
impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::NoAdapter(e) => write!(f, "找不到可用的 GPU：{e}"),
            RenderError::NoDevice(e) => write!(f, "GPU 開不起來：{e}"),
            RenderError::BadSize(w, h) => write!(f, "畫面大小不能用：{w}×{h}"),
            RenderError::BadTexture(w, h) => write!(f, "模型貼圖太大：{w}×{h}"),
        }
    }
}
impl std::error::Error for RenderError {}

/// 一幀各段花多久（毫秒）：給效能量測用
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    /// 表情 morph＋上傳頂點
    pub morph: f64,
    /// 送 GPU 畫＋等它畫完＋讀回
    pub gpu: f64,
}

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
/// 垂直視角（照網頁 stageCast.ts 的 FOV）
const FOV_DEG: f32 = 24.0;
/// 鏡頭離多遠、比頭低多少：2:3 直式從頭頂（含翹毛）照到大腿（網頁是寬畫面只照上半身，鏡頭在 1.75）
pub(super) const CAM_BACK: f32 = 2.0;
pub(super) const CAM_DROP: f32 = 0.17;
/// 光從哪來（照網頁 DirectionalLight position (1, 1.6, 2)）
const LIGHT: Vec3 = Vec3::new(1.0, 1.6, 2.0);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    light: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MatU {
    base: [f32; 4],
    shade: [f32; 4],
    params: [f32; 4],
    outline: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Fixed {
    uv: [f32; 2],
    joints: [u16; 4],
    weights: [f32; 4],
}

struct GpuPrim {
    /// 位置＋法線（有表情的每幀重傳）
    pn: wgpu::Buffer,
    fixed: wgpu::Buffer,
    index: wgpu::Buffer,
    count: u32,
    material: usize,
    skin: usize,
    mesh: usize,
    prim: usize,
    morphs: bool,
}

/// 開好的 GPU 和編好的畫法，跟畫哪個模型、多大無關。開一次比畫一張慢得多：
/// 會一直換模型的地方留著它，每次用 [`Offscreen::on`]
#[derive(Clone)]
pub struct Gpu {
    /// 用的是哪張 GPU（效能紀錄要寫哪台機器）
    pub name: String,
    lost: Arc<AtomicBool>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    g_layout: wgpu::BindGroupLayout,
    j_layout: wgpu::BindGroupLayout,
    m_layout: wgpu::BindGroupLayout,
    solid_cull: wgpu::RenderPipeline,
    solid_both: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    outline: wgpu::RenderPipeline,
}

pub struct Offscreen {
    pub gpu: Gpu,
    /// 同 `gpu.name`；用的地方都換過去再拿掉
    pub gpu_name: String,
    width: u32,
    height: u32,
    /// 左邊多留的像素，給抬起來指內容的手；人在剩下那塊的中間，大小不變（網頁 castCamera 的 right）
    pub hand_room: u32,
    msaa: wgpu::TextureView,
    resolve: wgpu::Texture,
    depth: wgpu::TextureView,
    readback: wgpu::Buffer,
    globals: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    joints: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    materials: Vec<wgpu::BindGroup>,
    prims: Vec<GpuPrim>,
    last_morph: Vec<Vec<f32>>,
}

impl Gpu {
    /// 開 GPU、編畫法
    pub fn open() -> Result<Gpu, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .map_err(|e| RenderError::NoAdapter(e.to_string()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("natasha"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| RenderError::NoDevice(e.to_string()))?;

        let uniform_layout = |vis| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: vis,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let vf = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let g_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[uniform_layout(vf)],
        });
        let j_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let m_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                uniform_layout(vf),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::include_wgsl!("avatar.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&g_layout), Some(&j_layout), Some(&m_layout)],
            immediate_size: 0,
        });
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: 24,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Fixed>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![2 => Float32x2, 3 => Uint16x4, 4 => Float32x4],
            }),
        ];
        let pipeline = |vs: &str, fs: &str, cull: Option<wgpu::Face>, blend: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: cull,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(!blend),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLES,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR,
                        blend: blend.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let solid_cull = pipeline("vs_main", "fs_main", Some(wgpu::Face::Back), false);
        let solid_both = pipeline("vs_main", "fs_main", None, false);
        let blend = pipeline("vs_main", "fs_main", None, true);
        let outline = pipeline("vs_outline", "fs_outline", Some(wgpu::Face::Front), false);

        let lost = Arc::new(AtomicBool::new(false));
        let mark = lost.clone();
        device.set_device_lost_callback(move |_, _| mark.store(true, Ordering::SeqCst));
        Ok(Gpu {
            lost,
            name: format!(
                "{} ({:?})",
                adapter.get_info().name,
                adapter.get_info().backend
            ),
            device,
            queue,
            g_layout,
            j_layout,
            m_layout,
            solid_cull,
            solid_both,
            blend,
            outline,
        })
    }
}

impl Gpu {
    /// GPU 掉了（驅動重來、系統收走）：留著的要丟掉重開
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }
}

fn row_bytes(w: u32) -> u32 {
    (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

impl Offscreen {
    /// 畫布的寬高
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 開 GPU、把模型的頂點和貼圖傳上去。width、height 是裝置像素
    pub fn new(model: &Model, width: u32, height: u32) -> Result<Offscreen, RenderError> {
        // 寬高 0 不用開 GPU 就擋下
        if width == 0 || height == 0 {
            return Err(RenderError::BadSize(width, height));
        }
        Offscreen::on(&Gpu::open()?, model, width, height)
    }

    /// 同 [`Offscreen::new`]，用開好的 GPU：只傳這個模型的頂點和貼圖
    pub fn on(gpu: &Gpu, model: &Model, width: u32, height: u32) -> Result<Offscreen, RenderError> {
        if width == 0 || height == 0 {
            return Err(RenderError::BadSize(width, height));
        }
        let Gpu { device, queue, .. } = gpu;
        let max = device.limits().max_texture_dimension_2d;
        if width.max(height) > max {
            return Err(RenderError::BadSize(width, height));
        }
        if let Some(i) = model.images.iter().find(|i| i.width.max(i.height) > max) {
            return Err(RenderError::BadTexture(i.width, i.height));
        }

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = |label, format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let msaa = target(
            "msaa",
            COLOR,
            SAMPLES,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&Default::default());
        let resolve = target(
            "resolve",
            COLOR,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = target(
            "depth",
            DEPTH,
            SAMPLES,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: row_bytes(width) as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &gpu.g_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let joints = model
            .skins
            .iter()
            .map(|s| {
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("joints"),
                    size: (s.joints.len().max(1) * 64) as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &gpu.j_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buf.as_entire_binding(),
                    }],
                });
                (buf, bg)
            })
            .collect();

        // 貼圖（含 mipmap）；沒有貼圖的材質用一張 1×1 白圖
        let upload = |img: &Image| {
            let (w, h) = (img.width, img.height);
            // 每一級縮一半、做到 1×1（貼圖縮小時才不會閃）
            let smaller: Vec<Image> =
                std::iter::successors((w > 1 || h > 1).then(|| img.half()), |i| {
                    (i.width > 1 || i.height > 1).then(|| i.half())
                })
                .collect();
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: smaller.len() as u32 + 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            for (lv, i) in std::iter::once(img).chain(&smaller).enumerate() {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &t,
                        mip_level: lv as u32,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &i.rgba,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(i.width * 4),
                        rows_per_image: Some(i.height),
                    },
                    wgpu::Extent3d {
                        width: i.width,
                        height: i.height,
                        depth_or_array_layers: 1,
                    },
                );
            }
            t.create_view(&Default::default())
        };
        let views: Vec<_> = model.images.iter().map(upload).collect();
        let white = upload(&Image {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        });
        // 先送出去等它做完，傳貼圖用的暫存才會放掉
        queue.submit([]);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let materials = model
            .materials
            .iter()
            .map(|m| {
                let cut = match m.alpha {
                    Alpha::Opaque => 0.0,
                    Alpha::Mask => m.cutoff,
                    Alpha::Blend => -1.0,
                };
                let u = MatU {
                    base: m.base_color,
                    shade: [m.shade_color[0], m.shade_color[1], m.shade_color[2], cut],
                    params: [m.shading_shift, m.shading_toony, m.outline_width, m.lift],
                    outline: [
                        m.outline_color[0],
                        m.outline_color[1],
                        m.outline_color[2],
                        1.0,
                    ],
                };
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::bytes_of(&u),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &gpu.m_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(
                                m.base_tex.and_then(|i| views.get(i)).unwrap_or(&white),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(
                                m.shade_tex.and_then(|i| views.get(i)).unwrap_or(&white),
                            ),
                        },
                    ],
                })
            })
            .collect();

        let mut prims = Vec::new();
        for (mi, mesh) in model.meshes.iter().enumerate() {
            for (pi, p) in mesh.prims.iter().enumerate() {
                let pn: Vec<[f32; 3]> = p
                    .positions
                    .iter()
                    .zip(&p.normals)
                    .flat_map(|(a, b)| [*a, *b])
                    .collect();
                let fixed: Vec<Fixed> = (0..p.positions.len())
                    .map(|i| Fixed {
                        uv: p.uvs[i],
                        joints: p.joints[i],
                        weights: p.weights[i],
                    })
                    .collect();
                let init = |c: &[u8], u| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: c,
                        usage: u,
                    })
                };
                prims.push(GpuPrim {
                    pn: init(
                        bytemuck::cast_slice(&pn),
                        wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    ),
                    fixed: init(bytemuck::cast_slice(&fixed), wgpu::BufferUsages::VERTEX),
                    index: init(bytemuck::cast_slice(&p.indices), wgpu::BufferUsages::INDEX),
                    count: p.indices.len() as u32,
                    material: p.material,
                    skin: mesh.skin,
                    mesh: mi,
                    prim: pi,
                    morphs: !p.targets.is_empty(),
                });
            }
        }
        // 不透明的先畫，半透明的（眼睛高光、眉毛、眼線）最後畫
        prims.sort_by_key(|p| {
            model
                .materials
                .get(p.material)
                .map(|m| m.alpha == Alpha::Blend)
                .unwrap_or(false)
        });

        Ok(Offscreen {
            gpu_name: gpu.name.clone(),
            gpu: gpu.clone(),
            width,
            height,
            hand_room: 0,
            msaa,
            resolve,
            depth,
            readback,
            globals,
            globals_bg,
            joints,
            materials,
            prims,
            last_morph: vec![],
        })
    }

    /// 畫一幀、讀回。回傳一列一列的 RGBA（預乘 alpha，sRGB），寬 width、高 height
    pub fn draw(&mut self, model: &Model, frame: &Frame) -> (Vec<u8>, Timing) {
        let mut timing = Timing::default();
        let t0 = Instant::now();
        if frame.morph != self.last_morph {
            for p in self.prims.iter().filter(|p| p.morphs) {
                let (pos, nor) =
                    pose::morphed(&model.meshes[p.mesh].prims[p.prim], &frame.morph[p.mesh]);
                let pn: Vec<[f32; 3]> =
                    pos.into_iter().zip(nor).flat_map(|(a, b)| [a, b]).collect();
                self.gpu
                    .queue
                    .write_buffer(&p.pn, 0, bytemuck::cast_slice(&pn));
            }
            self.last_morph.clone_from(&frame.morph);
        }
        timing.morph = t0.elapsed().as_secs_f64() * 1e3;

        let t1 = Instant::now();
        let eye = Vec3::new(0.0, frame.head_y - CAM_DROP, CAM_BACK);
        let view = Mat4::look_at_rh(eye, Vec3::new(0.0, frame.head_y - CAM_DROP, 0.0), Vec3::Y);
        let room = self.hand_room.min(self.width - 1);
        let proj = Mat4::perspective_rh(
            FOV_DEG.to_radians(),
            (self.width - room) as f32 / self.height as f32,
            0.1,
            20.0,
        );
        let room = room as f32 / self.width as f32;
        let proj = Mat4::from_translation(Vec3::new(room, 0.0, 0.0))
            * Mat4::from_scale(Vec3::new(1.0 - room, 1.0, 1.0))
            * proj;
        let g = Globals {
            view_proj: (proj * view).to_cols_array_2d(),
            light: LIGHT.normalize().extend(0.0).to_array(),
        };
        self.gpu
            .queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));
        for ((buf, _), mats) in self.joints.iter().zip(&frame.joints) {
            let flat: Vec<[[f32; 4]; 4]> = mats.iter().map(|m| m.to_cols_array_2d()).collect();
            self.gpu
                .queue
                .write_buffer(buf, 0, bytemuck::cast_slice(&flat));
        }

        let resolve_view = self.resolve.create_view(&Default::default());
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("natasha"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa,
                    depth_slice: None,
                    resolve_target: Some(&resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_bg, &[]);
            for p in &self.prims {
                let m = &model.materials[p.material];
                pass.set_bind_group(1, &self.joints[p.skin].1, &[]);
                pass.set_bind_group(2, &self.materials[p.material], &[]);
                pass.set_vertex_buffer(0, p.pn.slice(..));
                pass.set_vertex_buffer(1, p.fixed.slice(..));
                pass.set_index_buffer(p.index.slice(..), wgpu::IndexFormat::Uint32);
                if m.outline_width > 0.0 && m.alpha != Alpha::Blend {
                    pass.set_pipeline(&self.gpu.outline);
                    pass.draw_indexed(0..p.count, 0, 0..1);
                }
                pass.set_pipeline(match (m.alpha, m.double_sided) {
                    (Alpha::Blend, _) => &self.gpu.blend,
                    (_, true) => &self.gpu.solid_both,
                    (_, false) => &self.gpu.solid_cull,
                });
                pass.draw_indexed(0..p.count, 0, 0..1);
            }
        }
        let row = row_bytes(self.width);
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.resolve,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.gpu.queue.submit([enc.finish()]);
        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        // 讀回失敗（GPU 掉了）給一張全透明的，不讓 App 當掉；回報 Failed 事件之後接
        match slice.get_mapped_range() {
            Err(_) => out.resize(self.width as usize * self.height as usize * 4, 0),
            Ok(data) => {
                for y in 0..self.height as usize {
                    let start = y * row as usize;
                    out.extend_from_slice(&data[start..start + self.width as usize * 4]);
                }
            }
        }
        self.readback.unmap();
        timing.gpu = t1.elapsed().as_secs_f64() * 1e3;
        (out, timing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 寬高 0 要回錯、不能 panic（不用開 GPU 就擋下）
    #[test]
    fn zero_size_is_error() {
        let m = crate::model::tests::tiny();
        assert!(matches!(
            Offscreen::new(&m, 0, 10),
            Err(RenderError::BadSize(0, 10))
        ));
        assert!(matches!(
            Offscreen::new(&m, 10, 0),
            Err(RenderError::BadSize(10, 0))
        ));
    }
}
