use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetActiveWindow, SetFocus};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId,
    IsIconic, IsWindow, SetForegroundWindow, ShowWindow, ASFW_ANY, SW_RESTORE,
};

use miniglass_render::d2d_color;
use miniglass_render::d2d_helpers::create_text_format;

use crate::apps_index::IndexedApp;

pub(crate) fn filter_apps<'a>(apps: &'a [IndexedApp], query: &str) -> Vec<&'a IndexedApp> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return apps.iter().collect();
    }
    let mut prefix = Vec::new();
    let mut contains = Vec::new();
    for app in apps {
        let name_l = app.name.to_ascii_lowercase();
        let cat_l = app.category.to_ascii_lowercase();
        if name_l.starts_with(&q) {
            prefix.push(app);
        } else if name_l.contains(&q) || cat_l.contains(&q) {
            contains.push(app);
        }
    }
    prefix.extend(contains);
    prefix
}

pub(crate) fn draw_text_left_vcentered(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
) {
    draw_text_vcentered_aligned(ctx, dwrite, text, rect, size, weight, color, false);
}

pub(crate) fn draw_text_right_vcentered(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
) {
    draw_text_vcentered_aligned(ctx, dwrite, text, rect, size, weight, color, true);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_vcentered_aligned(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
    align_right: bool,
) {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return;
    };
    unsafe {
        let _ = fmt.SetTextAlignment(if align_right {
            windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        });
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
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
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub(crate) fn measure_text_width(
    dwrite: &IDWriteFactory,
    text: &str,
    size: f32,
    weight: u16,
    max_width: f32,
) -> f32 {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return 0.0;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, max_width.max(10.0), 40.0) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.widthIncludingTrailingWhitespace
        } else {
            0.0
        }
    }
}

pub(crate) fn inset_rect(r: [f32; 4], pad: f32) -> [f32; 4] {
    [
        r[0] + pad,
        r[1] + pad,
        (r[2] - pad * 2.0).max(2.0),
        (r[3] - pad * 2.0).max(2.0),
    ]
}

pub(crate) fn scale_rect(r: [f32; 4], scale: f32) -> [f32; 4] {
    [r[0] * scale, r[1] * scale, r[2] * scale, r[3] * scale]
}

pub(crate) fn point_in_rect(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

pub(crate) fn format_mm_ss(sec: f64) -> String {
    let total = sec.max(0.0).round() as u32;
    format!("{}:{:02}", total / 60, total % 60)
}

pub(crate) fn force_foreground(hwnd: windows::Win32::Foundation::HWND) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() && fg != hwnd {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

pub fn focus_window_hwnd(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    force_foreground(hwnd);
    true
}

pub(crate) fn local_time_and_date() -> (String, String) {
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        let time = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let weekday = match st.wDayOfWeek {
            0 => "Sunday",
            1 => "Monday",
            2 => "Tuesday",
            3 => "Wednesday",
            4 => "Thursday",
            5 => "Friday",
            6 => "Saturday",
            _ => "",
        };
        let month = match st.wMonth {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "",
        };
        let date = format!("{weekday}, {month} {}", st.wDay);
        (time, date)
    }
}

pub(crate) fn shell_open(target: &str) {
    let w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

pub(crate) fn copy_to_clipboard(text: &str) {
    unsafe {
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = wide.len() * 2;
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0));
                }
            }
            let _ = CloseClipboard();
        }
    }
}

pub(crate) fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let mut out = None;
        if let Ok(h) = GetClipboardData(13) {
            let hmem = windows::Win32::Foundation::HGLOBAL(h.0);
            let ptr = GlobalLock(hmem);
            if !ptr.is_null() {
                if let Ok(text) = PCWSTR(ptr as *const u16).to_string() {
                    let cleaned = text.trim().to_string();
                    if !cleaned.is_empty() {
                        out = Some(cleaned);
                    }
                }
                let _ = GlobalUnlock(hmem);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub(crate) fn pick_path_dialog(owner: HWND, pick_folder: bool) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dialog.GetOptions().unwrap_or_default();
        opts |= FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
        if pick_folder {
            opts |= FOS_PICKFOLDERS;
        }
        let _ = dialog.SetOptions(opts);
        let res = dialog.Show(owner);
        if !owner.0.is_null() {
            let _ = SetForegroundWindow(owner);
        }
        if res.is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const std::ffi::c_void));
        path.filter(|p| !p.trim().is_empty())
    }
}
