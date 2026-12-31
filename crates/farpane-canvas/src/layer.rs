//! Draws the picture on a layer of its own beneath GPUI's, from any one thread.
//!
//! GPUI's content must be on the window's upper layer, which takes the change in
//! `vendor/gpui_renderer_d3d11`, and the window must have a transparent
//! background. The picture shows wherever GPUI paints nothing.

use std::mem::MaybeUninit;
use std::slice;

use farpane_protocol::frame::{Rect, plane_len};
use windows::Win32::Foundation::{CloseHandle, E_INVALIDARG, HANDLE, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{Error, Interface, PCSTR, Result, s};

use crate::view::View;

const SHADER: &str = "
cbuffer View : register(b0) { float2 origin; float2 picture; float scale; float2 chroma; };
Texture2D<float4> pixels : register(t0);
Texture2D<float> planes[3] : register(t0);
SamplerState smooth : register(s0);

float4 vertex(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 pixel(float4 at : SV_Position) : SV_Target {
    float2 from = (at.xy - origin) / scale;
    if (any(from < 0) || any(from >= picture)) return float4(0, 0, 0, 1);
    // At a whole-number scale each picture pixel covers whole window pixels, so
    // nothing may be blended.
    if (scale == floor(scale)) return float4(pixels.Load(int3(floor(from), 0)).rgb, 1);
    return float4(pixels.SampleLevel(smooth, from / picture, 0).rgb, 1);
}

// Full-range BT.709 with Display P3's colors, shown as sRGB.
float4 video(float4 at : SV_Position) : SV_Target {
    float2 from = (at.xy - origin) / scale;
    if (any(from < 0) || any(from >= picture)) return float4(0, 0, 0, 1);
    float3 ycc;
    ycc.x = scale == 1 ? planes[0].Load(int3(from, 0))
                       : planes[0].SampleLevel(smooth, from / picture, 0);
    [unroll] for (int i = 1; i < 3; i++) {
        // One sample for four pixels stands at the left two, halfway down.
        if (chroma.x > 0)
            ycc[i] = planes[i].SampleLevel(smooth, (from + float2(0.5, 0)) / chroma, 0);
        else
            ycc[i] = scale == 1 ? planes[i].Load(int3(from, 0))
                                : planes[i].SampleLevel(smooth, from / picture, 0);
    }
    ycc.yz -= 128.0 / 255;
    float3 p3 = saturate(float3(
        ycc.x + 1.5748 * ycc.z,
        ycc.x - 0.187324 * ycc.y - 0.468124 * ycc.z,
        ycc.x + 1.8556 * ycc.y));
    float3 light = p3 <= 0.04045 ? p3 / 12.92 : pow(abs(p3 + 0.055) / 1.055, 2.4);
    light = saturate(float3(
        dot(light, float3(1.224940, -0.224940, 0)),
        dot(light, float3(-0.042057, 1.042057, 0)),
        dot(light, float3(-0.019638, -0.078636, 1.098274))));
    float3 srgb = light <= 0.0031308 ? light * 12.92 : 1.055 * pow(abs(light), 1 / 2.4) - 0.055;
    return float4(srgb, 1);
}";

/// Wider and taller than any window.
const EVERYWHERE: f32 = 32_768.0;
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
const FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

/// The shader's `View`, padded to the 16 bytes a buffer needs.
#[repr(C)]
struct Constants {
    origin: [f32; 2],
    picture: [f32; 2],
    scale: f32,
    /// How many pixels the color planes cover if they have one sample for four
    /// pixels, or 0.
    chroma: [f32; 2],
    padding: f32,
}

/// What the picture's textures hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pixels,
    /// Y, Cb and Cr. The last two may have half the size.
    Video {
        half: bool,
    },
}

/// Some rows of a video picture.
pub struct Rows<'a> {
    pub top: u16,
    pub count: u16,
    /// Y, Cb and Cr in 8 bits, each with how far apart its rows start. Only the rows
    /// have to be written, and not what is between them.
    pub planes: [(&'a [MaybeUninit<u8>], usize); 3],
}

/// What stays the same for every frame.
struct Shaders {
    /// The buffer that holds the view.
    constants: ID3D11Buffer,
    pixels: ID3D11PixelShader,
    video: ID3D11PixelShader,
}

/// A picture on the graphics card.
struct Uploaded {
    size: (u16, u16),
    kind: Kind,
    /// One of the Mac's pixels, or three planes of video.
    textures: Vec<ID3D11Texture2D>,
    /// How the shader reads them.
    views: Vec<Option<ID3D11ShaderResourceView>>,
}

pub struct Layer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain2,
    /// Signaled when Windows can take another frame.
    ready: HANDLE,
    target: Option<ID3D11RenderTargetView>,
    window: (u32, u32),
    picture: Option<Uploaded>,
    /// The picture of the last session, with where it was.
    last: Option<(Uploaded, View)>,
    /// Where the picture was shown.
    view: Option<View>,
    shaders: Shaders,
    /// These keep the layer in the window.
    _composition: (IDCompositionDevice, IDCompositionTarget),
}

impl Layer {
    /// A window can have one such layer. It is black until the first upload.
    pub fn new(hwnd: HWND) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: Every pointer is to a local that outlives its call, and
        // Windows checks the window handle.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device: ID3D11Device = made(device)?;
        let context: ID3D11DeviceContext = made(context)?;
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: As above.
        unsafe {
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let swap_chain = swap_chain(&factory, &device, FLAGS)?;
            swap_chain.SetMaximumFrameLatency(1)?;

            // Behind the picture, or the desktop shows through while the
            // window grows faster than the picture's layer.
            let black = self::swap_chain(&factory, &device, DXGI_SWAP_CHAIN_FLAG(0))?;
            let target = render_target(&device, &black)?;
            context.ClearRenderTargetView(&target, &[0.0, 0.0, 0.0, 1.0]);
            black.Present(0, DXGI_PRESENT(0)).ok()?;

            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let everywhere = composition.CreateScaleTransform()?;
            everywhere.SetScaleX2(EVERYWHERE)?;
            everywhere.SetScaleY2(EVERYWHERE)?;
            let back = composition.CreateVisual()?;
            back.SetContent(&black)?;
            back.SetTransform(&everywhere)?;
            let front = composition.CreateVisual()?;
            front.SetContent(&swap_chain)?;
            let root = composition.CreateVisual()?;
            root.AddVisual(&back, false, None)?;
            root.AddVisual(&front, true, &back)?;
            let lower = composition.CreateTargetForHwnd(hwnd, false)?;
            lower.SetRoot(&root)?;
            composition.Commit()?;

            let shaders = set_up(&device, &context)?;
            // Acquire the owned handle last, so a failed setup cannot leak it.
            let ready = swap_chain.GetFrameLatencyWaitableObject();
            if ready.is_invalid() {
                return Err(Error::empty());
            }
            Ok(Self {
                device,
                context,
                swap_chain,
                ready,
                target: None,
                window: (1, 1),
                picture: None,
                last: None,
                view: None,
                shaders,
                _composition: (composition, lower),
            })
        }
    }

    /// The size of the picture, once there is one.
    pub fn picture(&self) -> Option<(u32, u32)> {
        let (width, height) = self.picture.as_ref()?.size;
        Some((width.into(), height.into()))
    }

    /// Another session draws from here on. What there is stays in the window until its
    /// first picture is shown, which can come in beside it.
    pub fn start_over(&mut self) {
        let last = self.picture.take().zip(self.view.take());
        self.last = last.or(self.last.take());
    }

    /// Copies these parts of a picture, given as BGRA pixels without gaps
    /// between rows. A picture of a new size starts out black.
    pub fn upload(&mut self, size: (u16, u16), bgra: &[u8], rects: &[Rect]) -> Result<()> {
        let row = usize::from(size.0) * 4;
        assert_eq!(bgra.len(), row * usize::from(size.1));
        let context = self.context.clone();
        let picture = self.prepare(size, Kind::Pixels)?;
        for rect in rects {
            assert!(rect.byte_len() > 0 && rect.check(size).is_ok());
            let first = usize::from(rect.y) * row + usize::from(rect.x) * 4;
            let area = D3D11_BOX {
                left: rect.x.into(),
                top: rect.y.into(),
                front: 0,
                right: u32::from(rect.x) + u32::from(rect.width),
                bottom: u32::from(rect.y) + u32::from(rect.height),
                back: 1,
            };
            // SAFETY: The assertions keep what Windows reads inside the slice
            // and what it writes inside the texture.
            unsafe {
                context.UpdateSubresource(
                    &picture.textures[0],
                    0,
                    Some(&area),
                    bgra[first..].as_ptr().cast(),
                    row as u32,
                    0,
                );
            }
        }
        Ok(())
    }

    /// Copies these rows of a video picture. With `half`, one sample of color
    /// stands for four pixels, and rows start at an even one. A picture of a new
    /// size or kind starts out empty.
    pub fn upload_video<'a>(
        &mut self,
        size: (u16, u16),
        half: bool,
        parts: impl IntoIterator<Item = Rows<'a>>,
    ) -> Result<()> {
        let context = self.context.clone();
        let picture = self.prepare(size, Kind::Video { half })?;
        for part in parts {
            let bottom = part.top.checked_add(part.count);
            let inside = bottom.is_some_and(|bottom| bottom <= size.1) && part.count > 0;
            if !inside || half && part.top % 2 != 0 {
                return Err(E_INVALIDARG.into());
            }
            for (plane, (bytes, pitch)) in part.planes.into_iter().enumerate() {
                let by = if half && plane > 0 { 2 } else { 1 };
                let (width, rows) = (size.0.div_ceil(by), part.count.div_ceil(by));
                let len = plane_len(width.into(), rows, pitch);
                if !len.is_some_and(|n| n <= bytes.len()) || pitch > u32::MAX as usize {
                    return Err(E_INVALIDARG.into());
                }
                let top = u32::from(part.top / by);
                let area = D3D11_BOX {
                    left: 0,
                    top,
                    front: 0,
                    right: width.into(),
                    bottom: top + u32::from(rows),
                    back: 1,
                };
                // SAFETY: The checked extent covers every row and the pitch fits
                // UINT. The rows are inside the texture, which `prepare` made.
                unsafe {
                    context.UpdateSubresource(
                        &picture.textures[plane],
                        0,
                        Some(&area),
                        bytes.as_ptr().cast(),
                        pitch as u32,
                        0,
                    );
                }
            }
        }
        Ok(())
    }

    /// Has textures of this size and kind.
    fn prepare(&mut self, size: (u16, u16), kind: Kind) -> Result<&Uploaded> {
        let picture = self.picture.take();
        let same = picture.filter(|picture| picture.size == size && picture.kind == kind);
        let picture = match same {
            Some(picture) => picture,
            None => self.new_picture(size, kind)?,
        };
        Ok(self.picture.insert(picture))
    }

    /// A black picture of this size.
    fn new_picture(&self, size: (u16, u16), kind: Kind) -> Result<Uploaded> {
        let (width, height) = size;
        let (format, sizes) = match kind {
            Kind::Pixels => (FORMAT, vec![(width, height)]),
            Kind::Video { half } => {
                let by = if half { 2 } else { 1 };
                let color = (width.div_ceil(by), height.div_ceil(by));
                (DXGI_FORMAT_R8_UNORM, vec![(width, height), color, color])
            }
        };
        let description = |(width, height): (u16, u16)| D3D11_TEXTURE2D_DESC {
            Width: width.into(),
            Height: height.into(),
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            ..Default::default()
        };
        let (mut textures, mut views) = (Vec::new(), Vec::new());
        for size in sizes {
            let (mut texture, mut pixels, mut target) = (None, None, None);
            // SAFETY: Output slots are local. The views are made on the same device and
            // retain their texture for the clear and subsequent draws. The context is
            // this layer's own, whose thread is the only one here.
            unsafe {
                self.device
                    .CreateTexture2D(&description(size), None, Some(&mut texture))?;
                let texture = made(texture)?;
                self.device
                    .CreateRenderTargetView(&texture, None, Some(&mut target))?;
                self.context
                    .ClearRenderTargetView(&made(target)?, &[0.0, 0.0, 0.0, 1.0]);
                self.device
                    .CreateShaderResourceView(&texture, None, Some(&mut pixels))?;
                textures.push(texture);
            }
            views.push(pixels);
        }
        Ok(Uploaded {
            size,
            kind,
            textures,
            views,
        })
    }

    /// Shows the picture, after waiting until Windows can take another frame. There
    /// has to be one.
    ///
    /// `aside` is how many pixels it is to the right of its place, or to the left if
    /// that is negative, on its way there. The window is as wide as what comes in, and
    /// the last session's picture leaves on the other side.
    pub fn show(&mut self, window: (u32, u32), view: &View, aside: f32) -> Result<()> {
        // SAFETY: The handle is open until `self` is dropped. Everything else belongs to
        // this layer, whose thread is the only one here.
        unsafe {
            WaitForSingleObject(self.ready, 1000);
            let target = match &self.target {
                Some(target) if self.window == window => target,
                _ => {
                    self.context.OMSetRenderTargets(None, None);
                    self.target = None;
                    self.swap_chain.ResizeBuffers(
                        0,
                        window.0.max(1),
                        window.1.max(1),
                        DXGI_FORMAT_UNKNOWN,
                        FLAGS,
                    )?;
                    self.window = window;
                    self.target
                        .insert(render_target(&self.device, &self.swap_chain)?)
                }
            };
            // Showing a frame takes the target away again.
            self.context
                .OMSetRenderTargets(Some(&[Some(target.clone())]), None);
        }
        let wide = window.0 as f32;
        if aside == 0.0 {
            self.last = None;
        }
        let picture = self.picture.as_ref().ok_or_else(Error::empty)?;
        let (from, to) = match self.last {
            Some(_) => (aside.clamp(0.0, wide), (wide + aside).clamp(0.0, wide)),
            // It is black beside the picture then.
            None => (0.0, wide),
        };
        self.paint(picture, view, (from, to));
        if let Some((last, view)) = &self.last {
            let (across, by) = match aside > 0.0 {
                true => ((0.0, from), aside - wide),
                false => ((to, wide), aside + wide),
            };
            let moved = View {
                origin: (view.origin.0 + by, view.origin.1),
                ..*view
            };
            self.paint(last, &moved, across);
        }
        self.view = Some(*view);
        // SAFETY: The swap chain belongs to this layer.
        unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)).ok() }
    }

    /// Draws a picture on a part of the window, from there to there across.
    fn paint(&self, picture: &Uploaded, view: &View, (from, to): (f32, f32)) {
        let covered = |length: u16| f32::from(length.div_ceil(2)) * 2.0;
        let (width, height) = picture.size;
        let constants = Constants {
            origin: view.origin.into(),
            picture: [width.into(), height.into()],
            scale: view.scale,
            chroma: match picture.kind {
                Kind::Video { half: true } => [covered(width), covered(height)],
                _ => [0.0; 2],
            },
            padding: 0.0,
        };
        let shader = match picture.kind {
            Kind::Pixels => &self.shaders.pixels,
            Kind::Video { .. } => &self.shaders.video,
        };
        let part = D3D11_VIEWPORT {
            TopLeftX: from,
            Width: to - from,
            Height: self.window.1 as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        if part.Width <= 0.0 {
            return;
        }
        // SAFETY: `constants` is as long as the buffer it replaces, and Direct3D takes
        // its own references to the rest before the slices expire.
        unsafe {
            self.context.UpdateSubresource(
                &self.shaders.constants,
                0,
                None,
                (&raw const constants).cast(),
                0,
                0,
            );
            self.context.RSSetViewports(Some(slice::from_ref(&part)));
            self.context.PSSetShaderResources(0, Some(&picture.views));
            self.context.PSSetShader(shader, None);
            self.context.Draw(3, 0);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: The handle is ours and nothing uses it after this.
        let _ = unsafe { CloseHandle(self.ready) };
    }
}

/// Windows fills these in whenever the call that makes them succeeds.
fn made<T>(value: Option<T>) -> Result<T> {
    value.ok_or_else(Error::empty)
}

fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D11Device,
    flags: DXGI_SWAP_CHAIN_FLAG,
) -> Result<IDXGISwapChain2> {
    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: 1,
        Height: 1,
        Format: FORMAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        // Nothing here is see-through, but this has Windows compose the picture.
        // Otherwise it goes straight to the screen, where G-Sync takes it for a
        // game's, and a 240 Hz monitor jumps between 4 and 24 ms a refresh and
        // flickers. Waiting for two refreshes also helps, but halves 60 Hz.
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: flags.0 as u32,
        ..Default::default()
    };
    // SAFETY: Windows reads the local descriptor during the call.
    unsafe { factory.CreateSwapChainForComposition(device, &description, None)? }.cast()
}

fn render_target(
    device: &ID3D11Device,
    swap_chain: &IDXGISwapChain2,
) -> Result<ID3D11RenderTargetView> {
    let mut target = None;
    // SAFETY: The back buffer lives through view creation and the output is local.
    unsafe {
        let buffer: ID3D11Texture2D = swap_chain.GetBuffer(0)?;
        device.CreateRenderTargetView(&buffer, None, Some(&mut target))?;
    }
    made(target)
}

/// Sets and makes everything that stays the same for every frame.
///
/// # Safety
/// The caller must exclusively use this device's immediate context.
unsafe fn set_up(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Shaders> {
    let (mut vertex, mut pixels, mut video) = (None, None, None);
    let (mut constants, mut smooth) = (None, None);
    let buffer = D3D11_BUFFER_DESC {
        ByteWidth: size_of::<Constants>() as u32,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        ..Default::default()
    };
    let sampler = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        ..Default::default()
    };
    // SAFETY: The shader names and profiles are static C strings. Each
    // compiled blob lives through creation of its shader on this device.
    unsafe {
        let code = compile(s!("vertex"), s!("vs_4_0"))?;
        device.CreateVertexShader(bytes(&code), None, Some(&mut vertex))?;
        let code = compile(s!("pixel"), s!("ps_4_0"))?;
        device.CreatePixelShader(bytes(&code), None, Some(&mut pixels))?;
        let code = compile(s!("video"), s!("ps_4_0"))?;
        device.CreatePixelShader(bytes(&code), None, Some(&mut video))?;
        device.CreateBuffer(&buffer, None, Some(&mut constants))?;
        device.CreateSamplerState(&sampler, Some(&mut smooth))?;
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(vertex.as_ref(), None);
        context.PSSetConstantBuffers(0, Some(slice::from_ref(&constants)));
        context.PSSetSamplers(0, Some(&[smooth]));
    }
    Ok(Shaders {
        constants: made(constants)?,
        pixels: made(pixels)?,
        video: made(video)?,
    })
}

/// # Safety
/// Both arguments must point to terminated strings valid for this call.
unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    // SAFETY: The source has the exact byte count passed below, the caller
    // supplies valid names and the output slot lives until compilation ends.
    unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            None,
        )?;
    }
    made(code)
}

/// # Safety
/// The blob must contain initialized bytecode and remain immutable while borrowed.
unsafe fn bytes(code: &ID3DBlob) -> &[u8] {
    // SAFETY: The blob owns this many bytes for as long as it lives.
    unsafe { slice::from_raw_parts(code.GetBufferPointer().cast(), code.GetBufferSize()) }
}
