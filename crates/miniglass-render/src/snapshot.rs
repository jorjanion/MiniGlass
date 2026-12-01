use anyhow::{Context, Result};
use std::path::Path;
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISurface;

use crate::device::RenderDevice;
use crate::shaders::GlassUniforms;

/// Generates a high-resolution dark-aurora desktop wallpaper RGBA8 buffer so
/// offscreen Liquid Glass snapshots refract and blur realistic tonal depth.
pub fn create_realistic_desktop_backdrop(width: u32, height: u32) -> Vec<u8> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mut out = vec![0u8; w * h * 4];

    for y in 0..h {
        let v = y as f32 / (h.saturating_sub(1).max(1)) as f32;
        for x in 0..w {
            let u = x as f32 / (w.saturating_sub(1).max(1)) as f32;

            // Deep twilight sky base
            let mut r = 10.0 + 18.0 * (1.0 - v) + 12.0 * u;
            let mut g = 18.0 + 28.0 * (1.0 - v) + 18.0 * (u * (1.0 - u) * 4.0);
            let mut b = 36.0 + 48.0 * (1.0 - v) + 28.0 * u;

            // Flowing cyan-teal aurora ribbon
            let wave1 = 0.36 + 0.12 * (u * 5.2 + 0.4).sin() + 0.05 * (u * 11.0).cos();
            let d1 = ((v - wave1) / 0.18).abs();
            let ribbon1 = (-d1 * d1 * 2.4).exp();
            r += ribbon1 * 28.0;
            g += ribbon1 * 112.0;
            b += ribbon1 * 145.0;

            // Secondary violet-magenta bloom
            let wave2 = 0.58 + 0.10 * (u * 4.1 - 1.1).cos();
            let d2 = ((v - wave2) / 0.22).abs();
            let ribbon2 = (-d2 * d2 * 2.0).exp() * (0.45 + 0.55 * u);
            r += ribbon2 * 88.0;
            g += ribbon2 * 36.0;
            b += ribbon2 * 132.0;

            // Warm subtle lower horizon reflection (shows clearly behind bottom Dock)
            let horizon = (-(v - 0.86) * (v - 0.86) * 24.0).exp();
            let center_glow = (-(u - 0.52) * (u - 0.52) * 5.0).exp();
            r += horizon * center_glow * 46.0;
            g += horizon * center_glow * 62.0;
            b += horizon * center_glow * 96.0;

            // Subtle dark mountain silhouette along bottom 22% for realistic desktop contrast
            let ridge = 0.78 + 0.05 * (u * 7.0).sin() + 0.025 * (u * 17.0 + 1.2).cos();
            if v > ridge {
                let depth = ((v - ridge) / 0.22).clamp(0.0, 1.0);
                let shade = 1.0 - 0.48 * depth;
                r *= shade;
                g *= shade;
                b *= shade;
            }

            // Deterministic triangular dither
            let hash = (((x * 73856093) ^ (y * 19349663)) & 255) as f32 / 255.0 - 0.5;
            let idx = (y * w + x) * 4;
            out[idx] = (r + hash).clamp(0.0, 255.0) as u8;
            out[idx + 1] = (g + hash).clamp(0.0, 255.0) as u8;
            out[idx + 2] = (b + hash).clamp(0.0, 255.0) as u8;
            out[idx + 3] = 255;
        }
    }
    out
}

/// Crops and Dual-Kawase blurs a region from an RGBA8 backdrop into a D3D11 SRV.
#[allow(clippy::too_many_arguments)]
pub fn create_blurred_backdrop_srv(
    device: &RenderDevice,
    backdrop_rgba: &[u8],
    bg_w: u32,
    bg_h: u32,
    crop_x: i32,
    crop_y: i32,
    crop_w: u32,
    crop_h: u32,
    blur_passes: u32,
) -> Result<ID3D11ShaderResourceView> {
    let cw = crop_w.max(16);
    let ch = crop_h.max(16);
    let mut bgra = vec![0u8; (cw * ch * 4) as usize];
    for y in 0..ch {
        let sy = (crop_y + y as i32).clamp(0, bg_h.saturating_sub(1) as i32) as u32;
        for x in 0..cw {
            let sx = (crop_x + x as i32).clamp(0, bg_w.saturating_sub(1) as i32) as u32;
            let src_idx = ((sy * bg_w + sx) * 4) as usize;
            let dst_idx = ((y * cw + x) * 4) as usize;
            bgra[dst_idx] = backdrop_rgba[src_idx + 2];
            bgra[dst_idx + 1] = backdrop_rgba[src_idx + 1];
            bgra[dst_idx + 2] = backdrop_rgba[src_idx];
            bgra[dst_idx + 3] = 255;
        }
    }
    let _guard = device.lock.lock();
    unsafe {
        let raw_srv = RenderDevice::create_srv_from_bgra(&device.d3d_device, cw, ch, &bgra)?;
        device.blur_backdrop(&raw_srv, cw, ch, blur_passes)
    }
}

/// Renders glass HLSL panels + Direct2D/DirectWrite overlay offscreen on the real GPU
/// and returns premultiplied BGRA8 pixel bytes (`width * height * 4`).
pub fn render_offscreen_glass_bgra<F>(
    device: &RenderDevice,
    width: u32,
    height: u32,
    dpi_scale: f32,
    backdrop_srv: Option<&ID3D11ShaderResourceView>,
    glass_panels: &[GlassUniforms],
    draw_d2d: F,
) -> Result<Vec<u8>>
where
    F: FnOnce(&ID2D1DeviceContext, f32, f32),
{
    let w = width.max(16);
    let h = height.max(16);
    let dpi = (96.0 * dpi_scale).max(72.0);
    let _guard = device.lock.lock();

    unsafe {
        let (tex, rtv, _srv) = device.create_rt_pair(w, h)?;
        device
            .d3d_context
            .ClearRenderTargetView(&rtv, &[0.0, 0.0, 0.0, 0.0]);

        for panel in glass_panels {
            device.draw_glass_panel(&rtv, w, h, backdrop_srv, panel);
        }

        let d2d_ctx = device
            .d2d_device
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        d2d_ctx.SetDpi(dpi, dpi);

        let dxgi_surface: IDXGISurface = tex.cast()?;
        let bmp_props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let target_bmp = d2d_ctx.CreateBitmapFromDxgiSurface(&dxgi_surface, Some(&bmp_props))?;
        d2d_ctx.SetTarget(&target_bmp);

        let dip_w = w as f32 * 96.0 / dpi;
        let dip_h = h as f32 * 96.0 / dpi;

        d2d_ctx.BeginDraw();
        draw_d2d(&d2d_ctx, dip_w, dip_h);
        d2d_ctx.EndDraw(None, None)?;
        d2d_ctx.SetTarget(None);

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        device
            .d3d_device
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging = staging.context("staging texture missing")?;

        device.d3d_context.CopyResource(&staging, &tex);
        device.d3d_context.Flush();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        device
            .d3d_context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

        let mut out = vec![0u8; (w * h * 4) as usize];
        let row_bytes = (w * 4) as usize;
        let src_ptr = mapped.pData as *const u8;
        for y in 0..h as usize {
            let src_row = std::slice::from_raw_parts(src_ptr.add(y * mapped.RowPitch as usize), row_bytes);
            let dst_row = &mut out[y * row_bytes..(y + 1) * row_bytes];
            dst_row.copy_from_slice(src_row);
        }
        device.d3d_context.Unmap(&staging, 0);
        Ok(out)
    }
}

/// Composites premultiplied BGRA8 foreground onto an opaque RGBA8 canvas.
#[allow(clippy::too_many_arguments)]
pub fn composite_premul_bgra_over_rgba(
    canvas_rgba: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    fg_bgra: &[u8],
    fg_w: u32,
    fg_h: u32,
    dst_x: i32,
    dst_y: i32,
) {
    for y in 0..fg_h as i32 {
        let cy = dst_y + y;
        if cy < 0 || cy >= canvas_h as i32 {
            continue;
        }
        for x in 0..fg_w as i32 {
            let cx = dst_x + x;
            if cx < 0 || cx >= canvas_w as i32 {
                continue;
            }
            let fg_idx = ((y as u32 * fg_w + x as u32) * 4) as usize;
            let bg_idx = ((cy as u32 * canvas_w + cx as u32) * 4) as usize;

            let fb = fg_bgra[fg_idx] as f32 / 255.0;
            let fg = fg_bgra[fg_idx + 1] as f32 / 255.0;
            let fr = fg_bgra[fg_idx + 2] as f32 / 255.0;
            let fa = fg_bgra[fg_idx + 3] as f32 / 255.0;

            let inv_a = 1.0 - fa;
            let br = canvas_rgba[bg_idx] as f32 / 255.0;
            let bg = canvas_rgba[bg_idx + 1] as f32 / 255.0;
            let bb = canvas_rgba[bg_idx + 2] as f32 / 255.0;

            canvas_rgba[bg_idx] = ((fr + br * inv_a) * 255.0).clamp(0.0, 255.0) as u8;
            canvas_rgba[bg_idx + 1] = ((fg + bg * inv_a) * 255.0).clamp(0.0, 255.0) as u8;
            canvas_rgba[bg_idx + 2] = ((fb + bb * inv_a) * 255.0).clamp(0.0, 255.0) as u8;
            canvas_rgba[bg_idx + 3] = 255;
        }
    }
}

pub fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .context("invalid RGBA buffer dimensions for PNG")?;
    img.save_with_format(path, image::ImageFormat::Png)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d2d_helpers::{draw_glass_pill, draw_text_centered};

    #[test]
    fn offscreen_gpu_pipeline_renders_and_saves_png() {
        let dev = RenderDevice::new().expect("render device");
        let mut bg = create_realistic_desktop_backdrop(320, 140);
        let srv = create_blurred_backdrop_srv(&dev, &bg, 320, 140, 20, 20, 280, 100, 2)
            .expect("blur backdrop");
        let uni = GlassUniforms {
            resolution: [280.0, 100.0],
            panel_origin: [10.0, 10.0],
            panel_size: [260.0, 80.0],
            corner_radius: 24.0,
            ..Default::default()
        };
        let dwrite = dev.dwrite_factory.clone();
        let fg = render_offscreen_glass_bgra(&dev, 280, 100, 1.0, Some(&srv), &[uni], |ctx, w, h| {
            draw_glass_pill(ctx, [20.0, 20.0, w - 40.0, h - 40.0], 12.0, [1.0, 1.0, 1.0, 0.1], [0.0; 4], 0.0);
            draw_text_centered(ctx, &dwrite, "MiniGlass GPU", [0.0, 0.0, w, h], 14.0, 600, [1.0; 4]);
        })
        .expect("offscreen render");
        assert_eq!(fg.len(), 280 * 100 * 4);
        assert!(fg.chunks_exact(4).any(|px| px[3] > 20));
        composite_premul_bgra_over_rgba(&mut bg, 320, 140, &fg, 280, 100, 20, 20);
        let out = std::env::temp_dir().join("miniglass_offscreen_test.png");
        save_rgba_png(&out, 320, 140, &bg).expect("save png");
        assert!(out.exists() && std::fs::metadata(&out).unwrap().len() > 100);
        let _ = std::fs::remove_file(out);
    }
}
