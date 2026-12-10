//! Pictures drawn by shaders, for screen savers and wallpapers: a [`Gpu`] with what it can
//! draw ([`Shader`], [`Picture`]) and a [`Stage`] to draw on, which is a window or a picture
//! of its own. Triangles with a depth buffer and smooth edges, or a shader over everything.
//!
//! Shaders are HLSL, compiled when they are made by the compiler Windows has. Vertices are
//! numbers: attribute `i` of a vertex is `A<i>` to the shader. The uniforms are
//! `cbuffer U : register(b0) { float4 u[64]; }`, pictures `register(t0)` and on, and
//! `register(s0)` reads them smoothly, up to their edges (`s1`: over and over).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d3dcompiler/nf-d3dcompiler-d3dcompile>
//! - <https://learn.microsoft.com/en-us/windows/win32/direct3d11/dx-graphics-overviews>
//! - <https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/dxgi-flip-model>

use core::cell::RefCell;
use std::rc::Rc;

use crow_win32::{Error, Win};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_MWA_NO_WINDOW_CHANGES, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIDevice1, IDXGIFactory2, IDXGISwapChain1,
};
use windows::core::{Interface, PCSTR, s};

use crate::{Color, Pixels, Result};

/// How many numbers a shader is told ([`Draw::uniforms`]).
pub const UNIFORMS: usize = 256;

/// The Direct3D device, and the states everything is drawn with.
pub struct Gpu {
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    uniforms: ID3D11Buffer,
    vertices: RefCell<(ID3D11Buffer, usize)>,
    samplers: [Option<ID3D11SamplerState>; 2],
    raster: ID3D11RasterizerState,
    /// With and without depth.
    depth: [ID3D11DepthStencilState; 2],
    /// Over what is there, and added to it.
    blend: [ID3D11BlendState; 2],
}

/// How something covers what is there.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Blend {
    #[default]
    Solid,
    /// By its alpha (colors are premultiplied).
    Over,
    /// As light.
    Add,
}

pub struct Shader {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    layout: Option<ID3D11InputLayout>,
    /// Numbers of a vertex.
    stride: usize,
}

/// A picture shaders can read.
pub struct Picture {
    view: ID3D11ShaderResourceView,
    pub size: (u32, u32),
}

/// Something to draw.
#[derive(Default)]
pub struct Draw<'a> {
    /// The corners of triangles, three by three; none: the shader covers everything (its
    /// vertex shader gets `SV_VertexID` 0 to 2).
    pub vertices: &'a [f32],
    pub uniforms: &'a [f32],
    pub pictures: &'a [&'a Picture],
    pub blend: Blend,
    /// What is farther away than what is there stays hidden.
    pub depth: bool,
}

fn some<T>(t: Option<T>) -> Result<T> {
    t.ok_or_else(Error::empty)
}

fn dynamic_buffer(d3d: &ID3D11Device, bytes: usize, bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut b = None;
    // SAFETY: live device; `desc` and the out-pointer outlive the call.
    unsafe { d3d.CreateBuffer(&desc, None, Some(&mut b))? };
    some(b)
}

fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let (mut code, mut errors) = (None, None);
    // SAFETY: the source and its length travel together; out-pointers are locals; names are
    // static strings.
    let r = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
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
        eprintln!("shader: {}", String::from_utf8_lossy(bytes(e)));
    }
    r?;
    some(code)
}

fn bytes(b: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob's bytes live and stay as they are as long as it does.
    unsafe { core::slice::from_raw_parts(b.GetBufferPointer().cast(), b.GetBufferSize()) }
}

impl Gpu {
    /// The graphics card, or a software one where there is none.
    pub fn new() -> Result<Rc<Self>> {
        let device = |driver| {
            let (mut d3d, mut context) = (None, None);
            // SAFETY: no adapter and no software module (both chosen by the driver type);
            // the out-pointers outlive the call.
            unsafe {
                D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    Some(&mut context),
                )?;
            }
            Ok::<_, Error>((some(d3d)?, some(context)?))
        };
        let (d3d, context): (ID3D11Device, ID3D11DeviceContext) =
            device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| device(D3D_DRIVER_TYPE_WARP))?;
        let sampler = |mode| {
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: mode,
                AddressV: mode,
                AddressW: mode,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut out = None;
            // SAFETY: live device; `desc` and the out-pointer outlive the call.
            unsafe { d3d.CreateSamplerState(&desc, Some(&mut out))? };
            Ok::<_, Error>(out)
        };
        let depth = |on: bool| {
            let desc = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: on.into(),
                DepthWriteMask: match on {
                    true => D3D11_DEPTH_WRITE_MASK_ALL,
                    false => D3D11_DEPTH_WRITE_MASK_ZERO,
                },
                DepthFunc: D3D11_COMPARISON_LESS_EQUAL,
                ..Default::default()
            };
            let mut out = None;
            // SAFETY: as above.
            unsafe { d3d.CreateDepthStencilState(&desc, Some(&mut out))? };
            some(out)
        };
        let blend = |dest| {
            let mut desc = D3D11_BLEND_DESC::default();
            desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: dest,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: dest,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut out = None;
            // SAFETY: as above.
            unsafe { d3d.CreateBlendState(&desc, Some(&mut out))? };
            some(out)
        };
        let raster = {
            let desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                MultisampleEnable: true.into(),
                ..Default::default()
            };
            let mut out = None;
            // SAFETY: as above.
            unsafe { d3d.CreateRasterizerState(&desc, Some(&mut out))? };
            some(out)?
        };
        const ROOM: usize = 64 * 1024;
        Ok(Rc::new(Self {
            uniforms: dynamic_buffer(&d3d, UNIFORMS * 4, D3D11_BIND_CONSTANT_BUFFER)?,
            vertices: RefCell::new((
                dynamic_buffer(&d3d, ROOM * 4, D3D11_BIND_VERTEX_BUFFER)?,
                ROOM,
            )),
            samplers: [
                sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?,
                sampler(D3D11_TEXTURE_ADDRESS_WRAP)?,
            ],
            raster,
            depth: [depth(true)?, depth(false)?],
            blend: [blend(D3D11_BLEND_INV_SRC_ALPHA)?, blend(D3D11_BLEND_ONE)?],
            d3d,
            context,
        }))
    }

    /// Compiles a shader with a vertex shader `vs` and a pixel shader `ps`; `attributes` is
    /// how many numbers each attribute of a vertex has (1 to 4).
    pub fn shader(&self, source: &str, attributes: &[u32]) -> Result<Shader> {
        let vs = compile(source, s!("vs"), s!("vs_5_0"))?;
        let ps = compile(source, s!("ps"), s!("ps_5_0"))?;
        let mut at = 0;
        let parts: Vec<D3D11_INPUT_ELEMENT_DESC> = attributes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let offset = at * 4;
                at += n;
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: s!("A"),
                    SemanticIndex: i as u32,
                    Format: match n {
                        1 => DXGI_FORMAT_R32_FLOAT,
                        2 => DXGI_FORMAT_R32G32_FLOAT,
                        3 => DXGI_FORMAT_R32G32B32_FLOAT,
                        _ => DXGI_FORMAT_R32G32B32A32_FLOAT,
                    },
                    AlignedByteOffset: offset,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    ..Default::default()
                }
            })
            .collect();
        let (mut vertex, mut pixel, mut layout) = (None, None, None);
        // SAFETY: live device; the shaders' code is what the compiler made; everything
        // outlives the calls.
        unsafe {
            self.d3d
                .CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
            self.d3d
                .CreatePixelShader(bytes(&ps), None, Some(&mut pixel))?;
            if !parts.is_empty() {
                self.d3d
                    .CreateInputLayout(&parts, bytes(&vs), Some(&mut layout))?;
            }
        }
        Ok(Shader {
            vertex: some(vertex)?,
            pixel: some(pixel)?,
            layout,
            stride: at as usize,
        })
    }

    /// Makes a picture for shaders; it stays sharp when it is drawn smaller.
    pub fn picture(&self, p: &Pixels) -> Result<Picture> {
        let mut desc = texture_desc((p.width, p.height), 1, DXGI_FORMAT_B8G8R8A8_UNORM);
        desc.MipLevels = 0; // all of them
        desc.BindFlags = (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32;
        desc.MiscFlags = D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32;
        if p.data.len() < (p.width * p.height * 4) as usize {
            return Err(Error::empty());
        }
        let (mut t, mut view) = (None, None);
        // SAFETY: live device; the pixels are as many as the size says (checked above).
        unsafe {
            self.d3d.CreateTexture2D(&desc, None, Some(&mut t))?;
            let t: ID3D11Texture2D = some(t)?;
            self.context.UpdateSubresource(
                &t,
                0,
                None,
                p.data.as_ptr().cast(),
                p.width * 4,
                p.width * p.height * 4,
            );
            self.d3d
                .CreateShaderResourceView(&t, None, Some(&mut view))?;
            let view = some(view)?;
            self.context.GenerateMips(&view);
            Ok(Picture {
                view,
                size: (p.width, p.height),
            })
        }
    }

    fn fill(&self, buffer: &ID3D11Buffer, data: &[f32]) -> Result<()> {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a dynamic buffer with room for `data` (the callers see to it), mapped for
        // writing only while it is written.
        unsafe {
            self.context
                .Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            core::ptr::copy_nonoverlapping(data.as_ptr(), m.pData.cast::<f32>(), data.len());
            self.context.Unmap(buffer, 0);
        }
        Ok(())
    }
}

fn texture_desc(size: (u32, u32), samples: u32, format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: samples,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    }
}

/// What a frame is drawn on before it is shown.
struct Canvas {
    texture: ID3D11Texture2D,
    color: ID3D11RenderTargetView,
    depth: ID3D11DepthStencilView,
}

/// Somewhere to draw: a window's inside, or a picture.
pub struct Stage {
    gpu: Rc<Gpu>,
    chain: Option<IDXGISwapChain1>,
    canvas: Canvas,
    size: (u32, u32),
}

/// A frame being drawn.
pub struct Scene<'a> {
    gpu: &'a Gpu,
    pub size: (u32, u32),
}

impl Stage {
    /// The inside of a window, which is not resized any more. `scale` below 1 draws fewer
    /// pixels than the window has, for shaders that take long.
    pub fn window(gpu: &Rc<Gpu>, win: Win, scale: f32) -> Result<Self> {
        let (w, h) = win.client_size_px();
        let part = |n: u32| ((n as f32 * scale) as u32).max(1);
        let size = (part(w), part(h));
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
            ..Default::default()
        };
        let hwnd = win.hwnd().raw();
        // SAFETY: live device and our own window; `desc` outlives the call.
        let chain = unsafe {
            let dxgi: IDXGIDevice1 = gpu.d3d.cast()?;
            let _ = dxgi.SetMaximumFrameLatency(1);
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(&gpu.d3d, hwnd, &desc, None, None)?;
            let _ = factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            chain
        };
        Ok(Self {
            canvas: Self::canvas(gpu, size)?,
            gpu: gpu.clone(),
            chain: Some(chain),
            size,
        })
    }

    /// A picture of so many pixels ([`Stage::pixels`]).
    pub fn picture(gpu: &Rc<Gpu>, size: (u32, u32)) -> Result<Self> {
        Ok(Self {
            canvas: Self::canvas(gpu, size)?,
            gpu: gpu.clone(),
            chain: None,
            size,
        })
    }

    fn canvas(gpu: &Gpu, size: (u32, u32)) -> Result<Canvas> {
        const SAMPLES: u32 = 4; // every Direct3D 11 device has them
        let mut color = texture_desc(size, SAMPLES, DXGI_FORMAT_B8G8R8A8_UNORM);
        color.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        let mut depth = texture_desc(size, SAMPLES, DXGI_FORMAT_D32_FLOAT);
        depth.BindFlags = D3D11_BIND_DEPTH_STENCIL.0 as u32;
        let (mut c, mut d, mut cv, mut dv) = (None, None, None, None);
        // SAFETY: live device; everything outlives the calls.
        unsafe {
            gpu.d3d.CreateTexture2D(&color, None, Some(&mut c))?;
            gpu.d3d.CreateTexture2D(&depth, None, Some(&mut d))?;
            let (c, d): (ID3D11Texture2D, ID3D11Texture2D) = (some(c)?, some(d)?);
            gpu.d3d.CreateRenderTargetView(&c, None, Some(&mut cv))?;
            gpu.d3d.CreateDepthStencilView(&d, None, Some(&mut dv))?;
            let out = Canvas {
                texture: c,
                color: some(cv)?,
                depth: some(dv)?,
            };
            gpu.context
                .ClearRenderTargetView(&out.color, &[0.0, 0.0, 0.0, 1.0]);
            gpu.context
                .ClearDepthStencilView(&out.depth, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            Ok(out)
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Draws: on `clear`, or on what was drawn before.
    pub fn draw(&mut self, clear: Option<Color>, f: impl FnOnce(&Scene<'_>)) {
        let c = &self.gpu.context;
        let t = &self.canvas;
        // SAFETY: live objects of one device.
        unsafe {
            if let Some(k) = clear {
                c.ClearRenderTargetView(&t.color, &[k.r, k.g, k.b, 1.0]);
                c.ClearDepthStencilView(&t.depth, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            }
            c.OMSetRenderTargets(Some(&[Some(t.color.clone())]), &t.depth);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            c.RSSetState(&self.gpu.raster);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let u = [Some(self.gpu.uniforms.clone())];
            c.VSSetConstantBuffers(0, Some(&u));
            c.PSSetConstantBuffers(0, Some(&u));
            c.PSSetSamplers(0, Some(&self.gpu.samplers));
        }
        f(&Scene {
            gpu: &self.gpu,
            size: self.size,
        });
    }

    fn resolve(&self, to: &ID3D11Texture2D) {
        // SAFETY: live textures of one device, size and format.
        unsafe {
            self.gpu.context.ResolveSubresource(
                to,
                0,
                &self.canvas.texture,
                0,
                DXGI_FORMAT_B8G8R8A8_UNORM,
            );
        }
    }

    /// Shows what was drawn, every `every`-th time the display refreshes (and waits for
    /// that); 0 does not wait. False when nobody can see it now.
    pub fn show(&mut self, every: u32) -> Result<bool> {
        let Some(chain) = &self.chain else {
            return Ok(true);
        };
        // SAFETY: live swap chain of our own window; its buffer is let go of at the end.
        let r = unsafe {
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            self.resolve(&back);
            chain.Present(every, DXGI_PRESENT(0))
        };
        r.ok()?;
        Ok(r != windows::Win32::Foundation::DXGI_STATUS_OCCLUDED)
    }

    /// What was drawn.
    pub fn pixels(&self) -> Result<Pixels> {
        let (w, h) = self.size;
        let flat = texture_desc(self.size, 1, DXGI_FORMAT_B8G8R8A8_UNORM);
        let mut read = flat;
        read.Usage = D3D11_USAGE_STAGING;
        read.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut data = vec![0u8; (w * h * 4) as usize];
        let (mut a, mut b) = (None, None);
        let c = &self.gpu.context;
        // SAFETY: live device; the mapped rows are `RowPitch` bytes apart, each with at least
        // `w * 4`, and are read while they are mapped.
        unsafe {
            let d3d = &self.gpu.d3d;
            d3d.CreateTexture2D(&flat, None, Some(&mut a))?;
            d3d.CreateTexture2D(&read, None, Some(&mut b))?;
            let (a, b): (ID3D11Texture2D, ID3D11Texture2D) = (some(a)?, some(b)?);
            self.resolve(&a);
            c.CopyResource(&b, &a);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&b, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let row = (w * 4) as usize;
            for (y, line) in data.chunks_exact_mut(row).enumerate() {
                let from = m.pData.cast::<u8>().add(y * m.RowPitch as usize);
                core::ptr::copy_nonoverlapping(from, line.as_mut_ptr(), row);
            }
            c.Unmap(&b, 0);
        }
        for p in data.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        Ok(Pixels {
            width: w,
            height: h,
            data,
        })
    }
}

impl Scene<'_> {
    /// Width by height.
    pub fn aspect(&self) -> f32 {
        self.size.0 as f32 / self.size.1.max(1) as f32
    }

    /// Draws something; errors are reported once on stderr.
    pub fn draw(&self, shader: &Shader, d: &Draw<'_>) {
        if let Err(e) = self.try_draw(shader, d) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| eprintln!("drawing: {e}"));
        }
    }

    fn try_draw(&self, shader: &Shader, d: &Draw<'_>) -> Result<()> {
        let c = &self.gpu.context;
        let mut uniforms = [0.0f32; UNIFORMS];
        let n = d.uniforms.len().min(UNIFORMS);
        uniforms[..n].copy_from_slice(&d.uniforms[..n]);
        self.gpu.fill(&self.gpu.uniforms, &uniforms)?;
        let mut count = 3;
        if let Some(n) = d.vertices.len().checked_div(shader.stride) {
            count = n;
            if count == 0 {
                return Ok(());
            }
            let mut room = self.gpu.vertices.borrow_mut();
            if room.1 < d.vertices.len() {
                let n = d.vertices.len().next_power_of_two();
                *room = (
                    dynamic_buffer(&self.gpu.d3d, n * 4, D3D11_BIND_VERTEX_BUFFER)?,
                    n,
                );
            }
            self.gpu.fill(&room.0, d.vertices)?;
            let (buffer, stride, offset) = ([Some(room.0.clone())], shader.stride as u32 * 4, 0u32);
            // SAFETY: one buffer with its stride and offset, which outlive the call.
            unsafe {
                c.IASetVertexBuffers(0, 1, Some(buffer.as_ptr()), Some(&stride), Some(&offset));
            }
        }
        let views: Vec<_> = d.pictures.iter().map(|p| Some(p.view.clone())).collect();
        let blend = match d.blend {
            Blend::Solid => None,
            Blend::Over => Some(&self.gpu.blend[0]),
            Blend::Add => Some(&self.gpu.blend[1]),
        };
        // SAFETY: live objects of one device; as many vertices as the buffer was filled with.
        unsafe {
            c.IASetInputLayout(shader.layout.as_ref());
            c.VSSetShader(&shader.vertex, None);
            c.PSSetShader(&shader.pixel, None);
            if !views.is_empty() {
                c.PSSetShaderResources(0, Some(&views));
            }
            c.OMSetBlendState(blend, None, u32::MAX);
            c.OMSetDepthStencilState(&self.gpu.depth[usize::from(!d.depth)], 0);
            c.Draw(count as u32, 0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_triangles_and_everything() {
        let gpu = Gpu::new().unwrap();
        let all = gpu
            .shader(
                "cbuffer U : register(b0) { float4 u[64]; }
                 float4 vs(uint i : SV_VertexID) : SV_Position {
                     return float4(float2((i << 1) & 2, i & 2) * 2 - 1, 0, 1); }
                 float4 ps() : SV_Target { return u[0]; }",
                &[],
            )
            .unwrap();
        let corner = gpu
            .shader(
                "float4 vs(float2 p : A0, float3 c : A1, out float3 k : K) : SV_Position {
                     k = c; return float4(p, 0.5, 1); }
                 float4 ps(float4 p : SV_Position, float3 k : K) : SV_Target {
                     return float4(k, 1); }",
                &[2, 3],
            )
            .unwrap();
        let mut s = Stage::picture(&gpu, (16, 16)).unwrap();
        #[rustfmt::skip]
        let green = [
            -1.0, 1.0, 0.0, 1.0, 0.0,
             0.0, 1.0, 0.0, 1.0, 0.0,
            -1.0, 0.0, 0.0, 1.0, 0.0,
        ];
        s.draw(Some(Color::rgba(0, 0, 255, 1.0)), |s| {
            s.draw(
                &all,
                &Draw {
                    uniforms: &[0.5, 0.0, 0.0, 0.5],
                    blend: Blend::Over,
                    ..Default::default()
                },
            );
            s.draw(
                &corner,
                &Draw {
                    vertices: &green,
                    depth: true,
                    ..Default::default()
                },
            );
        });
        let p = s.pixels().unwrap();
        let at = |x: usize, y: usize| &p.data[(y * 16 + x) * 4..][..3];
        assert_eq!(at(1, 1), [0, 255, 0]); // blue, green, red
        let k = at(14, 14);
        assert!(k[0].abs_diff(128) < 3 && k[2].abs_diff(128) < 3, "{k:?}");
        assert!(gpu.shader("nonsense", &[]).is_err());
        let one = Pixels {
            width: 2,
            height: 2,
            data: vec![9; 16],
        };
        assert_eq!(gpu.picture(&one).unwrap().size, (2, 2));
    }
}
