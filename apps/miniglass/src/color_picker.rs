use anyhow::Result;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, D2D1_LAYER_OPTIONS1_NONE,
    D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, LoadCursorW, SetCursor, SetForegroundWindow, SetWindowDisplayAffinity,
    IDC_CROSS, WDA_EXCLUDEFROMCAPTURE, WM_SETCURSOR,
};

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{copy_text_to_clipboard, cursor_monitor, MonitorInfo, ThemeTokens};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    d2d_color, draw_glass_pill, draw_text, draw_text_centered, hairline_color, CompositionSurface,
    RenderDevice, WindowPlacement,
};

pub const SAMPLE_GRID: usize = 17;
pub const SAMPLE_HALF: i32 = (SAMPLE_GRID as i32) / 2;
pub const PIXEL_ZOOM_DIP: f32 = 8.0;
const LOUPE_DIAMETER_DIP: f32 = SAMPLE_GRID as f32 * PIXEL_ZOOM_DIP; // 136.0 DIP
const READOUT_W_DIP: f32 = 212.0;
const READOUT_H_DIP: f32 = 76.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn from_bgra_u32(bgra: u32) -> Self {
        Self {
            b: (bgra & 0xFF) as u8,
            g: ((bgra >> 8) & 0xFF) as u8,
            r: ((bgra >> 16) & 0xFF) as u8,
        }
    }

    pub fn format_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn format_rgb(self) -> String {
        format!("rgb({}, {}, {})", self.r, self.g, self.b)
    }

    pub fn to_rgba_f32(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            1.0,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorPickerEvent {
    None,
    CopiedHex(String),
    CopiedRgb(String),
    Cancelled,
}

pub struct ColorPickerOverlay {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    is_open: bool,
    scale: f32,
    mon_id: String,
    mon_origin: [i32; 2],
    mon_size: [i32; 2],
    cursor_screen: [i32; 2],
    pixels: [RgbColor; SAMPLE_GRID * SAMPLE_GRID],
    dirty: bool,
}

impl ColorPickerOverlay {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surface: None,
            is_open: false,
            scale: 1.0,
            mon_id: String::new(),
            mon_origin: [0, 0],
            mon_size: [1920, 1080],
            cursor_screen: [0, 0],
            pixels: [RgbColor::default(); SAMPLE_GRID * SAMPLE_GRID],
            dirty: false,
        }
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.close();
        self.device = device;
        self.surface = None;
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn needs_render(&self) -> bool {
        self.is_open
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn hwnd(&self) -> Option<HWND> {
        if self.is_open {
            self.surface.as_ref().map(|s| s.hwnd)
        } else {
            None
        }
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn center_color(&self) -> RgbColor {
        self.pixels[(SAMPLE_HALF as usize) * SAMPLE_GRID + (SAMPLE_HALF as usize)]
    }

    pub fn open(&mut self, monitors: &[MonitorInfo]) -> Result<()> {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let cur_mon = cursor_monitor()
            .or_else(|| monitors.iter().find(|m| m.contains_point(pt.x, pt.y)).cloned())
            .or_else(|| monitors.first().cloned());
        let (mon_id, x, y, w, h, scale) = if let Some(m) = cur_mon {
            (m.id, m.x, m.y, m.width, m.height, m.scale_factor.max(0.5))
        } else {
            (String::new(), 0, 0, 1920, 1080, 1.0)
        };
        self.mon_id = mon_id;
        self.mon_origin = [x, y];
        self.mon_size = [w.max(1), h.max(1)];
        self.scale = scale;
        self.cursor_screen = [pt.x, pt.y];
        self.pixels = capture_pixel_region(pt.x, pt.y);

        if let Some(surf) = &mut self.surface {
            surf.set_bounds(x, y, w, h, scale)?;
            let _ = unsafe { SetWindowDisplayAffinity(surf.hwnd, WDA_EXCLUDEFROMCAPTURE) };
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
                let _ = SetCapture(surf.hwnd);
            }
        } else {
            let on_msg = Box::new(
                move |_hwnd: HWND,
                      msg: u32,
                      _wparam: windows::Win32::Foundation::WPARAM,
                      lparam: windows::Win32::Foundation::LPARAM| {
                    if msg == WM_SETCURSOR && (lparam.0 & 0xFFFF) as u32 == 1 {
                        unsafe {
                            if let Ok(hc) = LoadCursorW(None, IDC_CROSS) {
                                let _ = SetCursor(hc);
                                return Some(windows::Win32::Foundation::LRESULT(1));
                            }
                        }
                    }
                    None
                },
            );
            let surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassColorPickerOverlay",
                "MiniGlass Color Picker",
                WindowPlacement {
                    x,
                    y,
                    width: w,
                    height: h,
                    topmost: true,
                    click_through: false,
                    no_activate: false,
                },
                scale,
                Some(on_msg),
            )?;
            let _ = unsafe { SetWindowDisplayAffinity(surf.hwnd, WDA_EXCLUDEFROMCAPTURE) };
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
                let _ = SetCapture(surf.hwnd);
            }
            self.surface = Some(surf);
        }

        self.is_open = true;
        self.dirty = true;
        Ok(())
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.dirty = false;
        if let Some(surf) = &mut self.surface {
            unsafe {
                if GetCapture() == surf.hwnd {
                    let _ = ReleaseCapture();
                }
            }
            surf.hide();
        }
    }

    fn reposition_for_cursor(&mut self, sx: i32, sy: i32, monitors: &[MonitorInfo]) {
        let target_mon = monitors
            .iter()
            .find(|m| m.contains_point(sx, sy))
            .cloned()
            .or_else(cursor_monitor);
        let Some(m) = target_mon else {
            return;
        };
        let scale = m.scale_factor.max(0.5);
        if m.id == self.mon_id
            && m.x == self.mon_origin[0]
            && m.y == self.mon_origin[1]
            && m.width == self.mon_size[0]
            && m.height == self.mon_size[1]
            && (self.scale - scale).abs() <= 0.01
        {
            return;
        }
        self.mon_id = m.id;
        self.mon_origin = [m.x, m.y];
        self.mon_size = [m.width.max(1), m.height.max(1)];
        self.scale = scale;
        if let Some(surf) = &mut self.surface {
            if surf.set_bounds(m.x, m.y, m.width, m.height, scale).is_ok() {
                let _ = unsafe { SetWindowDisplayAffinity(surf.hwnd, WDA_EXCLUDEFROMCAPTURE) };
                surf.show();
            }
        }
        self.dirty = true;
    }

    pub fn on_mouse_move(&mut self, local_px_x: i32, local_px_y: i32, monitors: &[MonitorInfo]) {
        if !self.is_open {
            return;
        }
        let mut pt = POINT::default();
        let (sx, sy) = if unsafe { GetCursorPos(&mut pt).is_ok() } {
            (pt.x, pt.y)
        } else {
            (self.mon_origin[0] + local_px_x, self.mon_origin[1] + local_px_y)
        };
        self.reposition_for_cursor(sx, sy, monitors);
        if self.cursor_screen != [sx, sy] {
            self.cursor_screen = [sx, sy];
            self.pixels = capture_pixel_region(sx, sy);
            self.dirty = true;
        }
    }

    pub fn sync_cursor_monitor(&mut self, monitors: &[MonitorInfo]) -> bool {
        if !self.is_open {
            return false;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt).is_err() } {
            return false;
        }
        let prev_dirty = self.dirty;
        self.reposition_for_cursor(pt.x, pt.y, monitors);
        if self.cursor_screen != [pt.x, pt.y] {
            self.cursor_screen = [pt.x, pt.y];
            self.pixels = capture_pixel_region(pt.x, pt.y);
            self.dirty = true;
        }
        self.dirty && !prev_dirty || self.dirty
    }

    pub fn on_left_click(&mut self) -> ColorPickerEvent {
        if !self.is_open {
            return ColorPickerEvent::None;
        }
        let hex = self.center_color().format_hex();
        let _ = copy_text_to_clipboard(&hex);
        self.close();
        ColorPickerEvent::CopiedHex(hex)
    }

    pub fn on_right_click(&mut self) -> ColorPickerEvent {
        if !self.is_open {
            return ColorPickerEvent::None;
        }
        let rgb = self.center_color().format_rgb();
        let _ = copy_text_to_clipboard(&rgb);
        self.close();
        ColorPickerEvent::CopiedRgb(rgb)
    }

    pub fn on_key_down(&mut self, vk: u32) -> ColorPickerEvent {
        if !self.is_open {
            return ColorPickerEvent::None;
        }
        if vk == VK_ESCAPE.0 as u32 {
            self.close();
            return ColorPickerEvent::Cancelled;
        }
        ColorPickerEvent::None
    }

    pub fn render(
        &mut self,
        lang: Language,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        time_sec: f32,
    ) -> Result<bool> {
        if !self.is_open || !self.dirty {
            return Ok(false);
        }
        self.dirty = false;

        let pixels = self.pixels;
        let center = self.center_color();
        let Some(surf) = &mut self.surface else {
            return Ok(false);
        };

        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let scale = self.scale;
        let win_w_dip = sw / scale;
        let win_h_dip = sh / scale;

        let cur_dip_x = (self.cursor_screen[0] - self.mon_origin[0]) as f32 / scale;
        let cur_dip_y = (self.cursor_screen[1] - self.mon_origin[1]) as f32 / scale;

        let (loupe_x, loupe_y) = compute_loupe_origin(cur_dip_x, cur_dip_y, win_w_dip, win_h_dip);
        let readout_x = (loupe_x + (LOUPE_DIAMETER_DIP - READOUT_W_DIP) * 0.5)
            .clamp(12.0, (win_w_dip - READOUT_W_DIP - 12.0).max(12.0));
        let readout_y = if loupe_y + LOUPE_DIAMETER_DIP + 10.0 + READOUT_H_DIP <= win_h_dip - 12.0 {
            loupe_y + LOUPE_DIAMETER_DIP + 10.0
        } else {
            (loupe_y - READOUT_H_DIP - 10.0).max(12.0)
        };

        let glass_card = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [
                readout_x * scale,
                readout_y * scale,
                READOUT_W_DIP * scale,
                READOUT_H_DIP * scale,
            ],
            14.0 * scale,
            time_sec,
            0.16,
            [cur_dip_x * scale, cur_dip_y * scale],
        );

        let hex_str = center.format_hex();
        let rgb_str = center.format_rgb();
        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();

        surf.render_frame(&[glass_card], |ctx, _w, _h| {
            let dwrite = &dwrite;
            let d2d_factory = &d2d_factory;

            // Subtle target crosshair at the exact cursor position (open center so pixel is visible)
            unsafe {
                let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color([1.0, 1.0, 1.0, 0.90]), None)
                else {
                    return;
                };
                let ellipse = D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: cur_dip_x,
                        y: cur_dip_y,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                ctx.DrawEllipse(&ellipse, &brush, 1.5, None);

                // Circular 8x pixel magnifier loupe
                let cx = loupe_x + LOUPE_DIAMETER_DIP * 0.5;
                let cy = loupe_y + LOUPE_DIAMETER_DIP * 0.5;
                let radius = LOUPE_DIAMETER_DIP * 0.5;

                let loupe_ellipse = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                };
                if let Ok(clip_geom) = d2d_factory.CreateEllipseGeometry(&loupe_ellipse) {
                    let layer_params = D2D1_LAYER_PARAMETERS1 {
                        contentBounds: D2D_RECT_F {
                            left: loupe_x,
                            top: loupe_y,
                            right: loupe_x + LOUPE_DIAMETER_DIP,
                            bottom: loupe_y + LOUPE_DIAMETER_DIP,
                        },
                        geometricMask: std::mem::ManuallyDrop::new(Some(clip_geom.into())),
                        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        maskTransform: windows::Foundation::Numerics::Matrix3x2::identity(),
                        opacity: 1.0,
                        opacityBrush: std::mem::ManuallyDrop::new(None),
                        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    };
                    ctx.PushLayer(&layer_params, None);

                    for row in 0..SAMPLE_GRID {
                        for col in 0..SAMPLE_GRID {
                            let c = pixels[row * SAMPLE_GRID + col];
                            let rect = D2D_RECT_F {
                                left: loupe_x + col as f32 * PIXEL_ZOOM_DIP,
                                top: loupe_y + row as f32 * PIXEL_ZOOM_DIP,
                                right: loupe_x + (col + 1) as f32 * PIXEL_ZOOM_DIP,
                                bottom: loupe_y + (row + 1) as f32 * PIXEL_ZOOM_DIP,
                            };
                            brush.SetColor(&d2d_color(c.to_rgba_f32()));
                            ctx.FillRectangle(&rect, &brush);
                        }
                    }

                    // Faint pixel grid inside loupe
                    brush.SetColor(&d2d_color([1.0, 1.0, 1.0, 0.12]));
                    for i in 1..SAMPLE_GRID {
                        let offset = i as f32 * PIXEL_ZOOM_DIP;
                        ctx.DrawLine(
                            D2D_POINT_2F {
                                x: loupe_x + offset,
                                y: loupe_y,
                            },
                            D2D_POINT_2F {
                                x: loupe_x + offset,
                                y: loupe_y + LOUPE_DIAMETER_DIP,
                            },
                            &brush,
                            0.5,
                            None,
                        );
                        ctx.DrawLine(
                            D2D_POINT_2F {
                                x: loupe_x,
                                y: loupe_y + offset,
                            },
                            D2D_POINT_2F {
                                x: loupe_x + LOUPE_DIAMETER_DIP,
                                y: loupe_y + offset,
                            },
                            &brush,
                            0.5,
                            None,
                        );
                    }

                    // Highlighted center pixel box
                    let mid = SAMPLE_HALF as f32 * PIXEL_ZOOM_DIP;
                    let mid_rect = D2D_RECT_F {
                        left: loupe_x + mid,
                        top: loupe_y + mid,
                        right: loupe_x + mid + PIXEL_ZOOM_DIP,
                        bottom: loupe_y + mid + PIXEL_ZOOM_DIP,
                    };
                    brush.SetColor(&d2d_color([0.0, 0.0, 0.0, 0.85]));
                    ctx.DrawRectangle(&mid_rect, &brush, 2.2, None);
                    brush.SetColor(&d2d_color([1.0, 1.0, 1.0, 0.96]));
                    ctx.DrawRectangle(&mid_rect, &brush, 1.1, None);

                    ctx.PopLayer();
                    // Explicitly drop ManuallyDrop mask inside layer_params
                    let mut lp = layer_params;
                    std::mem::ManuallyDrop::drop(&mut lp.geometricMask);
                    std::mem::ManuallyDrop::drop(&mut lp.opacityBrush);
                }

                // Liquid Glass specular outer rim around loupe
                brush.SetColor(&d2d_color([0.0, 0.0, 0.0, 0.35]));
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: radius + 1.5,
                        radiusY: radius + 1.5,
                    },
                    &brush,
                    2.5,
                    None,
                );
                brush.SetColor(&d2d_color(tokens.specular));
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &brush,
                    2.2,
                    None,
                );
            }

            // Readout glass card content (#HEX, RGB, and short hint)
            let swatch_r = [readout_x + 12.0, readout_y + 12.0, 32.0, 32.0];
            draw_glass_pill(
                ctx,
                swatch_r,
                9.0,
                center.to_rgba_f32(),
                hairline_color(tokens, 0.40),
                1.0,
            );
            draw_text(
                ctx,
                dwrite,
                &hex_str,
                [readout_x + 52.0, readout_y + 10.0, READOUT_W_DIP - 64.0, 20.0],
                14.0,
                700,
                tokens.text_primary,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &rgb_str,
                [readout_x + 52.0, readout_y + 29.0, READOUT_W_DIP - 64.0, 16.0],
                11.0,
                500,
                tokens.text_secondary,
                false,
                false,
            );
            let hint = format!(
                "{} / {}",
                tr(lang, "color_picker.copy_hex"),
                tr(lang, "color_picker.cancel")
            );
            draw_text_centered(
                ctx,
                dwrite,
                &hint,
                [readout_x + 8.0, readout_y + 52.0, READOUT_W_DIP - 16.0, 18.0],
                9.6,
                500,
                tokens.text_secondary,
            );
        })?;

        Ok(false)
    }
}

pub fn compute_loupe_origin(
    cur_x: f32,
    cur_y: f32,
    screen_w: f32,
    screen_h: f32,
) -> (f32, f32) {
    let offset = 24.0;
    let margin = 12.0;
    let total_h = LOUPE_DIAMETER_DIP + READOUT_H_DIP + 16.0;
    let lx = if cur_x + offset + LOUPE_DIAMETER_DIP <= screen_w - margin {
        cur_x + offset
    } else {
        (cur_x - offset - LOUPE_DIAMETER_DIP).max(margin)
    };
    let ly = if cur_y + offset + total_h <= screen_h - margin {
        cur_y + offset
    } else {
        (cur_y - offset - LOUPE_DIAMETER_DIP).max(margin)
    };
    (lx, ly)
}

/// Captures a tiny 17x17 px region centered at `(screen_x, screen_y)` using GDI `GetDC`/`BitBlt`.
pub fn capture_pixel_region(screen_x: i32, screen_y: i32) -> [RgbColor; SAMPLE_GRID * SAMPLE_GRID] {
    let mut out = [RgbColor::default(); SAMPLE_GRID * SAMPLE_GRID];
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return out;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return out;
        }
        let bmp = CreateCompatibleBitmap(screen_dc, SAMPLE_GRID as i32, SAMPLE_GRID as i32);
        if bmp.is_invalid() {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return out;
        }
        let prev = SelectObject(mem_dc, bmp);
        let ok = BitBlt(
            mem_dc,
            0,
            0,
            SAMPLE_GRID as i32,
            SAMPLE_GRID as i32,
            screen_dc,
            screen_x - SAMPLE_HALF,
            screen_y - SAMPLE_HALF,
            SRCCOPY,
        )
        .is_ok();

        if ok {
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: SAMPLE_GRID as i32,
                    biHeight: -(SAMPLE_GRID as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut raw = [0u32; SAMPLE_GRID * SAMPLE_GRID];
            let rows = GetDIBits(
                mem_dc,
                bmp,
                0,
                SAMPLE_GRID as u32,
                Some(raw.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if rows > 0 {
                for (dst, &px) in out.iter_mut().zip(raw.iter()) {
                    *dst = RgbColor::from_bgra_u32(px);
                }
            }
        }

        let _ = SelectObject(mem_dc, prev);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_color_formats_hex_and_rgb_cleanly() {
        let c = RgbColor::from_bgra_u32(0x006B_B8FF);
        assert_eq!(c, RgbColor::new(0x6B, 0xB8, 0xFF));
        assert_eq!(c.format_hex(), "#6BB8FF");
        assert_eq!(c.format_rgb(), "rgb(107, 184, 255)");
    }

    #[test]
    fn loupe_origin_flips_away_from_screen_edges() {
        let (lx, ly) = compute_loupe_origin(100.0, 100.0, 1920.0, 1080.0);
        assert!(lx > 100.0 && ly > 100.0);

        let (rx, ry) = compute_loupe_origin(1900.0, 1060.0, 1920.0, 1080.0);
        assert!(rx < 1900.0 - LOUPE_DIAMETER_DIP);
        assert!(ry < 1060.0 - LOUPE_DIAMETER_DIP);
    }
}
