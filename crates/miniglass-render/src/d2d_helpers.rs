use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::core::{w, Interface};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle1, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};

pub fn d2d_color(c: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c[0],
        g: c[1],
        b: c[2],
        a: c[3],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextFormatCacheKey {
    factory_ptr: usize,
    size_tenths: u32,
    weight_bucket: u16,
    text_align: u8, // 0 = leading, 1 = center, 2 = trailing, 3 = external leading, 4 = external center
    wrap: bool,
}

const MAX_BITMAP_DIM: u32 = 8192;

fn checked_bitmap_byte_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_BITMAP_DIM || height > MAX_BITMAP_DIM {
        return None;
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
}

static SURFACE_DROP_EPOCH: AtomicU64 = AtomicU64::new(0);
static DEVICE_DROP_EPOCH: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static TEXT_FORMAT_CACHE: RefCell<HashMap<TextFormatCacheKey, IDWriteTextFormat>> =
        RefCell::new(HashMap::new());
    static SOLID_BRUSH_CACHE: RefCell<HashMap<usize, ID2D1SolidColorBrush>> =
        RefCell::new(HashMap::new());
    static ROUND_STROKE_CACHE: RefCell<HashMap<usize, ID2D1StrokeStyle1>> =
        RefCell::new(HashMap::new());
    static LAST_SURFACE_EPOCH: Cell<u64> = const { Cell::new(0) };
    static LAST_DEVICE_EPOCH: Cell<u64> = const { Cell::new(0) };
}

fn sync_surface_epoch() {
    let cur = SURFACE_DROP_EPOCH.load(Ordering::Acquire);
    LAST_SURFACE_EPOCH.with(|last| {
        if last.get() != cur {
            SOLID_BRUSH_CACHE.with(|cache| cache.borrow_mut().clear());
            last.set(cur);
        }
    });
}

fn sync_device_epoch() {
    let cur = DEVICE_DROP_EPOCH.load(Ordering::Acquire);
    LAST_DEVICE_EPOCH.with(|last| {
        if last.get() != cur {
            SOLID_BRUSH_CACHE.with(|cache| cache.borrow_mut().clear());
            ROUND_STROKE_CACHE.with(|cache| cache.borrow_mut().clear());
            TEXT_FORMAT_CACHE.with(|cache| cache.borrow_mut().clear());
            last.set(cur);
        }
    });
}

/// Evicts cached resources bound to `ctx` from the current thread and bumps the surface drop
/// epoch so other threads drop stale solid-brush entries before reusing a COM pointer address.
pub fn evict_d2d_context_cache(ctx: &ID2D1DeviceContext) {
    let key = ctx.as_raw() as usize;
    SOLID_BRUSH_CACHE.with(|cache| {
        cache.borrow_mut().remove(&key);
    });
    SURFACE_DROP_EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// Invalidates factory-bound thread-local D2D/DWrite caches after a `RenderDevice` is dropped.
pub(crate) fn notify_device_dropped() {
    DEVICE_DROP_EPOCH.fetch_add(1, Ordering::AcqRel);
}

unsafe fn cached_solid_brush(
    ctx: &ID2D1DeviceContext,
    color: [f32; 4],
) -> Option<ID2D1SolidColorBrush> {
    sync_device_epoch();
    sync_surface_epoch();
    let key = ctx.as_raw() as usize;
    let d2d_col = d2d_color(color);
    if let Some(brush) = SOLID_BRUSH_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        brush.SetColor(&d2d_col);
        return Some(brush);
    }
    let brush = ctx.CreateSolidColorBrush(&d2d_col, None).ok()?;
    SOLID_BRUSH_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if map.len() >= 32 {
            map.clear();
        }
        map.insert(key, brush.clone());
    });
    Some(brush)
}

unsafe fn cached_round_stroke(d2d_factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle1> {
    sync_device_epoch();
    let key = d2d_factory.as_raw() as usize;
    if let Some(stroke) = ROUND_STROKE_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Some(stroke);
    }
    let stroke = d2d_factory
        .CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        )
        .ok()?;
    ROUND_STROKE_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if map.len() >= 16 {
            map.clear();
        }
        map.insert(key, stroke.clone());
    });
    Some(stroke)
}

/// Clears all thread-local Direct2D and DirectWrite resource caches.
/// Call on GPU device recreation so stale brushes, stroke styles, and text formats are released.
pub fn clear_d2d_resource_caches() {
    SOLID_BRUSH_CACHE.with(|cache| cache.borrow_mut().clear());
    ROUND_STROKE_CACHE.with(|cache| cache.borrow_mut().clear());
    TEXT_FORMAT_CACHE.with(|cache| cache.borrow_mut().clear());
    LAST_SURFACE_EPOCH.with(|last| last.set(SURFACE_DROP_EPOCH.load(Ordering::Acquire)));
    LAST_DEVICE_EPOCH.with(|last| last.set(DEVICE_DROP_EPOCH.load(Ordering::Acquire)));
}

fn create_text_format_cached(
    dwrite: &IDWriteFactory,
    size: f32,
    weight: u16,
    centered: bool,
    wrap: bool,
    text_align_override: Option<u8>,
) -> Option<IDWriteTextFormat> {
    sync_device_epoch();
    let weight_bucket = match weight {
        600..=900 => 600,
        500..=599 => 500,
        _ => 400,
    };
    let size_tenths = (size.max(1.0) * 10.0).round() as u32;
    let norm_size = size_tenths as f32 / 10.0;
    let text_align = text_align_override.unwrap_or(if centered { 4 } else { 3 });
    let key = TextFormatCacheKey {
        factory_ptr: dwrite.as_raw() as usize,
        size_tenths,
        weight_bucket,
        text_align,
        wrap,
    };

    let cached = TEXT_FORMAT_CACHE.with(|cache| cache.borrow().get(&key).cloned());
    if let Some(fmt) = cached {
        // Restore canonical alignment in case a caller customized an external format object.
        if text_align >= 3 {
            unsafe {
                let _ = fmt.SetTextAlignment(if centered {
                    DWRITE_TEXT_ALIGNMENT_CENTER
                } else {
                    DWRITE_TEXT_ALIGNMENT_LEADING
                });
                let _ = fmt.SetParagraphAlignment(if centered {
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER
                } else {
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR
                });
            }
        }
        return Some(fmt);
    }

    let w = match weight_bucket {
        600 => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        500 => DWRITE_FONT_WEIGHT_MEDIUM,
        _ => DWRITE_FONT_WEIGHT_NORMAL,
    };
    let fmt = unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                w,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                norm_size,
                w!(""),
            )
            .or_else(|_| {
                dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    w,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    norm_size,
                    w!(""),
                )
            })
            .ok()?;

        let dwrite_align = match text_align {
            1 | 4 => DWRITE_TEXT_ALIGNMENT_CENTER,
            2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
        };
        let _ = fmt.SetTextAlignment(dwrite_align);
        let _ = fmt.SetParagraphAlignment(if centered {
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER
        } else {
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR
        });
        let _ = fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        if !wrap {
            if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&fmt) {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = fmt.SetTrimming(&trimming, Some(&ellipsis));
            }
        }
        fmt
    };

    TEXT_FORMAT_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(key, fmt.clone());
    });
    Some(fmt)
}

pub fn create_text_format(
    dwrite: &IDWriteFactory,
    size: f32,
    weight: u16,
    centered: bool,
    wrap: bool,
) -> Option<IDWriteTextFormat> {
    create_text_format_cached(dwrite, size, weight, centered, wrap, None)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
    align_right: bool,
    wrap: bool,
) {
    let align_code = if align_right { 2 } else { 0 };
    let Some(fmt) = create_text_format_cached(dwrite, size, weight, false, wrap, Some(align_code))
    else {
        return;
    };
    unsafe {
        if let Some(brush) = cached_solid_brush(ctx, color) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let drect = D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            };
            let rt: &ID2D1RenderTarget = ctx;
            rt.DrawText(
                &wide,
                &fmt,
                &drect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub fn draw_text_centered(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
) {
    let Some(fmt) = create_text_format_cached(dwrite, size, weight, true, false, Some(1)) else {
        return;
    };
    unsafe {
        if let Some(brush) = cached_solid_brush(ctx, color) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let drect = D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            };
            let rt: &ID2D1RenderTarget = ctx;
            rt.DrawText(
                &wide,
                &fmt,
                &drect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub fn draw_glass_pill(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    radius: f32,
    fill: [f32; 4],
    border: [f32; 4],
    border_width: f32,
) {
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            },
            radiusX: radius,
            radiusY: radius,
        };
        if fill[3] > 0.002 {
            if let Some(b) = cached_solid_brush(ctx, fill) {
                ctx.FillRoundedRectangle(&rr, &b);
            }
        }
        if border[3] > 0.002 && border_width > 0.0 {
            if let Some(b) = cached_solid_brush(ctx, border) {
                ctx.DrawRoundedRectangle(&rr, &b, border_width, None);
            }
        }
    }
}

pub fn draw_progress_bar(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    progress: f32,
    track: [f32; 4],
    fill: [f32; 4],
) {
    let r = (rect[3] * 0.5).max(1.0);
    draw_glass_pill(ctx, rect, r, track, [0.0; 4], 0.0);
    let p = progress.clamp(0.0, 1.0);
    if p > 0.005 {
        let w = (rect[2] * p).max(rect[3]);
        draw_glass_pill(ctx, [rect[0], rect[1], w, rect[3]], r, fill, [0.0; 4], 0.0);
    }
}

pub fn create_bitmap_from_rgba(
    ctx: &ID2D1DeviceContext,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<ID2D1Bitmap1> {
    let byte_len = checked_bitmap_byte_len(width, height)?;
    if rgba.len() < byte_len {
        return None;
    }
    let mut bgra = vec![0u8; byte_len];
    for (src, dst) in rgba[..byte_len]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src[3] as f32 / 255.0;
        dst[0] = (src[2] as f32 * a) as u8;
        dst[1] = (src[1] as f32 * a) as u8;
        dst[2] = (src[0] as f32 * a) as u8;
        dst[3] = src[3];
    }
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        ctx.CreateBitmap(
            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height },
            Some(bgra.as_ptr() as *const _),
            width * 4,
            &props,
        )
        .ok()
    }
}

pub fn create_bitmap_from_hicon(ctx: &ID2D1DeviceContext, hicon: HICON) -> Option<ID2D1Bitmap1> {
    if hicon.is_invalid() {
        return None;
    }
    unsafe {
        let mut ii = ICONINFO::default();
        if GetIconInfo(hicon, &mut ii).is_err() {
            return None;
        }
        let mut bmp = BITMAP::default();
        let hbm = if !ii.hbmColor.is_invalid() {
            ii.hbmColor
        } else {
            ii.hbmMask
        };
        let got = GetObjectW(
            hbm,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut _),
        );
        let res = if got > 0 && bmp.bmWidth > 0 && bmp.bmHeight > 0 {
            let is_monochrome = ii.hbmColor.is_invalid();
            let w = bmp.bmWidth as u32;
            let raw_h = bmp.bmHeight as u32;
            let h = if is_monochrome { raw_h / 2 } else { raw_h };
            if let Some(byte_len) = checked_bitmap_byte_len(w, h) {
                let hdc = CreateCompatibleDC(None);
                if hdc.is_invalid() {
                    None
                } else {
                    let old = SelectObject(hdc, hbm);
                    let mut bi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: w as i32,
                            biHeight: -(h as i32),
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let mut bgra = vec![0u8; byte_len];
                    let lines = GetDIBits(
                        hdc,
                        hbm,
                        0,
                        h,
                        Some(bgra.as_mut_ptr() as *mut _),
                        &mut bi,
                        DIB_RGB_COLORS,
                    );
                    let mut mask_bgra = Vec::new();
                    let any_alpha = lines > 0 && bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
                    if lines > 0 && !any_alpha && !ii.hbmMask.is_invalid() {
                        mask_bgra.resize(byte_len, 0);
                        let old_m = SelectObject(hdc, ii.hbmMask);
                        let _ = GetDIBits(
                            hdc,
                            ii.hbmMask,
                            0,
                            h,
                            Some(mask_bgra.as_mut_ptr() as *mut _),
                            &mut bi,
                            DIB_RGB_COLORS,
                        );
                        SelectObject(hdc, old_m);
                    }
                    SelectObject(hdc, old);
                    let _ = DeleteDC(hdc);

                    if lines > 0 {
                        for (idx, px) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            if !any_alpha {
                                px[3] = if !mask_bgra.is_empty() && mask_bgra[idx * 4] != 0 {
                                    0
                                } else {
                                    255
                                };
                            }
                            let a = px[3] as f32 / 255.0;
                            px[0] = (px[0] as f32 * a) as u8;
                            px[1] = (px[1] as f32 * a) as u8;
                            px[2] = (px[2] as f32 * a) as u8;
                        }
                        let props = D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                            },
                            dpiX: 96.0,
                            dpiY: 96.0,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                            ..Default::default()
                        };
                        ctx.CreateBitmap(
                            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                                width: w,
                                height: h,
                            },
                            Some(bgra.as_ptr() as *const _),
                            w * 4,
                            &props,
                        )
                        .ok()
                    } else {
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask);
        }
        res
    }
}

/// Creates a premultiplied-alpha D2D bitmap from straight 32bpp BGRA pixel data.
pub fn create_bitmap_from_bgra(
    ctx: &ID2D1DeviceContext,
    width: u32,
    height: u32,
    bgra_straight: &[u8],
) -> Option<ID2D1Bitmap1> {
    let byte_len = checked_bitmap_byte_len(width, height)?;
    if bgra_straight.len() < byte_len {
        return None;
    }
    let mut premul = vec![0u8; byte_len];
    for (src, dst) in bgra_straight[..byte_len]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(premul.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src[3] as f32 / 255.0;
        dst[0] = (src[0] as f32 * a) as u8;
        dst[1] = (src[1] as f32 * a) as u8;
        dst[2] = (src[2] as f32 * a) as u8;
        dst[3] = src[3];
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        ..Default::default()
    };
    unsafe {
        ctx.CreateBitmap(
            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height },
            Some(premul.as_ptr() as *const _),
            width * 4,
            &props,
        )
        .ok()
    }
}

/// Decodes the best-matching PNG image entry from a `.ico` buffer into a D2D bitmap.
pub fn create_bitmap_from_ico_bytes(
    ctx: &ID2D1DeviceContext,
    ico_bytes: &[u8],
    preferred_size: i32,
) -> Option<ID2D1Bitmap1> {
    if ico_bytes.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
    if count == 0 || ico_bytes.len() < 6 + count * 16 {
        return None;
    }
    let mut best: Option<(i32, usize, usize)> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        let w = if ico_bytes[off] == 0 { 256 } else { ico_bytes[off] as i32 };
        let size = u32::from_le_bytes([
            ico_bytes[off + 8],
            ico_bytes[off + 9],
            ico_bytes[off + 10],
            ico_bytes[off + 11],
        ]) as usize;
        let img_off = u32::from_le_bytes([
            ico_bytes[off + 12],
            ico_bytes[off + 13],
            ico_bytes[off + 14],
            ico_bytes[off + 15],
        ]) as usize;
        if size == 0 || img_off.saturating_add(size) > ico_bytes.len() {
            continue;
        }
        let score = -(w - preferred_size).abs();
        if best.is_none_or(|(bs, ..)| score > bs) {
            best = Some((score, img_off, size));
        }
    }
    let (_, img_off, size) = best?;
    let slice = &ico_bytes[img_off..img_off + size];
    if let Ok(img) = image::load_from_memory(slice) {
        let rgba = img.to_rgba8();
        return create_bitmap_from_rgba(ctx, rgba.width(), rgba.height(), rgba.as_raw());
    }
    None
}

/// Draws the 4-pane Windows 11 logo cleanly centered inside `rect`.
pub fn draw_win11_logo(ctx: &ID2D1DeviceContext, rect: [f32; 4], scale_boost: f32) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let total = (rect[2].min(rect[3]) * 0.52 * scale_boost).max(12.0);
    let gap = (total * 0.095).max(1.4);
    let pane = (total - gap) * 0.5;
    let r = (pane * 0.16).max(0.8);
    let x0 = cx - total * 0.5;
    let y0 = cy - total * 0.5;

    // Subtle Windows 11 4-pane fluent blues
    let tl = [0.47, 0.83, 1.0, 0.98];
    let tr = [0.27, 0.71, 0.99, 0.98];
    let bl = [0.14, 0.58, 0.96, 0.98];
    let br = [0.05, 0.45, 0.88, 0.98];

    draw_glass_pill(ctx, [x0, y0, pane, pane], r, tl, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0 + pane + gap, y0, pane, pane], r, tr, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0, y0 + pane + gap, pane, pane], r, bl, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0 + pane + gap, y0 + pane + gap, pane, pane], r, br, [0.0; 4], 0.0);
}

/// Draws a sleek dark vector Terminal squircle icon (`>_`) when no app icon is extracted yet.
pub fn draw_terminal_vector_icon(ctx: &ID2D1DeviceContext, d2d_factory: &ID2D1Factory1, rect: [f32; 4], accent: [f32; 4]) {
    let r = rect[2].min(rect[3]) * 0.24;
    draw_glass_pill(
        ctx,
        rect,
        r,
        [0.09, 0.11, 0.15, 0.94],
        [1.0, 1.0, 1.0, 0.20],
        1.0,
    );
    let x = rect[0] + rect[2] * 0.26;
    let y = rect[1] + rect[3] * 0.34;
    let w = rect[2] * 0.48;
    let h = rect[3] * 0.34;
    unsafe {
        if let (Some(brush), Some(stroke)) = (
            cached_solid_brush(ctx, [accent[0].max(0.45), accent[1].max(0.82), 1.0, 0.96]),
            cached_round_stroke(d2d_factory),
        ) {
            let sw = (rect[2] * 0.075).max(1.5);
            ctx.DrawLine(
                D2D_POINT_2F { x, y },
                D2D_POINT_2F { x: x + w * 0.34, y: y + h * 0.44 },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F { x: x + w * 0.34, y: y + h * 0.44 },
                D2D_POINT_2F { x, y: y + h * 0.88 },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F { x: x + w * 0.50, y: y + h * 0.88 },
                D2D_POINT_2F { x: x + w * 0.96, y: y + h * 0.88 },
                &brush,
                sw,
                &stroke,
            );
        }
    }
}

/// Draws a crisp HaloBar-style vector speaker icon inside `rect`.
pub fn draw_speaker_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
    muted: bool,
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]) * 0.45;
    unsafe {
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        if let Some(brush) = cached_solid_brush(ctx, color) {
            if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = geom.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: cx - s * 0.85, y: cy - s * 0.30 }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLines(&[
                        D2D_POINT_2F { x: cx - s * 0.42, y: cy - s * 0.30 },
                        D2D_POINT_2F { x: cx + s * 0.05, y: cy - s * 0.72 },
                        D2D_POINT_2F { x: cx + s * 0.05, y: cy + s * 0.72 },
                        D2D_POINT_2F { x: cx - s * 0.42, y: cy + s * 0.30 },
                        D2D_POINT_2F { x: cx - s * 0.85, y: cy + s * 0.30 },
                    ]);
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    ctx.FillGeometry(&geom, &brush, None);
                }
            }
        }
        if muted {
            if let Some(red) = cached_solid_brush(ctx, [0.96, 0.42, 0.45, 0.95]) {
                ctx.DrawLine(
                    D2D_POINT_2F { x: cx + s * 0.32, y: cy - s * 0.34 },
                    D2D_POINT_2F { x: cx + s * 0.88, y: cy + s * 0.34 },
                    &red,
                    1.6,
                    &stroke,
                );
                ctx.DrawLine(
                    D2D_POINT_2F { x: cx + s * 0.88, y: cy - s * 0.34 },
                    D2D_POINT_2F { x: cx + s * 0.32, y: cy + s * 0.34 },
                    &red,
                    1.6,
                    &stroke,
                );
            }
        } else {
            // Subtle dual sound waves
            for (r, op) in [(s * 0.48, 0.90), (s * 0.82, 0.55)] {
                if let Some(wb) = cached_solid_brush(ctx, [color[0], color[1], color[2], color[3] * op]) {
                    if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(D2D_POINT_2F { x: cx + r * 0.55, y: cy - r * 0.62 }, D2D1_FIGURE_BEGIN_HOLLOW);
                            sink.AddQuadraticBezier(
                                &windows::Win32::Graphics::Direct2D::D2D1_QUADRATIC_BEZIER_SEGMENT {
                                    point1: D2D_POINT_2F { x: cx + r * 1.05, y: cy },
                                    point2: D2D_POINT_2F { x: cx + r * 0.55, y: cy + r * 0.62 },
                                },
                            );
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            ctx.DrawGeometry(&geom, &wb, 1.4, &stroke);
                        }
                    }
                }
            }
        }
    }
}

/// Draws a crisp vector magnifying glass icon inside `rect`.
pub fn draw_search_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.43;
    let cy = rect[1] + rect[3] * 0.43;
    let r = rect[2].min(rect[3]) * 0.25;
    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        let sw = (rect[2].min(rect[3]) * 0.085).clamp(1.4, 2.4);
        ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r,
                radiusY: r,
            },
            &brush,
            sw,
            &stroke,
        );
        let d = r * 0.72;
        ctx.DrawLine(
            D2D_POINT_2F { x: cx + d, y: cy + d },
            D2D_POINT_2F {
                x: cx + r * 1.55,
                y: cy + r * 1.55,
            },
            &brush,
            sw * 1.05,
            &stroke,
        );
    }
}

/// Draws a crisp vector close ('X') icon inside `rect`.
pub fn draw_close_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let half = rect[2].min(rect[3]) * 0.22;
    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        let sw = (rect[2].min(rect[3]) * 0.075).clamp(1.3, 2.2);
        ctx.DrawLine(
            D2D_POINT_2F { x: cx - half, y: cy - half },
            D2D_POINT_2F { x: cx + half, y: cy + half },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx + half, y: cy - half },
            D2D_POINT_2F { x: cx - half, y: cy + half },
            &brush,
            sw,
            &stroke,
        );
    }
}

/// Draws a crisp rounded vector checkbox with a geometric checkmark when checked.
pub fn draw_checkbox_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    checked: bool,
    accent: [f32; 4],
    border: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let bx = rect[0] + (rect[2] - sz) * 0.5;
    let by = rect[1] + (rect[3] - sz) * 0.5;
    let box_r = [bx, by, sz, sz];
    let radius = (sz * 0.28).max(3.0);

    if checked {
        draw_glass_pill(ctx, box_r, radius, accent, accent, 1.0);
        unsafe {
            if let (Some(brush), Some(stroke)) = (
                cached_solid_brush(ctx, [0.98, 0.99, 1.0, 0.98]),
                cached_round_stroke(d2d_factory),
            ) {
                let sw = (sz * 0.12).clamp(1.4, 2.2);
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: bx + sz * 0.24,
                        y: by + sz * 0.53,
                    },
                    D2D_POINT_2F {
                        x: bx + sz * 0.43,
                        y: by + sz * 0.72,
                    },
                    &brush,
                    sw,
                    &stroke,
                );
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: bx + sz * 0.43,
                        y: by + sz * 0.72,
                    },
                    D2D_POINT_2F {
                        x: bx + sz * 0.76,
                        y: by + sz * 0.30,
                    },
                    &brush,
                    sw,
                    &stroke,
                );
            }
        }
    } else {
        draw_glass_pill(ctx, box_r, radius, [0.0; 4], border, 1.25);
    }
}

/// Draws a sleek minimalist vector music/audio mark inside `rect`.
pub fn draw_music_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]) * 0.38;
    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        let sw = (s * 0.16).clamp(1.4, 2.6);
        let note_r = (s * 0.24).max(2.2);
        // Two noteheads
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: cx - s * 0.42,
                    y: cy + s * 0.44,
                },
                radiusX: note_r,
                radiusY: note_r * 0.78,
            },
            &brush,
        );
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: cx + s * 0.36,
                    y: cy + s * 0.32,
                },
                radiusX: note_r,
                radiusY: note_r * 0.78,
            },
            &brush,
        );
        // Stems + angled top beam
        ctx.DrawLine(
            D2D_POINT_2F {
                x: cx - s * 0.22,
                y: cy + s * 0.40,
            },
            D2D_POINT_2F {
                x: cx - s * 0.22,
                y: cy - s * 0.52,
            },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F {
                x: cx + s * 0.56,
                y: cy + s * 0.28,
            },
            D2D_POINT_2F {
                x: cx + s * 0.56,
                y: cy - s * 0.66,
            },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F {
                x: cx - s * 0.22,
                y: cy - s * 0.52,
            },
            D2D_POINT_2F {
                x: cx + s * 0.56,
                y: cy - s * 0.66,
            },
            &brush,
            sw * 1.4,
            &stroke,
        );
    }
}

/// Draws a crisp minimalist timer/clock vector glyph inside `rect`.
pub fn draw_timer_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.53;
    let r = rect[2].min(rect[3]) * 0.34;
    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        let sw = (r * 0.22).clamp(1.2, 2.0);
        ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r,
                radiusY: r,
            },
            &brush,
            sw,
            &stroke,
        );
        // Top crown + clock hands
        ctx.DrawLine(
            D2D_POINT_2F { x: cx - r * 0.3, y: cy - r * 1.32 },
            D2D_POINT_2F { x: cx + r * 0.3, y: cy - r * 1.32 },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx, y: cy },
            D2D_POINT_2F { x: cx, y: cy - r * 0.55 },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx, y: cy },
            D2D_POINT_2F { x: cx + r * 0.45, y: cy + r * 0.20 },
            &brush,
            sw,
            &stroke,
        );
    }
}

/// Draws a crisp 2x2 rounded bento grid icon for widget tiles.
pub fn draw_widget_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], color: [f32; 4]) {
    let s = rect[2].min(rect[3]) * 0.48;
    let x0 = rect[0] + (rect[2] - s) * 0.5;
    let y0 = rect[1] + (rect[3] - s) * 0.5;
    let gap = (s * 0.18).max(2.0);
    let cell = (s - gap) * 0.5;
    let r = (cell * 0.28).max(1.5);
    let soft = [color[0], color[1], color[2], color[3] * 0.55];
    draw_glass_pill(ctx, [x0, y0, cell, cell], r, color, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0 + cell + gap, y0, cell, cell], r, soft, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0, y0 + cell + gap, cell, cell], r, soft, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0 + cell + gap, y0 + cell + gap, cell, cell], r, color, [0.0; 4], 0.0);
}

/// Draws a crisp external-link / launch diagonal arrow icon.
pub fn draw_external_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]) * 0.24;
    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        let sw = (s * 0.22).clamp(1.4, 2.2);
        ctx.DrawLine(
            D2D_POINT_2F { x: cx - s, y: cy + s },
            D2D_POINT_2F { x: cx + s, y: cy - s },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx - s * 0.05, y: cy - s },
            D2D_POINT_2F { x: cx + s, y: cy - s },
            &brush,
            sw,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx + s, y: cy - s },
            D2D_POINT_2F { x: cx + s, y: cy + s * 0.05 },
            &brush,
            sw,
            &stroke,
        );
    }
}

/// Draws a crisp rounded app-window glyph when no extracted app icon is present.
pub fn draw_app_icon_fallback(ctx: &ID2D1DeviceContext, rect: [f32; 4], color: [f32; 4]) {
    let s = rect[2].min(rect[3]) * 0.52;
    let x0 = rect[0] + (rect[2] - s) * 0.5;
    let y0 = rect[1] + (rect[3] - s) * 0.5;
    let r = (s * 0.25).max(3.0);
    draw_glass_pill(
        ctx,
        [x0, y0, s, s],
        r,
        [color[0], color[1], color[2], color[3] * 0.18],
        color,
        1.5,
    );
    draw_glass_pill(
        ctx,
        [x0 + s * 0.2, y0 + s * 0.24, s * 0.6, (s * 0.12).max(1.8)],
        1.0,
        color,
        [0.0; 4],
        0.0,
    );
}

/// Draws a sleek geometric Liquid Glass brand emblem (overlapping translucent lenses).
pub fn draw_brand_mark(ctx: &ID2D1DeviceContext, rect: [f32; 4], accent: [f32; 4], specular: [f32; 4]) {
    let s = rect[2].min(rect[3]);
    let x = rect[0] + (rect[2] - s) * 0.5;
    let y = rect[1] + (rect[3] - s) * 0.5;
    let sub = s * 0.68;
    let r = sub * 0.34;
    draw_glass_pill(
        ctx,
        [x, y + s - sub, sub, sub],
        r,
        [accent[0], accent[1], accent[2], 0.55],
        [accent[0], accent[1], accent[2], 0.85],
        1.0,
    );
    draw_glass_pill(
        ctx,
        [x + s - sub, y, sub, sub],
        r,
        [specular[0], specular[1], specular[2], 0.28],
        [specular[0], specular[1], specular[2], 0.65],
        1.0,
    );
}

/// Draws a crisp minimalist settings gear icon inside `rect`.
pub fn draw_gear_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let r = rect[2].min(rect[3]) * 0.28;
    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        // Outer gear body ring + inner hub
        ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r * 0.78,
                radiusY: r * 0.78,
            },
            &brush,
            (r * 0.28).clamp(1.6, 2.8),
            &stroke,
        );
        ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: r * 0.28,
                radiusY: r * 0.28,
            },
            &brush,
            (r * 0.16).clamp(1.1, 1.8),
            &stroke,
        );
        // 8 short gear teeth anchored tightly to outer ring
        let tooth_sw = (r * 0.30).clamp(1.8, 3.0);
        for i in 0..8 {
            let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
            let (s, c) = ang.sin_cos();
            ctx.DrawLine(
                D2D_POINT_2F { x: cx + c * r * 0.86, y: cy + s * r * 0.86 },
                D2D_POINT_2F { x: cx + c * r * 1.12, y: cy + s * r * 1.12 },
                &brush,
                tooth_sw,
                &stroke,
            );
        }
    }
}

/// Draws a crisp 3-bar activity/telemetry icon inside `rect`.
pub fn draw_telemetry_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], color: [f32; 4]) {
    let s = rect[2].min(rect[3]) * 0.48;
    let x0 = rect[0] + (rect[2] - s) * 0.5;
    let y0 = rect[1] + (rect[3] - s) * 0.5;
    let gap = (s * 0.18).max(2.0);
    let bw = (s - gap * 2.0) / 3.0;
    let r = (bw * 0.45).max(1.2);
    let soft = [color[0], color[1], color[2], color[3] * 0.60];

    let h1 = s * 0.52;
    let h2 = s * 0.94;
    let h3 = s * 0.70;
    draw_glass_pill(ctx, [x0, y0 + s - h1, bw, h1], r, soft, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0 + bw + gap, y0 + s - h2, bw, h2], r, color, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0 + (bw + gap) * 2.0, y0 + s - h3, bw, h3], r, soft, [0.0; 4], 0.0);
}

/// Draws a crisp minimalist folder icon inside `rect`.
pub fn draw_folder_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], accent: [f32; 4]) {
    let w = rect[2] * 0.54;
    let h = rect[3] * 0.42;
    let x0 = rect[0] + (rect[2] - w) * 0.5;
    let y0 = rect[1] + (rect[3] - h) * 0.52;
    let tab_w = w * 0.42;
    let tab_h = h * 0.24;
    let r = (w * 0.16).max(2.5);
    let tab_col = [accent[0], accent[1], accent[2], 0.85];
    let body_col = [accent[0], accent[1], accent[2], 0.55];
    draw_glass_pill(ctx, [x0, y0 - tab_h * 0.45, tab_w, tab_h + 2.0], r * 0.6, tab_col, [0.0; 4], 0.0);
    draw_glass_pill(ctx, [x0, y0, w, h], r, body_col, [accent[0], accent[1], accent[2], 0.92], 1.2);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaGlyph {
    Prev,
    Play,
    Pause,
    Next,
}

/// Draws crisp vector playback controls (Prev / Play / Pause / Next).
pub fn draw_media_glyph(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    kind: MediaGlyph,
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]) * 0.34;
    unsafe {
        match kind {
            MediaGlyph::Play => {
                let Some(brush) = cached_solid_brush(ctx, color) else {
                    return;
                };
                if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        sink.BeginFigure(D2D_POINT_2F { x: cx - s * 0.55, y: cy - s * 0.82 }, D2D1_FIGURE_BEGIN_FILLED);
                        sink.AddLines(&[
                            D2D_POINT_2F { x: cx + s * 0.85, y: cy },
                            D2D_POINT_2F { x: cx - s * 0.55, y: cy + s * 0.82 },
                        ]);
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        let _ = sink.Close();
                        ctx.FillGeometry(&geom, &brush, None);
                    }
                }
            }
            MediaGlyph::Pause => {
                let bw = (s * 0.42).max(2.0);
                let bh = s * 1.45;
                draw_glass_pill(ctx, [cx - bw - 1.3, cy - bh * 0.5, bw, bh], 1.0, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [cx + 1.3, cy - bh * 0.5, bw, bh], 1.0, color, [0.0; 4], 0.0);
            }
            MediaGlyph::Next => {
                if let Some(brush) = cached_solid_brush(ctx, color) {
                    if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(D2D_POINT_2F { x: cx - s * 0.75, y: cy - s * 0.65 }, D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddLines(&[
                                D2D_POINT_2F { x: cx + s * 0.38, y: cy },
                                D2D_POINT_2F { x: cx - s * 0.75, y: cy + s * 0.65 },
                            ]);
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            let _ = sink.Close();
                            ctx.FillGeometry(&geom, &brush, None);
                        }
                    }
                }
                draw_glass_pill(ctx, [cx + s * 0.45, cy - s * 0.62, 1.8, s * 1.24], 0.9, color, [0.0; 4], 0.0);
            }
            MediaGlyph::Prev => {
                draw_glass_pill(ctx, [cx - s * 0.65, cy - s * 0.62, 1.8, s * 1.24], 0.9, color, [0.0; 4], 0.0);
                if let Some(brush) = cached_solid_brush(ctx, color) {
                    if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(D2D_POINT_2F { x: cx + s * 0.75, y: cy - s * 0.65 }, D2D1_FIGURE_BEGIN_FILLED);
                            sink.AddLines(&[
                                D2D_POINT_2F { x: cx - s * 0.38, y: cy },
                                D2D_POINT_2F { x: cx + s * 0.75, y: cy + s * 0.65 },
                            ]);
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            let _ = sink.Close();
                            ctx.FillGeometry(&geom, &brush, None);
                        }
                    }
                }
            }
        }
    }
}

/// Draws a crisp vector Wi-Fi signal icon inside `rect`.
#[allow(clippy::too_many_arguments)]
pub fn draw_wifi_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    signal_percent: u8,
    connected: bool,
    enabled: bool,
    color: [f32; 4],
    muted_color: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let base_y = rect[1] + rect[3] * 0.78;
    let sw = (sz * 0.10).clamp(1.25, 2.0);
    let dot_r = (sz * 0.09).clamp(1.2, 2.0);

    unsafe {
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        let active_bars = if !enabled || !connected {
            0
        } else if signal_percent >= 75 {
            3
        } else if signal_percent >= 42 {
            2
        } else {
            1
        };

        let dot_col = if enabled && connected {
            color
        } else {
            muted_color
        };
        if let Some(b) = cached_solid_brush(ctx, dot_col) {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: base_y },
                    radiusX: dot_r,
                    radiusY: dot_r,
                },
                &b,
            );
        }

        let arcs = [
            (sz * 0.22, sz * 0.18, 1u8),
            (sz * 0.36, sz * 0.30, 2u8),
            (sz * 0.50, sz * 0.42, 3u8),
        ];
        for (hw, h, idx) in arcs {
            let arc_col = if idx <= active_bars { color } else { muted_color };
            if let Some(wb) = cached_solid_brush(ctx, arc_col) {
                if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        let y_end = base_y - h * 0.62;
                        let y_ctrl = base_y - h * 1.48;
                        sink.BeginFigure(
                            D2D_POINT_2F {
                                x: cx - hw,
                                y: y_end,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        sink.AddQuadraticBezier(
                            &windows::Win32::Graphics::Direct2D::D2D1_QUADRATIC_BEZIER_SEGMENT {
                                point1: D2D_POINT_2F { x: cx, y: y_ctrl },
                                point2: D2D_POINT_2F {
                                    x: cx + hw,
                                    y: y_end,
                                },
                            },
                        );
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        ctx.DrawGeometry(&geom, &wb, sw, &stroke);
                    }
                }
            }
        }

        if !enabled {
            if let Some(slash_b) = cached_solid_brush(ctx, [0.96, 0.44, 0.46, 0.92]) {
                let pad = sz * 0.16;
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: rect[0] + pad,
                        y: rect[1] + rect[3] - pad,
                    },
                    D2D_POINT_2F {
                        x: rect[0] + rect[2] - pad,
                        y: rect[1] + pad,
                    },
                    &slash_b,
                    sw,
                    &stroke,
                );
            }
        }
    }
}

/// Draws a crisp minimalist Ethernet / LAN icon inside `rect`.
pub fn draw_ethernet_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    connected: bool,
    color: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let sw = (sz * 0.095).clamp(1.2, 1.9);
    let col = if connected {
        color
    } else {
        [color[0], color[1], color[2], color[3] * 0.5]
    };
    let node_w = (sz * 0.24).max(3.2);
    let node_h = (sz * 0.20).max(2.8);
    let top_y = cy - sz * 0.34;
    let bot_y = cy + sz * 0.14;
    let bus_y = cy;

    // Top host node + two lower LAN nodes
    draw_glass_pill(
        ctx,
        [cx - node_w * 0.5, top_y, node_w, node_h],
        1.2,
        col,
        [0.0; 4],
        0.0,
    );
    draw_glass_pill(
        ctx,
        [cx - sz * 0.32 - node_w * 0.3, bot_y, node_w, node_h],
        1.2,
        col,
        [0.0; 4],
        0.0,
    );
    draw_glass_pill(
        ctx,
        [cx + sz * 0.32 - node_w * 0.7, bot_y, node_w, node_h],
        1.2,
        col,
        [0.0; 4],
        0.0,
    );

    unsafe {
        if let (Some(brush), Some(stroke)) = (
            cached_solid_brush(ctx, col),
            cached_round_stroke(d2d_factory),
        ) {
            ctx.DrawLine(
                D2D_POINT_2F { x: cx, y: top_y + node_h },
                D2D_POINT_2F { x: cx, y: bus_y },
                &brush,
                sw,
                &stroke,
            );
            let lx = cx - sz * 0.32 + node_w * 0.2;
            let rx = cx + sz * 0.32 - node_w * 0.2;
            ctx.DrawLine(
                D2D_POINT_2F { x: lx, y: bus_y },
                D2D_POINT_2F { x: rx, y: bus_y },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F { x: lx, y: bus_y },
                D2D_POINT_2F { x: lx, y: bot_y },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F { x: rx, y: bus_y },
                D2D_POINT_2F { x: rx, y: bot_y },
                &brush,
                sw,
                &stroke,
            );
        }
    }
}

/// Draws a crisp Bluetooth rune icon inside `rect`.
pub fn draw_bluetooth_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    enabled: bool,
    has_connected: bool,
    color: [f32; 4],
    accent: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let h = sz * 0.38;
    let w = sz * 0.24;
    let sw = (sz * 0.095).clamp(1.25, 1.9);

    let rune_col = if !enabled {
        [color[0], color[1], color[2], color[3] * 0.42]
    } else if has_connected {
        accent
    } else {
        color
    };

    unsafe {
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };
        if let Some(brush) = cached_solid_brush(ctx, rune_col) {
            if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = geom.Open() {
                    sink.BeginFigure(
                        D2D_POINT_2F {
                            x: cx - w,
                            y: cy - h * 0.46,
                        },
                        D2D1_FIGURE_BEGIN_HOLLOW,
                    );
                    sink.AddLines(&[
                        D2D_POINT_2F {
                            x: cx + w,
                            y: cy + h * 0.46,
                        },
                        D2D_POINT_2F { x: cx, y: cy + h },
                        D2D_POINT_2F { x: cx, y: cy - h },
                        D2D_POINT_2F {
                            x: cx + w,
                            y: cy - h * 0.46,
                        },
                        D2D_POINT_2F {
                            x: cx - w,
                            y: cy + h * 0.46,
                        },
                    ]);
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    ctx.DrawGeometry(&geom, &brush, sw, &stroke);
                }
            }
        }
        if !enabled {
            if let Some(slash_b) = cached_solid_brush(ctx, [0.96, 0.44, 0.46, 0.90]) {
                let pad = sz * 0.17;
                ctx.DrawLine(
                    D2D_POINT_2F {
                        x: rect[0] + pad,
                        y: rect[1] + rect[3] - pad,
                    },
                    D2D_POINT_2F {
                        x: rect[0] + rect[2] - pad,
                        y: rect[1] + pad,
                    },
                    &slash_b,
                    sw,
                    &stroke,
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerGlyph {
    Power,
    Lock,
    SwitchUser,
    SignOut,
    Sleep,
    Restart,
}

/// Draws a crisp IEC power symbol (open circle + top vertical stem) inside `rect`.
pub fn draw_power_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.53;
    let r = sz * 0.34;
    let sw = (sz * 0.095).clamp(1.3, 2.1);

    unsafe {
        let Some(brush) = cached_solid_brush(ctx, color) else {
            return;
        };
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };

        if let Ok(geom) = d2d_factory.CreatePathGeometry() {
            if let Ok(sink) = geom.Open() {
                let start_deg = -52.0f32;
                let end_deg = 232.0f32;
                let steps = 22usize;
                for i in 0..=steps {
                    let t = i as f32 / steps as f32;
                    let rad = (start_deg + (end_deg - start_deg) * t).to_radians();
                    let pt = D2D_POINT_2F {
                        x: cx + rad.cos() * r,
                        y: cy + rad.sin() * r,
                    };
                    if i == 0 {
                        sink.BeginFigure(pt, D2D1_FIGURE_BEGIN_HOLLOW);
                    } else {
                        sink.AddLine(pt);
                    }
                }
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                ctx.DrawGeometry(&geom, &brush, sw, &stroke);
            }
        }

        ctx.DrawLine(
            D2D_POINT_2F {
                x: cx,
                y: cy - r * 1.12,
            },
            D2D_POINT_2F {
                x: cx,
                y: cy - r * 0.12,
            },
            &brush,
            sw,
            &stroke,
        );
    }
}

/// Draws crisp vector glyphs for the power and session menu options.
pub fn draw_power_action_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    glyph: PowerGlyph,
    color: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let sw = (sz * 0.092).clamp(1.25, 2.0);

    if glyph == PowerGlyph::Power {
        draw_power_icon(ctx, d2d_factory, rect, color);
        return;
    }

    unsafe {
        let Some(stroke) = cached_round_stroke(d2d_factory) else {
            return;
        };

        match glyph {
            PowerGlyph::Power => unreachable!(),
            PowerGlyph::Lock => {
                let bw = sz * 0.54;
                let bh = sz * 0.40;
                let bx = cx - bw * 0.5;
                let by = cy - sz * 0.04;
                draw_glass_pill(ctx, [bx, by, bw, bh], 2.5, [0.0; 4], color, sw);
                let Some(brush) = cached_solid_brush(ctx, color) else {
                    return;
                };
                let sr = sz * 0.16;
                if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        sink.BeginFigure(
                            D2D_POINT_2F {
                                x: cx - sr,
                                y: by,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        for i in 0..=12 {
                            let rad = (180.0 + 180.0 * (i as f32 / 12.0)).to_radians();
                            sink.AddLine(D2D_POINT_2F {
                                x: cx + rad.cos() * sr,
                                y: by - sz * 0.10 + rad.sin() * sr,
                            });
                        }
                        sink.AddLine(D2D_POINT_2F {
                            x: cx + sr,
                            y: by,
                        });
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        ctx.DrawGeometry(&geom, &brush, sw, &stroke);
                    }
                }
            }
            PowerGlyph::SwitchUser => {
                let Some(brush) = cached_solid_brush(ctx, color) else {
                    return;
                };
                // Person head + shoulders on left
                let ux = cx - sz * 0.14;
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: ux,
                            y: cy - sz * 0.18,
                        },
                        radiusX: sz * 0.13,
                        radiusY: sz * 0.13,
                    },
                    &brush,
                    sw,
                    &stroke,
                );
                if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        sink.BeginFigure(
                            D2D_POINT_2F {
                                x: ux - sz * 0.22,
                                y: cy + sz * 0.28,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        sink.AddQuadraticBezier(
                            &windows::Win32::Graphics::Direct2D::D2D1_QUADRATIC_BEZIER_SEGMENT {
                                point1: D2D_POINT_2F {
                                    x: ux,
                                    y: cy + sz * 0.04,
                                },
                                point2: D2D_POINT_2F {
                                    x: ux + sz * 0.22,
                                    y: cy + sz * 0.28,
                                },
                            },
                        );
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        ctx.DrawGeometry(&geom, &brush, sw, &stroke);
                    }
                }
                // Right swap arrows
                let ax0 = cx + sz * 0.12;
                let ax1 = cx + sz * 0.36;
                let ay1 = cy - sz * 0.10;
                let ay2 = cy + sz * 0.14;
                ctx.DrawLine(D2D_POINT_2F { x: ax0, y: ay1 }, D2D_POINT_2F { x: ax1, y: ay1 }, &brush, sw, &stroke);
                ctx.DrawLine(D2D_POINT_2F { x: ax1 - sz * 0.09, y: ay1 - sz * 0.08 }, D2D_POINT_2F { x: ax1, y: ay1 }, &brush, sw, &stroke);
                ctx.DrawLine(D2D_POINT_2F { x: ax0, y: ay2 }, D2D_POINT_2F { x: ax1, y: ay2 }, &brush, sw, &stroke);
                ctx.DrawLine(D2D_POINT_2F { x: ax0 + sz * 0.09, y: ay2 + sz * 0.08 }, D2D_POINT_2F { x: ax0, y: ay2 }, &brush, sw, &stroke);
            }
            PowerGlyph::SignOut => {
                let Some(brush) = cached_solid_brush(ctx, color) else {
                    return;
                };
                // Left door frame
                let x0 = cx - sz * 0.30;
                let x1 = cx - sz * 0.02;
                let y0 = cy - sz * 0.32;
                let y1 = cy + sz * 0.32;
                if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        sink.BeginFigure(D2D_POINT_2F { x: x1, y: y0 }, D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddLines(&[
                            D2D_POINT_2F { x: x0, y: y0 },
                            D2D_POINT_2F { x: x0, y: y1 },
                            D2D_POINT_2F { x: x1, y: y1 },
                        ]);
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        ctx.DrawGeometry(&geom, &brush, sw, &stroke);
                    }
                }
                // Exit arrow right
                let ax0 = cx - sz * 0.10;
                let ax1 = cx + sz * 0.32;
                ctx.DrawLine(D2D_POINT_2F { x: ax0, y: cy }, D2D_POINT_2F { x: ax1, y: cy }, &brush, sw, &stroke);
                ctx.DrawLine(
                    D2D_POINT_2F { x: ax1 - sz * 0.14, y: cy - sz * 0.14 },
                    D2D_POINT_2F { x: ax1, y: cy },
                    &brush,
                    sw,
                    &stroke,
                );
                ctx.DrawLine(
                    D2D_POINT_2F { x: ax1 - sz * 0.14, y: cy + sz * 0.14 },
                    D2D_POINT_2F { x: ax1, y: cy },
                    &brush,
                    sw,
                    &stroke,
                );
            }
            PowerGlyph::Sleep => {
                let Some(brush) = cached_solid_brush(ctx, color) else {
                    return;
                };
                let r = sz * 0.32;
                let outer = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx - sz * 0.04, y: cy + sz * 0.02 },
                    radiusX: r,
                    radiusY: r,
                };
                let cutout = D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: cx + r * 0.42,
                        y: cy - r * 0.28,
                    },
                    radiusX: r * 0.85,
                    radiusY: r * 0.85,
                };
                if let (Ok(g_outer), Ok(g_cutout), Ok(path)) = (
                    d2d_factory.CreateEllipseGeometry(&outer),
                    d2d_factory.CreateEllipseGeometry(&cutout),
                    d2d_factory.CreatePathGeometry(),
                ) {
                    if let Ok(sink) = path.Open() {
                        if g_outer
                            .CombineWithGeometry(
                                &g_cutout,
                                windows::Win32::Graphics::Direct2D::D2D1_COMBINE_MODE_EXCLUDE,
                                None,
                                0.25,
                                &sink,
                            )
                            .is_ok()
                        {
                            let _ = sink.Close();
                            ctx.FillGeometry(&path, &brush, None);
                            return;
                        }
                        let _ = sink.Close();
                    }
                }
                ctx.DrawEllipse(&outer, &brush, sw, &stroke);
            }
            PowerGlyph::Restart => {
                let Some(brush) = cached_solid_brush(ctx, color) else {
                    return;
                };
                let r = sz * 0.32;
                let start_deg = -45.0f32;
                let end_deg = 245.0f32;
                if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        let steps = 20usize;
                        for i in 0..=steps {
                            let t = i as f32 / steps as f32;
                            let rad = (start_deg + (end_deg - start_deg) * t).to_radians();
                            let pt = D2D_POINT_2F {
                                x: cx + rad.cos() * r,
                                y: cy + rad.sin() * r,
                            };
                            if i == 0 {
                                sink.BeginFigure(pt, D2D1_FIGURE_BEGIN_HOLLOW);
                            } else {
                                sink.AddLine(pt);
                            }
                        }
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        ctx.DrawGeometry(&geom, &brush, sw, &stroke);
                    }
                }
                let tip_rad = start_deg.to_radians();
                let tx = cx + tip_rad.cos() * r;
                let ty = cy + tip_rad.sin() * r;
                ctx.DrawLine(
                    D2D_POINT_2F { x: tx - sz * 0.16, y: ty - sz * 0.02 },
                    D2D_POINT_2F { x: tx, y: ty },
                    &brush,
                    sw,
                    &stroke,
                );
                ctx.DrawLine(
                    D2D_POINT_2F { x: tx + sz * 0.02, y: ty - sz * 0.16 },
                    D2D_POINT_2F { x: tx, y: ty },
                    &brush,
                    sw,
                    &stroke,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::RenderDevice;
    use windows::Win32::Graphics::Direct2D::D2D1_DEVICE_CONTEXT_OPTIONS_NONE;

    #[test]
    fn d2d_resource_caches_reuse_and_clear_cleanly() {
        clear_d2d_resource_caches();
        let dev = RenderDevice::new().expect("render device");
        let ctx = unsafe {
            dev.d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
        }
        .expect("d2d device context");

        unsafe {
            let b1 = cached_solid_brush(&ctx, [0.2, 0.4, 0.6, 0.8]).expect("first brush");
            let b2 = cached_solid_brush(&ctx, [0.9, 0.1, 0.3, 1.0]).expect("second brush");
            assert_eq!(b1.as_raw(), b2.as_raw(), "brush must be reused per context");
            let col = b2.GetColor();
            assert!((col.r - 0.9).abs() < 1e-5);
            assert!((col.g - 0.1).abs() < 1e-5);
            assert!((col.b - 0.3).abs() < 1e-5);
            assert!((col.a - 1.0).abs() < 1e-5);

            let s1 = cached_round_stroke(&dev.d2d_factory).expect("first stroke");
            let s2 = cached_round_stroke(&dev.d2d_factory).expect("second stroke");
            assert_eq!(s1.as_raw(), s2.as_raw(), "round stroke must be reused per factory");
        }

        let _fmt = create_text_format(&dev.dwrite_factory, 13.0, 500, false, false)
            .expect("cached text format");

        SOLID_BRUSH_CACHE.with(|c| assert!(!c.borrow().is_empty()));
        ROUND_STROKE_CACHE.with(|c| assert!(!c.borrow().is_empty()));
        TEXT_FORMAT_CACHE.with(|c| assert!(!c.borrow().is_empty()));

        clear_d2d_resource_caches();

        SOLID_BRUSH_CACHE.with(|c| assert!(c.borrow().is_empty()));
        ROUND_STROKE_CACHE.with(|c| assert!(c.borrow().is_empty()));
        TEXT_FORMAT_CACHE.with(|c| assert!(c.borrow().is_empty()));
    }

    #[test]
    fn create_bitmap_rejects_invalid_dimensions_overflow_and_short_slice() {
        let dev = RenderDevice::new().expect("render device");
        let ctx = unsafe {
            dev.d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
        }
        .expect("d2d device context");
        let short = [0u8; 63];
        let one_px = [255u8; 4];

        assert!(create_bitmap_from_rgba(&ctx, 0, 1, &one_px).is_none());
        assert!(create_bitmap_from_rgba(&ctx, 1, 0, &one_px).is_none());
        assert!(create_bitmap_from_rgba(&ctx, 8193, 1, &one_px).is_none());
        assert!(create_bitmap_from_rgba(&ctx, 1, 8193, &one_px).is_none());
        assert!(create_bitmap_from_rgba(&ctx, u32::MAX, 2, &one_px).is_none());
        assert!(create_bitmap_from_rgba(&ctx, 4, 4, &short).is_none());

        assert!(create_bitmap_from_bgra(&ctx, 0, 1, &one_px).is_none());
        assert!(create_bitmap_from_bgra(&ctx, 1, 0, &one_px).is_none());
        assert!(create_bitmap_from_bgra(&ctx, 8193, 1, &one_px).is_none());
        assert!(create_bitmap_from_bgra(&ctx, 1, 8193, &one_px).is_none());
        assert!(create_bitmap_from_bgra(&ctx, u32::MAX, 2, &one_px).is_none());
        assert!(create_bitmap_from_bgra(&ctx, 4, 4, &short).is_none());
    }
}
