use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1Factory1, D2D1_FACTORY_TYPE_MULTI_THREADED,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11BlendState, ID3D11Device, ID3D11DeviceContext,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIFactory2, IDXGIAdapter};

use crate::shaders::{CompiledGlassShaders, GlassUniforms, KawaseUniforms};

/// Reusable offscreen ping-pong render targets for `RenderDevice::blur_backdrop_into`.
pub struct BlurScratch {
    width: u32,
    height: u32,
    _tex_a: ID3D11Texture2D,
    rtv_a: ID3D11RenderTargetView,
    srv_a: ID3D11ShaderResourceView,
    _tex_b: ID3D11Texture2D,
    rtv_b: ID3D11RenderTargetView,
    srv_b: ID3D11ShaderResourceView,
}

pub struct RenderDevice {
    pub d3d_device: ID3D11Device,
    pub d3d_context: ID3D11DeviceContext,
    pub dxgi_factory: IDXGIFactory2,
    pub dcomp_device: IDCompositionDevice,
    pub d2d_factory: ID2D1Factory1,
    pub d2d_device: ID2D1Device,
    pub dwrite_factory: IDWriteFactory,
    pub shaders: CompiledGlassShaders,
    pub premul_blend: ID3D11BlendState,
    pub default_backdrop_srv: ID3D11ShaderResourceView,
    pub lock: Mutex<()>,
    device_lost: AtomicBool,
}

impl RenderDevice {
    pub fn new() -> Result<Arc<Self>> {
        unsafe {
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            let levels = [D3D_FEATURE_LEVEL_11_0];
            let mut d3d_device = None;
            let mut d3d_context = None;

            let hr = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                Some(&mut d3d_context),
            );
            if hr.is_err() {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_device),
                    None,
                    Some(&mut d3d_context),
                )?;
            }

            let d3d_device = d3d_device.context("D3D11 device missing")?;
            let d3d_context = d3d_context.context("D3D11 context missing")?;
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;
            let adapter: IDXGIAdapter = dxgi_device.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;

            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let shaders = CompiledGlassShaders::compile_all(&d3d_device)?;

            let blend_desc = D3D11_BLEND_DESC {
                RenderTarget: [
                    D3D11_RENDER_TARGET_BLEND_DESC {
                        BlendEnable: true.into(),
                        SrcBlend: D3D11_BLEND_ONE,
                        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                        BlendOp: D3D11_BLEND_OP_ADD,
                        SrcBlendAlpha: D3D11_BLEND_ONE,
                        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                        BlendOpAlpha: D3D11_BLEND_OP_ADD,
                        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                    },
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                ],
                ..Default::default()
            };
            let mut premul_blend = None;
            d3d_device.CreateBlendState(&blend_desc, Some(&mut premul_blend))?;
            let premul_blend = premul_blend.unwrap();

            let default_backdrop_srv = Self::create_synthetic_backdrop_srv(&d3d_device)?;

            #[allow(clippy::arc_with_non_send_sync)]
            Ok(Arc::new(Self {
                d3d_device,
                d3d_context,
                dxgi_factory,
                dcomp_device,
                d2d_factory,
                d2d_device,
                dwrite_factory,
                shaders,
                premul_blend,
                default_backdrop_srv,
                lock: Mutex::new(()),
                device_lost: AtomicBool::new(false),
            }))
        }
    }

    /// Creates a subtle atmospheric gradient backdrop texture used when no desktop/wallpaper
    /// sample has been bound yet, giving Liquid Glass realistic soft depth immediately.
    unsafe fn create_synthetic_backdrop_srv(
        device: &ID3D11Device,
    ) -> Result<ID3D11ShaderResourceView> {
        let w = 64u32;
        let h = 64u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let u = x as f32 / (w - 1) as f32;
                let v = y as f32 / (h - 1) as f32;
                let r = (28.0 + u * 36.0 + (1.0 - v) * 28.0) as u8;
                let g = (44.0 + u * 48.0 + (1.0 - v) * 42.0) as u8;
                let b = (78.0 + u * 54.0 + (1.0 - v) * 60.0) as u8;
                let idx = ((y * w + x) * 4) as usize;
                // BGRA8
                pixels[idx] = b;
                pixels[idx + 1] = g;
                pixels[idx + 2] = r;
                pixels[idx + 3] = 255;
            }
        }
        Self::create_srv_from_bgra(device, w, h, &pixels)
    }

    /// Creates an immutable BGRA8 shader resource view from raw pixel bytes.
    ///
    /// # Safety
    /// Caller must provide a valid D3D11 device and a slice of at least `width * height * 4` bytes.
    pub unsafe fn create_srv_from_bgra(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> Result<ID3D11ShaderResourceView> {
        const MAX_TEXTURE_DIM: u32 = 16384;
        if width == 0 || height == 0 || width > MAX_TEXTURE_DIM || height > MAX_TEXTURE_DIM {
            anyhow::bail!("invalid BGRA texture dimensions: {width}x{height}");
        }
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| anyhow::anyhow!("BGRA buffer dimensions overflow: {width}x{height}"))?;
        if bgra.len() < expected_len {
            anyhow::bail!(
                "BGRA buffer too small for {width}x{height}: got {} bytes, need {expected_len}",
                bgra.len()
            );
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let sub = D3D11_SUBRESOURCE_DATA {
            pSysMem: bgra.as_ptr() as *const _,
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        device.CreateTexture2D(&desc, Some(&sub), Some(&mut tex))?;
        let tex = tex.context("CreateTexture2D returned null")?;
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
        srv.context("CreateShaderResourceView returned null")
    }

    pub fn update_constant_buffer<T: Copy>(
        &self,
        buf: &windows::Win32::Graphics::Direct3D11::ID3D11Buffer,
        data: &T,
    ) {
        let size = std::mem::size_of::<T>();
        if size == 0 {
            return;
        }
        unsafe {
            let mut desc = D3D11_BUFFER_DESC::default();
            buf.GetDesc(&mut desc);
            if (desc.ByteWidth as usize) < size {
                tracing::warn!(
                    "constant buffer too small: ByteWidth={} < size_of::<T>()={size}",
                    desc.ByteWidth
                );
                return;
            }
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .d3d_context
                .Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .is_ok()
            {
                if !mapped.pData.is_null() {
                    std::ptr::copy_nonoverlapping(data as *const T, mapped.pData as *mut T, 1);
                } else {
                    tracing::warn!("Map returned null pData for constant buffer");
                }
                self.d3d_context.Unmap(buf, 0);
            }
        }
    }

    /// Runs a Dual-Kawase blur pass chain on `source_srv` into an intermediate blurred SRV.
    pub fn blur_backdrop(
        &self,
        source_srv: &ID3D11ShaderResourceView,
        width: u32,
        height: u32,
        passes: u32,
    ) -> Result<ID3D11ShaderResourceView> {
        let mut scratch = None;
        self.blur_backdrop_into(source_srv, width, height, passes, &mut scratch)
    }

    /// Runs a Dual-Kawase blur pass chain on `source_srv`, reusing ping-pong render targets
    /// in `scratch` whenever `(width, height)` match.
    pub fn blur_backdrop_into(
        &self,
        source_srv: &ID3D11ShaderResourceView,
        width: u32,
        height: u32,
        passes: u32,
        scratch: &mut Option<BlurScratch>,
    ) -> Result<ID3D11ShaderResourceView> {
        let w = (width / 2).max(32);
        let h = (height / 2).max(32);
        unsafe {
            let needs_alloc = match scratch {
                Some(s) => s.width != w || s.height != h,
                None => true,
            };
            if needs_alloc {
                let (tex_a, rtv_a, srv_a) = self.create_rt_pair(w, h)?;
                let (tex_b, rtv_b, srv_b) = self.create_rt_pair(w, h)?;
                *scratch = Some(BlurScratch {
                    width: w,
                    height: h,
                    _tex_a: tex_a,
                    rtv_a,
                    srv_a,
                    _tex_b: tex_b,
                    rtv_b,
                    srv_b,
                });
            }
            let buf = scratch.as_ref().expect("scratch initialized above");

            let ctx = &self.d3d_context;
            let vp = windows::Win32::Graphics::Direct3D11::D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            ctx.VSSetShader(&self.shaders.kawase_vs, None);
            ctx.PSSetSamplers(0, Some(&[Some(self.shaders.linear_clamp.clone())]));

            let mut cur_srv = source_srv.clone();
            let count = passes.clamp(1, 4);
            for i in 0..count {
                let (dst_rtv, next_srv) = if i % 2 == 0 {
                    (&buf.rtv_a, buf.srv_a.clone())
                } else {
                    (&buf.rtv_b, buf.srv_b.clone())
                };
                let uni = KawaseUniforms {
                    texel_size: [1.0 / w as f32, 1.0 / h as f32],
                    offset: 1.0 + i as f32 * 0.75,
                    _pad: 0.0,
                };
                self.update_constant_buffer(&self.shaders.kawase_cb, &uni);
                // Unbind SRV slot before binding dst_rtv to avoid D3D11 SRV/RTV hazard.
                ctx.PSSetShaderResources(0, Some(&[None]));
                ctx.OMSetRenderTargets(Some(&[Some(dst_rtv.clone())]), None);
                ctx.PSSetShader(&self.shaders.kawase_down_ps, None);
                ctx.PSSetConstantBuffers(0, Some(&[Some(self.shaders.kawase_cb.clone())]));
                ctx.PSSetShaderResources(0, Some(&[Some(cur_srv)]));
                ctx.Draw(3, 0);
                cur_srv = next_srv;
            }
            for i in 0..count {
                let use_a = (count + i).is_multiple_of(2);
                let (dst_rtv, next_srv) = if use_a {
                    (&buf.rtv_a, buf.srv_a.clone())
                } else {
                    (&buf.rtv_b, buf.srv_b.clone())
                };
                let uni = KawaseUniforms {
                    texel_size: [1.0 / w as f32, 1.0 / h as f32],
                    offset: (count - i) as f32 * 0.75,
                    _pad: 0.0,
                };
                self.update_constant_buffer(&self.shaders.kawase_cb, &uni);
                // Unbind SRV slot before binding dst_rtv to avoid D3D11 SRV/RTV hazard.
                ctx.PSSetShaderResources(0, Some(&[None]));
                ctx.OMSetRenderTargets(Some(&[Some(dst_rtv.clone())]), None);
                ctx.PSSetShader(&self.shaders.kawase_up_ps, None);
                ctx.PSSetConstantBuffers(0, Some(&[Some(self.shaders.kawase_cb.clone())]));
                ctx.PSSetShaderResources(0, Some(&[Some(cur_srv)]));
                ctx.Draw(3, 0);
                cur_srv = next_srv;
            }
            // Unbind SRVs cleanly
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
            Ok(cur_srv)
        }
    }

    /// Creates a render-target + shader-resource texture pair for offscreen blur passes.
    ///
    /// # Safety
    /// Caller must ensure `width` and `height` are within D3D11 texture dimension limits.
    pub unsafe fn create_rt_pair(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(
        ID3D11Texture2D,
        ID3D11RenderTargetView,
        ID3D11ShaderResourceView,
    )> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width.max(1),
            Height: height.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            ..Default::default()
        };
        let mut tex = None;
        self.d3d_device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.context("CreateTexture2D returned null")?;
        let mut rtv = None;
        self.d3d_device
            .CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
        let mut srv = None;
        self.d3d_device
            .CreateShaderResourceView(&tex, None, Some(&mut srv))?;
        Ok((
            tex,
            rtv.context("CreateRenderTargetView returned null")?,
            srv.context("CreateShaderResourceView returned null")?,
        ))
    }

    pub fn draw_glass_panel(
        &self,
        rtv: &ID3D11RenderTargetView,
        width: u32,
        height: u32,
        backdrop: Option<&ID3D11ShaderResourceView>,
        uniforms: &GlassUniforms,
    ) {
        unsafe {
            let ctx = &self.d3d_context;
            let vp = windows::Win32::Graphics::Direct3D11::D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            self.update_constant_buffer(&self.shaders.glass_cb, uniforms);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.OMSetBlendState(&self.premul_blend, None, 0xFFFF_FFFF);
            ctx.RSSetViewports(Some(&[vp]));
            ctx.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            ctx.VSSetShader(&self.shaders.glass_vs, None);
            ctx.PSSetShader(&self.shaders.glass_ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.shaders.glass_cb.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.shaders.linear_clamp.clone())]));
            let srv = backdrop.unwrap_or(&self.default_backdrop_srv);
            ctx.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
        }
    }

    pub fn note_device_lost(&self) {
        self.device_lost.store(true, Ordering::Release);
    }

    pub fn is_device_lost(&self) -> bool {
        if self.device_lost.load(Ordering::Acquire) {
            return true;
        }
        let removed = unsafe { self.d3d_device.GetDeviceRemovedReason().is_err() };
        if removed {
            self.device_lost.store(true, Ordering::Release);
        }
        removed
    }

    pub fn commit_frame(&self) {
        unsafe {
            if let Err(err) = self.dcomp_device.Commit() {
                if crate::surface::is_device_lost_hresult(err.code().0) {
                    self.note_device_lost();
                }
            }
        }
    }
}

impl Drop for RenderDevice {
    fn drop(&mut self) {
        crate::d2d_helpers::notify_device_dropped();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_render_device_blurs_and_draws_liquid_glass() {
        let dev = RenderDevice::new().expect("D3D11 + DComp + D2D device creation");
        unsafe {
            let (_tex, rtv, _srv) = dev.create_rt_pair(256, 128).expect("offscreen RT");
            let blurred = dev
                .blur_backdrop(&dev.default_backdrop_srv, 256, 128, 2)
                .expect("dual-kawase blur");
            let uni = GlassUniforms::default();
            dev.draw_glass_panel(&rtv, 256, 128, Some(&blurred), &uni);
            dev.d3d_context.Flush();
        }
    }

    #[test]
    fn render_device_tracks_device_lost_and_commits_frame() {
        let dev = RenderDevice::new().expect("D3D11 + DComp + D2D device creation");
        assert!(!dev.is_device_lost());
        dev.commit_frame();
        assert!(!dev.is_device_lost());
        dev.note_device_lost();
        assert!(dev.is_device_lost());
    }

    #[test]
    fn create_srv_from_bgra_rejects_invalid_dimensions_overflow_and_short_slice() {
        let dev = RenderDevice::new().expect("D3D11 + DComp + D2D device creation");
        let small = [0u8; 63];
        let one_px = [0u8; 4];
        unsafe {
            assert!(RenderDevice::create_srv_from_bgra(&dev.d3d_device, 0, 1, &one_px).is_err());
            assert!(RenderDevice::create_srv_from_bgra(&dev.d3d_device, 1, 0, &one_px).is_err());
            assert!(
                RenderDevice::create_srv_from_bgra(&dev.d3d_device, 16385, 1, &one_px).is_err()
            );
            assert!(
                RenderDevice::create_srv_from_bgra(&dev.d3d_device, 1, 16385, &one_px).is_err()
            );
            assert!(
                RenderDevice::create_srv_from_bgra(&dev.d3d_device, u32::MAX, u32::MAX, &one_px)
                    .is_err()
            );
            assert!(RenderDevice::create_srv_from_bgra(&dev.d3d_device, 4, 4, &small).is_err());
        }
    }
}
