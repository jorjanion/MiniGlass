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

use miniglass_core::i18n::{month_short_name, weekday_short_name, Language};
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

pub(crate) fn format_local_time_and_date(
    hour: u16,
    minute: u16,
    dow: u16,
    month: u16,
    day: u16,
    lang: Language,
) -> (String, String) {
    let time = format!("{hour:02}:{minute:02}");
    let weekday = weekday_short_name(lang, dow);
    let month_name = month_short_name(lang, month);
    let date = format!("{weekday}, {month_name} {day}");
    (time, date)
}

pub(crate) fn local_time_and_date(lang: Language) -> (String, String) {
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format_local_time_and_date(st.wHour, st.wMinute, st.wDayOfWeek, st.wMonth, st.wDay, lang)
    }
}

const BLOCKED_SHELL_SCHEMES: &[&str] = &["javascript:", "vbscript:", "ms-msdt:", "search-ms:"];

pub(crate) fn is_shell_open_allowed(target: &str) -> bool {
    if target.is_empty() || target.contains('\0') {
        return false;
    }
    let trimmed = target.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    !BLOCKED_SHELL_SCHEMES.iter().any(|scheme| {
        trimmed
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    })
}

pub(crate) fn is_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || trimmed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

pub(crate) fn percent_encode_rfc3986(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

pub(crate) fn build_web_search_url(template: &str, query: &str) -> Option<String> {
    if !is_http_url(template) {
        return None;
    }
    let encoded = percent_encode_rfc3986(query);
    let url = template.trim().replace("{query}", &encoded);
    is_http_url(&url).then_some(url)
}

pub(crate) fn shell_open(target: &str) {
    if !is_shell_open_allowed(target) {
        tracing::warn!(target = %target, "blocked unsafe ShellExecuteW target");
        return;
    }
    let w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let hinst = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
        let code = hinst.0 as isize;
        if code <= 32 {
            tracing::warn!(target = %target, code, "ShellExecuteW failed");
        }
    }
}

pub(crate) fn copy_to_clipboard(text: &str) {
    let _ = miniglass_core::copy_text_to_clipboard(text);
}

pub(crate) fn read_clipboard_text() -> Option<String> {
    miniglass_core::read_clipboard_text_safe()
        .map(|text| text.trim().to_string())
        .filter(|cleaned| !cleaned.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_search_percent_encodes_rfc3986_and_validates_scheme() {
        assert_eq!(
            percent_encode_rfc3986("C++ & rust #1?x=2"),
            "C%2B%2B%20%26%20rust%20%231%3Fx%3D2"
        );
        assert_eq!(percent_encode_rfc3986("AZaz09-._~"), "AZaz09-._~");
        assert_eq!(
            build_web_search_url("https://duckduckgo.com/?q={query}", "C++ & rust #1?x=2"),
            Some("https://duckduckgo.com/?q=C%2B%2B%20%26%20rust%20%231%3Fx%3D2".to_string())
        );
        assert!(build_web_search_url("http://example.com/?q={query}", "ok").is_some());
        assert!(build_web_search_url("file:///C:/Windows/System32/cmd.exe", "x").is_none());
        assert!(build_web_search_url("ms-msdt:/id PCWDiagnostic", "x").is_none());
        assert!(build_web_search_url("javascript:alert(1)", "x").is_none());
        assert!(!is_http_url("file:///etc/passwd"));
        assert!(!is_http_url("ms-msdt:foo"));
        assert!(!is_http_url("https://example.com/\0bad"));
        assert!(is_http_url("https://example.com/page"));
    }

    #[test]
    fn shell_open_blocks_nuls_and_dangerous_schemes() {
        assert!(!is_shell_open_allowed(""));
        assert!(!is_shell_open_allowed("notepad.exe\0calc.exe"));
        assert!(!is_shell_open_allowed("javascript:alert(1)"));
        assert!(!is_shell_open_allowed("  JAVASCRIPT:void(0)"));
        assert!(!is_shell_open_allowed("vbscript:msgbox(1)"));
        assert!(!is_shell_open_allowed("ms-msdt:/id PCWDiagnostic"));
        assert!(!is_shell_open_allowed("search-ms:query=foo"));
        assert!(is_shell_open_allowed("https://duckduckgo.com"));
        assert!(is_shell_open_allowed("notepad.exe"));
    }
}
