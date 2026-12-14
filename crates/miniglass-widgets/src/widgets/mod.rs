mod battery;
mod calculator;
mod clock;
mod media;
mod system_monitor;
mod timers;
mod todo;

use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::{
    BatterySnapshot, HardwareSnapshot, MediaSnapshot, MiniGlassConfig, ThemeTokens, WidgetKind,
};
use miniglass_render::UiTokens;

use crate::chrome::draw_edit_chrome;
use crate::state::{CalcState, TimerState, TodoRenderState, WidgetHit};

use self::battery::draw_battery_widget;
use self::calculator::draw_calculator_widget;
use self::clock::draw_clock_calendar_widget;
use self::media::draw_media_player_widget;
use self::system_monitor::draw_system_monitor_widget;
use self::timers::draw_timer_stopwatch_widget;
use self::todo::draw_todo_notes_widget;

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_widget_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    kind: WidgetKind,
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    audio_spectrum: &[f32; 16],
    battery: &BatterySnapshot,
    time_sec: f32,
    seek_preview_sec: Option<f64>,
    todos: &[miniglass_core::config::TodoItem],
    note: &str,
    todo_ui: TodoRenderState<'_>,
    calc: &CalcState,
    timer: &TimerState,
    album_bmp: Option<&ID2D1Bitmap1>,
    edit_mode: bool,
    hits: &mut Vec<WidgetHit>,
) {
    let pad = UiTokens::SHADOW_PAD;
    let inset = 15.0;
    let inner = [
        pad + inset,
        pad + inset,
        (dip_w - (pad + inset) * 2.0).max(80.0),
        (dip_h - (pad + inset) * 2.0).max(60.0),
    ];

    let lang = cfg.language;
    match kind {
        WidgetKind::MediaPlayer => {
            draw_media_player_widget(
                ctx,
                dwrite,
                d2d_factory,
                inner,
                tokens,
                accent,
                media,
                audio_spectrum,
                seek_preview_sec,
                album_bmp,
                lang,
                hits,
            );
        }
        WidgetKind::ClockCalendar => {
            draw_clock_calendar_widget(ctx, dwrite, inner, tokens, accent, lang);
        }
        WidgetKind::TodoNotes => {
            draw_todo_notes_widget(
                ctx,
                dwrite,
                d2d_factory,
                inner,
                tokens,
                accent,
                todos,
                note,
                todo_ui,
                lang,
                hits,
            );
        }
        WidgetKind::Calculator => {
            draw_calculator_widget(ctx, dwrite, inner, tokens, accent, calc, hits);
        }
        WidgetKind::AlarmStopwatch => {
            draw_timer_stopwatch_widget(
                ctx, dwrite, inner, tokens, accent, timer, edit_mode, lang, hits,
            );
        }
        WidgetKind::SystemMonitor => {
            draw_system_monitor_widget(ctx, dwrite, inner, tokens, accent, hw, lang);
        }
        WidgetKind::Battery => {
            draw_battery_widget(
                ctx,
                dwrite,
                d2d_factory,
                inner,
                cfg,
                tokens,
                accent,
                battery,
                time_sec,
                hits,
            );
        }
    }

    if edit_mode {
        draw_edit_chrome(ctx, d2d_factory, dip_w, dip_h, pad, tokens, accent, hits);
    }
}
