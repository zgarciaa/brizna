//! Direct3D 11 backend.
//!
//! One instanced draw call per frame: every background run, glyph,
//! decoration and the cursor is a 32-byte instance in a single dynamic
//! vertex buffer. Glyphs and procedural sprites come from an R8 atlas that
//! grows on demand. The swapchain is flip-model with 2 buffers and vsync.

use crate::atlas::{self, Alloc, GlyphCache, GlyphEntry};
use crate::sprite;
use crate::text::{self, CellMetrics, Text};
use crate::{CursorShape, Frame, GpuPreference, Presented, RenderError, Renderer, Result, cell_flags};
use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0,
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

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Instance {
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 2],
    color: u32,
    kind: u32,
}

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

/// The atlas was cleared while building a frame; glyph UVs pushed so far
/// are stale and the frame must be rebuilt.
struct AtlasReset;

pub struct D3D11Renderer {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swapchain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    cbuf: ID3D11Buffer,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    inst_buf: Option<ID3D11Buffer>,
    inst_cap: usize,
    atlas_tex: ID3D11Texture2D,
    atlas_srv: ID3D11ShaderResourceView,
    cache: GlyphCache,
    text: Text,
    /// Scratch mask for `sprite::draw` (one cell, reused).
    sprite_buf: Vec<u8>,
    instances: Vec<Instance>,
    width: u32,
    height: u32,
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

fn create_atlas(device: &ID3D11Device, size: u32) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size,
        Height: size,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8_UNORM,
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

impl D3D11Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, font_px: f32, line_height: f32, gpu: GpuPreference) -> Result<Self> {
        unsafe {
            let adapter = pick_adapter(gpu);
            // Single-threaded device and no driver worker threads: fewer
            // threads and less driver memory, and we only touch the device
            // from the UI thread anyway.
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT
                | D3D11_CREATE_DEVICE_SINGLETHREADED
                | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
            let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
            let (mut device, mut ctx) = (None, None);
            let mut level = D3D_FEATURE_LEVEL::default();
            D3D11CreateDevice(
                adapter.as_ref(),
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

            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swapchain = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            device.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1)?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            let mut vs = None;
            device.CreateVertexShader(VS, None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(PS, None, Some(&mut ps))?;

            let el = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: 0,
                Format: format,
                InputSlot: 0,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            };
            let elements = [
                el(s!("POS"), DXGI_FORMAT_R32G32_FLOAT, 0),
                el(s!("SIZE"), DXGI_FORMAT_R32G32_FLOAT, 8),
                el(s!("UV"), DXGI_FORMAT_R32G32_FLOAT, 16),
                el(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, 24),
                el(s!("KIND"), DXGI_FORMAT_R32_UINT, 28),
            ];
            let mut layout = None;
            device.CreateInputLayout(&elements, VS, Some(&mut layout))?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<Globals>() as u32,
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
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster))?;

            let cache = GlyphCache::new();
            let (atlas_tex, atlas_srv) = create_atlas(&device, cache.size())?;

            let mut r = Self {
                device,
                ctx,
                swapchain,
                rtv: None,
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
                cache,
                text: Text::new(font_px, line_height),
                sprite_buf: Vec::new(),
                instances: Vec::new(),
                width: width.max(1),
                height: height.max(1),
            };
            r.create_rtv()?;
            Ok(r)
        }
    }

    fn create_rtv(&mut self) -> Result<()> {
        unsafe {
            let back: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            self.rtv = rtv;
        }
        Ok(())
    }

    /// Looks up a glyph, rasterizing (or drawing, for `text::SPRITE`) and
    /// uploading it on a miss.
    fn glyph(&mut self, ch: u32, font: u8) -> Result<std::result::Result<GlyphEntry, AtlasReset>> {
        if let Some(e) = self.cache.get(ch, font) {
            return Ok(Ok(e));
        }
        let c = char::from_u32(ch).unwrap_or('\u{fffd}');
        let m = self.text.metrics();
        // Size and placement: `left` to the right of the pen, `top` above
        // the baseline.
        let placed = if font == text::SPRITE {
            sprite::draw(ch, &m, &mut self.sprite_buf).map(|s| (s.w, s.h, 0, m.baseline as i32 - s.y as i32))
        } else {
            self.text.rasterize(font, c).map(|(p, _)| (p.width, p.height, p.left, p.top))
        };
        let Some((w, h, left, top)) = placed.filter(|&(w, h, ..)| w > 0 && h > 0) else {
            let empty = GlyphEntry::default();
            self.cache.insert(ch, font, empty);
            return Ok(Ok(empty));
        };
        let (x, y) = loop {
            match self.cache.allocate(w, h) {
                Alloc::At(x, y) => break (x, y),
                Alloc::Grow(n) => self.grow_atlas(n)?,
                Alloc::Full => {
                    self.cache.clear();
                    return Ok(Err(AtlasReset));
                }
            }
        };
        // Re-borrow the bitmap: `grow_atlas` doesn't touch `text`, but the
        // borrow checker can't see through the loop above.
        let data = if font == text::SPRITE {
            &self.sprite_buf[..]
        } else {
            self.text.rasterize(font, c).expect("rasterized above").1
        };
        let dst = D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: x as u32 + w, bottom: y as u32 + h, back: 1 };
        unsafe {
            self.ctx.UpdateSubresource(&self.atlas_tex, 0, Some(&dst), data.as_ptr().cast(), w, 0);
        }
        let e = GlyphEntry { x, y, w: w as u16, h: h as u16, left: left as i16, top: top as i16 };
        self.cache.insert(ch, font, e);
        Ok(Ok(e))
    }

    fn grow_atlas(&mut self, new_size: u32) -> Result<()> {
        let (tex, srv) = create_atlas(&self.device, new_size)?;
        unsafe {
            self.ctx.CopySubresourceRegion(&tex, 0, 0, 0, 0, &self.atlas_tex, 0, None);
        }
        self.atlas_tex = tex;
        self.atlas_srv = srv;
        self.cache.grow(new_size);
        Ok(())
    }

    fn build_instances(&mut self, frame: &Frame) -> Result<std::result::Result<(), AtlasReset>> {
        self.instances.clear();
        let m = self.text.metrics();
        let (cw, chh) = (m.width as f32, m.height as f32);
        let [px, py] = frame.padding;
        let cols = frame.cols;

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
        let block = frame.cursor.filter(|cur| cur.shape == CursorShape::Block && cur.row < frame.rows && cur.col < cols);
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
                    let font = match (cell.flags & cell_flags::BOLD != 0, cell.flags & cell_flags::ITALIC != 0) {
                        _ if is_sprite => text::SPRITE,
                        (false, false) => text::REGULAR,
                        (true, false) => text::BOLD,
                        (false, true) => text::ITALIC,
                        (true, true) => text::BOLD_ITALIC,
                    };
                    let g = match self.glyph(cell.ch, font)? {
                        Ok(g) => g,
                        Err(reset) => return Ok(Err(reset)),
                    };
                    if g.w > 0 {
                        self.instances.push(Instance {
                            pos: [x + g.left as f32, y + m.baseline as f32 - g.top as f32],
                            size: [g.w as f32, g.h as f32],
                            uv: [g.x as f32, g.y as f32],
                            color: fg,
                            kind: if is_sprite { KIND_SPRITE } else { KIND_GLYPH },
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
                    let g = match self.glyph(code, text::SPRITE)? {
                        Ok(g) => g,
                        Err(reset) => return Ok(Err(reset)),
                    };
                    // One sprite per cell, so a wide char gets two.
                    for i in 0..span as usize {
                        if g.w > 0 {
                            self.instances.push(Instance {
                                pos: [x + i as f32 * cw, y + m.baseline as f32 - g.top as f32],
                                size: [g.w as f32, g.h as f32],
                                uv: [g.x as f32, g.y as f32],
                                color: ul,
                                kind: KIND_SPRITE,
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
            let rect = |pos: [f32; 2], size: [f32; 2]| Instance { pos, size, color: cur.color, kind: KIND_RECT, ..Default::default() };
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
        Ok(Ok(()))
    }

    fn upload_instances(&mut self) -> Result<()> {
        let n = self.instances.len();
        if n > self.inst_cap || self.inst_buf.is_none() {
            let cap = n.next_power_of_two().max(1024);
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: (cap * std::mem::size_of::<Instance>()) as u32,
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
}

impl Renderer for D3D11Renderer {
    fn cell_metrics(&self) -> CellMetrics {
        self.text.metrics()
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 || (width == self.width && height == self.height) {
            return Ok(());
        }
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.rtv = None;
            self.swapchain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.width = width;
        self.height = height;
        self.create_rtv()
    }

    fn set_font(&mut self, px: f32, line_height: f32) -> Result<()> {
        self.text.set_size(px, line_height);
        self.cache.clear();
        Ok(())
    }

    fn render(&mut self, frame: &Frame) -> Result<Presented> {
        if self.rtv.is_none() {
            self.create_rtv()?;
        }
        if self.build_instances(frame)?.is_err() {
            // The atlas was full and got cleared: rebuild once with a fresh atlas.
            if self.build_instances(frame)?.is_err() {
                return Err(RenderError::Backend("glyph atlas too small for one frame".into()));
            }
        }
        self.upload_instances()?;

        let size = self.cache.size() as f32;
        let globals = Globals {
            viewport: [self.width as f32, self.height as f32],
            atlas_size: [size, size],
            text_contrast: frame.text_contrast,
            _pad: [0.0; 3],
        };
        let ctx = &self.ctx;
        unsafe {
            ctx.UpdateSubresource(&self.cbuf, 0, None, std::ptr::from_ref(&globals).cast(), 0, 0);
            let bg = [(frame.default_bg & 0xff) as f32, ((frame.default_bg >> 8) & 0xff) as f32, ((frame.default_bg >> 16) & 0xff) as f32, 255.0]
                .map(|c| c / 255.0);
            let rtv = self.rtv.as_ref().unwrap();
            ctx.ClearRenderTargetView(rtv, &bg);

            // Rebind everything each frame: cheap, and `trim()` clears state.
            let stride = std::mem::size_of::<Instance>() as u32;
            let offset = 0u32;
            ctx.IASetInputLayout(&self.layout);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.IASetVertexBuffers(0, 1, Some(&self.inst_buf), Some(&stride), Some(&offset));
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            ctx.PSSetShader(&self.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(self.atlas_srv.clone())]));
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.width as f32,
                Height: self.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            if !self.instances.is_empty() {
                ctx.DrawInstanced(4, self.instances.len() as u32, 0, 0);
            }
            presented(self.swapchain.Present(1, DXGI_PRESENT(0)))
        }
    }

    fn probe(&mut self) -> Result<Presented> {
        // Draws nothing: only reports whether a present would be seen.
        unsafe { presented(self.swapchain.Present(0, DXGI_PRESENT_TEST)) }
    }

    fn trim(&mut self) {
        self.inst_buf = None;
        self.inst_cap = 0;
        self.instances = Vec::new();
        unsafe {
            // Every reference to the back buffers must go before
            // `ResizeBuffers`: our RTV and the one bound to the context.
            self.ctx.OMSetRenderTargets(None, None);
            self.rtv = None;
            self.ctx.ClearState();
            match self.swapchain.ResizeBuffers(0, 1, 1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)) {
                // `resize` back to the window size recreates the RTV.
                Ok(()) => (self.width, self.height) = (1, 1),
                Err(e) => eprintln!("trim: shrink swapchain: {e}"),
            }
            if self.cache.size() > atlas::INITIAL_SIZE {
                match create_atlas(&self.device, atlas::INITIAL_SIZE) {
                    Ok((tex, srv)) => {
                        self.atlas_tex = tex;
                        self.atlas_srv = srv;
                        self.cache.reset();
                    }
                    Err(e) => eprintln!("trim: shrink atlas: {e}"),
                }
            }
            self.ctx.Flush();
            if let Ok(d) = self.device.cast::<IDXGIDevice3>() {
                d.Trim();
            }
        }
    }
}

/// `Present` result: failures are errors, `DXGI_STATUS_OCCLUDED` (a success
/// code) means nothing was seen.
fn presented(hr: windows::core::HRESULT) -> Result<Presented> {
    hr.ok()?;
    Ok(if hr == DXGI_STATUS_OCCLUDED { Presented::Occluded } else { Presented::Shown })
}
