//! The map, painted by the graphics chip: many small pictures on a few planes. Vulkan and OpenGL (ES) here, and by the
//! same code Metal, WebGPU and WebGL. It is told what to paint, gives back the pixels, and knows nothing of windows
//! or of the game, so that it serves on a phone or a web page too. The colours are those of the painter that works on
//! the processor (`render_live`), which is still needed where there is no such chip.
mod share;
pub use share::Picture;
use std::collections::HashMap;
use std::sync::mpsc;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Pixels that stay the same, colours multiplied by alpha. They go to the chip once.
#[derive(Debug, Default)]
pub struct Pixels {
    id: u64,
    px: Vec<[u8; 4]>,
}

impl Pixels {
    pub fn new(px: Vec<[u8; 4]>) -> Pixels {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Pixels { id: NEXT.fetch_add(1, Ordering::Relaxed), px }
    }

    /// For [`Step::key`]: the picture that begins at pixel `first`.
    pub fn key(&self, first: usize) -> Option<(u64, usize)> {
        Some((self.id, first))
    }
}

impl std::ops::Deref for Pixels {
    type Target = Vec<[u8; 4]>;
    fn deref(&self) -> &Vec<[u8; 4]> {
        &self.px
    }
}

pub const ADD: u8 = 2;
pub const SUBTRACT: u8 = 3;
pub const MULTIPLY: u8 = 4;

/// One picture to put on the canvas: a rectangle of a sheet, `at` its top left corner.
pub struct Step<'a> {
    /// Multiplied by alpha; the first pixel is that of the rectangle.
    pub px: &'a [[u8; 4]],
    /// Pixels from row to row; 0: the first one fills it all.
    pub stride: usize,
    pub size: (i32, i32),
    pub at: (i32, i32),
    /// BYOND's `blend_mode`.
    pub mode: u8,
    /// `None`: made for this picture only.
    pub key: Option<(u64, usize)>,
}

pub struct Shadow<'a> {
    pub color: [u8; 3],
    pub alpha: u8,
    /// How the rows weigh in it (32768 is all), the middle one first; at most 64.
    pub weights: &'a [i16],
    pub at: (i32, i32),
    pub grow: bool,
}

pub struct Plane<'a, 'b> {
    pub steps: &'b [Step<'a>],
    /// Painted apart and then put on the rest with this `blend_mode`.
    pub apart: Option<u8>,
    pub shadow: Option<Shadow<'b>>,
    /// What these planes cover is taken out of it.
    pub masks: Vec<usize>,
    /// Only there for others.
    pub hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    OpenGl,
    Vulkan,
}

const SIDE: u32 = 2048;
/// The last layer is for what is made for one picture only.
const LAYERS: u32 = 3;
const MARGIN: u32 = 32;
/// Pictures begun and not yet fetched. A chip that also works for others takes a while for each; with only two the
/// screen got every other one.
const ON_THE_WAY: usize = 3;
const SLOW: std::time::Duration = std::time::Duration::from_millis(50);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Where there is room on a layer: shelves, filled from left to right.
#[derive(Clone, Copy, Default)]
struct Shelf {
    x: u32,
    y: u32,
    high: u32,
}

impl Shelf {
    fn room(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if self.x + w > SIDE {
            *self = Shelf { x: 0, y: self.y + self.high, high: 0 };
        }
        if w > SIDE || self.y + h > SIDE {
            return None;
        }
        let at = (self.x, self.y);
        (self.x, self.high) = (self.x + w, self.high.max(h));
        Some(at)
    }
}

struct Canvas {
    size: (u32, u32),
    out: Layer,
    /// The size asked for, if it is another one, and what makes it so.
    scaled: Option<((u32, u32), Layer, wgpu::BindGroup)>,
    apart: Layer,
    mask: Layer,
    wide: [Layer; 2],
    /// Half as big, for quick shadows.
    half: [Layer; 2],
    screen: wgpu::BindGroup,
    /// Where the finished pictures are fetched from.
    back: [wgpu::Buffer; ON_THE_WAY],
    row: u32,
    /// Or where they are put for others; more than are on their way, as some are still being shown.
    shared: Vec<share::Shared>,
}

/// A picture on its way: which buffer, and 1 when it is there, 2 when it failed.
struct Coming {
    begun: std::time::Instant,
    back: usize,
    /// The chip has been told. Until then other calls to it would wait.
    told: Arc<AtomicBool>,
}

/// Work for the chip, and the picture to copy out of its memory afterwards.
struct Fetch {
    work: wgpu::CommandBuffer,
    from: From,
    size: (u32, u32),
    told: Arc<AtomicBool>,
}

enum From {
    /// To be copied out of this, with that many bytes from one line to the next.
    Buffer(wgpu::Buffer, u32),
    Shared(Picture),
}
/// Nanoseconds the chip's threads spent telling it, waiting for it and copying, all together: for measurements.
pub static SPENT: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

fn spent(on: usize, since: std::time::Instant) {
    SPENT[on].fetch_add(since.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

/// A finished picture: its pixels, or where they are in the chip's memory.
pub enum Done {
    Pixels(Vec<u8>),
    Shared(Picture),
}

type Fetched = (Option<Done>, std::time::Duration, [std::time::Instant; 4]);

/// On a small computer telling the chip takes 25 ms, and copying the picture 10, both longer than everything
/// else (measured 2026-12-31, Intel HD 400, Vulkan). So other threads do them, one each:
/// the chip draws the next picture while the last one is copied.
/// Two threads that work for a [`Gpu`]. They end with it: left alone they let go of the chip while the program was ending, and
/// the driver did not like that.
struct Fetcher {
    ask: Option<mpsc::Sender<Fetch>>,
    given: mpsc::Receiver<Fetched>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for Fetcher {
    fn drop(&mut self) {
        self.ask = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn fetcher(device: wgpu::Device, queue: wgpu::Queue) -> Fetcher {
    let (ask, asked) = mpsc::channel::<Fetch>();
    let (give, given) = mpsc::channel();
    let (begun, drawing) = mpsc::channel();
    let submits = std::thread::spawn(move || {
        for f in asked {
            let start = std::time::Instant::now();
            let nth = queue.submit([f.work]);
            spent(0, start);
            let (there, ok) = mpsc::channel();
            match &f.from {
                From::Buffer(b, _) => b.map_async(wgpu::MapMode::Read, .., move |r| {
                    let _ = there.send(r.is_ok());
                }),
                From::Shared(_) => {
                    let _ = there.send(true);
                }
            }
            f.told.store(true, Ordering::Release);
            if begun.send((f.from, f.size, nth, ok, [start, std::time::Instant::now()])).is_err() {
                break;
            }
        }
    });
    let waits = std::thread::spawn(move || {
        for (from, size, nth, ok, told) in drawing {
            let start = std::time::Instant::now();
            let waiting = start;
            let waited = device.poll(wgpu::PollType::Wait { submission_index: Some(nth), timeout: None }).is_ok();
            // The other thread's next `submit` may be the one that tells us, a little after `poll` is back. Not waiting for it
            // left the buffer mapped, and the chip was given up at its next use.
            let ok = waited && ok.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(false);
            spent(1, start);
            let start = std::time::Instant::now();
            let px = ok.then(|| {
                let (from, row) = match from {
                    From::Buffer(b, row) => (b, row),
                    From::Shared(p) => return Some(Done::Shared(p)),
                };
                let seen = from.get_mapped_range(..).ok()?;
                let line = size.0 as usize * 4;
                let mut out = vec![0; line * size.1 as usize];
                for (to, line_of) in out.chunks_exact_mut(line).zip(seen.chunks(row as usize)) {
                    fetch(to, &line_of[..line]);
                }
                drop(seen);
                from.unmap();
                Some(Done::Pixels(out))
            }).flatten();
            spent(2, start);
            if give.send((px, start.elapsed(), [told[0], told[1], waiting, std::time::Instant::now()])).is_err() {
                break;
            }
        }
    });
    Fetcher { ask: Some(ask), given, threads: vec![submits, waits] }
}

struct Layer {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// Copy from memory that a graphics chip has written. On small Intel chips the processor does not cache that memory, and
/// reading it the usual way takes longer than all the drawing; there is an instruction for just that.
fn fetch(to: &mut [u8], from: &[u8]) {
    assert_eq!(to.len(), from.len());
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("sse4.1") && from.as_ptr() as usize % 16 == 0 {
        // SAFETY: the processor can do it, and it is as long as that.
        return unsafe { stream(to, from) };
    }
    to.copy_from_slice(from);
}

/// # Safety
/// `from` lies at a multiple of 16, and `to` is as long.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn stream(to: &mut [u8], from: &[u8]) {
    use std::arch::x86_64::*;
    let whole = from.len() / 64 * 64;
    for i in (0..whole).step_by(64) {
        // SAFETY: 64 bytes from `i` are inside both; `from` is aligned.
        unsafe {
            let p = from.as_ptr().add(i).cast::<__m128i>();
            let four = [_mm_stream_load_si128(p), _mm_stream_load_si128(p.add(1)), _mm_stream_load_si128(p.add(2)), _mm_stream_load_si128(p.add(3))];
            for (n, v) in four.into_iter().enumerate() {
                _mm_storeu_si128(to.as_mut_ptr().add(i + 16 * n).cast(), v);
            }
        }
    }
    to[whole..].copy_from_slice(&from[whole..]);
}

/// A part of a picture.
#[derive(Clone)]
struct Area {
    x: std::ops::Range<i32>,
    y: std::ops::Range<i32>,
}

impl Area {
    /// Around the boxes of `runs`.
    fn of(all: &[[i32; 8]], runs: &[(usize, std::ops::Range<u32>)]) -> Area {
        let none = Area { x: i32::MAX..i32::MIN, y: i32::MAX..i32::MIN };
        runs.iter().flat_map(|(_, r)| &all[r.start as usize..r.end as usize]).fold(none, |a, b| Area {
            x: a.x.start.min(b[0])..a.x.end.max(b[0] + b[2]),
            y: a.y.start.min(b[1])..a.y.end.max(b[1] + b[3]),
        })
    }

    fn is_empty(&self) -> bool {
        self.x.is_empty() || self.y.is_empty()
    }

    /// Only for one that is clipped.
    fn wider(&self, x: i32, y: i32) -> Area {
        if self.is_empty() { self.clone() } else { Area { x: self.x.start - x..self.x.end + x, y: self.y.start - y..self.y.end + y } }
    }

    fn moved(&self, x: i32, y: i32) -> Area {
        Area { x: self.x.start + x..self.x.end + x, y: self.y.start + y..self.y.end + y }
    }

    fn clip(&self, (w, h): (i32, i32)) -> Area {
        let a = Area { x: self.x.start.max(0)..self.x.end.min(w), y: self.y.start.max(0)..self.y.end.min(h) };
        if a.is_empty() { Area { x: 0..0, y: 0..0 } } else { a }
    }
}

/// What the shaders are given.
struct Layouts {
    paint: wgpu::BindGroupLayout,
    copy: wgpu::BindGroupLayout,
    scale: wgpu::BindGroupLayout,
    shadow: wgpu::BindGroupLayout,
    /// With a sampler that looks between the pixels.
    smooth: wgpu::BindGroupLayout,
}

/// The steps of a shadow at half the size.
struct Quick {
    shrink: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    along: wgpu::RenderPipeline,
    cast: wgpu::RenderPipeline,
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    atlas: Layer,
    kept: HashMap<(u64, usize, i32, i32), [i32; 3]>,
    shelves: [Shelf; LAYERS as usize],
    layouts: Layouts,
    paint: [wgpu::RenderPipeline; 4],
    copy: [wgpu::RenderPipeline; 4],
    cut: wgpu::RenderPipeline,
    grow: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    along: wgpu::RenderPipeline,
    boxes: wgpu::Buffer,
    canvas: Option<Canvas>,
    scale: wgpu::RenderPipeline,
    larger: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    soft: Quick,
    /// Shadows at half the size: less exact, but a small chip needs most of its time for them.
    pub quick: bool,
    /// When what happened to the last picture that was finished, in ms from its beginning: for measurements.
    pub journey: String,
    begun: u32,
    /// It can leave finished pictures in its memory for others.
    pub can_share: bool,
    /// It shall.
    pub share: bool,
    /// The size in which [`Gpu::finished`] gives the pictures, if not that in which they are drawn.
    pub shown: Option<(u32, u32)>,
    coming: VecDeque<Coming>,
    fetcher: Fetcher,
    /// How long the last one took to copy from the chip's memory.
    pub fetching: std::time::Duration,
    /// How long a picture is on its way, about.
    takes: std::time::Duration,
    /// The first thing that went wrong.
    broken: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

/// Which of the pipelines a `blend_mode` takes.
fn nth(mode: u8) -> usize {
    match mode {
        ADD => 1,
        SUBTRACT => 2,
        MULTIPLY => 3,
        _ => 0,
    }
}

fn blends() -> [wgpu::BlendState; 4] {
    use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as O};
    let c = |src_factor, dst_factor, operation| C { src_factor, dst_factor, operation };
    let keep = c(F::Zero, F::One, O::Add);
    let over = c(F::One, F::OneMinusSrcAlpha, O::Add);
    [
        wgpu::BlendState { color: over, alpha: over },
        wgpu::BlendState { color: c(F::One, F::One, O::Add), alpha: c(F::One, F::One, O::Max) },
        wgpu::BlendState { color: c(F::One, F::One, O::ReverseSubtract), alpha: keep },
        wgpu::BlendState { color: c(F::Dst, F::OneMinusSrcAlpha, O::Add), alpha: keep },
    ]
}

impl Gpu {
    /// `Err` if there is no such chip; one that is only imitated by the processor does not count unless `any`.
    pub fn new(api: Api, any: bool) -> Result<Gpu, String> {
        let mut how = wgpu::InstanceDescriptor::new_without_display_handle();
        how.backends = match api {
            Api::OpenGl => wgpu::Backends::GL,
            Api::Vulkan => wgpu::Backends::VULKAN,
        };
        let all = pollster::block_on(wgpu::Instance::new(how).enumerate_adapters(wgpu::Backends::all()));
        // llvmpipe says it is a processor; so does lavapipe.
        let chip = all.into_iter().find(|a| any || a.get_info().device_type != wgpu::DeviceType::Cpu).ok_or("no graphics chip")?;
        let info = chip.get_info();
        let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(chip.limits());
        let sharing = if api == Api::Vulkan { share::open(&chip, &limits) } else { None };
        let can_share = sharing.is_some();
        let (device, queue) = if let Some(s) = sharing { s } else { pollster::block_on(chip.request_device(&wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() })).map_err(|e| e.to_string())? };
        // Without this any mistake or a chip that goes away would end the program.
        let broken = std::sync::Arc::new(std::sync::Mutex::new(None));
        let note = broken.clone();
        device.on_uncaptured_error(std::sync::Arc::new(move |e: wgpu::Error| {
            note.lock().unwrap().get_or_insert(e.to_string());
        }));
        // Without the checks that would ask for the size of the texture at each pixel, which took a small chip longer than the pixel.
        // SAFETY: these are only the files next to this one. They read inside of their textures: `place` gives rooms of the atlas, `copy`
        // is held to the size of what it copies by the scissors, the others compare or clamp; `weight` stays below `count`, at most 64.
        let shader = |source: &'static str| unsafe {
            device.create_shader_module_trusted(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.into()) }, wgpu::ShaderRuntimeChecks::unchecked())
        };
        let (draw, plane) = (shader(include_str!("draw.wgsl")), shader(include_str!("plane.wgsl")));
        // The same for all that take the same things, so that one group serves them all.
        let takes = |atlas: bool, uniform: Option<u64>| {
            let mut entries = vec![wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: if atlas { wgpu::TextureViewDimension::D2Array } else { wgpu::TextureViewDimension::D2 },
                    multisampled: false,
                },
                count: None,
            }];
            entries.extend(uniform.map(|size| wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: std::num::NonZeroU64::new(size) },
                count: None,
            }));
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
        };
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let smooth = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
                entry(1, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }),
                entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let layouts = Layouts { smooth,  paint: takes(true, Some(16)), copy: takes(false, None), scale: takes(false, Some(16)), shadow: takes(false, Some(288)) };
        let places = wgpu::vertex_attr_array![0 => Sint32x4, 1 => Sint32x4];
        let boxed = [Some(wgpu::VertexBufferLayout { array_stride: 32, step_mode: wgpu::VertexStepMode::Instance, attributes: &places })];
        let pipeline = |module: &wgpu::ShaderModule, vertex, fragment, blend, instanced: bool| {
            // `scale` shares the corners of the others.
            let corners = if instanced { module } else { &plane };
            let takes = if instanced { &layouts.paint } else if fragment == "copy" { &layouts.copy } else if fragment == "scale" { &layouts.scale } else if ["larger", "shrink", "soft_down", "soft_along", "put"].contains(&fragment) { &layouts.smooth } else { &layouts.shadow };
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(takes)], immediate_size: 0 });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: corners,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: if instanced { &boxed } else { &[] },
                },
                primitive: wgpu::PrimitiveState { topology: if instanced { wgpu::PrimitiveTopology::TriangleStrip } else { wgpu::PrimitiveTopology::TriangleList }, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let paint = blends().map(|b| pipeline(&draw, "place", "paint", Some(b), true));
        let copy = blends().map(|b| pipeline(&plane, "whole", "copy", Some(b), false));
        let away = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let cut = pipeline(&plane, "whole", "copy", Some(wgpu::BlendState { color: away, alpha: away }), false);
        let (grow, down, along) = (pipeline(&plane, "whole", "grow", None, false), pipeline(&plane, "whole", "down", None, false), pipeline(&plane, "whole", "along", Some(blends()[0]), false));
        let scale = pipeline(&shader(include_str!("scale.wgsl")), "whole", "scale", None, false);
        let larger = pipeline(&shader(include_str!("larger.wgsl")), "whole", "larger", None, false);
        let q = shader(include_str!("quick.wgsl"));
        let soft = Quick {
            shrink: pipeline(&q, "whole", "shrink", None, false),
            down: pipeline(&q, "whole", "soft_down", None, false),
            along: pipeline(&q, "whole", "soft_along", None, false),
            cast: pipeline(&q, "whole", "put", Some(blends()[0]), false),
        };
        let quick = info.device_type == wgpu::DeviceType::IntegratedGpu;
        let atlas = layer(&device, (SIDE, SIDE), LAYERS);
        if let Some(e) = broken.lock().unwrap().take() {
            return Err(e);
        }
        let boxes = boxes(&device, 4096);
        Ok(Gpu { name: format!("{} ({:?})", info.name, info.backend), atlas, kept: HashMap::new(), shelves: Default::default(), layouts, paint, copy, cut, scale, larger, sampler, soft, quick, shown: None, journey: String::new(), begun: 0, can_share, share: false, takes: std::time::Duration::ZERO, fetching: std::time::Duration::ZERO, grow, down, along, boxes, canvas: None, coming: VecDeque::new(), fetcher: fetcher(device.clone(), queue.clone()), broken, device, queue })
    }

    /// The chip and how it is spoken to.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn send(&self, s: &Step, (x, y): (u32, u32), layer: u32) {
        let (w, h) = if s.stride == 0 { (1, 1) } else { (s.size.0 as u32, s.size.1 as u32) };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.atlas.texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: layer }, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(&s.px[..(h as usize - 1) * s.stride + w as usize]),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(s.stride.max(1) as u32 * 4), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }

    /// Why it can not be used any more.
    pub fn broken(&self) -> Option<String> {
        self.broken.lock().unwrap().clone()
    }

    /// Where the picture of `s` is in the atlas. `None`: there is no room.
    fn find(&mut self, s: &Step) -> Option<[i32; 3]> {
        let (w, h) = if s.stride == 0 { (1, 1) } else { s.size };
        // One colour: kept by what it is. There is a black one for every tile out of sight.
        let key = if s.stride == 0 { Some((u64::MAX, u32::from_le_bytes(s.px[0]) as usize, w, h)) } else { s.key.map(|k| (k.0, k.1, w, h)) };
        if let Some(at) = key.and_then(|k| self.kept.get(&k)) {
            return Some(*at);
        }
        let mut layers = if key.is_some() { 0..LAYERS - 1 } else { LAYERS - 1..LAYERS };
        let (at, layer) = layers.find_map(|l| Some((self.shelves[l as usize].room(w as u32, h as u32)?, l)))?;
        self.send(s, at, layer);
        let at = [at.0 as i32, at.1 as i32, layer as i32];
        if let Some(k) = key {
            self.kept.insert(k, at);
        }
        Some(at)
    }

    /// The picture, `w` by `h`, on black. `None` if it can not be done: too much at once, or the chip is gone.
    pub fn draw(&mut self, w: u32, h: u32, planes: &[Plane]) -> Option<Vec<u8>> {
        while self.finished(true).is_some() {}
        let share = std::mem::replace(&mut self.share, false);
        let begun = self.begin(w, h, planes);
        self.share = share;
        begun?;
        match self.finished(true)?.0 {
            Done::Pixels(px) => Some(px),
            Done::Shared(_) => None,
        }
    }

    /// Enough pictures are on their way: no more now.
    pub fn busy(&self) -> bool {
        self.why_busy().is_some()
    }

    /// What [`Gpu::busy`] is about: for measurements.
    pub fn why_busy(&self) -> Option<&'static str> {
        let shared = || self.canvas.as_ref().map_or(&[][..], |c| &c.shared);
        if self.coming.iter().filter(|c| !c.told.load(Ordering::Acquire)).count() > 1 {
            Some("the last ones are not told yet")
        // On a slow chip more of them only make everything late.
        } else if self.coming.len() >= if self.takes > SLOW { 2 } else { ON_THE_WAY } {
            Some("enough are on the way")
        } else if self.share && !shared().is_empty() && !shared().iter().any(|s| s.free()) {
            Some("all are being shown")
        } else {
            None
        }
    }

    /// The next picture that was begun, its width and height. `None`: none is there yet, or with `wait` none was begun.
    pub fn finished(&mut self, wait: bool) -> Option<(Done, u32, u32)> {
        self.coming.front()?;
        let (px, took, when) = if wait { self.fetcher.given.recv().ok()? } else { self.fetcher.given.try_recv().ok()? };
        let done = self.coming.pop_front()?;
        self.takes = (self.takes * 7 + done.begun.elapsed()) / 8;
        self.fetching = took;
        let ms = |t: std::time::Instant| t.saturating_duration_since(done.begun).as_secs_f64() * 1e3;
        self.journey = format!("submit {:.1} to {:.1}, waited from {:.1}, done {:.1}, taken {:.1}, {} more on the way", ms(when[0]), ms(when[1]), ms(when[2]), ms(when[3]), ms(std::time::Instant::now()), self.coming.len());
        let c = self.canvas.as_ref()?;
        let size = c.scaled.as_ref().map_or(c.size, |s| s.0);
        px.filter(|_| self.broken().is_none()).map(|px| (px, size.0, size.1))
    }

    /// Like [`Gpu::draw`], but does not wait for the picture: [`Gpu::finished`] has it later. Not while [`Gpu::busy`].
    pub fn begin(&mut self, w: u32, h: u32, planes: &[Plane]) -> Option<()> {
        assert!(!self.busy());
        // What is written from here on would reach the chip before a picture that is still being told, and spoil it. The caller was
        // busy with other things since the last one, so this seldom waits.
        let since = std::time::Instant::now();
        while self.coming.back().is_some_and(|c| !c.told.load(Ordering::Acquire)) {
            if since.elapsed() > std::time::Duration::from_secs(1) {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        if w == 0 || h == 0 || w.max(h) + 2 * MARGIN > SIDE {
            return None;
        }
        let mut all: Vec<[i32; 8]> = vec![];
        let mut runs: Vec<Vec<(usize, std::ops::Range<u32>)>> = vec![];
        // When it is full: once more from the start, with only what is wanted now.
        for again in [false, true] {
            self.shelves[LAYERS as usize - 1] = Shelf::default();
            if again {
                self.kept.clear();
                self.shelves = Default::default();
            }
            (all, runs) = (vec![], vec![]);
            let mut full = false;
            for p in planes {
                let mut run: Vec<(usize, std::ops::Range<u32>)> = vec![];
                for s in p.steps.iter().filter(|s| s.size.0 > 0 && s.size.1 > 0) {
                    let Some(f) = self.find(s) else {
                        full = true;
                        break;
                    };
                    let n = all.len() as u32;
                    all.push([s.at.0, s.at.1, s.size.0, s.size.1, f[0], f[1], f[2], (s.stride != 0) as i32]);
                    match run.last_mut() {
                        Some((mode, r)) if *mode == nth(s.mode) => r.end = n + 1,
                        _ => run.push((nth(s.mode), n..n + 1)),
                    }
                }
                runs.push(run);
            }
            if !full {
                break;
            }
            if again {
                return None;
            }
        }
        if all.len() as u64 * 32 > self.boxes.size() {
            self.boxes = boxes(&self.device, all.len().next_power_of_two() as u64);
        }
        self.queue.write_buffer(&self.boxes, 0, bytemuck::cast_slice(&all));
        self.begun += 1;
        if self.begun % 128 == 1 && std::env::var_os("SS13_STATS").is_some() {
            eprintln!("  scene {w}x{h}, shown {:?}", self.shown);
            for (n, p) in planes.iter().enumerate() {
                let covers = runs[n].iter().flat_map(|(_, r)| &all[r.start as usize..r.end as usize]).map(|b| b[2] as f64 * b[3] as f64).sum::<f64>() / (w * h) as f64;
                let a = Area::of(&all, &runs[n]).clip((w as i32, h as i32));
                let modes: Vec<usize> = runs[n].iter().map(|r| r.0).take(8).collect();
                eprintln!("  plane {n}{}{}{} masks {:?}: {} boxes in {} runs {modes:?} cover {covers:.2}, area {:.2}", if p.hidden { " hidden" } else { "" }, p.apart.map_or(String::new(), |m| format!(" apart({m})")), p.shadow.as_ref().map_or(String::new(), |s| format!(" shadow({})", s.weights.len())), p.masks, p.steps.len(), runs[n].len(), a.x.len() as f64 * a.y.len() as f64 / (w * h) as f64);
            }
        }
        let shown = self.shown.filter(|s| *s != (w, h) && s.0.min(s.1) > 0 && s.0.max(s.1) <= SIDE);
        if self.canvas.as_ref().is_none_or(|c| c.size != (w, h) || c.scaled.as_ref().map(|s| s.0) != shown) {
            // These come first, or they would be taken for new ones.
            for _ in self.coming.drain(..) {
                let _ = self.fetcher.given.recv();
            }
            self.canvas = Some(self.canvas(w, h, shown));
        }
        let to = self.coming.back().map_or(0, |c| (c.back + 1) % ON_THE_WAY);
        if self.share && self.canvas.as_ref().is_some_and(|c| c.shared.is_empty()) {
            let size = shown.unwrap_or((w, h));
            let made: Option<Vec<_>> = (0..ON_THE_WAY + 3).map(|_| share::Shared::new(&self.device, size)).collect();
            self.share = made.is_some();
            if let (Some(c), Some(made)) = (&mut self.canvas, made) {
                c.shared = made;
            }
        }
        let c = self.canvas.as_ref()?;
        let shared = c.shared.iter().filter(|_| self.share).find(|s| s.free());
        let mut enc = self.device.create_command_encoder(&Default::default());
        let cut = self.group(&self.layouts.copy, None, &c.mask);
        let copied = self.group(&self.layouts.copy, None, &c.apart);
        let steps = |pass: &mut wgpu::RenderPass, n: usize| {
            pass.set_bind_group(0, &c.screen, &[]);
            pass.set_vertex_buffer(0, self.boxes.slice(..));
            for (mode, r) in &runs[n] {
                pass.set_pipeline(&self.paint[*mode]);
                pass.draw(0..4, r.clone());
            }
        };
        // Only where there is something: the shadows cost a small chip more than all the rest.
        let whole = |pass: &mut wgpu::RenderPass, p: &wgpu::RenderPipeline, g: &wgpu::BindGroup, on: &Area| {
            if on.is_empty() {
                return;
            }
            pass.set_scissor_rect(on.x.start as u32, on.y.start as u32, on.x.len() as u32, on.y.len() as u32);
            pass.set_pipeline(p);
            pass.set_bind_group(0, g, &[]);
            pass.draw(0..3, 0..1);
        };
        // Those that need nothing apart go on in the same pass: on a small chip each new one costs.
        let mut n = 0;
        let mut first = true;
        while n < planes.len() || first {
            // Lights that are added up and then added to the picture may as well be added to it one by one.
            let added = |n: usize| planes[n].apart == Some(ADD) && runs[n].iter().all(|r| r.0 == nth(ADD));
            let plain = |n: usize| planes[n].shadow.is_none() && planes[n].masks.is_empty() && (planes[n].apart.is_none() || added(n));
            {
                let mut pass = begin(&mut enc, &c.out, first.then_some(wgpu::Color::BLACK));
                first = false;
                while let Some(p) = planes.get(n).filter(|p| p.hidden || plain(n)) {
                    if !p.hidden {
                        steps(&mut pass, n);
                    }
                    n += 1;
                }
            }
            let Some(p) = planes.get(n) else { break };
            steps(&mut begin(&mut enc, &c.apart, Some(wgpu::Color::TRANSPARENT)), n);
            let area = Area::of(&all, &runs[n]);
            let (screen, wide) = ((w as i32, h as i32), ((w + 2 * MARGIN) as i32, (h + 2 * MARGIN) as i32));
            let own = area.clip(screen);
            for &m in &p.masks {
                steps(&mut begin(&mut enc, &c.mask, Some(wgpu::Color::TRANSPARENT)), m);
                whole(&mut begin(&mut enc, &c.apart, None), &self.cut, &cut, &own);
            }
            let soft = p.shadow.as_ref().filter(|_| self.quick).map(|s| {
                let u = self.soft_shadow(s);
                let g = [&c.apart, &c.half[0], &c.half[1]].map(|l| self.smooth(&u, l));
                let (m, reach) = (MARGIN as i32, s.weights.len() as i32 + 2);
                let halved = |a: &Area| Area { x: a.x.start / 2..(a.x.end + 1) / 2, y: a.y.start / 2..(a.y.end + 1) / 2 }.clip((wide.0 / 2, wide.1 / 2));
                let on = own.wider(3, 3).moved(s.at.0 + m, s.at.1 + m).clip(wide);
                whole(&mut begin(&mut enc, &c.half[0], Some(wgpu::Color::TRANSPARENT)), &self.soft.shrink, &g[0], &halved(&on));
                let on = on.wider(0, reach).clip(wide);
                whole(&mut begin(&mut enc, &c.half[1], Some(wgpu::Color::TRANSPARENT)), &self.soft.down, &g[1], &halved(&on));
                let on = on.wider(reach, 0).clip(wide);
                whole(&mut begin(&mut enc, &c.half[0], Some(wgpu::Color::TRANSPARENT)), &self.soft.along, &g[2], &halved(&on));
                (g, on.moved(-m, -m).clip(screen))
            });
            let shadow = p.shadow.as_ref().filter(|_| !self.quick).map(|s| {
                let u = self.shadow(s);
                let g = [&c.apart, &c.wide[0], &c.wide[1]].map(|l| self.group(&self.layouts.shadow, Some(&u), l));
                let (m, reach) = (MARGIN as i32, s.weights.len() as i32);
                let on = own.wider(1, 1).moved(s.at.0 + m, s.at.1 + m).clip(wide);
                whole(&mut begin(&mut enc, &c.wide[0], Some(wgpu::Color::TRANSPARENT)), &self.grow, &g[0], &on);
                let on = on.wider(0, reach).clip(wide);
                whole(&mut begin(&mut enc, &c.wide[1], Some(wgpu::Color::TRANSPARENT)), &self.down, &g[1], &on);
                (g, on.wider(reach, 0).moved(-m, -m).clip(screen))
            });
            let mut pass = begin(&mut enc, &c.out, None);
            if let Some((g, on)) = &soft {
                whole(&mut pass, &self.soft.cast, &g[1], on);
            }
            if let Some((g, on)) = &shadow {
                whole(&mut pass, &self.along, &g[2], on);
            }
            // A few things on a wide field: once more themselves, not the whole field with nothing in most of it.
            let again = self.quick && p.apart.is_none() && p.masks.is_empty() && runs[n].iter().all(|r| r.0 == nth(0)) && {
                let covers: i64 = runs[n].iter().flat_map(|(_, r)| &all[r.start as usize..r.end as usize]).map(|b| b[2] as i64 * b[3] as i64).sum();
                covers * 10 < own.x.len() as i64 * own.y.len() as i64 * 7
            };
            if again {
                pass.set_scissor_rect(0, 0, w, h);
                steps(&mut pass, n);
            } else {
                let mode = nth(p.apart.unwrap_or(0));
                whole(&mut pass, &self.copy[mode], &copied, &own);
            }
            drop(pass);
            n += 1;
        }
        if let Some(((w, h), to, from)) = &c.scaled {
            // Right to where it is shown from, if it may lie there.
            whole(&mut begin(&mut enc, shared.map_or(to, |s| &s.layer), Some(wgpu::Color::BLACK)), if w >= &c.size.0 && h >= &c.size.1 { &self.larger } else { &self.scale }, from, &Area { x: 0..*w as i32, y: 0..*h as i32 });
        }
        let (done, (w, h)) = c.scaled.as_ref().map_or((&c.out, (w, h)), |s| (&s.1, s.0));
        let whole = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let from = if let Some(s) = shared {
            if c.scaled.is_none() {
                enc.copy_texture_to_texture(done.texture.as_image_copy(), s.layer.texture.as_image_copy(), whole);
            }
            From::Shared(s.take())
        } else {
            enc.copy_texture_to_buffer(
            done.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &c.back[to], layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(c.row), rows_per_image: None } },
            whole,
            );
            From::Buffer(c.back[to].clone(), c.row)
        };
        let told = Arc::new(AtomicBool::new(false));
        self.fetcher.ask.as_ref()?.send(Fetch { work: enc.finish(), from, size: (w, h), told: told.clone() }).ok()?;
        self.coming.push_back(Coming { begun: std::time::Instant::now(), back: to, told });
        self.broken().is_none().then_some(())
    }

    fn shadow(&self, s: &Shadow) -> wgpu::Buffer {
        let mut u = [0u32; 72];
        u[..8].copy_from_slice(&[s.color[0] as u32, s.color[1] as u32, s.color[2] as u32, s.alpha as u32, s.at.0 as u32, s.at.1 as u32, s.grow as u32, s.weights.len().min(64) as u32]);
        u[8..].iter_mut().zip(s.weights).for_each(|(u, w)| *u = *w as u32);
        let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 288, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        self.queue.write_buffer(&b, 0, bytemuck::cast_slice(&u));
        b
    }

    fn smooth(&self, uniform: &wgpu::Buffer, l: &Layer) -> wgpu::BindGroup {
        let entries = [
            wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&l.view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
        ];
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layouts.smooth, entries: &entries })
    }

    /// What quick.wgsl takes: the weights for every second pixel, two of them in one look between the two.
    fn soft_shadow(&self, s: &Shadow) -> wgpu::Buffer {
        let w = |i: usize| s.weights.get(i).map_or(0.0, |w| *w as f32 / 32768.0);
        let mut half: Vec<f32> = (0..=s.weights.len() / 2).map(|j| w(2 * j) + 0.5 * (w(2 * j + 1) + w((2 * j).abs_diff(1)))).collect();
        let all = half[0] + 2.0 * half[1..].iter().sum::<f32>();
        half.iter_mut().for_each(|v| *v /= all.max(1e-6));
        let mut u = [0u32; 40];
        let f = |v: f32| v.to_bits();
        u[..7].copy_from_slice(&[f(s.color[0] as f32 / 255.0), f(s.color[1] as f32 / 255.0), f(s.color[2] as f32 / 255.0), f(s.alpha as f32 / 255.0), f(s.at.0 as f32), f(s.at.1 as f32), f(s.grow as u32 as f32)]);
        u[9] = f(half[0]);
        let mut n = 1;
        for (i, two) in half[1..].chunks(2).enumerate().take(7) {
            let (a, b, at) = (two[0], two.get(1).copied().unwrap_or(0.0), (2 * i + 1) as f32);
            if a + b > 0.0 {
                (u[8 + 4 * n], u[9 + 4 * n]) = (f(at + b / (a + b)), f(a + b));
                n += 1;
            }
        }
        u[7] = n as u32;
        let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 160, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        self.queue.write_buffer(&b, 0, bytemuck::cast_slice(&u));
        b
    }

    fn group(&self, layout: &wgpu::BindGroupLayout, uniform: Option<&wgpu::Buffer>, l: &Layer) -> wgpu::BindGroup {
        let mut entries = vec![wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&l.view) }];
        entries.extend(uniform.map(|u| wgpu::BindGroupEntry { binding: 0, resource: u.as_entire_binding() }));
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
    }

    fn canvas(&self, w: u32, h: u32, shown: Option<(u32, u32)>) -> Canvas {
        let new = || layer(&self.device, (w, h), 1);
        let wide = || layer(&self.device, (w + 2 * MARGIN, h + 2 * MARGIN), 1);
        let half = || layer(&self.device, ((w + 2 * MARGIN) / 2, (h + 2 * MARGIN) / 2), 1);
        let size = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        self.queue.write_buffer(&size, 0, bytemuck::cast_slice(&[w as f32, h as f32, 0.0, 0.0]));
        let out = new();
        let scaled = shown.map(|to| {
            let sizes = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            self.queue.write_buffer(&sizes, 0, bytemuck::cast_slice(&[w as f32, h as f32, to.0 as f32, to.1 as f32]));
            let from = if to.0 >= w && to.1 >= h { self.smooth(&sizes, &out) } else { self.group(&self.layouts.scale, Some(&sizes), &out) };
            (to, layer(&self.device, to, 1), from)
        });
        let (width, height) = shown.unwrap_or((w, h));
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let back = || self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * height) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Canvas { size: (w, h), out, scaled, apart: new(), mask: new(), wide: [wide(), wide()], half: [half(), half()], screen: self.group(&self.layouts.paint, Some(&size), &self.atlas), back: std::array::from_fn(|_| back()), row, shared: vec![] }
    }
}

fn boxes(device: &wgpu::Device, n: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: None, size: n * 32, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

fn layer(device: &wgpu::Device, (width, height): (u32, u32), layers: u32) -> Layer {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: layers },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(if layers > 1 { wgpu::TextureViewDimension::D2Array } else { wgpu::TextureViewDimension::D2 }), ..Default::default() });
    Layer { texture, view }
}

fn begin<'a>(enc: &'a mut wgpu::CommandEncoder, on: &Layer, clear: Option<wgpu::Color>) -> wgpu::RenderPass<'a> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &on.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}
