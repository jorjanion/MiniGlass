use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1RenderTarget, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_PROPERTIES1, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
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

pub fn create_text_format(
    dwrite: &IDWriteFactory,
    size: f32,
    weight: u16,
    centered: bool,
    wrap: bool,
) -> Option<IDWriteTextFormat> {
    let w = match weight {
        600..=900 => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        500..=599 => DWRITE_FONT_WEIGHT_MEDIUM,
        _ => DWRITE_FONT_WEIGHT_NORMAL,
    };
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                w!("Segoe UI Variable Text"),
                None,
                w,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )
            .or_else(|_| {
                dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    w,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )
            })
            .ok()?;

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
        let _ = fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        Some(fmt)
    }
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
    let Some(fmt) = create_text_format(dwrite, size, weight, false, wrap) else {
        return;
    };
    unsafe {
        if align_right {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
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
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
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
    let Some(fmt) = create_text_format(dwrite, size, weight, true, false) else {
        return;
    };
    unsafe {
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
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
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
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
            if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(fill), None) {
                ctx.FillRoundedRectangle(&rr, &b);
            }
        }
        if border[3] > 0.002 && border_width > 0.0 {
            if let Ok(b) = ctx.CreateSolidColorBrush(&d2d_color(border), None) {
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
    if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
        return None;
    }
    let mut bgra = vec![0u8; (width * height * 4) as usize];
    for (src, dst) in rgba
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
            let w = bmp.bmWidth as u32;
            let h = bmp.bmHeight as u32;
            let hdc = CreateCompatibleDC(None);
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
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let lines = GetDIBits(
                hdc,
                hbm,
                0,
                h,
                Some(bgra.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            );
            SelectObject(hdc, old);
            let _ = DeleteDC(hdc);

            if lines > 0 {
                let any_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
                for px in bgra.as_chunks_mut::<4>().0 {
                    if !any_alpha {
                        px[3] = 255;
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
