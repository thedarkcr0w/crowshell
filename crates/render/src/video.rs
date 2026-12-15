//! Films on the screen: a Direct3D 11 device that FFmpeg decodes on and that shows what it
//! decoded ([`VideoDevice`]), and the window's swap chain that pictures are drawn into
//! ([`Screen`]): a picture on the graphics card (NV12, P010) is read by a shader where it
//! was decoded, one in memory is uploaded plane by plane. The shader turns Y'CbCr into RGB
//! by the picture's matrix (BT.601, 709, 2020) and range, tone-maps HDR10 and HLG to SDR
//! (BT.2390's curve) and applies brightness, contrast, saturation and gamma. Pictures of the
//! app's own (the controls, subtitles) are drawn over it ([`Layer`]).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/dxgi-flip-model>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_3/nf-dxgi1_3-idxgiswapchain2-getframelatencywaitableobject>
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/recommended-8-bit-yuv-formats-for-video-rendering>
//! - ITU-R BT.2390 (the EETF), BT.2100 (PQ, HLG), BT.709, BT.2020

use std::collections::HashMap;
use std::sync::Arc;

use crow_win32::{Error, Win};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
    D3D_SRV_DIMENSION_TEXTURE2DARRAY, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM,
    DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_MWA_NO_WINDOW_CHANGES, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISwapChain1, IDXGISwapChain2,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{Interface, PCSTR, s};

use crate::ffmpeg::{self, Colors, Frame, HwDevice, color};
use crate::{Pixels, Result};

fn some<T>(t: Option<T>) -> Result<T> {
    t.ok_or_else(Error::empty)
}

fn fail(text: &str) -> Error {
    Error::new(windows::Win32::Foundation::E_FAIL, text)
}

/// The graphics card the pictures are decoded and drawn on.
pub struct VideoDevice {
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    lock: ID3D11Multithread,
    /// A graphics card, not Windows' software one.
    pub hardware: bool,
    /// The card's name.
    pub name: String,
}

// SAFETY: a Direct3D 11 device is free-threaded; its immediate context is used only while
// its lock is held (`Held`), as FFmpeg does through the same lock.
unsafe impl Send for VideoDevice {}
// SAFETY: as above.
unsafe impl Sync for VideoDevice {}

/// The device's lock, held while its context is used.
struct Held(ID3D11Multithread);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: entered by `VideoDevice::hold` on this thread.
        unsafe { self.0.Leave() };
    }
}

impl VideoDevice {
    /// The graphics card (with what decoding needs), else Windows' software device.
    pub fn new() -> Result<Arc<Self>> {
        let make = |driver, flags| {
            let (mut d3d, mut context) = (None, None);
            // SAFETY: no adapter or software module (chosen by the driver type); the
            // out-pointers outlive the call.
            unsafe {
                D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    Some(&mut context),
                )?;
            }
            Ok::<_, Error>((some(d3d)?, some(context)?))
        };
        let video = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let (d3d, context, hardware) = match make(D3D_DRIVER_TYPE_HARDWARE, video) {
            Ok((d, c)) => (d, c, true),
            Err(_) => {
                let (d, c) = make(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
                (d, c, false)
            }
        };
        let lock: ID3D11Multithread = context.cast()?;
        // SAFETY: plain calls on live interfaces.
        let name = unsafe {
            let _ = lock.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = d3d.cast()?;
            let desc = dxgi.GetAdapter()?.GetDesc()?;
            let n = desc.Description;
            let len = n.iter().position(|c| *c == 0).unwrap_or(n.len());
            String::from_utf16_lossy(&n[..len])
        };
        Ok(Arc::new(Self {
            d3d,
            context,
            lock,
            hardware,
            name,
        }))
    }

    fn hold(&self) -> Held {
        // SAFETY: a live interface; left by `Held`'s drop.
        unsafe { self.lock.Enter() };
        Held(self.lock.clone())
    }

    /// FFmpeg's view of this device, to decode on it. None for the software device. FFmpeg
    /// has to be loaded ([`ffmpeg::api`]).
    pub fn decoding(&self) -> Option<HwDevice> {
        if !self.hardware {
            return None;
        }
        HwDevice::new(&self.d3d)
            .inspect_err(|e| eprintln!("video decoding device: {e}"))
            .ok()
    }
}

/// How a picture is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Where the picture goes in the window, in pixels: left, top, width, height. It may
    /// reach past the window's edges (zoomed in).
    pub dest: [f32; 4],
    /// The part of the picture that is shown: left, top, right, bottom, as parts of 1.
    pub crop: [f32; 4],
    /// Quarter turns clockwise.
    pub turn: u32,
    /// Mirrored left to right, and upside down.
    pub mirror: bool,
    pub flip: bool,
    /// 1 is as it is: brightness 0 to 2, contrast 0 to 2, saturation 0 to 3, gamma 0.1 to 10.
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    /// What white is on this display, in nits, when HDR is tone-mapped (BT.2408's 203).
    pub sdr_white: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            dest: [0.0; 4],
            crop: [0.0, 0.0, 1.0, 1.0],
            turn: 0,
            mirror: false,
            flip: false,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            sdr_white: 203.0,
        }
    }
}

/// A picture of the app's over the film (premultiplied BGRA): the controls, subtitles.
#[derive(Clone)]
pub struct Layer {
    /// Changes when the pixels do: what is uploaded is kept by it.
    pub id: u64,
    pub pixels: Arc<Pixels>,
    /// Where in the window, in pixels: left, top, width, height.
    pub at: [f32; 4],
    pub opacity: f32,
}

/// What is shown.
pub struct Scene<'a> {
    pub frame: Option<&'a Frame>,
    pub look: Look,
    pub layers: &'a [Layer],
}

const SHADER: &str = r#"
cbuffer U : register(b0) {
    float4 rgb0; float4 rgb1; float4 rgb2;
    float4 mode;
    float4 gam0; float4 gam1; float4 gam2;
    float4 adjust;
    float4 quad;
    float4 uv01; float4 uv23;
    float4 extra;
};
Texture2DArray<float4> p0 : register(t0);
Texture2DArray<float4> p1 : register(t1);
Texture2DArray<float4> p2 : register(t2);
SamplerState sm : register(s0);

struct V { float4 pos : SV_Position; float2 uv : UV; };

V vs(uint i : SV_VertexID) {
    V o;
    float2 c = float2(i & 1, i >> 1);
    o.pos = float4(lerp(quad.x, quad.z, c.x), lerp(quad.y, quad.w, c.y), 0, 1);
    float2 uv[4] = { uv01.xy, uv01.zw, uv23.xy, uv23.zw };
    o.uv = uv[i];
    return o;
}

static const float M1 = 0.1593017578125, M2 = 78.84375;
static const float C1 = 0.8359375, C2 = 18.8515625, C3 = 18.6875;

float3 pq_to_nits(float3 e) {
    float3 p = pow(saturate(e), 1.0 / M2);
    return 10000.0 * pow(max(p - C1, 0) / (C2 - C3 * p), 1.0 / M1);
}
float nits_to_pq(float n) {
    float y = pow(saturate(n / 10000.0), M1);
    return pow((C1 + C2 * y) / (1 + C3 * y), M2);
}
float pq1_to_nits(float e) {
    float p = pow(saturate(e), 1.0 / M2);
    return 10000.0 * pow(max(p - C1, 0) / (C2 - C3 * p), 1.0 / M1);
}
float3 hlg_to_nits(float3 e) {
    const float a = 0.17883277, b = 0.28466892, c = 0.55991073;
    float3 lo = e * e / 3.0;
    float3 hi = (exp((e - c) / a) + b) / 12.0;
    float3 scene = e <= 0.5 ? lo : hi;
    float ys = dot(scene, float3(0.2627, 0.6780, 0.0593));
    return 1000.0 * pow(max(ys, 1e-6), 0.2) * scene;
}
// BT.2390's EETF: from the source's peak to the display's, in PQ.
float eetf(float nits, float from, float to) {
    float top = nits_to_pq(from);
    float e = nits_to_pq(nits) / top;
    float most = nits_to_pq(to) / top;
    float ks = 1.5 * most - 0.5;
    if (e > ks && ks < 1.0) {
        float t = (e - ks) / (1.0 - ks);
        float t2 = t * t, t3 = t2 * t;
        e = (2 * t3 - 3 * t2 + 1) * ks + (t3 - 2 * t2 + t) * (1 - ks) + (-2 * t3 + 3 * t2) * most;
    }
    return pq1_to_nits(min(e, 1.0) * top);
}

float4 ps(V v) : SV_Target {
    float3 uvw = float3(v.uv, 0);
    float3 t;
    if (mode.x < 0.5) {
        t.x = p0.Sample(sm, uvw).r;
        t.yz = p1.Sample(sm, uvw).rg;
    } else if (mode.x < 1.5) {
        t = float3(p0.Sample(sm, uvw).r, p1.Sample(sm, uvw).r, p2.Sample(sm, uvw).r);
    } else if (mode.x < 2.5) {
        t = p0.Sample(sm, uvw).rgb;
    } else {
        t = float3(p0.Sample(sm, uvw).r, 0, 0);
    }
    float4 y = float4(t, 1);
    float3 c = float3(dot(rgb0, y), dot(rgb1, y), dot(rgb2, y));
    if (mode.y > 0.5) {
        float3 n = mode.y < 1.5 ? pq_to_nits(c) : hlg_to_nits(saturate(c));
        n = max(float3(dot(gam0.xyz, n), dot(gam1.xyz, n), dot(gam2.xyz, n)), 0);
        float m = max(max(n.r, n.g), n.b);
        if (m > 1e-4) {
            n *= eetf(m, mode.z, mode.w) / m;
        }
        c = pow(saturate(n / mode.w), 1.0 / 2.4);
    } else if (extra.x > 0.5) {
        float3 l = pow(saturate(c), 2.4);
        l = max(float3(dot(gam0.xyz, l), dot(gam1.xyz, l), dot(gam2.xyz, l)), 0);
        c = pow(saturate(l), 1.0 / 2.4);
    }
    c = pow(saturate(c), 1.0 / adjust.w);
    c = (c - 0.5) * adjust.y + 0.5 + (adjust.x - 1.0);
    float l = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = l + (c - l) * adjust.z;
    float noise = frac(sin(dot(v.pos.xy, float2(12.9898, 78.233))) * 43758.5453) - 0.5;
    c += noise * extra.y;
    return float4(saturate(c), 1);
}

float4 layer(V v) : SV_Target {
    return p0.Sample(sm, float3(v.uv, 0)) * extra.z;
}
"#;

/// The uniforms, as the shader has them.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Uniforms {
    rgb: [[f32; 4]; 3],
    mode: [f32; 4],
    gamut: [[f32; 4]; 3],
    adjust: [f32; 4],
    quad: [f32; 4],
    uv01: [f32; 4],
    uv23: [f32; 4],
    extra: [f32; 4],
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let (mut code, mut errors) = (None, None);
    // SAFETY: the source and its length travel together; the out-pointers are locals.
    let r = unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let (Err(_), Some(e)) = (&r, &errors) {
        // SAFETY: a blob's bytes live as long as it does.
        let b = unsafe {
            core::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize())
        };
        eprintln!("video shader: {}", String::from_utf8_lossy(b));
    }
    r?;
    some(code)
}

fn blob(b: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob's bytes live and stay as they are as long as it does.
    unsafe { core::slice::from_raw_parts(b.GetBufferPointer().cast(), b.GetBufferSize()) }
}

/// What everything is drawn with.
struct Pipe {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layer: ID3D11PixelShader,
    uniforms: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
}

impl Pipe {
    fn new(d3d: &ID3D11Device) -> Result<Self> {
        let vs = compile(s!("vs"), s!("vs_5_0"))?;
        let ps = compile(s!("ps"), s!("ps_5_0"))?;
        let layer = compile(s!("layer"), s!("ps_5_0"))?;
        let (mut v, mut p, mut l, mut u, mut sm, mut b, mut r) =
            (None, None, None, None, None, None, None);
        let ub = D3D11_BUFFER_DESC {
            ByteWidth: core::mem::size_of::<Uniforms>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let sd = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut bd = D3D11_BLEND_DESC::default();
        bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let rd = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            ..Default::default()
        };
        // SAFETY: a live device; descriptions and code outlive the calls.
        unsafe {
            d3d.CreateVertexShader(blob(&vs), None, Some(&mut v))?;
            d3d.CreatePixelShader(blob(&ps), None, Some(&mut p))?;
            d3d.CreatePixelShader(blob(&layer), None, Some(&mut l))?;
            d3d.CreateBuffer(&ub, None, Some(&mut u))?;
            d3d.CreateSamplerState(&sd, Some(&mut sm))?;
            d3d.CreateBlendState(&bd, Some(&mut b))?;
            d3d.CreateRasterizerState(&rd, Some(&mut r))?;
        }
        Ok(Self {
            vs: some(v)?,
            ps: some(p)?,
            layer: some(l)?,
            uniforms: some(u)?,
            sampler: some(sm)?,
            blend: some(b)?,
            raster: some(r)?,
        })
    }
}

/// How the planes of a picture in memory are read.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Planes {
    /// 0: luma and interleaved chroma, 1: three planes, 2: RGB, 3: gray.
    mode: u32,
    /// What each plane is uploaded as, and its size.
    formats: [DXGI_FORMAT; 3],
    sizes: [(u32, u32); 3],
    count: usize,
    /// Bytes of a texel of each plane.
    texel: [u32; 3],
    /// What a sample read from a plane is multiplied by to be a fraction of the largest
    /// value of its bits.
    scale: f32,
    depth: u32,
    /// The second chroma comes first (NV21).
    swapped: bool,
}

/// The views a picture is read through, how, and how much of the textures it fills.
type Views = ([Option<ID3D11ShaderResourceView>; 3], Planes, (f32, f32));

/// A texture of our own, written by the processor.
struct Upload {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

/// A window's swap chain.
struct Chain {
    chain: IDXGISwapChain1,
    target: ID3D11RenderTargetView,
    waitable: HANDLE,
    size: (u32, u32),
}

impl Drop for Chain {
    fn drop(&mut self) {
        if !self.waitable.is_invalid() {
            // SAFETY: our own handle, closed once.
            let _ = unsafe { CloseHandle(self.waitable) };
        }
    }
}

/// What a window shows of films.
pub struct Screen {
    dev: Arc<VideoDevice>,
    win: Option<Win>,
    pipe: Pipe,
    chain: Option<Chain>,
    /// Views of the textures FFmpeg decodes into: texture, index, format.
    cards: HashMap<(usize, u32, i32), [ID3D11ShaderResourceView; 2]>,
    uploads: Vec<Upload>,
    planes: Option<Planes>,
    /// Pictures in a format the shader doesn't read, converted.
    scaler: ffmpeg::Scaler,
    layers: HashMap<u64, (ID3D11ShaderResourceView, (u32, u32))>,
}

impl Screen {
    /// For a window; `None`: only pictures ([`Screen::picture`]).
    pub fn new(dev: &Arc<VideoDevice>, win: Option<Win>) -> Result<Self> {
        Ok(Self {
            pipe: Pipe::new(&dev.d3d)?,
            dev: dev.clone(),
            win,
            chain: None,
            cards: HashMap::new(),
            uploads: Vec::new(),
            planes: None,
            scaler: ffmpeg::Scaler::default(),
            layers: HashMap::new(),
        })
    }

    pub fn device(&self) -> &Arc<VideoDevice> {
        &self.dev
    }

    /// Lets go of the swap chain and what was uploaded (the window is minimized).
    pub fn release(&mut self) {
        let _held = self.dev.hold();
        // SAFETY: a live context, under the lock.
        unsafe {
            self.dev.context.ClearState();
            self.dev.context.Flush();
        }
        self.chain = None;
        self.cards.clear();
        self.uploads.clear();
        self.planes = None;
        self.layers.clear();
    }

    /// Waits until a frame can be shown without waiting in `Present` (at most `ms`).
    pub fn wait(&self, ms: u32) {
        if let Some(c) = &self.chain {
            // SAFETY: our own handle.
            let _ = unsafe { WaitForSingleObject(c.waitable, ms) } == WAIT_OBJECT_0;
        }
    }

    fn fit(&mut self, size: (u32, u32)) -> Result<()> {
        let Some(win) = self.win else {
            return Err(Error::empty());
        };
        if self.chain.as_ref().is_some_and(|c| c.size == size) {
            return Ok(());
        }
        let flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
        // SAFETY: a live device and our own window; the old target is dropped before the
        // buffers are resized; everything outlives the calls.
        unsafe {
            let (chain, waitable) = match self.chain.take() {
                Some(mut old) => {
                    // Nothing may hold the buffers while they change: the view goes first.
                    let chain = old.chain.clone();
                    let waitable = core::mem::take(&mut old.waitable);
                    drop(old);
                    let _held = self.dev.hold();
                    self.dev.context.OMSetRenderTargets(None, None);
                    self.dev.context.Flush();
                    chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, flags)?;
                    (chain, waitable)
                }
                None => {
                    let desc = DXGI_SWAP_CHAIN_DESC1 {
                        Width: size.0,
                        Height: size.1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: 2,
                        Scaling: DXGI_SCALING_STRETCH,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                        Flags: flags.0 as u32,
                        ..Default::default()
                    };
                    let hwnd = win.hwnd().raw();
                    let dxgi: IDXGIDevice = self.dev.d3d.cast()?;
                    let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
                    let chain =
                        factory.CreateSwapChainForHwnd(&self.dev.d3d, hwnd, &desc, None, None)?;
                    let _ = factory.MakeWindowAssociation(
                        hwnd,
                        DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES,
                    );
                    let two: IDXGISwapChain2 = chain.cast()?;
                    two.SetMaximumFrameLatency(1)?;
                    (chain, two.GetFrameLatencyWaitableObject())
                }
            };
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut target = None;
            self.dev
                .d3d
                .CreateRenderTargetView(&back, None, Some(&mut target))?;
            self.chain = Some(Chain {
                chain,
                target: some(target)?,
                waitable,
                size,
            });
        }
        Ok(())
    }

    /// Draws a scene into the window and shows it at the next refresh. The window's size is
    /// read here.
    pub fn show(&mut self, scene: &Scene<'_>) -> Result<()> {
        let Some(win) = self.win else {
            return Err(Error::empty());
        };
        let (w, h) = win.client_size_px();
        if w < 1 || h < 1 {
            return Ok(());
        }
        self.fit((w, h))?;
        let target = some(self.chain.as_ref())?.target.clone();
        let held = self.dev.hold();
        self.render(&target, (w, h), scene)?;
        let chain = some(self.chain.as_ref())?.chain.clone();
        // SAFETY: a live swap chain of our own window, under the lock.
        let r = unsafe { chain.Present(1, DXGI_PRESENT(0)) };
        drop(held);
        r.ok()?;
        Ok(())
    }

    /// The picture alone, as it is shown (turned, its colors), at `size` pixels: for
    /// snapshots.
    pub fn picture(&mut self, frame: &Frame, look: &Look, size: (u32, u32)) -> Result<Pixels> {
        let (w, h) = (size.0.max(1), size.1.max(1));
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let (mut t, mut read, mut view) = (None, None, None);
        let mut data = vec![0u8; (w * h * 4) as usize];
        // SAFETY: a live device; the mapped rows are `RowPitch` apart, each with `w * 4`
        // bytes, read while mapped and under the lock.
        unsafe {
            self.dev.d3d.CreateTexture2D(&desc, None, Some(&mut t))?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            self.dev.d3d.CreateTexture2D(&desc, None, Some(&mut read))?;
            let (t, read): (ID3D11Texture2D, ID3D11Texture2D) = (some(t)?, some(read)?);
            self.dev
                .d3d
                .CreateRenderTargetView(&t, None, Some(&mut view))?;
            let view = some(view)?;
            let mut look = *look;
            look.dest = [0.0, 0.0, w as f32, h as f32];
            let _held = self.dev.hold();
            let scene = Scene {
                frame: Some(frame),
                look,
                layers: &[],
            };
            self.render(&view, (w, h), &scene)?;
            let c = &self.dev.context;
            c.CopyResource(&read, &t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&read, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let row = (w * 4) as usize;
            for (y, line) in data.chunks_exact_mut(row).enumerate() {
                let from = m.pData.cast::<u8>().add(y * m.RowPitch as usize);
                core::ptr::copy_nonoverlapping(from, line.as_mut_ptr(), row);
            }
            c.Unmap(&read, 0);
        }
        Ok(Pixels {
            width: w,
            height: h,
            data,
        })
    }

    /// Draws a scene into `target` (`size` pixels). The lock is held.
    fn render(
        &mut self,
        target: &ID3D11RenderTargetView,
        size: (u32, u32),
        scene: &Scene<'_>,
    ) -> Result<()> {
        let c = self.dev.context.clone();
        // SAFETY: live objects of one device, under the lock.
        unsafe {
            c.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0]);
            c.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: size.0 as f32,
                Height: size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            c.RSSetState(&self.pipe.raster);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            c.IASetInputLayout(None);
            c.VSSetShader(&self.pipe.vs, None);
            let u = [Some(self.pipe.uniforms.clone())];
            c.VSSetConstantBuffers(0, Some(&u));
            c.PSSetConstantBuffers(0, Some(&u));
            c.PSSetSamplers(0, Some(&[Some(self.pipe.sampler.clone())]));
        }
        if let Some(f) = scene.frame
            && let Err(e) = self.draw_frame(f, &scene.look, size)
        {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| eprintln!("video picture: {e}"));
        }
        self.draw_layers(scene.layers, size)?;
        Ok(())
    }

    fn fill(&self, u: &Uniforms) -> Result<()> {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a dynamic buffer of the uniforms' size, mapped for writing only while it is
        // written, under the lock.
        unsafe {
            self.dev.context.Map(
                &self.pipe.uniforms,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut m),
            )?;
            core::ptr::copy_nonoverlapping(u, m.pData.cast::<Uniforms>(), 1);
            self.dev.context.Unmap(&self.pipe.uniforms, 0);
        }
        Ok(())
    }

    fn draw_frame(&mut self, f: &Frame, look: &Look, size: (u32, u32)) -> Result<()> {
        let (views, planes, uv_max) = match f.on_card() {
            Some(card)
                if matches!(
                    card.format,
                    ffmpeg::AV_PIX_FMT_NV12 | ffmpeg::AV_PIX_FMT_P010LE
                ) =>
            {
                self.card_views(&card, (f.width(), f.height()))?
            }
            Some(_) => {
                // A format of the card's the shader doesn't read: through memory.
                let m = f.to_memory().map_err(|e| fail(&e.text))?;
                return self.draw_frame(&m, look, size);
            }
            None => self.upload(f)?,
        };
        let mut u = Uniforms::default();
        let colors = f.colors();
        u.rgb = matrix(&colors, &planes, f.width(), f.height());
        let hdr = f.hdr();
        let transfer = match colors.transfer {
            color::AVCOL_TRC_SMPTE2084 => 1.0,
            color::AVCOL_TRC_ARIB_STD_B67 => 2.0,
            _ => 0.0,
        };
        let peak = match transfer {
            2.0 => 1000.0,
            _ => hdr
                .max_cll
                .filter(|p| *p > 100.0)
                .or(hdr.mastering_peak)
                .unwrap_or(1000.0)
                .clamp(400.0, 10_000.0),
        };
        u.mode = [planes.mode as f32, transfer, peak, look.sdr_white.max(80.0)];
        let wide = colors.primaries == color::AVCOL_PRI_BT2020;
        u.gamut = if wide || transfer > 0.0 {
            BT2020_TO_709
        } else {
            IDENTITY
        };
        u.extra = [
            if wide && transfer == 0.0 { 1.0 } else { 0.0 },
            if planes.depth > 8 || transfer > 0.0 {
                1.0 / 255.0
            } else {
                0.0
            },
            1.0,
            0.0,
        ];
        u.adjust = [
            look.brightness,
            look.contrast,
            look.saturation,
            look.gamma.clamp(0.1, 10.0),
        ];
        u.quad = quad(look.dest, size);
        let [u01, u23] = corners(look, uv_max);
        u.uv01 = u01;
        u.uv23 = u23;
        self.fill(&u)?;
        let c = &self.dev.context;
        // SAFETY: live objects of one device, under the lock.
        unsafe {
            c.PSSetShader(&self.pipe.ps, None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.PSSetShaderResources(0, Some(&views));
            c.Draw(4, 0);
            c.PSSetShaderResources(0, Some(&[None, None, None]));
        }
        Ok(())
    }

    /// Views of a picture where the card decoded it.
    fn card_views(&mut self, card: &ffmpeg::hw::OnCard, size: (u32, u32)) -> Result<Views> {
        let ten = card.format == ffmpeg::AV_PIX_FMT_P010LE;
        // SAFETY: the frame keeps its texture alive while this runs; borrowed, then a
        // reference of our own.
        let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&card.texture) }
            .ok_or_else(Error::empty)?
            .clone();
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a live texture.
        unsafe { texture.GetDesc(&mut desc) };
        let key = (card.texture as usize, card.index, card.format);
        if self.cards.len() > 96 {
            self.cards.clear();
        }
        if !self.cards.contains_key(&key) {
            let view = |format| {
                let d = D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D_SRV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                            MostDetailedMip: 0,
                            MipLevels: 1,
                            FirstArraySlice: card.index,
                            ArraySize: 1,
                        },
                    },
                };
                let mut v = None;
                // SAFETY: a live device and texture; the description outlives the call.
                unsafe {
                    self.dev
                        .d3d
                        .CreateShaderResourceView(&texture, Some(&d), Some(&mut v))?
                };
                some(v)
            };
            let pair = match ten {
                true => [
                    view(DXGI_FORMAT_R16_UNORM)?,
                    view(DXGI_FORMAT_R16G16_UNORM)?,
                ],
                false => [view(DXGI_FORMAT_R8_UNORM)?, view(DXGI_FORMAT_R8G8_UNORM)?],
            };
            self.cards.insert(key, pair);
        }
        let [y, uv] = self.cards[&key].clone();
        let (depth, scale) = match ten {
            true => (10, 65535.0 / (1023.0 * 64.0)),
            false => (8, 1.0),
        };
        let planes = Planes {
            mode: 0,
            formats: [DXGI_FORMAT_UNKNOWN; 3],
            sizes: [(0, 0); 3],
            count: 2,
            texel: [0; 3],
            scale,
            depth,
            swapped: false,
        };
        // The decoder's textures are larger than the picture (1088 rows for 1080).
        let uv_max = (
            (size.0 as f32 / desc.Width.max(1) as f32).min(1.0),
            (size.1 as f32 / desc.Height.max(1) as f32).min(1.0),
        );
        Ok(([Some(y), Some(uv), None], planes, uv_max))
    }

    /// The picture's planes, uploaded.
    fn upload(&mut self, f: &Frame) -> Result<Views> {
        let planes = match plan(f) {
            Some(p) => p,
            None => {
                // Converted to BGRA, once, at its size.
                let px = self
                    .scaler
                    .bgra(f, f.width(), f.height())
                    .map_err(|e| fail(&e.text))?;
                return self.upload_bgra(&px);
            }
        };
        if self.planes != Some(planes) {
            self.uploads.clear();
            for i in 0..planes.count {
                self.uploads
                    .push(self.texture(planes.sizes[i], planes.formats[i])?);
            }
            self.planes = Some(planes);
        }
        let c = &self.dev.context;
        for i in 0..planes.count {
            let (w, rows) = planes.sizes[i];
            let Some((data, pitch)) = f.plane(i, rows as usize) else {
                return Err(Error::empty());
            };
            let bytes = (w * planes.texel[i]) as usize;
            let up = &self.uploads[i];
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: a dynamic texture of these rows, mapped for writing while they are
            // copied (each `bytes` long, within both pitches), under the lock.
            unsafe {
                c.Map(&up.texture, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
                for y in 0..rows as usize {
                    let from = &data[y * pitch..][..bytes.min(pitch)];
                    let to = m.pData.cast::<u8>().add(y * m.RowPitch as usize);
                    core::ptr::copy_nonoverlapping(from.as_ptr(), to, from.len());
                }
                c.Unmap(&up.texture, 0);
            }
        }
        let mut views = [None, None, None];
        for (i, v) in views.iter_mut().enumerate().take(planes.count) {
            *v = Some(self.uploads[i].view.clone());
        }
        Ok((views, planes, (1.0, 1.0)))
    }

    fn upload_bgra(&mut self, px: &Pixels) -> Result<Views> {
        let planes = Planes {
            mode: 2,
            formats: [
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_UNKNOWN,
                DXGI_FORMAT_UNKNOWN,
            ],
            sizes: [(px.width, px.height), (0, 0), (0, 0)],
            count: 1,
            texel: [4, 0, 0],
            scale: 1.0,
            depth: 8,
            swapped: false,
        };
        if self.planes != Some(planes) {
            self.uploads = vec![self.texture(planes.sizes[0], planes.formats[0])?];
            self.planes = Some(planes);
        }
        let up = &self.uploads[0];
        let c = &self.dev.context;
        let row = (px.width * 4) as usize;
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: as in `upload`.
        unsafe {
            c.Map(&up.texture, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            for (y, line) in px.data.chunks_exact(row).enumerate() {
                let to = m.pData.cast::<u8>().add(y * m.RowPitch as usize);
                core::ptr::copy_nonoverlapping(line.as_ptr(), to, row);
            }
            c.Unmap(&up.texture, 0);
        }
        Ok(([Some(up.view.clone()), None, None], planes, (1.0, 1.0)))
    }

    fn texture(&self, size: (u32, u32), format: DXGI_FORMAT) -> Result<Upload> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1),
            Height: size.1.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let sd = array_view(format);
        let (mut t, mut v) = (None, None);
        // SAFETY: a live device; the descriptions outlive the calls.
        unsafe {
            self.dev.d3d.CreateTexture2D(&desc, None, Some(&mut t))?;
            let t: ID3D11Texture2D = some(t)?;
            self.dev
                .d3d
                .CreateShaderResourceView(&t, Some(&sd), Some(&mut v))?;
            Ok(Upload {
                texture: t,
                view: some(v)?,
            })
        }
    }

    fn draw_layers(&mut self, layers: &[Layer], size: (u32, u32)) -> Result<()> {
        self.layers
            .retain(|id, _| layers.iter().any(|l| l.id == *id));
        for l in layers {
            if l.pixels.width == 0 || l.pixels.height == 0 || l.opacity <= 0.0 {
                continue;
            }
            if !self.layers.contains_key(&l.id) {
                let view = self.immutable(&l.pixels)?;
                self.layers
                    .insert(l.id, (view, (l.pixels.width, l.pixels.height)));
            }
            let (view, _) = self.layers[&l.id].clone();
            let u = Uniforms {
                quad: quad(l.at, size),
                uv01: [0.0, 0.0, 1.0, 0.0],
                uv23: [0.0, 1.0, 1.0, 1.0],
                extra: [0.0, 0.0, l.opacity.clamp(0.0, 1.0), 0.0],
                ..Default::default()
            };
            self.fill(&u)?;
            let c = &self.dev.context;
            // SAFETY: live objects of one device, under the lock.
            unsafe {
                c.PSSetShader(&self.pipe.layer, None);
                c.OMSetBlendState(&self.pipe.blend, None, u32::MAX);
                c.PSSetShaderResources(0, Some(&[Some(view)]));
                c.Draw(4, 0);
            }
        }
        // SAFETY: as above.
        unsafe {
            self.dev
                .context
                .PSSetShaderResources(0, Some(&[None, None, None]))
        };
        Ok(())
    }

    fn immutable(&self, p: &Pixels) -> Result<ID3D11ShaderResourceView> {
        if p.data.len() < (p.width * p.height * 4) as usize {
            return Err(Error::empty());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: p.width,
            Height: p.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: p.data.as_ptr().cast(),
            SysMemPitch: p.width * 4,
            SysMemSlicePitch: 0,
        };
        let sd = array_view(DXGI_FORMAT_B8G8R8A8_UNORM);
        let (mut t, mut v) = (None, None);
        // SAFETY: a live device; the pixels are as many as the size says (checked above) and
        // copied by the call.
        unsafe {
            self.dev
                .d3d
                .CreateTexture2D(&desc, Some(&init), Some(&mut t))?;
            let t: ID3D11Texture2D = some(t)?;
            self.dev
                .d3d
                .CreateShaderResourceView(&t, Some(&sd), Some(&mut v))?;
        }
        some(v)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.release();
    }
}

fn array_view(format: DXGI_FORMAT) -> D3D11_SHADER_RESOURCE_VIEW_DESC {
    D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                FirstArraySlice: 0,
                ArraySize: 1,
            },
        },
    }
}

const IDENTITY: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// Linear BT.2020 to BT.709 primaries (BT.2087).
const BT2020_TO_709: [[f32; 4]; 3] = [
    [1.6605, -0.5876, -0.0728, 0.0],
    [-0.1246, 1.1329, -0.0083, 0.0],
    [-0.0182, -0.1006, 1.1187, 0.0],
];

/// Where a rectangle of the window (pixels) is in the shader's terms.
fn quad(r: [f32; 4], size: (u32, u32)) -> [f32; 4] {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    [
        r[0] / w * 2.0 - 1.0,
        1.0 - r[1] / h * 2.0,
        (r[0] + r[2]) / w * 2.0 - 1.0,
        1.0 - (r[1] + r[3]) / h * 2.0,
    ]
}

/// The picture's places at the corners of the quad (top left, top right, bottom left, bottom
/// right): cropped, turned and mirrored. `max` is how much of the texture the picture fills.
fn corners(look: &Look, max: (f32, f32)) -> [[f32; 4]; 2] {
    let [l, t, r, b] = look.crop;
    let (l, r) = (l * max.0, r * max.0);
    let (t, b) = (t * max.1, b * max.1);
    // Top left, top right, bottom left, bottom right of the picture.
    let mut c = [[l, t], [r, t], [l, b], [r, b]];
    for _ in 0..look.turn % 4 {
        // Turned clockwise: what is at the top left now was at the bottom left.
        c = [c[2], c[0], c[3], c[1]];
    }
    if look.mirror {
        c = [c[1], c[0], c[3], c[2]];
    }
    if look.flip {
        c = [c[2], c[3], c[0], c[1]];
    }
    [
        [c[0][0], c[0][1], c[1][0], c[1][1]],
        [c[2][0], c[2][1], c[3][0], c[3][1]],
    ]
}

/// How a picture in memory is uploaded; none when it is converted to BGRA first.
fn plan(f: &Frame) -> Option<Planes> {
    use ffmpeg::{
        AV_PIX_FMT_FLAG_ALPHA, AV_PIX_FMT_FLAG_BAYER, AV_PIX_FMT_FLAG_BE,
        AV_PIX_FMT_FLAG_BITSTREAM, AV_PIX_FMT_FLAG_FLOAT, AV_PIX_FMT_FLAG_HWACCEL,
        AV_PIX_FMT_FLAG_PAL, AV_PIX_FMT_FLAG_RGB,
    };
    let d = f.layout()?;
    let odd = (AV_PIX_FMT_FLAG_BE
        | AV_PIX_FMT_FLAG_PAL
        | AV_PIX_FMT_FLAG_RGB
        | AV_PIX_FMT_FLAG_FLOAT
        | AV_PIX_FMT_FLAG_BITSTREAM
        | AV_PIX_FMT_FLAG_HWACCEL
        | AV_PIX_FMT_FLAG_BAYER) as u64;
    if d.flags & odd != 0 || d.depth > 16 {
        return None;
    }
    let alpha = d.flags & AV_PIX_FMT_FLAG_ALPHA as u64 != 0;
    let colors = d.components - u32::from(alpha);
    let wide = d.depth > 8;
    let (one, two) = match wide {
        true => (DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM),
        false => (DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM),
    };
    let bytes = if wide { 2 } else { 1 };
    let (w, h) = (f.width(), f.height());
    let cw = w.div_ceil(1 << d.chroma_w);
    let ch = h.div_ceil(1 << d.chroma_h);
    let scale = match wide {
        true => 65535.0 / (((1u32 << d.depth) - 1) as f32 * (1u32 << d.shift) as f32),
        false => 1.0,
    };
    let base = Planes {
        mode: 0,
        formats: [one, DXGI_FORMAT_UNKNOWN, DXGI_FORMAT_UNKNOWN],
        sizes: [(w, h), (0, 0), (0, 0)],
        count: 1,
        texel: [bytes, 0, 0],
        scale,
        depth: d.depth,
        swapped: false,
    };
    // One sample of each component per step, or the shader can't read it.
    match (colors, d.planes - u32::from(alpha)) {
        (1, 1) if d.step == bytes => Some(Planes { mode: 3, ..base }),
        (3, 3) if d.step == bytes => Some(Planes {
            mode: 1,
            formats: [one, one, one],
            sizes: [(w, h), (cw, ch), (cw, ch)],
            count: 3,
            texel: [bytes; 3],
            ..base
        }),
        (3, 2) if d.step == bytes => Some(Planes {
            mode: 0,
            formats: [one, two, DXGI_FORMAT_UNKNOWN],
            sizes: [(w, h), (cw, ch), (0, 0)],
            count: 2,
            texel: [bytes, bytes * 2, 0],
            swapped: f.chroma_swapped(),
            ..base
        }),
        _ => None,
    }
}

/// Y'CbCr samples (as the shader reads them) to R'G'B': three rows of four.
fn matrix(c: &Colors, p: &Planes, width: u32, height: u32) -> [[f32; 4]; 3] {
    if p.mode == 2 {
        return IDENTITY;
    }
    let (kr, kb) = match c.matrix {
        color::AVCOL_SPC_BT709 => (0.2126, 0.0722),
        color::AVCOL_SPC_BT2020_NCL | color::AVCOL_SPC_BT2020_CL => (0.2627, 0.0593),
        color::AVCOL_SPC_SMPTE170M | color::AVCOL_SPC_BT470BG => (0.299, 0.114),
        color::AVCOL_SPC_SMPTE240M => (0.212, 0.087),
        color::AVCOL_SPC_FCC => (0.30, 0.11),
        // Unknown: what pictures of that size usually are.
        _ if c.primaries == color::AVCOL_PRI_BT2020 => (0.2627, 0.0593),
        _ if width >= 1280 || height > 576 => (0.2126, 0.0722),
        _ => (0.299, 0.114),
    };
    let kg = 1.0 - kr - kb;
    let a = [
        [1.0, 0.0, 2.0 * (1.0 - kr)],
        [
            1.0,
            -2.0 * (1.0 - kb) * kb / kg,
            -2.0 * (1.0 - kr) * kr / kg,
        ],
        [1.0, 2.0 * (1.0 - kb), 0.0],
    ];
    let d = p.depth.clamp(8, 16) as f32;
    let n = 2f32.powf(d) - 1.0;
    let m = 2f32.powf(d - 8.0);
    let k = p.scale;
    let ((ay, by), (ac, bc)) = match c.full {
        true => ((k, 0.0), (k, -2f32.powf(d - 1.0) / n)),
        false => (
            (k * n / (219.0 * m), -16.0 / 219.0),
            (k * n / (224.0 * m), -128.0 / 224.0),
        ),
    };
    let gray = p.mode == 3;
    let mut out = [[0.0f32; 4]; 3];
    for (row, a) in out.iter_mut().zip(a) {
        let (cb, cr) = if p.swapped {
            (a[2], a[1])
        } else {
            (a[1], a[2])
        };
        *row = match gray {
            true => [a[0] * ay, 0.0, 0.0, a[0] * by],
            false => [a[0] * ay, cb * ac, cr * ac, a[0] * by + (cb + cr) * bc],
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_come_out_right() {
        let p = Planes {
            mode: 0,
            formats: [DXGI_FORMAT_UNKNOWN; 3],
            sizes: [(0, 0); 3],
            count: 2,
            texel: [0; 3],
            scale: 1.0,
            depth: 8,
            swapped: false,
        };
        let apply = |m: &[[f32; 4]; 3], y: f32, cb: f32, cr: f32| {
            m.map(|r| r[0] * y + r[1] * cb + r[2] * cr + r[3])
        };
        let c = Colors {
            matrix: color::AVCOL_SPC_BT709,
            ..Default::default()
        };
        let m = matrix(&c, &p, 1920, 1080);
        // Limited range: 16 is black, 235 white, 128 no color.
        let black = apply(&m, 16.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0);
        let white = apply(&m, 235.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0);
        assert!(black.iter().all(|v| v.abs() < 1e-4), "{black:?}");
        assert!(white.iter().all(|v| (v - 1.0).abs() < 1e-4), "{white:?}");
        // BT.709 red: Y 63, Cb 102, Cr 240.
        let red = apply(&m, 63.0 / 255.0, 102.0 / 255.0, 240.0 / 255.0);
        assert!(
            (red[0] - 1.0).abs() < 0.02 && red[1].abs() < 0.02 && red[2].abs() < 0.03,
            "{red:?}"
        );
        // Ten bits in the high bits of 16 (P010): the same.
        let p10 = Planes {
            depth: 10,
            scale: 65535.0 / (1023.0 * 64.0),
            ..p
        };
        let m = matrix(&c, &p10, 1920, 1080);
        let w = apply(
            &m,
            940.0 * 64.0 / 65535.0,
            512.0 * 64.0 / 65535.0,
            512.0 * 64.0 / 65535.0,
        );
        assert!(w.iter().all(|v| (v - 1.0).abs() < 1e-3), "{w:?}");
        // Full range.
        let full = Colors { full: true, ..c };
        let m = matrix(&full, &p, 1920, 1080);
        let w = apply(&m, 1.0, 128.0 / 255.0, 128.0 / 255.0);
        assert!(w.iter().all(|v| (v - 1.0).abs() < 0.01), "{w:?}");
    }

    /// A gray picture of ten bits in PQ (HDR10), `code` its luma (limited range).
    fn pq_gray(code: u16) -> Option<Frame> {
        use crate::ffmpeg::*;
        let a = api().ok()?;
        let f = Frame::new().ok()?;
        // SAFETY: our own frame, given a buffer of its size and format, filled row by row.
        unsafe {
            let g = f.0;
            (*g).width = 16;
            (*g).height = 16;
            (*g).format = AV_PIX_FMT_YUV420P10LE;
            (*g).color_trc = AVCOL_TRC_SMPTE2084;
            (*g).color_primaries = AVCOL_PRI_BT2020;
            (*g).colorspace = AVCOL_SPC_BT2020_NCL;
            (*g).color_range = AVCOL_RANGE_MPEG;
            if (a.av_frame_get_buffer)(g, 0) < 0 {
                return None;
            }
            for (plane, value, rows) in [(0, code, 16), (1, 512, 8), (2, 512, 8)] {
                for y in 0..rows {
                    let row = (*g).data[plane]
                        .add(y * (*g).linesize[plane] as usize)
                        .cast::<u16>();
                    for x in 0..16 / if plane == 0 { 1 } else { 2 } {
                        *row.add(x) = value;
                    }
                }
            }
        }
        Some(f)
    }

    /// HDR10 is tone-mapped: darker stays darker, nothing past white, its peak is white.
    #[test]
    fn hdr_comes_out_in_order() {
        let Some(dark) = pq_gray(64) else {
            eprintln!("skipped: no FFmpeg");
            return;
        };
        let Ok(dev) = VideoDevice::new() else { return };
        let mut s = Screen::new(&dev, None).unwrap();
        let nits = |n: f32| {
            // PQ of `n` nits, as ten bits of limited range.
            let y = (n / 10_000.0).powf(0.159_301_76);
            let e = ((0.835_937_5 + 18.851_563 * y) / (1.0 + 18.6875 * y)).powf(78.84375);
            (64.0 + e * 876.0).round() as u16
        };
        let look = Look::default();
        let level = |s: &mut Screen, code: u16| {
            let f = pq_gray(code).unwrap();
            let p = s.picture(&f, &look, (16, 16)).unwrap();
            p.data[8 * 64 + 8 * 4 + 1]
        };
        let black = level(&mut s, 64);
        let _ = dark;
        let hundred = level(&mut s, nits(100.0));
        let white = level(&mut s, nits(203.0));
        let peak = level(&mut s, nits(1000.0));
        let over = level(&mut s, nits(4000.0));
        assert!(black < 4, "{black}");
        assert!(
            black < hundred && hundred < white && white < peak,
            "{hundred} {white} {peak}"
        );
        assert!(peak >= 250 && over >= 250, "{peak} {over}");
        assert!((150..250).contains(&hundred), "{hundred}");
    }

    #[test]
    fn turning_and_mirroring() {
        let mut look = Look::default();
        let plain = corners(&look, (1.0, 1.0));
        assert_eq!(plain, [[0.0, 0.0, 1.0, 0.0], [0.0, 1.0, 1.0, 1.0]]);
        look.turn = 1;
        // Clockwise: the top left of the screen shows the picture's bottom left.
        assert_eq!(corners(&look, (1.0, 1.0))[0][..2], [0.0, 1.0]);
        look.turn = 0;
        look.mirror = true;
        assert_eq!(corners(&look, (1.0, 1.0))[0][..2], [1.0, 0.0]);
        assert_eq!(
            quad([0.0, 0.0, 100.0, 50.0], (100, 50)),
            [-1.0, 1.0, 1.0, -1.0]
        );
    }
}
