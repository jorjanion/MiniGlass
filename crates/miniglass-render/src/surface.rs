use anyhow::{Context, Result};
use std::cell::RefCell;
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::{IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGISurface, IDXGISwapChain1, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetAncestor, GetDesktopWindow, GetForegroundWindow, GetSystemMetrics, GetWindowDisplayAffinity,
    GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible, LoadCursorW, RegisterClassExW,
    SetForegroundWindow, SetParent, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, ASFW_ANY, CREATESTRUCTW, GA_PARENT, GWLP_USERDATA, GWL_EXSTYLE, HWND_BOTTOM,
    HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETDESKWALLPAPER, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    WINDOW_DISPLAY_AFFINITY, WM_NCCREATE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::device::{BlurScratch, RenderDevice};
use crate::shaders::GlassUniforms;

const MAX_CAPTURE_DIM: i32 = 4096;

fn checked_bgra_len(width: i32, height: i32) -> Option<usize> {
    if width <= 0 || height <= 0 || width > MAX_CAPTURE_DIM || height > MAX_CAPTURE_DIM {
        return None;
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
}

struct HwndGuard(HWND);

impl HwndGuard {
    fn disarm(mut self) -> HWND {
        let hwnd = self.0;
        self.0 = HWND::default();
        hwnd
    }
}

impl Drop for HwndGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

const DXGI_ERR_DEVICE_REMOVED: i32 = 0x887A_0005u32 as i32;
const DXGI_ERR_DEVICE_HUNG: i32 = 0x887A_0006u32 as i32;
const DXGI_ERR_DEVICE_RESET: i32 = 0x887A_0007u32 as i32;
const D2D_ERR_RECREATE_TARGET: i32 = 0x8899_000Cu32 as i32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderOutcome {
    Presented,
    DeviceLost,
}

pub fn is_device_lost_hresult(code: i32) -> bool {
    matches!(
        code,
        DXGI_ERR_DEVICE_REMOVED
            | DXGI_ERR_DEVICE_HUNG
            | DXGI_ERR_DEVICE_RESET
            | D2D_ERR_RECREATE_TARGET
    )
}

#[derive(Debug, Clone, Copy)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub topmost: bool,
    pub click_through: bool,
    pub no_activate: bool,
}

impl Default for WindowPlacement {
    fn default() -> Self {
        Self {
            x: 100,
            y: 100,
            width: 400,
            height: 120,
            topmost: true,
            click_through: false,
            no_activate: true,
        }
    }
}

pub type WindowMsgCallback = Box<dyn FnMut(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;

struct SurfaceCallbacks {
    on_msg: RefCell<Option<WindowMsgCallback>>,
}

#[derive(Clone)]
pub struct SharedBackdrop {
    pub srv: ID3D11ShaderResourceView,
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: i32,
    pub height: i32,
}

struct CachedScreenBackdrop {
    srv: ID3D11ShaderResourceView,
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
}

pub struct CompositionSurface {
    pub hwnd: HWND,
    pub device: Arc<RenderDevice>,
    pub swapchain: IDXGISwapChain1,
    pub dcomp_target: IDCompositionTarget,
    pub dcomp_visual: IDCompositionVisual,
    pub d2d_ctx: ID2D1DeviceContext,
    pub rtv: Option<ID3D11RenderTargetView>,
    pub target_bitmap: Option<ID2D1Bitmap1>,
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
    pub backdrop_srv: Option<ID3D11ShaderResourceView>,
    backdrop_uv_rect: [f32; 4],
    live_backdrop: Option<CachedScreenBackdrop>,
    live_win_pos: [i32; 2],
    duplicated_backdrop: Option<CachedScreenBackdrop>,
    blur_scratch: Option<BlurScratch>,
    live_blur_scratch: Option<BlurScratch>,
    _callbacks: Box<SurfaceCallbacks>,
}

impl CompositionSurface {
    pub fn new(
        device: Arc<RenderDevice>,
        class_name: &str,
        title: &str,
        placement: WindowPlacement,
        dpi_scale: f32,
        on_msg: Option<WindowMsgCallback>,
    ) -> Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let class_w: Vec<u16> = class_name.encode_utf16().chain(std::iter::once(0)).collect();
            let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(surface_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let mut ex_style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW;
            if placement.topmost {
                ex_style |= WS_EX_TOPMOST;
            }
            if placement.no_activate {
                ex_style |= WS_EX_NOACTIVATE;
            }
            if placement.click_through {
                ex_style |= WS_EX_LAYERED | windows::Win32::UI::WindowsAndMessaging::WS_EX_TRANSPARENT;
            }

            let callbacks = Box::new(SurfaceCallbacks {
                on_msg: RefCell::new(on_msg),
            });
            let cb_ptr = &*callbacks as *const SurfaceCallbacks as isize;

            let w = placement.width.max(16) as u32;
            let h = placement.height.max(16) as u32;

            let hwnd = CreateWindowExW(
                ex_style,
                PCWSTR(class_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                WS_POPUP,
                placement.x,
                placement.y,
                w as i32,
                h as i32,
                None,
                None,
                hinst,
                Some(cb_ptr as *const _),
            )?;
            // Declared after `callbacks` so partial init failures clear GWLP_USERDATA and
            // destroy the HWND before `callbacks` is dropped.
            let hwnd_guard = HwndGuard(hwnd);

            let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };

            let swapchain = device
                .dxgi_factory
                .CreateSwapChainForComposition(&device.d3d_device, &sc_desc, None)?;

            let dcomp_target = device.dcomp_device.CreateTargetForHwnd(hwnd, true)?;
            let dcomp_visual = device.dcomp_device.CreateVisual()?;
            dcomp_visual.SetContent(&swapchain)?;
            dcomp_target.SetRoot(&dcomp_visual)?;
            if let Err(err) = device.dcomp_device.Commit() {
                if is_device_lost_hresult(err.code().0) {
                    device.note_device_lost();
                }
                return Err(err.into());
            }

            let d2d_ctx = device
                .d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dpi = (96.0 * dpi_scale).max(72.0);
            d2d_ctx.SetDpi(dpi, dpi);

            let (rtv, target_bitmap) = Self::bind_backbuffer(&device, &swapchain, &d2d_ctx, dpi)?;

            Ok(Self {
                hwnd: hwnd_guard.disarm(),
                device,
                swapchain,
                dcomp_target,
                dcomp_visual,
                d2d_ctx,
                rtv: Some(rtv),
                target_bitmap: Some(target_bitmap),
                width: w,
                height: h,
                dpi,
                backdrop_srv: None,
                backdrop_uv_rect: [0.0, 0.0, 1.0, 1.0],
                live_backdrop: None,
                live_win_pos: [placement.x, placement.y],
                duplicated_backdrop: None,
                blur_scratch: None,
                live_blur_scratch: None,
                _callbacks: callbacks,
            })
        }
    }

    unsafe fn bind_backbuffer(
        device: &RenderDevice,
        swapchain: &IDXGISwapChain1,
        d2d_ctx: &ID2D1DeviceContext,
        dpi: f32,
    ) -> Result<(ID3D11RenderTargetView, ID2D1Bitmap1)> {
        let backbuffer: ID3D11Texture2D = swapchain.GetBuffer(0)?;
        let mut rtv = None;
        device
            .d3d_device
            .CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))?;
        let rtv = rtv.context("CreateRenderTargetView returned null")?;

        let dxgi_surface: IDXGISurface = swapchain.GetBuffer(0)?;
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
        let target_bitmap = d2d_ctx.CreateBitmapFromDxgiSurface(&dxgi_surface, Some(&bmp_props))?;
        d2d_ctx.SetTarget(&target_bitmap);
        Ok((rtv, target_bitmap))
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi_scale: f32) -> Result<()> {
        let w = width.max(16);
        let h = height.max(16);
        let dpi = (96.0 * dpi_scale).max(72.0);
        if w == self.width && h == self.height && (dpi - self.dpi).abs() < 0.1 {
            return Ok(());
        }
        unsafe {
            let _guard = self.device.lock.lock();
            self.d2d_ctx.SetTarget(None);
            self.device.d3d_context.OMSetRenderTargets(None, None);
            // Release every outstanding COM reference to backbuffer 0 before ResizeBuffers
            self.target_bitmap.take();
            self.rtv.take();
            self.device.d3d_context.Flush();

            if let Err(err) = self
                .swapchain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, Default::default())
            {
                if is_device_lost_hresult(err.code().0) {
                    self.device.note_device_lost();
                }
                return Err(err.into());
            }
            self.d2d_ctx.SetDpi(dpi, dpi);
            let (rtv, bmp) =
                match Self::bind_backbuffer(&self.device, &self.swapchain, &self.d2d_ctx, dpi) {
                    Ok(pair) => pair,
                    Err(err) => {
                        if err
                            .downcast_ref::<windows::core::Error>()
                            .is_some_and(|e| is_device_lost_hresult(e.code().0))
                        {
                            self.device.note_device_lost();
                        }
                        return Err(err);
                    }
                };
            self.rtv = Some(rtv);
            self.target_bitmap = Some(bmp);
            self.width = w;
            self.height = h;
            self.dpi = dpi;
        }
        Ok(())
    }

    pub fn set_bounds(&mut self, x: i32, y: i32, width: i32, height: i32, dpi_scale: f32) -> Result<()> {
        let w = width.max(16);
        let h = height.max(16);
        let same_size = w as u32 == self.width && h as u32 == self.height;
        let mut flags = SWP_NOACTIVATE | SWP_NOZORDER;
        if same_size {
            flags |= SWP_NOSIZE;
        }
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, flags);
        }
        self.resize(w as u32, h as u32, dpi_scale)
    }

    pub fn set_position(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_topmost(&self, topmost: bool) {
        unsafe {
            let insert_after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let _ = SetWindowPos(
                self.hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn send_to_bottom(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn focus_for_text_input(&self) {
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let no_act = WS_EX_NOACTIVATE.0 as isize;
            if (ex & no_act) != 0 {
                let _ = SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex & !no_act);
            }
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.0.is_null() && fg != self.hwnd {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let attached = fg_tid != 0
                && fg_tid != cur_tid
                && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let _ = BringWindowToTop(self.hwnd);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetActiveWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
        }
    }

    pub fn restore_no_activate(&self) {
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let no_act = WS_EX_NOACTIVATE.0 as isize;
            if (ex & no_act) == 0 {
                let _ = SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex | no_act);
            }
        }
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Clips the DirectComposition visual to a surface-local physical pixel rect
    /// (`[left, top, right, bottom]`), or clears the clip when `None`.
    pub fn set_visual_clip(&self, clip_px: Option<[f32; 4]>) {
        let _guard = self.device.lock.lock();
        unsafe {
            match clip_px {
                Some([left, top, right, bottom]) => {
                    let rect = D2D_RECT_F {
                        left,
                        top,
                        right,
                        bottom,
                    };
                    let _ = self.dcomp_visual.SetClip2(&rect);
                }
                None => {
                    let _ = self.dcomp_visual.SetClip(None);
                }
            }
        }
    }

    pub fn enable_drop_files(&self, enabled: bool) {
        unsafe {
            windows::Win32::UI::Shell::DragAcceptFiles(self.hwnd, enabled);
        }
    }

    /// Captures and Dual-Kawase blurs the desktop area behind this window so the
    /// Liquid Glass shader refracts real underlying desktop content.
    pub fn refresh_backdrop_blur(&mut self, passes: u32) {
        unsafe {
            let mut rect = RECT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rect).is_err()
            {
                return;
            }
            let w = (rect.right - rect.left).max(16);
            let h = (rect.bottom - rect.top).max(16);
            self.refresh_backdrop_blur_rect(rect.left, rect.top, w, h, passes);
        }
    }

    /// Captures and Dual-Kawase blurs an explicit virtual-screen rectangle behind this window.
    /// Useful for auto-hidden surfaces whose visible resting rect differs from their current HWND rect.
    pub fn refresh_backdrop_blur_rect(
        &mut self,
        screen_x: i32,
        screen_y: i32,
        width: i32,
        height: i32,
        passes: u32,
    ) {
        unsafe {
            let w = width.clamp(16, MAX_CAPTURE_DIM);
            let h = height.clamp(16, MAX_CAPTURE_DIM);
            let Some(byte_len) = checked_bgra_len(w, h) else {
                return;
            };

            // Exclude this window from screen capture without hiding or flashing the HWND.
            // Only fall back to keeping the cached backdrop if exclusion fails while visible.
            let was_visible = IsWindowVisible(self.hwnd).as_bool();
            let mut restore_affinity: Option<WINDOW_DISPLAY_AFFINITY> = None;
            if was_visible {
                let mut prev_raw: u32 = 0;
                let got_prev = GetWindowDisplayAffinity(self.hwnd, &mut prev_raw).is_ok();
                let already_excluded = got_prev && prev_raw == WDA_EXCLUDEFROMCAPTURE.0;
                if !already_excluded {
                    if SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() {
                        restore_affinity = Some(if got_prev {
                            WINDOW_DISPLAY_AFFINITY(prev_raw)
                        } else {
                            WDA_NONE
                        });
                        let _ = DwmFlush();
                    } else {
                        // Keep the cached backdrop rather than hiding a visible window and causing flicker.
                        return;
                    }
                }
            }

            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                if let Some(prev) = restore_affinity {
                    let _ = SetWindowDisplayAffinity(self.hwnd, prev);
                }
                return;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let mut pixels = Vec::new();
            let mut ok = false;
            if !mem_dc.is_invalid() {
                let bmp = CreateCompatibleBitmap(screen_dc, w, h);
                if !bmp.is_invalid() {
                    let old = SelectObject(mem_dc, bmp);
                    if BitBlt(mem_dc, 0, 0, w, h, screen_dc, screen_x, screen_y, SRCCOPY).is_ok() {
                        pixels.resize(byte_len, 0u8);
                        let mut bi = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: w,
                                biHeight: -h, // top-down
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB.0,
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        let lines = GetDIBits(
                            mem_dc,
                            bmp,
                            0,
                            h as u32,
                            Some(pixels.as_mut_ptr() as *mut _),
                            &mut bi,
                            DIB_RGB_COLORS,
                        );
                        if lines > 0 {
                            // Force opaque alpha on captured screen pixels
                            for px in pixels.as_chunks_mut::<4>().0 {
                                px[3] = 255;
                            }
                            ok = true;
                        }
                    }
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(bmp);
                }
                let _ = DeleteDC(mem_dc);
            }
            let _ = ReleaseDC(None, screen_dc);

            if let Some(prev) = restore_affinity {
                let _ = SetWindowDisplayAffinity(self.hwnd, prev);
            }

            if ok {
                let _guard = self.device.lock.lock();
                if let Ok(raw_srv) =
                    RenderDevice::create_srv_from_bgra(&self.device.d3d_device, w as u32, h as u32, &pixels)
                {
                    if let Ok(blurred) = self.device.blur_backdrop_into(
                        &raw_srv,
                        w as u32,
                        h as u32,
                        passes,
                        &mut self.blur_scratch,
                    ) {
                        self.backdrop_srv = Some(blurred);
                        self.backdrop_uv_rect = [0.0, 0.0, 1.0, 1.0];
                    }
                }
            }
        }
    }

    /// Captures and Dual-Kawase blurs the virtual desktop ONCE at drag start so
    /// moving the window updates Liquid Glass refraction in real time at native refresh rate.
    pub fn begin_live_drag_backdrop(&mut self, passes: u32) {
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw <= 0 || vh <= 0 {
                return;
            }

            let mut rect = RECT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rect).is_ok()
            {
                self.live_win_pos = [rect.left, rect.top];
            }

            let was_visible = IsWindowVisible(self.hwnd).as_bool();
            let mut restore_affinity: Option<WINDOW_DISPLAY_AFFINITY> = None;
            if was_visible {
                let mut prev_raw: u32 = 0;
                let got_prev = GetWindowDisplayAffinity(self.hwnd, &mut prev_raw).is_ok();
                let already_excluded = got_prev && prev_raw == WDA_EXCLUDEFROMCAPTURE.0;
                if !already_excluded {
                    if SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() {
                        restore_affinity = Some(if got_prev {
                            WINDOW_DISPLAY_AFFINITY(prev_raw)
                        } else {
                            WDA_NONE
                        });
                        let _ = DwmFlush();
                    } else {
                        return;
                    }
                }
            }

            let cap_w = (vw / 2).clamp(64, MAX_CAPTURE_DIM);
            let cap_h = (vh / 2).clamp(64, MAX_CAPTURE_DIM);
            let Some(byte_len) = checked_bgra_len(cap_w, cap_h) else {
                if let Some(prev) = restore_affinity {
                    let _ = SetWindowDisplayAffinity(self.hwnd, prev);
                }
                return;
            };
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                if let Some(prev) = restore_affinity {
                    let _ = SetWindowDisplayAffinity(self.hwnd, prev);
                }
                return;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let mut pixels = Vec::new();
            let mut ok = false;
            if !mem_dc.is_invalid() {
                let bmp = CreateCompatibleBitmap(screen_dc, cap_w, cap_h);
                if !bmp.is_invalid() {
                    let old = SelectObject(mem_dc, bmp);
                    let _ = SetStretchBltMode(mem_dc, HALFTONE);
                    let blt_ok = StretchBlt(
                        mem_dc, 0, 0, cap_w, cap_h, screen_dc, vx, vy, vw, vh, SRCCOPY,
                    )
                    .as_bool();
                    if blt_ok {
                        pixels.resize(byte_len, 0u8);
                        let mut bi = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: cap_w,
                                biHeight: -cap_h,
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB.0,
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        let lines = GetDIBits(
                            mem_dc,
                            bmp,
                            0,
                            cap_h as u32,
                            Some(pixels.as_mut_ptr() as *mut _),
                            &mut bi,
                            DIB_RGB_COLORS,
                        );
                        if lines > 0 {
                            for px in pixels.as_chunks_mut::<4>().0 {
                                px[3] = 255;
                            }
                            ok = true;
                        }
                    }
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(bmp);
                }
                let _ = DeleteDC(mem_dc);
            }
            let _ = ReleaseDC(None, screen_dc);

            if let Some(prev) = restore_affinity {
                let _ = SetWindowDisplayAffinity(self.hwnd, prev);
            }

            if ok {
                let _guard = self.device.lock.lock();
                if let Ok(raw_srv) = RenderDevice::create_srv_from_bgra(
                    &self.device.d3d_device,
                    cap_w as u32,
                    cap_h as u32,
                    &pixels,
                ) {
                    if let Ok(blurred) = self.device.blur_backdrop_into(
                        &raw_srv,
                        cap_w as u32,
                        cap_h as u32,
                        passes,
                        &mut self.live_blur_scratch,
                    ) {
                        self.live_backdrop = Some(CachedScreenBackdrop {
                            srv: blurred,
                            origin_x: vx,
                            origin_y: vy,
                            width: vw,
                            height: vh,
                        });
                    }
                }
            }
        }
    }

    pub fn update_live_drag_position(&mut self, x: i32, y: i32) {
        self.live_win_pos = [x, y];
    }

    pub fn end_live_drag_backdrop(&mut self, passes: u32) {
        self.refresh_backdrop_blur(passes);
        self.live_backdrop = None;
    }

    pub fn clear_live_drag_backdrop(&mut self) {
        self.live_backdrop = None;
    }

    pub fn set_shared_backdrop(
        &mut self,
        backdrop: &SharedBackdrop,
        rect_x: i32,
        rect_y: i32,
        rect_w: i32,
        rect_h: i32,
    ) {
        self.backdrop_srv = Some(backdrop.srv.clone());
        self.backdrop_uv_rect = [
            (rect_x - backdrop.origin_x) as f32 / backdrop.width.max(1) as f32,
            (rect_y - backdrop.origin_y) as f32 / backdrop.height.max(1) as f32,
            rect_w.max(1) as f32 / backdrop.width.max(1) as f32,
            rect_h.max(1) as f32 / backdrop.height.max(1) as f32,
        ];
    }

    /// Binds a live frame from a `DesktopDuplicator` as this surface's backdrop.
    ///
    /// The shader resource view is sampled directly every frame, so the glass follows the
    /// real desktop without any CPU readback. A drag backdrop started with
    /// `begin_live_drag_backdrop` still takes priority while it is active.
    pub fn bind_duplicated_backdrop(&mut self, backdrop: &SharedBackdrop) {
        self.duplicated_backdrop = Some(CachedScreenBackdrop {
            srv: backdrop.srv.clone(),
            origin_x: backdrop.origin_x,
            origin_y: backdrop.origin_y,
            width: backdrop.width,
            height: backdrop.height,
        });
    }

    /// Binds the duplicator frame of the monitor behind this window.
    /// Returns `false` and keeps the current static backdrop when duplication has no frame.
    pub fn bind_desktop_duplicator(&mut self, dup: &crate::desktop_dup::DesktopDuplicator) -> bool {
        let mut rect = RECT::default();
        let ok = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rect).is_ok()
        };
        if !ok {
            return false;
        }
        match dup.backdrop_for_rect(
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ) {
            Some(backdrop) => {
                self.bind_duplicated_backdrop(&backdrop);
                true
            }
            None => false,
        }
    }

    /// Stops using duplication and returns to the static captured backdrop.
    pub fn unbind_duplicated_backdrop(&mut self) {
        self.duplicated_backdrop = None;
    }

    pub fn has_duplicated_backdrop(&self) -> bool {
        self.duplicated_backdrop.is_some()
    }

    fn compute_duplicated_uv_rect(&self) -> Option<[f32; 4]> {
        let db = self.duplicated_backdrop.as_ref()?;
        let mut rect = RECT::default();
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rect).ok()?;
        }
        Some(duplicated_uv_rect(
            [rect.left, rect.top],
            [self.width, self.height],
            [db.origin_x, db.origin_y],
            [db.width, db.height],
        ))
    }

    fn compute_live_uv_rect(&self) -> Option<[f32; 4]> {
        let lb = self.live_backdrop.as_ref()?;
        Some([
            (self.live_win_pos[0] - lb.origin_x) as f32 / lb.width.max(1) as f32,
            (self.live_win_pos[1] - lb.origin_y) as f32 / lb.height.max(1) as f32,
            self.width as f32 / lb.width.max(1) as f32,
            self.height as f32 / lb.height.max(1) as f32,
        ])
    }

    fn render_frame_inner<F>(
        &mut self,
        glass_panels: &[GlassUniforms],
        draw_d2d: F,
        commit_now: bool,
    ) -> Result<RenderOutcome>
    where
        F: FnOnce(&ID2D1DeviceContext, f32, f32),
    {
        let (Some(rtv), Some(target_bmp)) = (&self.rtv, &self.target_bitmap) else {
            return Ok(if self.device.is_device_lost() {
                RenderOutcome::DeviceLost
            } else {
                RenderOutcome::Presented
            });
        };
        let live_uv = self
            .compute_live_uv_rect()
            .or_else(|| self.compute_duplicated_uv_rect());
        let active_backdrop = self
            .live_backdrop
            .as_ref()
            .map(|lb| &lb.srv)
            .or(self.duplicated_backdrop.as_ref().map(|db| &db.srv))
            .or(self.backdrop_srv.as_ref());
        let _guard = self.device.lock.lock();
        unsafe {
            self.device
                .d3d_context
                .ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0]);

            for panel in glass_panels {
                let mut adjusted = *panel;
                adjusted.backdrop_uv_rect = live_uv.unwrap_or(self.backdrop_uv_rect);
                self.device.draw_glass_panel(
                    rtv,
                    self.width,
                    self.height,
                    active_backdrop,
                    &adjusted,
                );
            }

            let dip_w = self.width as f32 * 96.0 / self.dpi;
            let dip_h = self.height as f32 * 96.0 / self.dpi;

            self.d2d_ctx.SetTarget(target_bmp);
            self.d2d_ctx.BeginDraw();
            draw_d2d(&self.d2d_ctx, dip_w, dip_h);
            if let Err(err) = self.d2d_ctx.EndDraw(None, None) {
                if is_device_lost_hresult(err.code().0) {
                    self.device.note_device_lost();
                    return Ok(RenderOutcome::DeviceLost);
                }
                return Err(err.into());
            }

            // Present(0, 0): DirectComposition commits synchronize with DWM VSync without
            // blocking sequentially per swapchain across multi-monitor/multi-widget surfaces.
            let hr = self
                .swapchain
                .Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
            if is_device_lost_hresult(hr.0) {
                self.device.note_device_lost();
                return Ok(RenderOutcome::DeviceLost);
            }
            if commit_now {
                if let Err(err) = self.device.dcomp_device.Commit() {
                    if is_device_lost_hresult(err.code().0) {
                        self.device.note_device_lost();
                        return Ok(RenderOutcome::DeviceLost);
                    }
                    return Err(err.into());
                }
            }
        }
        Ok(RenderOutcome::Presented)
    }

    pub fn render_frame<F>(&mut self, glass_panels: &[GlassUniforms], draw_d2d: F) -> Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, f32, f32),
    {
        self.render_frame_inner(glass_panels, draw_d2d, true)?;
        Ok(())
    }

    pub fn render_frame_with_outcome<F>(
        &mut self,
        glass_panels: &[GlassUniforms],
        draw_d2d: F,
    ) -> Result<RenderOutcome>
    where
        F: FnOnce(&ID2D1DeviceContext, f32, f32),
    {
        self.render_frame_inner(glass_panels, draw_d2d, true)
    }

    pub fn render_frame_deferred_commit<F>(
        &mut self,
        glass_panels: &[GlassUniforms],
        draw_d2d: F,
    ) -> Result<RenderOutcome>
    where
        F: FnOnce(&ID2D1DeviceContext, f32, f32),
    {
        self.render_frame_inner(glass_panels, draw_d2d, false)
    }
}

impl Drop for CompositionSurface {
    fn drop(&mut self) {
        crate::d2d_helpers::evict_d2d_context_cache(&self.d2d_ctx);
        {
            let _guard = self.device.lock.lock();
            unsafe {
                self.d2d_ctx.SetTarget(None);
                self.device.d3d_context.OMSetRenderTargets(None, None);
                self.target_bitmap.take();
                self.rtv.take();
                let _ = self.dcomp_visual.SetContent(None);
                let _ = self.dcomp_target.SetRoot(None);
                let _ = self.device.dcomp_device.Commit();
                self.device.d3d_context.Flush();
            }
        }
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let parent = GetAncestor(self.hwnd, GA_PARENT);
                let desktop = GetDesktopWindow();
                if !parent.0.is_null() && parent != desktop {
                    let _ = SetParent(self.hwnd, HWND::default());
                }
                let _ = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn surface_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SurfaceCallbacks;
    if !ptr.is_null() {
        let cbs = &*ptr;
        if let Ok(mut slot) = cbs.on_msg.try_borrow_mut() {
            if let Some(cb) = slot.as_mut() {
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    cb(hwnd, msg, wparam, lparam)
                }));
                match res {
                    Ok(Some(ret)) => return ret,
                    Ok(None) => {}
                    Err(_) => {
                        tracing::error!(
                            "panic caught in surface_wnd_proc callback for msg {msg:#x}"
                        );
                    }
                }
            }
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Captures and Dual-Kawase blurs the virtual desktop once while temporarily excluding
/// all specified overlay HWNDs, so Dock, Widgets, and Settings can refresh in one batch.
pub fn capture_shared_desktop_backdrop(
    device: &RenderDevice,
    exclude_hwnds: &[HWND],
    passes: u32,
) -> Option<SharedBackdrop> {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            return None;
        }

        let mut restore_list: Vec<(HWND, WINDOW_DISPLAY_AFFINITY)> = Vec::new();
        for &hwnd in exclude_hwnds {
            if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            let mut prev_raw: u32 = 0;
            let got_prev = GetWindowDisplayAffinity(hwnd, &mut prev_raw).is_ok();
            let already_excluded = got_prev && prev_raw == WDA_EXCLUDEFROMCAPTURE.0;
            if !already_excluded && SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() {
                restore_list.push((
                    hwnd,
                    if got_prev {
                        WINDOW_DISPLAY_AFFINITY(prev_raw)
                    } else {
                        WDA_NONE
                    },
                ));
            }
        }
        if !restore_list.is_empty() {
            let _ = DwmFlush();
        }

        let cap_w = (vw / 2).clamp(64, MAX_CAPTURE_DIM);
        let cap_h = (vh / 2).clamp(64, MAX_CAPTURE_DIM);
        let Some(byte_len) = checked_bgra_len(cap_w, cap_h) else {
            for (hwnd, prev) in restore_list {
                let _ = SetWindowDisplayAffinity(hwnd, prev);
            }
            return None;
        };
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            for (hwnd, prev) in restore_list {
                let _ = SetWindowDisplayAffinity(hwnd, prev);
            }
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let mut pixels = Vec::new();
        let mut ok = false;
        if !mem_dc.is_invalid() {
            let bmp = CreateCompatibleBitmap(screen_dc, cap_w, cap_h);
            if !bmp.is_invalid() {
                let old = SelectObject(mem_dc, bmp);
                let _ = SetStretchBltMode(mem_dc, HALFTONE);
                let blt_ok = StretchBlt(
                    mem_dc, 0, 0, cap_w, cap_h, screen_dc, vx, vy, vw, vh, SRCCOPY,
                )
                .as_bool();
                if blt_ok {
                    pixels.resize(byte_len, 0u8);
                    let mut bi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: cap_w,
                            biHeight: -cap_h,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let lines = GetDIBits(
                        mem_dc,
                        bmp,
                        0,
                        cap_h as u32,
                        Some(pixels.as_mut_ptr() as *mut _),
                        &mut bi,
                        DIB_RGB_COLORS,
                    );
                    if lines > 0 {
                        for px in pixels.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                        ok = true;
                    }
                }
                SelectObject(mem_dc, old);
                let _ = DeleteObject(bmp);
            }
            let _ = DeleteDC(mem_dc);
        }
        let _ = ReleaseDC(None, screen_dc);

        for (hwnd, prev) in restore_list {
            let _ = SetWindowDisplayAffinity(hwnd, prev);
        }

        if !ok {
            return None;
        }

        let _guard = device.lock.lock();
        let raw_srv =
            RenderDevice::create_srv_from_bgra(&device.d3d_device, cap_w as u32, cap_h as u32, &pixels)
                .ok()?;
        let blurred = device
            .blur_backdrop(&raw_srv, cap_w as u32, cap_h as u32, passes)
            .ok()?;
        Some(SharedBackdrop {
            srv: blurred,
            origin_x: vx,
            origin_y: vy,
            width: vw,
            height: vh,
        })
    }
}

/// UV sub-rectangle of a window inside a monitor-sized backdrop texture.
fn duplicated_uv_rect(
    win_pos: [i32; 2],
    win_size: [u32; 2],
    origin: [i32; 2],
    backdrop_size: [i32; 2],
) -> [f32; 4] {
    let bw = backdrop_size[0].max(1) as f32;
    let bh = backdrop_size[1].max(1) as f32;
    [
        (win_pos[0] - origin[0]) as f32 / bw,
        (win_pos[1] - origin[1]) as f32 / bh,
        win_size[0] as f32 / bw,
        win_size[1] as f32 / bh,
    ]
}

pub fn crop_aspect_fill_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (u32, u32, u32, u32) {
    let sw = src_w.max(1);
    let sh = src_h.max(1);
    let dw = dst_w.max(1);
    let dh = dst_h.max(1);
    let src_aspect = sw as f64 / sh as f64;
    let dst_aspect = dw as f64 / dh as f64;
    if src_aspect > dst_aspect {
        let crop_w = ((sh as f64 * dst_aspect).round() as u32).clamp(1, sw);
        let crop_x = (sw - crop_w) / 2;
        (crop_x, 0, crop_w, sh)
    } else if dst_aspect > src_aspect {
        let crop_h = ((sw as f64 / dst_aspect).round() as u32).clamp(1, sh);
        let crop_y = (sh - crop_h) / 2;
        (0, crop_y, sw, crop_h)
    } else {
        (0, 0, sw, sh)
    }
}

fn load_active_windows_wallpaper_rgba() -> Option<image::RgbaImage> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let transcoded =
            std::path::PathBuf::from(appdata).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
        if transcoded.is_file() {
            candidates.push(transcoded);
        }
    }
    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if ok {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let raw = String::from_utf16_lossy(&buf[..end]);
        if !raw.is_empty() {
            let p = std::path::PathBuf::from(raw);
            if p.is_file() {
                candidates.push(p);
            }
        }
    }
    for path in candidates {
        if let Ok(reader) = image::ImageReader::open(&path) {
            if let Ok(guessed) = reader.with_guessed_format() {
                if let Ok(img) = guessed.decode() {
                    return Some(img.to_rgba8());
                }
            }
        }
    }
    None
}

/// Loads and Dual-Kawase blurs the active Windows desktop wallpaper directly from disk per monitor,
/// avoiding GDI screen captures that would ghost open application windows (e.g. Brave) into glass surfaces.
pub fn load_native_wallpaper_backdrops(
    device: &RenderDevice,
    monitors: &[miniglass_core::MonitorInfo],
) -> Vec<(miniglass_core::MonitorInfo, SharedBackdrop)> {
    if monitors.is_empty() {
        return Vec::new();
    }
    let Some(img) = load_active_windows_wallpaper_rgba() else {
        return Vec::new();
    };
    let (src_w, src_h) = img.dimensions();
    if src_w == 0 || src_h == 0 {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(monitors.len());
    for mon in monitors {
        let bw = (mon.width / 4).max(64) as u32;
        let bh = (mon.height / 4).max(64) as u32;
        let (cx, cy, cw, ch) = crop_aspect_fill_rect(src_w, src_h, bw, bh);
        let cropped = image::imageops::crop_imm(&img, cx, cy, cw, ch).to_image();
        let resized =
            image::imageops::resize(&cropped, bw, bh, image::imageops::FilterType::Triangle);

        let mut bgra = vec![0u8; (bw * bh * 4) as usize];
        for (src, dst) in resized
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }

        let _guard = device.lock.lock();
        let Ok(raw_srv) =
            (unsafe { RenderDevice::create_srv_from_bgra(&device.d3d_device, bw, bh, &bgra) })
        else {
            continue;
        };
        let Ok(blurred) = device.blur_backdrop(&raw_srv, bw, bh, 1) else {
            continue;
        };
        out.push((
            mon.clone(),
            SharedBackdrop {
                srv: blurred,
                origin_x: mon.x,
                origin_y: mon.y,
                width: mon.width,
                height: mon.height,
            },
        ));
    }
    out
}

pub fn compute_surface_monitor_clip(rect: [i32; 4], monitor_rect: [i32; 4]) -> Option<[f32; 4]> {
    let [rx, ry, rw, rh] = rect;
    let [mx, my, mw, mh] = monitor_rect;
    let rr = rx.saturating_add(rw);
    let rb = ry.saturating_add(rh);
    let mr = mx.saturating_add(mw);
    let mb = my.saturating_add(mh);

    if rx >= mx && ry >= my && rr <= mr && rb <= mb {
        return None;
    }

    let left = (mx - rx).clamp(0, rw) as f32;
    let top = (my - ry).clamp(0, rh) as f32;
    let right = (mr - rx).clamp(0, rw) as f32;
    let bottom = (mb - ry).clamp(0, rh) as f32;
    Some([left, top, right.max(left), bottom.max(top)])
}

#[allow(clippy::too_many_arguments)]
pub fn make_glass_uniforms_from_theme(
    tokens: &miniglass_core::ThemeTokens,
    accent: [f32; 4],
    surface_w_px: f32,
    surface_h_px: f32,
    panel_rect_px: [f32; 4],
    corner_radius_px: f32,
    time_sec: f32,
    hover: f32,
    cursor_px: [f32; 2],
) -> GlassUniforms {
    GlassUniforms {
        resolution: [surface_w_px, surface_h_px],
        panel_origin: [panel_rect_px[0], panel_rect_px[1]],
        panel_size: [panel_rect_px[2], panel_rect_px[3]],
        corner_radius: corner_radius_px,
        time: time_sec,
        tint_color: tokens.tint,
        accent_color: accent,
        specular_color: tokens.specular,
        refraction_strength: tokens.refraction_strength,
        chromatic_strength: tokens.chromatic_strength,
        noise_dither: 1.0 / 255.0,
        hover_progress: hover,
        cursor_pos: cursor_px,
        blur_mix: 0.85,
        is_oled_pure: if tokens.oled_pure { 1.0 } else { 0.0 },
        backdrop_uv_rect: [0.0, 0.0, 1.0, 1.0],
    }
}

pub fn apply_surface_opacity(
    u: &mut GlassUniforms,
    tokens: &miniglass_core::ThemeTokens,
    opacity: f32,
) {
    let op = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        0.74
    };
    if tokens.oled_pure {
        if op <= 0.001 {
            u.tint_color[3] = 0.0;
            u.blur_mix = 0.0;
            u.specular_color[3] = 0.0;
            u.accent_color[3] *= 0.25;
        } else {
            u.tint_color[3] = op;
            u.blur_mix = (op * 0.95).clamp(0.0, 1.0);
        }
    } else {
        u.tint_color[3] = op;
        u.blur_mix = if op <= 0.001 {
            0.0
        } else {
            (op * 1.15).clamp(0.0, 1.0)
        };
    }
    if op < 0.12 {
        let fade = (op / 0.12).clamp(0.0, 1.0);
        u.specular_color[3] *= fade;
        u.refraction_strength *= fade;
        u.chromatic_strength *= fade;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_surface_resize_and_render_succeeds() {
        let dev = RenderDevice::new().expect("render device");
        let mut surf = CompositionSurface::new(
            dev,
            "MiniGlassTestSurface",
            "Test",
            WindowPlacement {
                x: 0,
                y: 0,
                width: 240,
                height: 80,
                topmost: false,
                click_through: true,
                no_activate: true,
            },
            1.0,
            None,
        )
        .expect("create surface");

        surf.resize(420, 128, 1.25).expect("resize must release RTV/bitmap cleanly");
        assert_eq!(surf.width, 420);
        assert_eq!(surf.height, 128);
        let uni = GlassUniforms::default();
        surf.render_frame(&[uni], |_ctx, dip_w, dip_h| {
            assert!((dip_w - 420.0 / 1.25).abs() < 0.5);
            assert!((dip_h - 128.0 / 1.25).abs() < 0.5);
        })
        .expect("render after resize");
    }

    #[test]
    fn refresh_backdrop_blur_keeps_visible_window_shown_and_restores_affinity() {
        let dev = RenderDevice::new().expect("render device");
        let mut surf = CompositionSurface::new(
            dev.clone(),
            "MiniGlassTestSurfaceBackdrop",
            "TestBackdrop",
            WindowPlacement {
                x: 40,
                y: 40,
                width: 160,
                height: 90,
                topmost: false,
                click_through: false,
                no_activate: true,
            },
            1.0,
            None,
        )
        .expect("create surface");

        // Pre-populate a cached backdrop SRV so we also verify fallback preservation
        // when GDI BitBlt is unavailable (e.g. headless/locked sessions).
        let pixels = vec![128u8; 160 * 90 * 4];
        let cached_srv = unsafe {
            RenderDevice::create_srv_from_bgra(&dev.d3d_device, 160, 90, &pixels)
        }
        .expect("create srv");
        surf.backdrop_srv = Some(cached_srv);

        surf.show();
        assert!(unsafe { IsWindowVisible(surf.hwnd).as_bool() });
        surf.refresh_backdrop_blur(1);

        assert!(
            unsafe { IsWindowVisible(surf.hwnd).as_bool() },
            "refresh_backdrop_blur must never hide a visible window"
        );
        let mut aff: u32 = u32::MAX;
        unsafe {
            GetWindowDisplayAffinity(surf.hwnd, &mut aff).expect("query display affinity");
        }
        assert_eq!(aff, WDA_NONE.0);
        assert!(surf.backdrop_srv.is_some());

        surf.set_position(96, 72);
        let mut rect = RECT::default();
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(surf.hwnd, &mut rect)
                .expect("window rect");
        }
        assert_eq!(rect.left, 96);
        assert_eq!(rect.top, 72);
        assert_eq!(rect.right - rect.left, 160);
        assert_eq!(rect.bottom - rect.top, 90);
    }

    #[test]
    fn live_drag_backdrop_computes_subrect_uvs_and_clears_cleanly() {
        let dev = RenderDevice::new().expect("render device");
        let mut surf = CompositionSurface::new(
            dev.clone(),
            "MiniGlassTestSurfaceLiveDrag",
            "TestLiveDrag",
            WindowPlacement {
                x: 100,
                y: 80,
                width: 400,
                height: 200,
                topmost: false,
                click_through: false,
                no_activate: true,
            },
            1.0,
            None,
        )
        .expect("create surface");

        let pixels = vec![128u8; 64 * 64 * 4];
        let srv = unsafe { RenderDevice::create_srv_from_bgra(&dev.d3d_device, 64, 64, &pixels) }
            .expect("create srv");
        surf.live_backdrop = Some(CachedScreenBackdrop {
            srv,
            origin_x: -1080,
            origin_y: 0,
            width: 3000,
            height: 1500,
        });
        surf.update_live_drag_position(420, 300);
        let uv = surf.compute_live_uv_rect().expect("uv rect");
        assert!((uv[0] - 0.5).abs() < 1e-4);
        assert!((uv[1] - 0.2).abs() < 1e-4);
        assert!((uv[2] - (400.0 / 3000.0)).abs() < 1e-4);
        assert!((uv[3] - (200.0 / 1500.0)).abs() < 1e-4);

        let uni = GlassUniforms::default();
        surf.render_frame(&[uni], |_ctx, _w, _h| {}).expect("render live drag frame");
        surf.clear_live_drag_backdrop();
        assert!(surf.compute_live_uv_rect().is_none());
    }

    #[test]
    fn duplicated_uv_rect_maps_window_into_monitor_texture() {
        // Window at (-1000, 100) on a secondary monitor whose origin is (-1920, 0).
        let uv = duplicated_uv_rect([-1000, 100], [400, 200], [-1920, 0], [1920, 1080]);
        assert!((uv[0] - 920.0 / 1920.0).abs() < 1e-6);
        assert!((uv[1] - 100.0 / 1080.0).abs() < 1e-6);
        assert!((uv[2] - 400.0 / 1920.0).abs() < 1e-6);
        assert!((uv[3] - 200.0 / 1080.0).abs() < 1e-6);
    }

    #[test]
    fn duplicated_backdrop_binds_renders_and_unbinds() {
        let dev = RenderDevice::new().expect("render device");
        let mut surf = CompositionSurface::new(
            dev.clone(),
            "MiniGlassTestSurfaceDup",
            "TestDup",
            WindowPlacement {
                x: 60,
                y: 60,
                width: 200,
                height: 100,
                topmost: false,
                click_through: false,
                no_activate: true,
            },
            1.0,
            None,
        )
        .expect("create surface");
        let pixels = vec![90u8; 64 * 64 * 4];
        let srv = unsafe { RenderDevice::create_srv_from_bgra(&dev.d3d_device, 64, 64, &pixels) }
            .expect("create srv");
        let backdrop = SharedBackdrop {
            srv,
            origin_x: 0,
            origin_y: 0,
            width: 1920,
            height: 1080,
        };
        assert!(!surf.has_duplicated_backdrop());
        surf.bind_duplicated_backdrop(&backdrop);
        assert!(surf.has_duplicated_backdrop());
        let uv = surf.compute_duplicated_uv_rect().expect("uv");
        assert!((uv[0] - 60.0 / 1920.0).abs() < 1e-4);
        surf.render_frame(&[GlassUniforms::default()], |_c, _w, _h| {})
            .expect("render with duplicated backdrop");
        surf.unbind_duplicated_backdrop();
        assert!(surf.compute_duplicated_uv_rect().is_none());
    }

    #[test]
    fn crop_aspect_fill_centers_for_landscape_and_portrait() {
        // 16:9 image cropped for 9:16 portrait monitor -> crops width centered
        let (x, y, w, h) = crop_aspect_fill_rect(1920, 1080, 1080, 1920);
        assert_eq!(y, 0);
        assert_eq!(h, 1080);
        assert_eq!(w, 608);
        assert_eq!(x, (1920 - 608) / 2);

        // Square image cropped for 16:9 landscape monitor -> crops height centered
        let (x2, y2, w2, h2) = crop_aspect_fill_rect(1000, 1000, 1920, 1080);
        assert_eq!(x2, 0);
        assert_eq!(w2, 1000);
        assert_eq!(h2, 563);
        assert_eq!(y2, (1000 - 563) / 2);
    }

    #[test]
    fn apply_surface_opacity_scales_monotonically_and_clamps() {
        let dark = miniglass_core::ThemeTokens::from_preset(miniglass_core::ThemeId::LiquidGlass);
        let oled = miniglass_core::ThemeTokens::from_preset(miniglass_core::ThemeId::OledPure);

        let mut u_zero = GlassUniforms::default();
        let mut u_low = GlassUniforms::default();
        let mut u_high = GlassUniforms::default();
        apply_surface_opacity(&mut u_zero, &dark, 0.0);
        apply_surface_opacity(&mut u_low, &dark, 0.20);
        apply_surface_opacity(&mut u_high, &dark, 0.90);
        assert!((u_zero.tint_color[3] - 0.0).abs() < 1e-6);
        assert!((u_zero.blur_mix - 0.0).abs() < 1e-6);
        assert!((u_low.tint_color[3] - 0.20).abs() < 1e-6);
        assert!((u_high.tint_color[3] - 0.90).abs() < 1e-6);
        assert!(u_low.blur_mix < u_high.blur_mix);

        let mut u_oled = GlassUniforms::default();
        apply_surface_opacity(&mut u_oled, &oled, 0.0);
        assert!((u_oled.tint_color[3] - 0.0).abs() < 1e-6);
        assert!((u_oled.blur_mix - 0.0).abs() < 1e-6);

        apply_surface_opacity(&mut u_oled, &oled, 0.20);
        assert!(u_oled.tint_color[3] > 0.15 && u_oled.tint_color[3] <= 1.0);
    }

    #[test]
    fn is_device_lost_hresult_matches_expected_codes() {
        assert!(is_device_lost_hresult(0x887A_0005u32 as i32));
        assert!(is_device_lost_hresult(0x887A_0006u32 as i32));
        assert!(is_device_lost_hresult(0x887A_0007u32 as i32));
        assert!(is_device_lost_hresult(0x8899_000Cu32 as i32));

        assert!(!is_device_lost_hresult(0));
        assert!(!is_device_lost_hresult(0x8000_4005u32 as i32));
        assert!(!is_device_lost_hresult(0x087A_0001u32 as i32));
    }

    #[test]
    fn render_frame_outcomes_and_deferred_commit_succeed() {
        let dev = RenderDevice::new().expect("render device");
        let mut surf = CompositionSurface::new(
            dev.clone(),
            "MiniGlassTestSurfaceOutcome",
            "TestOutcome",
            WindowPlacement {
                x: 0,
                y: 0,
                width: 200,
                height: 80,
                topmost: false,
                click_through: true,
                no_activate: true,
            },
            1.0,
            None,
        )
        .expect("create surface");

        surf.enable_drop_files(true);
        surf.enable_drop_files(false);

        let uni = GlassUniforms::default();
        let outcome = surf
            .render_frame_with_outcome(&[uni], |_ctx, _w, _h| {})
            .expect("render with outcome");
        assert_eq!(outcome, RenderOutcome::Presented);

        let deferred = surf
            .render_frame_deferred_commit(&[uni], |_ctx, _w, _h| {})
            .expect("render deferred commit");
        assert_eq!(deferred, RenderOutcome::Presented);
        dev.commit_frame();
    }

    #[test]
    fn compute_surface_monitor_clip_clamps_to_monitor_bounds() {
        let mon = [0, 0, 1920, 1080];
        // Fully inside monitor -> no clip needed.
        assert_eq!(compute_surface_monitor_clip([500, 1000, 800, 72], mon), None);
        // Sliding past bottom edge -> clip bottom at monitor height.
        assert_eq!(
            compute_surface_monitor_clip([500, 1040, 800, 72], mon),
            Some([0.0, 0.0, 800.0, 40.0])
        );
        // Sliding past left edge -> clip left inside surface coordinates.
        assert_eq!(
            compute_surface_monitor_clip([-30, 400, 80, 300], mon),
            Some([30.0, 0.0, 80.0, 300.0])
        );
        // Sliding past right edge -> clip right.
        assert_eq!(
            compute_surface_monitor_clip([1880, 400, 80, 300], mon),
            Some([0.0, 0.0, 40.0, 300.0])
        );
        // Completely offscreen below monitor -> empty rect clip.
        assert_eq!(
            compute_surface_monitor_clip([500, 1100, 800, 72], mon),
            Some([0.0, 0.0, 800.0, 0.0])
        );
    }
}
