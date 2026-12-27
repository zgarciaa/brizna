//! Direct3D 11 backend.
//!
//! `D3D11Gpu` holds what every window shares: the device, the pipeline,
//! the font sets (one per scale in use), the R8 atlas that every set's
//! glyphs and procedural sprites come from (it grows on demand), the RGBA
//! atlas of the color glyphs (created at the first one, dropped when no
//! window is visible) and one dynamic instance buffer. `D3D11Surface` is
//! one window's
//! flip-model swapchain (2 buffers, vsync).
//!
//! A frame is one list of 36-byte instances, in order: the scene's `under`
//! layer, each pane (background runs, glyphs, decorations, cursor), the
//! `over` layer. Each of those ranges is one instanced draw with its own
//! scissor: a pane's `rect`, or for the two layers the whole surface or
//! the rect of their last `Prim::Clip`, which closes a range and opens the
//! next.

use crate::atlas::{self, Alloc, GlyphCache, GlyphEntry};
use crate::scene::{Prim, Rect, Scene};
use crate::text::{self, Acquired, CellMetrics, FontId, Text, UiMetrics};
use crate::{AtlasBytes, CursorShape, Frame, GpuPreference, Presented, RenderError, Renderer, Result, cell_flags};
use crate::{emoji, sprite};
use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, s};

static VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/quad_vs.cso"));
static PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/quad_ps.cso"));

const KIND_RECT: u32 = 0;
const KIND_GLYPH: u32 = 1;
/// An atlas mask drawn without the text contrast boost (sprites keep their
/// exact coverage).
const KIND_SPRITE: u32 = 2;
/// Rounded rect from an SDF: `uv` = (radius, border width), `color2` = the
/// border color.
const KIND_ROUNDED: u32 = 3;
/// Capsule: `uv` = (half width, diagonal). Its endpoints are the quad's
/// opposite corners inset by half width + 1 px: diagonal 0 runs from the
/// top-left to the bottom-right, 1 from the bottom-left to the top-right.
const KIND_SEGMENT: u32 = 4;
/// A color glyph from the RGBA atlas: its own colors, with the alpha of
/// `color` (the cell's opacity), never tinted.
const KIND_COLOR: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Instance {
    pos: [f32; 2],
    size: [f32; 2],
    /// Atlas corner for glyphs and sprites, SDF parameters for kinds 3–4.
    uv: [f32; 2],
    color: u32,
    color2: u32,
    kind: u32,
}

const _: () = assert!(size_of::<Instance>() == 36);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Globals {
    viewport: [f32; 2],
    atlas_size: [f32; 2],
    text_contrast: f32,
    _pad: [f32; 3],
}

impl From<windows::core::Error> for RenderError {
    fn from(e: windows::core::Error) -> Self {
        let code = e.code();
        if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
            RenderError::DeviceLost
        } else {
            RenderError::Backend(format!("{e}"))
        }
    }
}

/// Why building a frame's instances stopped.
enum Build {
    /// The atlas was cleared midway: glyph UVs pushed so far are stale and
    /// the frame must be rebuilt.
    AtlasReset,
    Failed(RenderError),
}

impl From<RenderError> for Build {
    fn from(e: RenderError) -> Self {
        Build::Failed(e)
    }
}

impl From<windows::core::Error> for Build {
    fn from(e: windows::core::Error) -> Self {
        Build::Failed(e.into())
    }
}

/// One draw: `count` instances from `start`, clipped to `clip` (a pane's
/// rect) or to the whole target.
#[derive(Clone, Copy)]
struct DrawRange {
    start: u32,
    count: u32,
    clip: Option<Rect>,
}

/// What every window shares: one per process.
pub struct D3D11Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    cbuf: ID3D11Buffer,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    /// Windows are drawn one at a time and a `WRITE_DISCARD` buffer can
    /// feed any swapchain of the device, so one buffer, sized for the
    /// largest window, serves them all.
    inst_buf: Option<ID3D11Buffer>,
    inst_cap: usize,
    atlas_tex: ID3D11Texture2D,
    atlas_srv: ID3D11ShaderResourceView,
    /// The RGBA atlas, while `cache.rgba_size()` is `Some`.
    color_tex: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    /// `font.color_emoji`.
    color_emoji: bool,
    cache: GlyphCache,
    text: Text,
    /// Scratch mask for `sprite::draw` (one cell, reused).
    sprite_buf: Vec<u8>,
    instances: Vec<Instance>,
    ranges: Vec<DrawRange>,
}

/// One window's swapchain.
pub struct D3D11Surface {
    hwnd: HWND,
    /// `None` only while `recreate_surface` replaces it.
    swapchain: Option<IDXGISwapChain1>,
    rtv: Option<ID3D11RenderTargetView>,
    width: u32,
    height: u32,
}

impl D3D11Surface {
    fn swapchain(&self) -> Result<&IDXGISwapChain1> {
        self.swapchain.as_ref().ok_or(RenderError::DeviceLost)
    }
}

fn pick_adapter(pref: GpuPreference) -> Option<IDXGIAdapter> {
    let gpu_pref = match pref {
        GpuPreference::LowPower => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        GpuPreference::HighPerformance => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        GpuPreference::System => return None,
    };
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        factory.EnumAdapterByGpuPreference::<IDXGIAdapter>(0, gpu_pref).ok()
    }
}

/// An atlas texture, `size`×`size`: R8 masks, or with `color` RGBA.
fn create_atlas(device: &ID3D11Device, size: u32, color: bool) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size,
        Height: size,
        MipLevels: 1,
        ArraySize: 1,
        Format: if color { DXGI_FORMAT_R8G8B8A8_UNORM } else { DXGI_FORMAT_R8_UNORM },
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    unsafe {
        let mut tex = None;
        device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.unwrap();
        let mut srv = None;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
        Ok((tex, srv.unwrap()))
    }
}

/// The scissor of a range: a pane's rect or a layer's clip out to whole
/// pixels, within the target.
fn scissor(clip: Option<Rect>, width: u32, height: u32) -> RECT {
    let (w, h) = (width as i32, height as i32);
    match clip {
        None => RECT { left: 0, top: 0, right: w, bottom: h },
        Some(r) => RECT {
            left: (r.x.floor() as i32).clamp(0, w),
            top: (r.y.floor() as i32).clamp(0, h),
            right: ((r.x + r.w).ceil() as i32).clamp(0, w),
            bottom: ((r.y + r.h).ceil() as i32).clamp(0, h),
        },
    }
}

/// The instance of a segment from `a` to `b`: its bounding box grown by
/// the half width plus 1 px of anti-aliasing, and which diagonal of it the
/// segment runs along.
fn segment(a: [f32; 2], b: [f32; 2], width: f32, color: u32) -> Instance {
    let hw = width / 2.0;
    let m = hw + 1.0;
    let (x0, x1) = (a[0].min(b[0]) - m, a[0].max(b[0]) + m);
    let (y0, y1) = (a[1].min(b[1]) - m, a[1].max(b[1]) + m);
    // Down-right (or flat) when x and y grow together.
    let diagonal = if (a[0] <= b[0]) == (a[1] <= b[1]) { 0.0 } else { 1.0 };
    Instance {
        pos: [x0, y0],
        size: [x1 - x0, y1 - y0],
        uv: [hw, diagonal],
        color,
        kind: KIND_SEGMENT,
        ..Default::default()
    }
}

impl D3D11Gpu {
    /// Creates the device on the adapter `gpu` asks for, with no font set
    /// yet (`Renderer::font`). No window is needed.
    pub fn new(gpu: GpuPreference) -> Result<Self> {
        let adapter = pick_adapter(gpu);
        let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        Self::with_driver(adapter.as_ref(), driver)
    }

    fn with_driver(adapter: Option<&IDXGIAdapter>, driver: D3D_DRIVER_TYPE) -> Result<Self> {
        unsafe {
            // Single-threaded device and no driver worker threads: fewer
            // threads and less driver memory, and we only touch the device
            // from the UI thread anyway.
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT
                | D3D11_CREATE_DEVICE_SINGLETHREADED
                | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
            let (mut device, mut ctx) = (None, None);
            let mut level = D3D_FEATURE_LEVEL::default();
            D3D11CreateDevice(
                adapter,
                driver,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut ctx),
            )?;
            let device: ID3D11Device = device.unwrap();
            let ctx: ID3D11DeviceContext = ctx.unwrap();

            let dxgi = device.cast::<IDXGIDevice1>()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            dxgi.SetMaximumFrameLatency(1)?;

            let mut vs = None;
            device.CreateVertexShader(VS, None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(PS, None, Some(&mut ps))?;

            let el = |name, index, format, offset| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: index,
                Format: format,
                InputSlot: 0,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            };
            let elements = [
                el(s!("POS"), 0, DXGI_FORMAT_R32G32_FLOAT, 0),
                el(s!("SIZE"), 0, DXGI_FORMAT_R32G32_FLOAT, 8),
                el(s!("UV"), 0, DXGI_FORMAT_R32G32_FLOAT, 16),
                el(s!("COLOR"), 0, DXGI_FORMAT_R8G8B8A8_UNORM, 24),
                el(s!("COLOR"), 1, DXGI_FORMAT_R8G8B8A8_UNORM, 28),
                el(s!("KIND"), 0, DXGI_FORMAT_R32_UINT, 32),
            ];
            let mut layout = None;
            device.CreateInputLayout(&elements, VS, Some(&mut layout))?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Globals>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuf = None;
            device.CreateBuffer(&cb_desc, None, Some(&mut cbuf))?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;

            let raster_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;

            let cache = GlyphCache::new();
            let (atlas_tex, atlas_srv) = create_atlas(&device, cache.size(), false)?;

            Ok(Self {
                device,
                ctx,
                factory,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                layout: layout.unwrap(),
                cbuf: cbuf.unwrap(),
                blend: blend.unwrap(),
                raster: raster.unwrap(),
                inst_buf: None,
                inst_cap: 0,
                atlas_tex,
                atlas_srv,
                color_tex: None,
                color_emoji: true,
                cache,
                text: Text::new(),
                sprite_buf: Vec::new(),
                instances: Vec::new(),
                ranges: Vec::new(),
            })
        }
    }

    /// A swapchain for `hwnd`, `width`×`height` physical px.
    pub fn create_surface(&self, hwnd: HWND, width: u32, height: u32) -> Result<D3D11Surface> {
        let mut s = D3D11Surface { hwnd, swapchain: None, rtv: None, width: width.max(1), height: height.max(1) };
        self.attach(&mut s)?;
        Ok(s)
    }

    /// Gives `surface` a new swapchain on this device (after a device
    /// loss, `surface` comes from the old one). The old swapchain goes
    /// first: a window holds at most one flip-model swapchain.
    pub fn recreate_surface(&self, surface: &mut D3D11Surface) -> Result<()> {
        surface.rtv = None;
        surface.swapchain = None;
        self.attach(surface)
    }

    fn attach(&self, s: &mut D3D11Surface) -> Result<()> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: s.width,
            Height: s.height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        unsafe {
            s.swapchain = Some(self.factory.CreateSwapChainForHwnd(&self.device, s.hwnd, &desc, None, None)?);
            let _ = self.factory.MakeWindowAssociation(s.hwnd, DXGI_MWA_NO_ALT_ENTER);
        }
        self.create_rtv(s)
    }

    fn create_rtv(&self, s: &mut D3D11Surface) -> Result<()> {
        unsafe {
            let back: ID3D11Texture2D = s.swapchain()?.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            s.rtv = rtv;
        }
        Ok(())
    }

    /// Looks up a glyph of font set `set`, rasterizing (or drawing, for
    /// `text::SPRITE`) and uploading it on a miss. `span` is the cells (UI
    /// advances) a fallback glyph is fitted into.
    fn glyph(&mut self, ch: u32, font: u8, set: FontId, span: u32) -> std::result::Result<GlyphEntry, Build> {
        let si = set.index();
        if let Some(e) = self.cache.get(ch, font, si) {
            return Ok(e);
        }
        brizna_trace::span!("glyph miss");
        let c = char::from_u32(ch).unwrap_or('\u{fffd}');
        let m = self.text.metrics(set);
        // Size and placement: `left` to the right of the pen, `top` above
        // the baseline.
        let placed = if font == text::SPRITE {
            sprite::draw(ch, &m, &mut self.sprite_buf).map(|s| (s.w, s.h, 0, m.baseline as i32 - s.y as i32, false))
        } else {
            self.text.rasterize(set, font, c, span).map(|r| (r.w, r.h, r.left, r.top, r.color))
        };
        let Some((w, h, left, top, color)) = placed.filter(|&(w, h, ..)| w > 0 && h > 0) else {
            let empty = GlyphEntry::default();
            self.cache.insert(ch, font, si, empty);
            return Ok(empty);
        };
        if color && self.color_tex.is_none() {
            self.color_tex = Some(create_atlas(&self.device, atlas::RGBA_INITIAL_SIZE, true)?);
            self.cache.open_rgba();
        }
        let (x, y) = loop {
            match self.cache.allocate(w, h, color) {
                Alloc::At(x, y) => break (x, y),
                Alloc::Grow(n) => self.grow_atlas(n, color)?,
                Alloc::Full => {
                    self.cache.clear();
                    return Err(Build::AtlasReset);
                }
            }
        };
        // `grow_atlas` touches neither mask.
        let data = if font == text::SPRITE { &self.sprite_buf[..] } else { self.text.mask() };
        let tex = match &self.color_tex {
            Some((tex, _)) if color => tex,
            _ => &self.atlas_tex,
        };
        let pitch = if color { 4 * w } else { w };
        let dst =
            D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: x as u32 + w, bottom: y as u32 + h, back: 1 };
        unsafe {
            self.ctx.UpdateSubresource(tex, 0, Some(&dst), data.as_ptr().cast(), pitch, 0);
        }
        let e = GlyphEntry { x, y, w: w as u16, h: h as u16, left: left as i16, top: top as i16, color };
        self.cache.insert(ch, font, si, e);
        Ok(e)
    }

    /// Replaces an atlas texture (the RGBA one with `color`) with one of
    /// `new_size` holding what it held.
    fn grow_atlas(&mut self, new_size: u32, color: bool) -> Result<()> {
        let (tex, srv) = create_atlas(&self.device, new_size, color)?;
        let old = match &mut self.color_tex {
            Some(c) if color => c,
            _ => {
                unsafe { self.ctx.CopySubresourceRegion(&tex, 0, 0, 0, 0, &self.atlas_tex, 0, None) };
                self.atlas_tex = tex;
                self.atlas_srv = srv;
                self.cache.grow(new_size, false);
                return Ok(());
            }
        };
        unsafe { self.ctx.CopySubresourceRegion(&tex, 0, 0, 0, 0, &old.0, 0, None) };
        *old = (tex, srv);
        self.cache.grow(new_size, true);
        Ok(())
    }

    /// Closes the RGBA atlas: its texture and every color glyph go.
    fn drop_color_atlas(&mut self) {
        if self.color_tex.take().is_some() {
            self.cache.drop_color();
        }
    }

    /// Closes the range that started where the last one ended.
    fn end_range(&mut self, clip: Option<Rect>) {
        let start = self.ranges.last().map_or(0, |r| r.start + r.count);
        let count = self.instances.len() as u32 - start;
        if count > 0 {
            self.ranges.push(DrawRange { start, count, clip });
        }
    }

    fn build<'f, I>(&mut self, scene: &Scene, panes: I) -> std::result::Result<(), Build>
    where
        I: Iterator<Item = &'f Frame>,
    {
        self.instances.clear();
        self.ranges.clear();
        self.push_prims(scene, &scene.under)?;
        for frame in panes {
            self.push_pane(frame, scene.clear, scene.font)?;
            self.end_range(Some(frame.rect));
        }
        self.push_prims(scene, &scene.over)?;
        Ok(())
    }

    /// Pushes a layer and closes its ranges: one per `Prim::Clip`, each
    /// with the clip in force since it.
    fn push_prims(&mut self, scene: &Scene, prims: &[Prim]) -> std::result::Result<(), Build> {
        let mut clip = None;
        for p in prims {
            match *p {
                Prim::Clip(c) => {
                    self.end_range(clip);
                    clip = c;
                }
                Prim::Rect { rect, color } => self.instances.push(Instance {
                    pos: [rect.x, rect.y],
                    size: [rect.w, rect.h],
                    color,
                    kind: KIND_RECT,
                    ..Default::default()
                }),
                Prim::Rounded { rect, radius, fill, border, border_width } => self.instances.push(Instance {
                    pos: [rect.x, rect.y],
                    size: [rect.w, rect.h],
                    uv: [radius, border_width],
                    color: fill,
                    color2: border,
                    kind: KIND_ROUNDED,
                }),
                Prim::Segment { a, b, width, color } => self.instances.push(segment(a, b, width, color)),
                Prim::Text { x, y, max_width, color, bold, ref range } => {
                    let um = self.text.ui_metrics(scene.font);
                    let s = scene.text_of(range);
                    let max_cols = (max_width / um.advance as f32).floor().max(0.0) as usize;
                    let (n, ellipsis) = text::fit(s, max_cols);
                    let text_font = if bold { text::UI_BOLD } else { text::UI_REGULAR };
                    let (x, baseline) = (x.round(), y.round() + um.baseline as f32);
                    let chars = s.chars().filter(|c| !c.is_control()).take(n).chain(ellipsis.then_some(text::ELLIPSIS));
                    let mut col = 0;
                    for c in chars {
                        let span = text::cols(c) as u32;
                        let emoji = self.color_emoji && emoji::wants_color(c as u32, 0);
                        let font = if emoji { text::UI_EMOJI } else { text_font };
                        let g = self.glyph(c as u32, font, scene.font, span)?;
                        let pen = x + (col * um.advance) as f32;
                        col += span;
                        if g.w > 0 {
                            self.instances.push(Instance {
                                pos: [pen + g.left as f32, baseline - g.top as f32],
                                size: [g.w as f32, g.h as f32],
                                uv: [g.x as f32, g.y as f32],
                                color,
                                kind: if g.color { KIND_COLOR } else { KIND_GLYPH },
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }
        self.end_range(clip);
        Ok(())
    }

    fn push_pane(&mut self, frame: &Frame, clear: u32, set: FontId) -> std::result::Result<(), Build> {
        let m = self.text.metrics(set);
        let (cw, chh) = (m.width as f32, m.height as f32);
        let px = frame.rect.x + frame.padding[0];
        let py = frame.rect.y + frame.padding[1];
        let cols = frame.cols;

        if frame.default_bg != clear {
            let r = frame.rect;
            self.instances.push(Instance {
                pos: [r.x, r.y],
                size: [r.w, r.h],
                color: frame.default_bg,
                kind: KIND_RECT,
                ..Default::default()
            });
        }

        // Backgrounds, merged into horizontal runs.
        for r in 0..frame.rows {
            let row = &frame.cells[r * cols..(r + 1) * cols];
            let y = py + r as f32 * chh;
            let mut c = 0;
            while c < cols {
                let bg = row[c].bg;
                let start = c;
                while c < cols && row[c].bg == bg {
                    c += 1;
                }
                if bg != frame.default_bg {
                    self.instances.push(Instance {
                        pos: [px + start as f32 * cw, y],
                        size: [(c - start) as f32 * cw, chh],
                        color: bg,
                        kind: KIND_RECT,
                        ..Default::default()
                    });
                }
            }
        }

        // Cursor block goes under the text; the glyph on top is recolored.
        let block =
            frame.cursor.filter(|cur| cur.shape == CursorShape::Block && cur.row < frame.rows && cur.col < cols);
        if let Some(cur) = block {
            let wide = frame.cells[cur.row * cols + cur.col].flags & cell_flags::WIDE != 0;
            self.instances.push(Instance {
                pos: [px + cur.col as f32 * cw, py + cur.row as f32 * chh],
                size: [cw * if wide { 2.0 } else { 1.0 }, chh],
                color: cur.color,
                kind: KIND_RECT,
                ..Default::default()
            });
        }

        // Glyphs and decorations.
        for r in 0..frame.rows {
            let y = py + r as f32 * chh;
            for c in 0..cols {
                let cell = frame.cells[r * cols + c];
                if cell.flags & cell_flags::SPACER != 0 {
                    continue;
                }
                let x = px + c as f32 * cw;
                let span = if cell.flags & cell_flags::WIDE != 0 { 2.0 } else { 1.0 };
                let under_cursor = block.is_some_and(|cur| cur.row == r && cur.col == c);
                let fg = if under_cursor { block.unwrap().text_color } else { cell.fg };
                if cell.ch != 0 {
                    let is_sprite = sprite::covers(cell.ch);
                    let is_emoji = !is_sprite && self.color_emoji && emoji::wants_color(cell.ch, cell.flags);
                    let font = match (cell.flags & cell_flags::BOLD != 0, cell.flags & cell_flags::ITALIC != 0) {
                        _ if is_sprite => text::SPRITE,
                        _ if is_emoji => text::EMOJI,
                        (false, false) => text::REGULAR,
                        (true, false) => text::BOLD,
                        (false, true) => text::ITALIC,
                        (true, true) => text::BOLD_ITALIC,
                    };
                    let g = self.glyph(cell.ch, font, set, span as u32)?;
                    if g.w > 0 {
                        self.instances.push(Instance {
                            pos: [x + g.left as f32, y + m.baseline as f32 - g.top as f32],
                            size: [g.w as f32, g.h as f32],
                            uv: [g.x as f32, g.y as f32],
                            color: fg,
                            kind: match () {
                                _ if g.color => KIND_COLOR,
                                _ if is_sprite => KIND_SPRITE,
                                _ => KIND_GLYPH,
                            },
                            ..Default::default()
                        });
                    }
                }
                // Under a block cursor every decoration takes its text color.
                let ul = if under_cursor { fg } else { cell.ul };
                let t = m.underline_thickness as f32;
                let deco = |yy: f32, color: u32| Instance {
                    pos: [x, y + yy],
                    size: [cw * span, t],
                    color,
                    kind: KIND_RECT,
                    ..Default::default()
                };
                if cell.flags & cell_flags::UNDERLINE != 0 {
                    self.instances.push(deco(m.underline_pos as f32, ul));
                }
                if cell.flags & cell_flags::DOUBLE_UNDERLINE != 0 {
                    let y0 = (m.underline_pos as f32 - t).max(0.0);
                    self.instances.push(deco(y0, ul));
                    self.instances.push(deco((y0 + 2.0 * t).min(chh - t), ul));
                }
                let styled = match cell.flags & (cell_flags::CURLY | cell_flags::DOTTED | cell_flags::DASHED) {
                    0 => None,
                    f if f & cell_flags::CURLY != 0 => Some(sprite::CURLY),
                    f if f & cell_flags::DOTTED != 0 => Some(sprite::DOTTED),
                    _ => Some(sprite::DASHED),
                };
                if let Some(code) = styled {
                    let g = self.glyph(code, text::SPRITE, set, 1)?;
                    // One sprite per cell, so a wide char gets two.
                    for i in 0..span as usize {
                        if g.w > 0 {
                            self.instances.push(Instance {
                                pos: [x + i as f32 * cw, y + m.baseline as f32 - g.top as f32],
                                size: [g.w as f32, g.h as f32],
                                uv: [g.x as f32, g.y as f32],
                                color: ul,
                                kind: KIND_SPRITE,
                                ..Default::default()
                            });
                        }
                    }
                }
                if cell.flags & cell_flags::STRIKE != 0 {
                    self.instances.push(deco(m.strike_pos as f32, fg));
                }
            }
        }

        // Non-block cursors go on top.
        if let Some(cur) = frame.cursor.filter(|c| c.row < frame.rows && c.col < cols) {
            let x = px + cur.col as f32 * cw;
            let y = py + cur.row as f32 * chh;
            let rect = |pos: [f32; 2], size: [f32; 2]| Instance {
                pos,
                size,
                color: cur.color,
                kind: KIND_RECT,
                ..Default::default()
            };
            let thin = (cw * 0.12).round().max(1.0);
            match cur.shape {
                CursorShape::Block => {}
                CursorShape::Bar => self.instances.push(rect([x, y], [thin, chh])),
                CursorShape::Underline => self.instances.push(rect([x, y + chh - thin], [cw, thin])),
                CursorShape::HollowBlock => {
                    let o = 1.0f32;
                    self.instances.push(rect([x, y], [cw, o]));
                    self.instances.push(rect([x, y + chh - o], [cw, o]));
                    self.instances.push(rect([x, y], [o, chh]));
                    self.instances.push(rect([x + cw - o, y], [o, chh]));
                }
            }
        }
        Ok(())
    }

    fn upload_instances(&mut self) -> Result<()> {
        let n = self.instances.len();
        if n > self.inst_cap || self.inst_buf.is_none() {
            let cap = n.next_power_of_two().max(1024);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: (cap * size_of::<Instance>()) as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut buf = None;
            unsafe { self.device.CreateBuffer(&desc, None, Some(&mut buf))? };
            self.inst_buf = buf;
            self.inst_cap = cap;
        }
        if n == 0 {
            return Ok(());
        }
        let buf = self.inst_buf.as_ref().unwrap();
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(self.instances.as_ptr(), mapped.pData.cast::<Instance>(), n);
            self.ctx.Unmap(buf, 0);
        }
        Ok(())
    }

    /// Builds, uploads and draws a frame into `rtv` (`width`×`height`),
    /// without presenting.
    fn draw_scene<'f, I>(
        &mut self,
        rtv: &ID3D11RenderTargetView,
        width: u32,
        height: u32,
        scene: &Scene,
        panes: I,
    ) -> Result<()>
    where
        I: Iterator<Item = &'f Frame> + Clone,
    {
        match self.build(scene, panes.clone()) {
            Ok(()) => {}
            Err(Build::Failed(e)) => return Err(e),
            // The atlas was full (or held dead glyphs) and got cleared:
            // rebuild once with a fresh atlas, which can still grow.
            Err(Build::AtlasReset) => match self.build(scene, panes) {
                Ok(()) => {}
                Err(Build::Failed(e)) => return Err(e),
                Err(Build::AtlasReset) => {
                    return Err(RenderError::Backend("glyph atlas too small for one frame".into()));
                }
            },
        }
        self.upload_instances()?;

        let size = self.cache.size() as f32;
        let globals = Globals {
            viewport: [width as f32, height as f32],
            atlas_size: [size, size],
            text_contrast: scene.text_contrast,
            _pad: [0.0; 3],
        };
        let ctx = &self.ctx;
        unsafe {
            ctx.UpdateSubresource(&self.cbuf, 0, None, std::ptr::from_ref(&globals).cast(), 0, 0);
            let c = scene.clear;
            let bg = [(c & 0xff) as f32, ((c >> 8) & 0xff) as f32, ((c >> 16) & 0xff) as f32, 255.0].map(|c| c / 255.0);
            ctx.ClearRenderTargetView(rtv, &bg);

            // Rebind everything each frame: cheap, and `trim()` clears state.
            let stride = size_of::<Instance>() as u32;
            let offset = 0u32;
            ctx.IASetInputLayout(&self.layout);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.IASetVertexBuffers(0, 1, Some(&self.inst_buf), Some(&stride), Some(&offset));
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            let color_srv = self.color_tex.as_ref().map(|(_, srv)| srv.clone());
            ctx.PSSetShaderResources(0, Some(&[Some(self.atlas_srv.clone()), color_srv]));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            for r in &self.ranges {
                ctx.RSSetScissorRects(Some(&[scissor(r.clip, width, height)]));
                ctx.DrawInstanced(4, r.count, 0, r.start);
            }
        }
        Ok(())
    }
}

impl Renderer for D3D11Gpu {
    type Surface = D3D11Surface;

    fn font(&mut self, px: f32, line_height: f32, ui_px: f32) -> Result<FontId> {
        let (id, how) = self.text.acquire(px, line_height, ui_px);
        if how == Acquired::Nearest {
            eprintln!(
                "font: {} sizes in use already; {px} px draws with the {} px set",
                text::MAX_SETS,
                self.text.px(id)
            );
        }
        Ok(id)
    }

    fn release_font(&mut self, id: FontId) {
        if self.text.release(id) {
            self.cache.remove_set(id.index());
            // Larger text needs a fraction of the instances of a small one:
            // the next frame makes room for its own.
            self.instances = Vec::new();
            self.inst_buf = None;
            self.inst_cap = 0;
            // A scale change: the color glyphs at the old size are dead
            // space, and the live sets draw theirs again on demand.
            self.drop_color_atlas();
        }
    }

    fn set_fallback(&mut self, families: &[String]) {
        if self.text.set_fallback(families) {
            // Glyphs another family drew must be looked up again.
            self.cache.clear();
        }
    }

    fn set_color_emoji(&mut self, on: bool) {
        self.color_emoji = on;
        if !on {
            self.drop_color_atlas();
        }
    }

    fn cell_metrics(&self, id: FontId) -> CellMetrics {
        self.text.metrics(id)
    }

    fn ui_metrics(&self, id: FontId) -> UiMetrics {
        self.text.ui_metrics(id)
    }

    fn resize(&mut self, s: &mut D3D11Surface, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || (width == s.width && height == s.height) {
            return Ok(());
        }
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            s.rtv = None;
            s.swapchain()?.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        s.width = width;
        s.height = height;
        self.create_rtv(s)
    }

    fn draw<'f, I>(&mut self, s: &mut D3D11Surface, scene: &Scene, panes: I) -> Result<()>
    where
        I: Iterator<Item = &'f Frame> + Clone,
    {
        brizna_trace::span!("draw");
        if s.rtv.is_none() {
            self.create_rtv(s)?;
        }
        let rtv = s.rtv.as_ref().unwrap();
        self.draw_scene(rtv, s.width, s.height, scene, panes)?;
        brizna_trace::plot!("atlas r8 KiB", self.atlas_bytes().r8 / 1024);
        Ok(())
    }

    fn present(&mut self, s: &mut D3D11Surface) -> Result<Presented> {
        brizna_trace::span!("present");
        unsafe { presented(s.swapchain()?.Present(1, DXGI_PRESENT(0))) }
    }

    fn probe(&mut self, s: &mut D3D11Surface) -> Result<Presented> {
        // Draws nothing: only reports whether a present would be seen.
        unsafe { presented(s.swapchain()?.Present(0, DXGI_PRESENT_TEST)) }
    }

    fn drop_surface(&mut self, s: D3D11Surface) {
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.ClearState();
            drop(s);
            // Without a flush the driver keeps the back buffers until the
            // next frame of another window, or forever.
            self.ctx.Flush();
        }
    }

    fn trim_surface(&mut self, s: &mut D3D11Surface) {
        unsafe {
            // Every reference to the back buffers must go before
            // `ResizeBuffers`: our RTV and the one bound to the context.
            self.ctx.OMSetRenderTargets(None, None);
            s.rtv = None;
            self.ctx.ClearState();
            let Some(sc) = &s.swapchain else { return };
            match sc.ResizeBuffers(0, 1, 1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)) {
                // `resize` back to the window size recreates the RTV.
                Ok(()) => (s.width, s.height) = (1, 1),
                Err(e) => eprintln!("trim: shrink swapchain: {e}"),
            }
        }
    }

    fn trim(&mut self) {
        self.inst_buf = None;
        self.inst_cap = 0;
        self.instances = Vec::new();
        self.ranges = Vec::new();
        // No window shows the color glyphs: the RGBA atlas goes whole.
        self.drop_color_atlas();
        unsafe {
            self.ctx.ClearState();
            if self.cache.size() > atlas::INITIAL_SIZE {
                match create_atlas(&self.device, atlas::INITIAL_SIZE, false) {
                    Ok((tex, srv)) => {
                        self.atlas_tex = tex;
                        self.atlas_srv = srv;
                        self.cache.reset();
                    }
                    Err(e) => eprintln!("trim: shrink atlas: {e}"),
                }
            } else if self.cache.stale() {
                // Same size: the texture stays, the space of a removed
                // set's glyphs comes back.
                self.cache.reset();
            }
            self.ctx.Flush();
            if let Ok(d) = self.device.cast::<IDXGIDevice3>() {
                d.Trim();
            }
        }
    }

    fn atlas_bytes(&self) -> AtlasBytes {
        let side = self.cache.size() as usize;
        let rgba = self.cache.rgba_size().map_or(0, |s| s as usize * s as usize * 4);
        AtlasBytes { r8: side * side, rgba }
    }
}

/// `Present` result: failures are errors, `DXGI_STATUS_OCCLUDED` (a success
/// code) means nothing was seen.
fn presented(hr: windows::core::HRESULT) -> Result<Presented> {
    hr.ok()?;
    Ok(if hr == DXGI_STATUS_OCCLUDED { Presented::Occluded } else { Presented::Shown })
}

#[cfg(test)]
mod tests {
    //! Draws on WARP, the software rasterizer every Windows install has,
    //! into an offscreen texture, and checks the pixels.

    use super::*;
    use crate::FrameCell;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;

    const W: u32 = 64;
    const H: u32 = 64;

    /// Packed RGBA, as `brizna_theme::Rgba`.
    const fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
        u32::from_le_bytes([r, g, b, a])
    }
    const BLACK: u32 = rgba(0, 0, 0, 255);
    const WHITE: u32 = rgba(255, 255, 255, 255);
    const RED: u32 = rgba(255, 0, 0, 255);
    const GREEN: u32 = rgba(0, 255, 0, 255);

    struct Image(Vec<u8>);

    impl Image {
        /// The pixel at (x, y) as packed RGBA.
        fn at(&self, x: u32, y: u32) -> u32 {
            let i = ((y * W + x) * 4) as usize;
            let [b, g, r, a] = [self.0[i], self.0[i + 1], self.0[i + 2], self.0[i + 3]];
            rgba(r, g, b, a)
        }
        /// Red channel: the coverage of a white shape on black.
        fn red(&self, x: u32, y: u32) -> u8 {
            self.at(x, y).to_le_bytes()[0]
        }
    }

    /// A WARP device with one font set (`FontId::default()`, the one a
    /// default `Scene` draws with).
    fn warp() -> D3D11Gpu {
        let mut gpu = D3D11Gpu::with_driver(None, D3D_DRIVER_TYPE_WARP).expect("WARP device");
        let f = gpu.font(17.0, 1.2, 13.0).unwrap();
        assert_eq!(f, FontId::default());
        gpu
    }

    fn draw<'f>(gpu: &mut D3D11Gpu, scene: &Scene, panes: impl Iterator<Item = &'f Frame> + Clone) -> Image {
        let t = Target::new(gpu);
        t.draw(gpu, scene, panes)
    }

    /// An offscreen `W`x`H` render target.
    struct Target {
        tex: ID3D11Texture2D,
        rtv: ID3D11RenderTargetView,
    }

    impl Target {
        fn new(gpu: &D3D11Gpu) -> Self {
            unsafe {
                let desc = target_desc();
                let mut tex = None;
                gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap();
                let tex = tex.unwrap();
                let mut rtv = None;
                gpu.device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).unwrap();
                Self { tex, rtv: rtv.unwrap() }
            }
        }

        fn draw<'f>(&self, gpu: &mut D3D11Gpu, scene: &Scene, panes: impl Iterator<Item = &'f Frame> + Clone) -> Image {
            gpu.draw_scene(&self.rtv, W, H, scene, panes).unwrap();
            read_back(gpu, &self.tex)
        }
    }

    fn target_desc() -> D3D11_TEXTURE2D_DESC {
        D3D11_TEXTURE2D_DESC {
            Width: W,
            Height: H,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        }
    }

    fn read_back(gpu: &D3D11Gpu, tex: &ID3D11Texture2D) -> Image {
        unsafe {
            let desc = target_desc();
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc
            };
            let mut staging = None;
            gpu.device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            gpu.ctx.CopyResource(&staging, tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            let mut px = Vec::with_capacity((W * H * 4) as usize);
            for y in 0..H as usize {
                let row = std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    (W * 4) as usize,
                );
                px.extend_from_slice(row);
            }
            gpu.ctx.Unmap(&staging, 0);
            Image(px)
        }
    }

    fn scene_with(over: Vec<Prim>) -> Scene {
        Scene { clear: BLACK, over, ..Default::default() }
    }

    fn rounded(rect: Rect, radius: f32, fill: u32, border: u32, border_width: f32) -> Prim {
        Prim::Rounded { rect, radius, fill, border, border_width }
    }

    #[test]
    fn instance_is_36_bytes() {
        assert_eq!(size_of::<Instance>(), 36);
    }

    #[test]
    fn rounded_rect_fill_edges_and_corners() {
        let mut gpu = warp();
        let img = draw(
            &mut gpu,
            &scene_with(vec![rounded(Rect::new(8.0, 8.0, 48.0, 32.0), 8.0, WHITE, 0, 0.0)]),
            std::iter::empty(),
        );
        assert_eq!(img.at(32, 24), WHITE, "interior");
        // Whole-pixel straight edges: fully covered, and nothing outside.
        for (x, y) in [(8, 24), (55, 24), (32, 8), (32, 39)] {
            assert_eq!(img.at(x, y), WHITE, "edge pixel ({x}, {y})");
        }
        for (x, y) in [(7, 24), (56, 24), (32, 7), (32, 40), (2, 2), (60, 60)] {
            assert_eq!(img.at(x, y), BLACK, "outside ({x}, {y})");
        }
        // The corners are cut, with some partial coverage on the arc.
        for (x, y) in [(8, 8), (55, 8), (8, 39), (55, 39)] {
            assert_eq!(img.at(x, y), BLACK, "corner ({x}, {y})");
        }
        let partial = (8..16)
            .flat_map(|x| (8..16).map(move |y| (x, y)))
            .filter(|&(x, y)| (1..255).contains(&img.red(x, y)))
            .count();
        assert!(partial >= 4, "{partial} anti-aliased pixels on the arc");
        // Symmetric: the arc is the same in every corner.
        for d in 0..8 {
            assert_eq!(img.red(8 + d, 10), img.red(55 - d, 37), "corner symmetry at {d}");
        }
    }

    #[test]
    fn rounded_rect_border_and_outline() {
        let mut gpu = warp();
        let scene = scene_with(vec![
            rounded(Rect::new(4.0, 4.0, 24.0, 24.0), 0.0, RED, WHITE, 2.0),
            rounded(Rect::new(36.0, 4.0, 24.0, 24.0), 6.0, 0, WHITE, 1.0),
        ]);
        let img = draw(&mut gpu, &scene, std::iter::empty());
        // The border is exactly 2 px at the edge midpoints, inside the rect.
        for (x, y) in [(4, 16), (5, 16), (27, 16), (26, 16), (16, 4), (16, 5), (16, 27), (16, 26)] {
            assert_eq!(img.at(x, y), WHITE, "border ({x}, {y})");
        }
        for (x, y) in [(6, 16), (25, 16), (16, 6), (16, 25), (16, 16)] {
            assert_eq!(img.at(x, y), RED, "fill ({x}, {y})");
        }
        assert_eq!(img.at(3, 16), BLACK);
        // Outline: 1 px ring, clear inside.
        assert_eq!(img.at(36, 16), WHITE);
        assert_eq!(img.at(37, 16), BLACK);
        assert_eq!(img.at(48, 16), BLACK, "outline center");
        assert_eq!(img.at(48, 4), WHITE);
        assert_eq!(img.at(48, 5), BLACK);
    }

    #[test]
    fn horizontal_segment_covers_its_rows() {
        let mut gpu = warp();
        let seg = Prim::Segment { a: [10.0, 20.0], b: [50.0, 20.0], width: 2.0, color: WHITE };
        let img = draw(&mut gpu, &scene_with(vec![seg]), std::iter::empty());
        for x in [10, 30, 49] {
            assert_eq!(img.at(x, 19), WHITE, "row 19 at {x}");
            assert_eq!(img.at(x, 20), WHITE, "row 20 at {x}");
            assert_eq!(img.at(x, 18), BLACK, "row 18 at {x}");
            assert_eq!(img.at(x, 21), BLACK, "row 21 at {x}");
        }
        // Round caps: nothing past an end by more than the half width + 1 px.
        for y in 17..23 {
            assert_eq!(img.at(7, y), BLACK);
            assert_eq!(img.at(52, y), BLACK);
        }
    }

    #[test]
    fn vertical_segment_covers_its_columns() {
        let mut gpu = warp();
        let seg = Prim::Segment { a: [20.0, 50.0], b: [20.0, 10.0], width: 1.0, color: WHITE };
        let img = draw(&mut gpu, &scene_with(vec![seg]), std::iter::empty());
        // A 1 px line centered on a pixel edge covers two columns by half.
        for y in [12, 30, 48] {
            let (l, r) = (img.red(19, y), img.red(20, y));
            assert!(l.abs_diff(r) <= 1 && (126..=129).contains(&l), "row {y}: {l} {r}");
            assert_eq!(img.at(18, y), BLACK);
            assert_eq!(img.at(21, y), BLACK);
        }
    }

    #[test]
    fn diagonal_segments_are_symmetric() {
        let mut gpu = warp();
        let down = Prim::Segment { a: [10.0, 10.0], b: [50.0, 50.0], width: 2.0, color: WHITE };
        // The mirror image of `down` (pixel row y ↔ H − 1 − y is y ↔ 64 − y).
        let up = Prim::Segment { a: [10.0, 54.0], b: [50.0, 14.0], width: 2.0, color: WHITE };
        let d = draw(&mut gpu, &scene_with(vec![down]), std::iter::empty());
        let u = draw(&mut gpu, &scene_with(vec![up]), std::iter::empty());
        let mut ink = 0;
        for x in 0..W {
            for y in 0..H {
                // Symmetric about its own axis (x = y)...
                assert!(d.red(x, y).abs_diff(d.red(y, x)) <= 1, "({x}, {y})");
                // ...and the other diagonal is its mirror image.
                assert!(d.red(x, y).abs_diff(u.red(x, H - 1 - y)) <= 1, "mirror ({x}, {y})");
                ink += (d.red(x, y) > 0) as u32;
            }
        }
        assert!(ink > 100, "{ink} pixels drawn");
        assert_eq!(d.at(30, 30), WHITE, "on the axis");
        assert_eq!(d.at(30, 36), BLACK, "off the axis");
    }

    fn pane(rect: Rect, cols: usize, rows: usize, default_bg: u32, bg: u32) -> Frame {
        let mut f = Frame { default_bg, rect, ..Default::default() };
        f.resize(cols, rows);
        for c in &mut f.cells {
            *c = FrameCell { fg: WHITE, bg, ..Default::default() };
        }
        f
    }

    #[test]
    fn panes_are_clipped_to_their_rect_and_layers_are_not() {
        let mut gpu = warp();
        let cw = gpu.cell_metrics(FontId::default()).width;
        // Red cells run past the pane's right edge at x = 32.
        let cols = (W / cw + 1) as usize;
        let left = pane(Rect::new(0.0, 0.0, 32.0, 64.0), cols, 2, BLACK, RED);
        let line = Prim::Rect { rect: Rect::new(0.0, 56.0, 64.0, 4.0), color: GREEN };
        let img = draw(&mut gpu, &scene_with(vec![line]), std::iter::once(&left));
        assert_eq!(img.at(2, 2), RED);
        assert_eq!(img.at(31, 2), RED);
        for x in 32..W {
            for y in 0..50 {
                assert_eq!(img.at(x, y), BLACK, "outside the pane ({x}, {y})");
            }
        }
        assert_eq!(img.at(40, 57), GREEN, "the over layer is not clipped");
    }

    #[test]
    fn each_pane_fills_its_rect() {
        let mut gpu = warp();
        let a = pane(Rect::new(0.0, 0.0, 32.0, 64.0), 0, 0, RED, RED);
        let b = pane(Rect::new(32.0, 0.0, 32.0, 64.0), 0, 0, GREEN, GREEN);
        let under = Prim::Rect { rect: Rect::new(0.0, 0.0, 64.0, 8.0), color: WHITE };
        let scene = Scene { clear: BLACK, under: vec![under], ..Default::default() };
        let img = draw(&mut gpu, &scene, [&a, &b].into_iter());
        assert_eq!(img.at(10, 30), RED);
        assert_eq!(img.at(50, 30), GREEN);
        // `under` is drawn first, so the panes cover it.
        assert_eq!(img.at(10, 2), RED);
        // A pane on the scene's clear color draws no fill.
        let c = pane(Rect::new(0.0, 0.0, 64.0, 64.0), 0, 0, BLACK, BLACK);
        let img = draw(&mut gpu, &scene, std::iter::once(&c));
        assert_eq!(img.at(10, 2), WHITE);
        assert_eq!(img.at(10, 30), BLACK);
    }

    #[test]
    fn ui_text_is_cut_at_its_width() {
        let mut gpu = warp();
        let adv = gpu.ui_metrics(FontId::default()).advance;
        let mut scene = scene_with(Vec::new());
        // Room for 4 advances: 3 chars and the ellipsis.
        let t = scene.text("WWWWWWWWWW", 2.0, 2.0, (4 * adv) as f32 + 0.5, WHITE, false);
        scene.over.push(t);
        let full = scene.text("WWWW", 2.0, 30.0, (4 * adv) as f32, WHITE, true);
        scene.over.push(full);
        let img = draw(&mut gpu, &scene, std::iter::empty());
        let ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
            (x0..x1).flat_map(|x| (y0..y1).map(move |y| (x, y))).filter(|&(x, y)| img.red(x, y) > 0).count()
        };
        let right = 2 + 4 * adv;
        assert!(ink(2, right, 2, 26) > 0);
        assert_eq!(ink(right + 1, W, 2, 26), 0, "nothing past the max width");
        // The 4th advance holds the ellipsis: ink only in its lower half.
        let cell4 = 2 + 3 * adv;
        let um = gpu.ui_metrics(FontId::default());
        assert!(ink(cell4, cell4 + adv, 2 + um.baseline - 3, 2 + um.baseline + 1) > 0);
        assert_eq!(ink(cell4, cell4 + adv, 2, 2 + um.baseline / 2), 0, "the 4th char is an ellipsis");
        // A string that fits is not cut: the 4th W reaches the top.
        assert!(ink(cell4, cell4 + adv, 30, 30 + um.baseline / 2) > 0);
    }

    #[test]
    fn clip_cuts_the_primitives_after_it() {
        let mut gpu = warp();
        // A rect from x = 8 to 40 clipped to x < 24, then one after the clip
        // ends, which is drawn whole.
        let clip = Rect::new(8.0, 0.0, 16.0, 32.0);
        let over = vec![
            Prim::Clip(Some(clip)),
            Prim::Rect { rect: Rect::new(8.0, 4.0, 32.0, 8.0), color: RED },
            rounded(Rect::new(16.0, 16.0, 32.0, 8.0), 4.0, GREEN, 0, 0.0),
            Prim::Clip(None),
            Prim::Rect { rect: Rect::new(8.0, 40.0, 48.0, 8.0), color: WHITE },
        ];
        let img = draw(&mut gpu, &scene_with(over), std::iter::empty());
        assert_eq!(img.at(8, 6), RED);
        assert_eq!(img.at(23, 6), RED);
        for x in 24..W {
            for y in 0..32 {
                assert_eq!(img.at(x, y), BLACK, "outside the clip ({x}, {y})");
            }
        }
        // The rounded rect is cut at the clip's edge, not at its own corner.
        assert_eq!(img.at(23, 20), GREEN);
        assert_eq!(img.at(8, 44), WHITE);
        assert_eq!(img.at(55, 44), WHITE, "after `Clip(None)` nothing is clipped");
    }

    #[test]
    fn clip_is_per_layer() {
        let mut gpu = warp();
        // A clip left open in `under` does not reach the panes or `over`.
        let under = vec![
            Prim::Clip(Some(Rect::new(0.0, 0.0, 16.0, 64.0))),
            Prim::Rect { rect: Rect::new(0.0, 0.0, 64.0, 8.0), color: RED },
        ];
        let over = vec![Prim::Rect { rect: Rect::new(0.0, 32.0, 64.0, 8.0), color: GREEN }];
        let scene = Scene { clear: BLACK, under, over, ..Default::default() };
        let a = pane(Rect::new(32.0, 48.0, 32.0, 16.0), 0, 0, WHITE, WHITE);
        let img = draw(&mut gpu, &scene, std::iter::once(&a));
        assert_eq!(img.at(15, 4), RED);
        assert_eq!(img.at(16, 4), BLACK);
        assert_eq!(img.at(63, 36), GREEN);
        assert_eq!(img.at(63, 56), WHITE);
    }

    /// Rows with ink (red > 128) in an image: a glyph's height.
    fn ink_rows(img: &Image) -> u32 {
        (0..H).filter(|&y| (0..W).any(|x| img.red(x, y) > 128)).count() as u32
    }

    #[test]
    fn two_windows_draw_with_their_own_font_sets() {
        let mut gpu = warp();
        let small = FontId::default();
        let big = gpu.font(34.0, 1.2, 26.0).unwrap();
        assert_ne!(small, big);
        // Equal sizes share a set.
        assert_eq!(gpu.font(34.0, 1.2, 26.0).unwrap(), big);
        gpu.release_font(big);
        let (a, b) = (Target::new(&gpu), Target::new(&gpu));
        let mut frame = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 2, 1, BLACK, BLACK);
        for c in &mut frame.cells {
            c.ch = 'H' as u32;
        }
        let scene = |font| Scene { clear: BLACK, font, ..Default::default() };
        let (scene_a, scene_b) = (scene(small), scene(big));
        // Drawn alternately, as two windows at two scales would be.
        let a1 = a.draw(&mut gpu, &scene_a, std::iter::once(&frame));
        let b1 = b.draw(&mut gpu, &scene_b, std::iter::once(&frame));
        let a2 = a.draw(&mut gpu, &scene_a, std::iter::once(&frame));
        let b2 = b.draw(&mut gpu, &scene_b, std::iter::once(&frame));
        // Each set's size: 'H' at 34 px is about twice as tall as at 17.
        let (ha, hb) = (ink_rows(&a1), ink_rows(&b1));
        assert!(ha >= 8 && hb as f32 >= 1.7 * ha as f32, "{ha} vs {hb} rows");
        // The second draw of each is the first one: the sets did not evict
        // each other.
        assert!(a1.0 == a2.0, "the small set's frame changed");
        assert!(b1.0 == b2.0, "the big set's frame changed");
        // Both sets' glyphs are cached at once.
        let (si, bi) = (small.index(), big.index());
        let h_small = gpu.cache.get('H' as u32, text::REGULAR, si).expect("small 'H' cached").h;
        let h_big = gpu.cache.get('H' as u32, text::REGULAR, bi).expect("big 'H' cached").h;
        assert!(h_small > 0 && h_big > h_small, "{h_small} vs {h_big}");
        // Releasing the big set removes its glyphs only, and `trim` gives
        // their space back.
        gpu.release_font(big);
        assert!(gpu.cache.get('H' as u32, text::REGULAR, bi).is_none());
        assert!(gpu.cache.get('H' as u32, text::REGULAR, si).is_some());
        assert!(gpu.cache.stale());
        gpu.trim();
        assert!(!gpu.cache.stale());
        let a3 = a.draw(&mut gpu, &scene_a, std::iter::once(&frame));
        assert!(a1.0 == a3.0, "redrawn after the trim");
    }

    #[test]
    fn many_text_sizes_do_not_grow_the_atlas() {
        let mut gpu = warp();
        let target = Target::new(&gpu);
        let mut frame = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 26, 2, BLACK, BLACK);
        for (i, c) in frame.cells.iter_mut().enumerate() {
            c.ch = 'A' as u32 + i as u32 % 58;
        }
        let mut set = FontId::default();
        let mut draw = |gpu: &mut D3D11Gpu, px: f32| {
            gpu.release_font(set);
            set = gpu.font(px, 1.2, 13.0).unwrap();
            let scene = Scene { clear: BLACK, font: set, ..Default::default() };
            target.draw(gpu, &scene, std::iter::once(&frame))
        };
        let first = draw(&mut gpu, 20.0);
        // 52 glyphs of each size: dozens of sizes would fill 512x512 many
        // times over.
        for _ in 0..4 {
            for px in 10..32 {
                draw(&mut gpu, px as f32);
            }
        }
        assert_eq!(gpu.cache.size(), atlas::INITIAL_SIZE);
        // The glyphs drawn again after a clear are the same.
        assert!(draw(&mut gpu, 20.0).0 == first.0);
    }

    /// Columns with ink (red > 128) in an image.
    fn ink_cols(img: &Image) -> std::ops::Range<u32> {
        let has = |x: u32| (0..H).any(|y| img.red(x, y) > 128);
        let first = (0..W).find(|&x| has(x)).unwrap_or(0);
        let last = (0..W).rev().find(|&x| has(x)).map_or(0, |x| x + 1);
        first..last
    }

    #[test]
    fn a_wide_fallback_glyph_fills_its_two_cells_and_stays_cached() {
        let mut gpu = warp();
        let m = gpu.cell_metrics(FontId::default());
        let mut frame = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 4, 1, BLACK, BLACK);
        // 'あ' in cells 1–2, as `brizna-term` stores a wide char.
        frame.cells[1] =
            FrameCell { ch: 'あ' as u32, fg: WHITE, bg: BLACK, flags: cell_flags::WIDE, ..Default::default() };
        frame.cells[2].flags = cell_flags::SPACER;
        let scene = Scene { clear: BLACK, ..Default::default() };
        let first = draw(&mut gpu, &scene, std::iter::once(&frame));
        // Inside its two cells, and wider than one.
        let ink = ink_cols(&first);
        assert!(ink.start >= m.width && ink.end <= 3 * m.width, "ink {ink:?}, cells {}..{}", m.width, 3 * m.width);
        assert!(ink.len() as u32 > m.width, "ink {ink:?} fits one {} px cell", m.width);
        assert!(ink_rows(&first) as f32 > 0.6 * 17.0);
        // Its file unmapped: the glyph is in the atlas and draws the same,
        // with no new lookup and nothing mapped again.
        let lookups = gpu.text.fallback_mut().lookups();
        gpu.text.fallback_mut().unmap_all();
        let again = draw(&mut gpu, &scene, std::iter::once(&frame));
        assert!(first.0 == again.0, "the frame changed");
        assert_eq!(gpu.text.fallback_mut().lookups(), lookups);
        assert_eq!(gpu.text.fallback_mut().mapped(), 0);
        // A new fallback list drops the cached glyphs; the same list keeps them.
        gpu.set_fallback(&[]);
        assert!(gpu.cache.get('あ' as u32, text::REGULAR, 0).is_some());
        gpu.set_fallback(&["No Such Family 1234".into()]);
        assert!(gpu.cache.get('あ' as u32, text::REGULAR, 0).is_none());
        let redrawn = draw(&mut gpu, &scene, std::iter::once(&frame));
        assert!(first.0 == redrawn.0, "redrawn with the new list");
    }

    /// Pixels of `img` in columns `xs` whose channels differ: ink that is
    /// not the gray of a white mask on black.
    fn hued(img: &Image, xs: std::ops::Range<u32>) -> usize {
        xs.flat_map(|x| (0..H).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = img.at(x, y).to_le_bytes();
                r.abs_diff(g) > 40 || g.abs_diff(b) > 40
            })
            .count()
    }

    #[test]
    fn emoji_are_drawn_in_color_from_their_own_atlas() {
        let mut gpu = warp();
        let m = gpu.cell_metrics(FontId::default());
        let scene = Scene { clear: BLACK, ..Default::default() };
        let cell =
            |ch: char, flags: u16| FrameCell { ch: ch as u32, fg: WHITE, bg: BLACK, flags, ..Default::default() };
        // ASCII only: no color atlas.
        let mut frame = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 6, 2, BLACK, BLACK);
        frame.cells[0] = cell('A', 0);
        draw(&mut gpu, &scene, std::iter::once(&frame));
        assert_eq!(gpu.atlas_bytes().rgba, 0, "a color atlas at idle");
        // Row 0: 😀 (wide), ❤ as text, ❤ with U+FE0F. Row 1: 😀 with
        // U+FE0E (text), bold 🚀 selected (another background, dim).
        frame.cells[0] = cell('😀', cell_flags::WIDE);
        frame.cells[1] = FrameCell { flags: cell_flags::SPACER, ..cell(' ', 0) };
        frame.cells[2] = cell('\u{2764}', 0);
        frame.cells[3] = cell('\u{2764}', cell_flags::EMOJI_VS);
        frame.cells[6] = cell('😀', cell_flags::WIDE | cell_flags::TEXT_VS);
        frame.cells[7] = FrameCell { flags: cell_flags::SPACER, ..cell(' ', 0) };
        let img = draw(&mut gpu, &scene, std::iter::once(&frame));
        let cw = m.width;
        assert!(hued(&img, 0..2 * cw) > 10, "😀 is not in color");
        assert_eq!(hued(&img, 2 * cw..3 * cw), 0, "❤ without U+FE0F is not a mask");
        assert!(hued(&img, 3 * cw..4 * cw) > 3, "❤ with U+FE0F is not in color");
        let row1 = |x: u32, y: u32| img.at(x, m.height + y);
        let text_emoji = (0..2 * cw).flat_map(|x| (0..m.height).map(move |y| (x, y))).filter(|&(x, y)| {
            let [r, g, b, _] = row1(x, y).to_le_bytes();
            r > 128 && (r.abs_diff(g) > 40 || g.abs_diff(b) > 40)
        });
        assert_eq!(text_emoji.count(), 0, "😀 with U+FE0E is not a mask");
        assert_eq!(gpu.atlas_bytes().rgba, (atlas::RGBA_INITIAL_SIZE * atlas::RGBA_INITIAL_SIZE * 4) as usize);
        let e = gpu.cache.get('😀' as u32, text::EMOJI, 0).expect("😀 cached as a color glyph");
        assert!(e.color && e.w > 0);
        // A color glyph keeps its colors whatever the foreground: drawn in
        // red, the frame is the same.
        let mut red = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 6, 2, BLACK, BLACK);
        red.cells[..2].copy_from_slice(&frame.cells[..2]);
        red.cells[0].fg = RED;
        let white = {
            let mut f = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 6, 2, BLACK, BLACK);
            f.cells[..2].copy_from_slice(&frame.cells[..2]);
            draw(&mut gpu, &scene, std::iter::once(&f))
        };
        assert!(draw(&mut gpu, &scene, std::iter::once(&red)).0 == white.0, "the emoji was tinted");
        // Dim (the cell's opacity) fades it.
        red.cells[0].fg = rgba(255, 0, 0, 0x99);
        let dim = draw(&mut gpu, &scene, std::iter::once(&red));
        let sum = |img: &Image| {
            (0..2 * cw).flat_map(|x| (0..H).map(move |y| (x, y))).map(|(x, y)| img.red(x, y) as u32).sum::<u32>()
        };
        assert!(sum(&dim) < sum(&white) * 3 / 4, "dim did not fade the emoji");
        // Every window minimized: the color atlas goes, the next emoji
        // brings it back.
        gpu.trim();
        assert_eq!(gpu.atlas_bytes().rgba, 0);
        assert!(gpu.cache.get('😀' as u32, text::EMOJI, 0).is_none());
        let again = draw(&mut gpu, &scene, std::iter::once(&frame));
        assert!(again.0 == img.0, "redrawn after the trim");
        assert!(gpu.atlas_bytes().rgba > 0);
        // Turned off: drawn as masks, no atlas.
        gpu.set_color_emoji(false);
        assert_eq!(gpu.atlas_bytes().rgba, 0);
        let mono = draw(&mut gpu, &scene, std::iter::once(&frame));
        assert_eq!(hued(&mono, 0..W), 0, "color with color_emoji off");
        assert!(ink_cols(&mono).len() as u32 > cw, "the emoji are not drawn as masks");
        assert_eq!(gpu.atlas_bytes().rgba, 0);
        gpu.set_color_emoji(true);
        assert!(draw(&mut gpu, &scene, std::iter::once(&frame)).0 == img.0);
    }

    #[test]
    fn a_new_scale_drops_the_color_atlas() {
        let mut gpu = warp();
        let big = gpu.font(34.0, 1.2, 26.0).unwrap();
        let mut frame = pane(Rect::new(0.0, 0.0, W as f32, H as f32), 4, 1, BLACK, BLACK);
        frame.cells[0] = FrameCell { ch: '🚀' as u32, fg: WHITE, flags: cell_flags::WIDE, ..Default::default() };
        frame.cells[1].flags = cell_flags::SPACER;
        draw(&mut gpu, &Scene { clear: BLACK, font: big, ..Default::default() }, std::iter::once(&frame));
        let small = draw(&mut gpu, &Scene { clear: BLACK, ..Default::default() }, std::iter::once(&frame));
        assert!(gpu.atlas_bytes().rgba > 0);
        // The big set goes (its window moved to another monitor): so does
        // the color atlas; the small set's emoji come back on demand.
        gpu.release_font(big);
        assert_eq!(gpu.atlas_bytes().rgba, 0);
        assert!(gpu.cache.get('🚀' as u32, text::EMOJI, 0).is_none());
        let again = draw(&mut gpu, &Scene { clear: BLACK, ..Default::default() }, std::iter::once(&frame));
        assert!(again.0 == small.0);
    }

    #[test]
    fn a_wide_ui_char_takes_two_advances() {
        let mut gpu = warp();
        let um = gpu.ui_metrics(FontId::default());
        let mut scene = Scene { clear: BLACK, ..Default::default() };
        // "漢a": the 'a' starts two advances in.
        let p = scene.text("漢a", 0.0, 0.0, W as f32, WHITE, false);
        scene.over.push(p);
        let img = draw(&mut gpu, &scene, std::iter::empty());
        let ink = ink_cols(&img);
        assert!(ink.end > 2 * um.advance && ink.end <= 3 * um.advance + 1, "ink {ink:?}, advance {}", um.advance);
        // The CJK glyph's ink reaches past the first advance.
        let a_only = {
            let mut s = Scene { clear: BLACK, ..Default::default() };
            let p = s.text("  a", 0.0, 0.0, W as f32, WHITE, false);
            s.over.push(p);
            draw(&mut gpu, &s, std::iter::empty())
        };
        let a = ink_cols(&a_only);
        assert_eq!(a.end, ink.end, "the 'a' moved");
        assert!(ink.start < um.advance && (um.advance..a.start).any(|x| (0..H).any(|y| img.red(x, y) > 128)));
    }
}
