use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::{tr, Language};
use miniglass_core::ThemeTokens;
use miniglass_render::{
    draw_checkbox_icon, draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered,
    hairline_color, surface_fill,
};

use crate::chrome::{draw_plus_icon, measure_text_width};
use crate::state::{
    add_days_ymd, classify_deadline, format_iso_date, local_date_ymd, DeadlineUrgency,
    TodoInputFocus, TodoRenderState, TodoTab, WidgetHit, WidgetHitAction,
};

fn pt_in_widget_rect(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_todo_notes_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    inner: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    todos: &[miniglass_core::config::TodoItem],
    note: &str,
    ui: TodoRenderState<'_>,
    lang: Language,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let line = hairline_color(tokens, 0.14);

    // Header: segmented Tasks | Notes switcher + right action buttons
    let pending_count = todos.iter().filter(|t| !t.done).count();
    let any_done = todos.iter().any(|t| t.done);
    let tasks_label = if pending_count > 0 {
        format!("Tasks · {pending_count}")
    } else {
        "Tasks".to_string()
    };

    let tab_container_w = (iw - 82.0).clamp(118.0, 152.0);
    let tab_container = [ix, iy, tab_container_w, 26.0];
    draw_glass_pill(
        ctx,
        tab_container,
        9.0,
        surface_fill(tokens, 0.06),
        line,
        0.65,
    );
    let seg_w = (tab_container_w - 6.0) * 0.5;
    for (idx, (tab, lbl)) in [
        (TodoTab::Tasks, tasks_label.as_str()),
        (TodoTab::Notes, "Notes"),
    ]
    .into_iter()
    .enumerate()
    {
        let sr = [ix + 3.0 + idx as f32 * seg_w, iy + 3.0, seg_w, 20.0];
        let active = ui.tab == tab;
        let hov = pt_in_widget_rect(ui.cursor, sr);
        if active || hov {
            draw_glass_pill(
                ctx,
                sr,
                7.0,
                if active {
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if tokens.dark { 0.28 } else { 0.20 },
                    ]
                } else {
                    surface_fill(tokens, 0.08)
                },
                if active {
                    [accent[0], accent[1], accent[2], 0.44]
                } else {
                    [0.0; 4]
                },
                if active { 0.7 } else { 0.0 },
            );
        }
        draw_text_centered(
            ctx,
            dwrite,
            lbl,
            sr,
            10.2,
            if active { 600 } else { 500 },
            if active { text_pri } else { text_sec },
        );
        hits.push(WidgetHit {
            rect: sr,
            action: WidgetHitAction::TodoSelectTab(tab),
        });
    }

    match ui.tab {
        TodoTab::Tasks => {
            if any_done {
                let clear_r = [ix + iw - 74.0, iy + 2.0, 44.0, 22.0];
                let clear_hov = pt_in_widget_rect(ui.cursor, clear_r);
                draw_glass_pill(
                    ctx,
                    clear_r,
                    8.0,
                    surface_fill(tokens, if clear_hov { 0.14 } else { 0.07 }),
                    line,
                    0.65,
                );
                draw_text_centered(ctx, dwrite, "Clear", clear_r, 9.8, 600, text_sec);
                hits.push(WidgetHit {
                    rect: clear_r,
                    action: WidgetHitAction::TodoClearCompleted,
                });
            }

            let add_r = [ix + iw - 24.0, iy + 1.0, 24.0, 24.0];
            let add_hov = pt_in_widget_rect(ui.cursor, add_r);
            draw_glass_pill(
                ctx,
                add_r,
                12.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if tokens.dark {
                        if add_hov {
                            0.34
                        } else {
                            0.24
                        }
                    } else if add_hov {
                        0.26
                    } else {
                        0.16
                    },
                ],
                [accent[0], accent[1], accent[2], 0.36],
                0.7,
            );
            draw_plus_icon(
                ctx,
                d2d_factory,
                add_r,
                if tokens.dark { text_pri } else { accent },
            );
            hits.push(WidgetHit {
                rect: add_r,
                action: WidgetHitAction::TodoAdd,
            });

            // Task composer box
            let mut cur_y = iy + 34.0;
            let composer_r = [ix, cur_y, iw, 28.0];
            let comp_focused = ui.focus == TodoInputFocus::NewTaskText;
            draw_glass_pill(
                ctx,
                composer_r,
                9.0,
                surface_fill(tokens, if comp_focused { 0.10 } else { 0.05 }),
                if comp_focused { accent } else { line },
                if comp_focused { 1.0 } else { 0.65 },
            );
            let (comp_txt, comp_col) = if ui.draft_text.is_empty() && !comp_focused {
                (
                    tr(lang, "widgets.add_todo").to_string(),
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.65],
                )
            } else if comp_focused {
                (format!("{}|", ui.draft_text), text_pri)
            } else {
                (ui.draft_text.to_string(), text_pri)
            };
            draw_text(
                ctx,
                dwrite,
                &comp_txt,
                [composer_r[0] + 10.0, composer_r[1] + 6.0, iw - 20.0, 17.0],
                11.5,
                400,
                comp_col,
                false,
                false,
            );
            hits.push(WidgetHit {
                rect: composer_r,
                action: WidgetHitAction::TodoFocusComposer,
            });
            cur_y += 34.0;

            let show_draft_chips = matches!(
                ui.focus,
                TodoInputFocus::NewTaskText | TodoInputFocus::NewTaskDeadline
            ) || ui.draft_deadline.is_some();
            if show_draft_chips {
                let today = local_date_ymd();
                let d_today = format_iso_date(today.0, today.1, today.2);
                let tmw = add_days_ymd(today.0, today.1, today.2, 1);
                let d_tmw = format_iso_date(tmw.0, tmw.1, tmw.2);
                let d3 = add_days_ymd(today.0, today.1, today.2, 3);
                let d_3 = format_iso_date(d3.0, d3.1, d3.2);
                let custom_focused = ui.focus == TodoInputFocus::NewTaskDeadline;
                let custom_active = ui
                    .draft_deadline
                    .is_some_and(|d| d != d_today && d != d_tmw && d != d_3);

                let chip_gap = 4.0;
                let chips_w = iw;
                let c_none_w = 48.0;
                let c_today_w = 46.0;
                let c_tmw_w = 42.0;
                let c_3d_w = 34.0;
                let c_cust_w =
                    (chips_w - c_none_w - c_today_w - c_tmw_w - c_3d_w - chip_gap * 4.0).max(54.0);
                let mut cx = ix;
                let chips: [(&str, Option<String>, f32, bool); 4] = [
                    (
                        "None",
                        None,
                        c_none_w,
                        ui.draft_deadline.is_none() && !custom_focused,
                    ),
                    (
                        "Today",
                        Some(d_today.clone()),
                        c_today_w,
                        ui.draft_deadline == Some(d_today.as_str()),
                    ),
                    (
                        "Tmw",
                        Some(d_tmw.clone()),
                        c_tmw_w,
                        ui.draft_deadline == Some(d_tmw.as_str()),
                    ),
                    (
                        "+3d",
                        Some(d_3.clone()),
                        c_3d_w,
                        ui.draft_deadline == Some(d_3.as_str()),
                    ),
                ];
                for (lbl, val, cw, active) in chips {
                    let cr = [cx, cur_y, cw, 20.0];
                    draw_glass_pill(
                        ctx,
                        cr,
                        7.0,
                        if active {
                            [accent[0], accent[1], accent[2], 0.24]
                        } else {
                            surface_fill(tokens, 0.05)
                        },
                        if active {
                            [accent[0], accent[1], accent[2], 0.48]
                        } else {
                            line
                        },
                        0.65,
                    );
                    draw_text_centered(
                        ctx,
                        dwrite,
                        lbl,
                        cr,
                        9.4,
                        if active { 600 } else { 500 },
                        if active { text_pri } else { text_sec },
                    );
                    hits.push(WidgetHit {
                        rect: cr,
                        action: WidgetHitAction::TodoSetDraftDeadline(val),
                    });
                    cx += cw + chip_gap;
                }

                let cust_r = [cx, cur_y, c_cust_w, 20.0];
                let cust_label = if custom_focused {
                    if ui.custom_deadline_buf.is_empty() {
                        "YYYY-MM-DD|".to_string()
                    } else {
                        format!("{}|", ui.custom_deadline_buf)
                    }
                } else if custom_active {
                    ui.draft_deadline.unwrap_or("Custom").to_string()
                } else {
                    "Date...".to_string()
                };
                draw_glass_pill(
                    ctx,
                    cust_r,
                    7.0,
                    if custom_focused || custom_active {
                        [accent[0], accent[1], accent[2], 0.22]
                    } else {
                        surface_fill(tokens, 0.05)
                    },
                    if custom_focused { accent } else { line },
                    if custom_focused { 0.95 } else { 0.65 },
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &cust_label,
                    cust_r,
                    9.2,
                    if custom_focused || custom_active {
                        600
                    } else {
                        500
                    },
                    if custom_focused || custom_active {
                        text_pri
                    } else {
                        text_sec
                    },
                );
                hits.push(WidgetHit {
                    rect: cust_r,
                    action: WidgetHitAction::TodoFocusDraftDeadlineCustom,
                });
                cur_y += 26.0;
            }

            draw_hairline_h(ctx, ix, cur_y, iw, hairline_color(tokens, 0.08));
            cur_y += 6.0;

            let list_h = (iy + ih - cur_y).max(40.0);
            if todos.is_empty() {
                *ui.max_scroll_y = 0.0;
                *ui.scroll_y = 0.0;
                draw_text_centered(
                    ctx,
                    dwrite,
                    "No tasks yet. Type above to add one.",
                    [ix, cur_y + 12.0, iw, 34.0],
                    11.5,
                    400,
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.72],
                );
                return;
            }

            let today = local_date_ymd();
            let editing_idx = match ui.focus {
                TodoInputFocus::EditTaskText(i) | TodoInputFocus::EditTaskDeadline(i) => Some(i),
                _ => None,
            };

            let row_gap = 6.0;
            let row_height_for = |idx: usize, t: &miniglass_core::config::TodoItem| -> f32 {
                if editing_idx == Some(idx) {
                    62.0
                } else if t.deadline.as_deref().is_some_and(|d| !d.trim().is_empty()) {
                    44.0
                } else {
                    34.0
                }
            };
            let total_h: f32 = todos
                .iter()
                .enumerate()
                .map(|(i, t)| row_height_for(i, t))
                .sum::<f32>()
                + (todos.len().saturating_sub(1) as f32) * row_gap;
            *ui.max_scroll_y = (total_h - list_h).max(0.0);
            *ui.scroll_y = (*ui.scroll_y).clamp(0.0, *ui.max_scroll_y);

            let clip_rect = D2D_RECT_F {
                left: ix - 2.0,
                top: cur_y - 2.0,
                right: ix + iw + 2.0,
                bottom: cur_y + list_h + 2.0,
            };
            unsafe {
                ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            let mut ty = cur_y - *ui.scroll_y;
            for (idx, t) in todos.iter().enumerate() {
                let rh = row_height_for(idx, t);
                let visible = ty + rh >= cur_y - 2.0 && ty <= cur_y + list_h + 2.0;
                let clickable = ty + rh >= cur_y && ty <= cur_y + list_h;
                if visible {
                    if editing_idx == Some(idx) {
                        let card = [ix, ty, iw, rh];
                        draw_glass_pill(
                            ctx,
                            card,
                            10.0,
                            surface_fill(tokens, 0.09),
                            [accent[0], accent[1], accent[2], 0.42],
                            0.85,
                        );
                        let edit_txt_focused = ui.focus == TodoInputFocus::EditTaskText(idx);
                        let edit_dl_focused = ui.focus == TodoInputFocus::EditTaskDeadline(idx);

                        let input_w = (iw - 60.0).max(80.0);
                        let input_r = [ix + 6.0, ty + 6.0, input_w, 24.0];
                        draw_glass_pill(
                            ctx,
                            input_r,
                            7.0,
                            surface_fill(tokens, 0.07),
                            if edit_txt_focused { accent } else { line },
                            if edit_txt_focused { 0.95 } else { 0.6 },
                        );
                        let etxt = if edit_txt_focused {
                            format!("{}|", ui.edit_text)
                        } else {
                            ui.edit_text.to_string()
                        };
                        draw_text(
                            ctx,
                            dwrite,
                            &etxt,
                            [input_r[0] + 8.0, input_r[1] + 4.0, input_w - 16.0, 16.0],
                            11.2,
                            400,
                            text_pri,
                            false,
                            false,
                        );
                        if clickable {
                            hits.push(WidgetHit {
                                rect: input_r,
                                action: WidgetHitAction::TodoFocusEditText(idx),
                            });
                        }

                        let ok_r = [ix + iw - 50.0, ty + 6.0, 21.0, 24.0];
                        draw_glass_pill(
                            ctx,
                            ok_r,
                            7.0,
                            [accent[0], accent[1], accent[2], 0.30],
                            [accent[0], accent[1], accent[2], 0.55],
                            0.75,
                        );
                        draw_text_centered(ctx, dwrite, "✓", ok_r, 11.0, 700, text_pri);
                        if clickable {
                            hits.push(WidgetHit {
                                rect: ok_r,
                                action: WidgetHitAction::TodoCommitEdit(idx),
                            });
                        }

                        let cancel_r = [ix + iw - 26.0, ty + 6.0, 20.0, 24.0];
                        draw_glass_pill(
                            ctx,
                            cancel_r,
                            7.0,
                            surface_fill(tokens, 0.08),
                            line,
                            0.65,
                        );
                        draw_text_centered(ctx, dwrite, "×", cancel_r, 11.5, 600, text_sec);
                        if clickable {
                            hits.push(WidgetHit {
                                rect: cancel_r,
                                action: WidgetHitAction::TodoCancelEdit,
                            });
                        }

                        // Deadline chips inside edit card
                        let d_today = format_iso_date(today.0, today.1, today.2);
                        let tmw = add_days_ymd(today.0, today.1, today.2, 1);
                        let d_tmw = format_iso_date(tmw.0, tmw.1, tmw.2);
                        let d3 = add_days_ymd(today.0, today.1, today.2, 3);
                        let d_3 = format_iso_date(d3.0, d3.1, d3.2);
                        let custom_active = ui
                            .edit_deadline
                            .is_some_and(|d| d != d_today && d != d_tmw && d != d_3);

                        let chip_y = ty + 35.0;
                        let chip_gap = 4.0;
                        let inner_w = iw - 12.0;
                        let cw_none = 44.0;
                        let cw_today = 44.0;
                        let cw_tmw = 40.0;
                        let cw_3d = 32.0;
                        let cw_cust = (inner_w
                            - cw_none
                            - cw_today
                            - cw_tmw
                            - cw_3d
                            - chip_gap * 4.0)
                            .max(48.0);
                        let mut cx = ix + 6.0;
                        for (lbl, val, cw, active) in [
                            (
                                "None",
                                None,
                                cw_none,
                                ui.edit_deadline.is_none() && !edit_dl_focused,
                            ),
                            (
                                "Today",
                                Some(d_today.clone()),
                                cw_today,
                                ui.edit_deadline == Some(d_today.as_str()),
                            ),
                            (
                                "Tmw",
                                Some(d_tmw.clone()),
                                cw_tmw,
                                ui.edit_deadline == Some(d_tmw.as_str()),
                            ),
                            (
                                "+3d",
                                Some(d_3.clone()),
                                cw_3d,
                                ui.edit_deadline == Some(d_3.as_str()),
                            ),
                        ] {
                            let cr = [cx, chip_y, cw, 20.0];
                            draw_glass_pill(
                                ctx,
                                cr,
                                6.5,
                                if active {
                                    [accent[0], accent[1], accent[2], 0.26]
                                } else {
                                    surface_fill(tokens, 0.05)
                                },
                                if active {
                                    [accent[0], accent[1], accent[2], 0.45]
                                } else {
                                    line
                                },
                                0.6,
                            );
                            draw_text_centered(
                                ctx,
                                dwrite,
                                lbl,
                                cr,
                                9.0,
                                if active { 600 } else { 500 },
                                if active { text_pri } else { text_sec },
                            );
                            if clickable {
                                hits.push(WidgetHit {
                                    rect: cr,
                                    action: WidgetHitAction::TodoSetEditDeadline(val),
                                });
                            }
                            cx += cw + chip_gap;
                        }
                        let cust_r = [cx, chip_y, cw_cust, 20.0];
                        let cust_txt = if edit_dl_focused {
                            if ui.edit_deadline_buf.is_empty() {
                                "YYYY-MM-DD|".to_string()
                            } else {
                                format!("{}|", ui.edit_deadline_buf)
                            }
                        } else if custom_active {
                            ui.edit_deadline.unwrap_or("Custom").to_string()
                        } else {
                            "Date...".to_string()
                        };
                        draw_glass_pill(
                            ctx,
                            cust_r,
                            6.5,
                            if edit_dl_focused || custom_active {
                                [accent[0], accent[1], accent[2], 0.22]
                            } else {
                                surface_fill(tokens, 0.05)
                            },
                            if edit_dl_focused { accent } else { line },
                            if edit_dl_focused { 0.9 } else { 0.6 },
                        );
                        draw_text_centered(
                            ctx,
                            dwrite,
                            &cust_txt,
                            cust_r,
                            8.8,
                            if edit_dl_focused || custom_active {
                                600
                            } else {
                                500
                            },
                            if edit_dl_focused || custom_active {
                                text_pri
                            } else {
                                text_sec
                            },
                        );
                        if clickable {
                            hits.push(WidgetHit {
                                rect: cust_r,
                                action: WidgetHitAction::TodoFocusEditDeadlineCustom(idx),
                            });
                        }
                    } else {
                        let row = [ix, ty, iw, rh];
                        let row_hov = pt_in_widget_rect(ui.cursor, row);
                        draw_glass_pill(
                            ctx,
                            row,
                            9.0,
                            surface_fill(tokens, if row_hov { 0.08 } else { 0.04 }),
                            if row_hov { line } else { [0.0; 4] },
                            if row_hov { 0.6 } else { 0.0 },
                        );

                        let chk_r = [ix + 8.0, ty + 9.0, 16.0, 16.0];
                        draw_checkbox_icon(
                            ctx,
                            d2d_factory,
                            chk_r,
                            t.done,
                            accent,
                            hairline_color(tokens, 0.28),
                        );

                        let txt_x = ix + 31.0;
                        let txt_w = (iw - 58.0).max(40.0);
                        let txt_col = if t.done {
                            [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.70]
                        } else {
                            text_pri
                        };
                        let txt_y = if t.deadline.is_some() {
                            ty + 5.0
                        } else {
                            ty + 8.0
                        };
                        draw_text(
                            ctx,
                            dwrite,
                            &t.text,
                            [txt_x, txt_y, txt_w, 18.0],
                            12.0,
                            500,
                            txt_col,
                            false,
                            false,
                        );
                        if t.done {
                            let strike_w =
                                measure_text_width(dwrite, &t.text, 12.0, txt_w).clamp(12.0, txt_w);
                            draw_hairline_h(ctx, txt_x, txt_y + 9.5, strike_w, txt_col);
                        }

                        if let Some(raw_dl) = t.deadline.as_deref().filter(|d| !d.trim().is_empty())
                        {
                            let (dl_label, urgency) = classify_deadline(raw_dl, today, lang);
                            let (bg, border, fg) = if t.done {
                                (
                                    surface_fill(tokens, 0.06),
                                    [0.0; 4],
                                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.72],
                                )
                            } else {
                                match urgency {
                                    DeadlineUrgency::Overdue => (
                                        [0.95, 0.36, 0.38, 0.20],
                                        [0.95, 0.40, 0.42, 0.48],
                                        [0.98, 0.62, 0.62, 0.98],
                                    ),
                                    DeadlineUrgency::Today => (
                                        [accent[0], accent[1], accent[2], 0.22],
                                        [accent[0], accent[1], accent[2], 0.45],
                                        text_pri,
                                    ),
                                    DeadlineUrgency::Soon | DeadlineUrgency::Normal => {
                                        (surface_fill(tokens, 0.08), line, text_sec)
                                    }
                                }
                            };
                            let badge_w = (measure_text_width(dwrite, &dl_label, 9.0, txt_w) + 14.0)
                                .clamp(44.0, txt_w);
                            let badge_r = [txt_x, ty + 24.0, badge_w, 15.0];
                            draw_glass_pill(ctx, badge_r, 6.0, bg, border, 0.65);
                            draw_text_centered(ctx, dwrite, &dl_label, badge_r, 8.8, 600, fg);
                        }

                        let del_r = [ix + iw - 25.0, ty + (rh - 20.0) * 0.5, 20.0, 20.0];
                        let del_hov = pt_in_widget_rect(ui.cursor, del_r);
                        if del_hov {
                            draw_glass_pill(
                                ctx,
                                del_r,
                                6.0,
                                [0.95, 0.38, 0.40, 0.22],
                                [0.95, 0.40, 0.42, 0.42],
                                0.6,
                            );
                        }
                        draw_text_centered(
                            ctx,
                            dwrite,
                            "×",
                            del_r,
                            12.0,
                            600,
                            if del_hov {
                                [0.98, 0.55, 0.56, 0.98]
                            } else {
                                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.72]
                            },
                        );

                        if clickable {
                            hits.push(WidgetHit {
                                rect: [txt_x, ty, (iw - 56.0).max(30.0), rh],
                                action: WidgetHitAction::TodoStartEdit(idx),
                            });
                            hits.push(WidgetHit {
                                rect: [ix, ty, 28.0, rh],
                                action: WidgetHitAction::TodoToggle(idx),
                            });
                            hits.push(WidgetHit {
                                rect: del_r,
                                action: WidgetHitAction::TodoDelete(idx),
                            });
                        }
                    }
                }
                ty += rh + row_gap;
            }

            unsafe {
                ctx.PopAxisAlignedClip();
            }
        }
        TodoTab::Notes => {
            *ui.max_scroll_y = 0.0;
            *ui.scroll_y = 0.0;
            if !note.is_empty() {
                let clear_r = [ix + iw - 48.0, iy + 2.0, 48.0, 22.0];
                let clear_hov = pt_in_widget_rect(ui.cursor, clear_r);
                draw_glass_pill(
                    ctx,
                    clear_r,
                    8.0,
                    surface_fill(tokens, if clear_hov { 0.14 } else { 0.07 }),
                    line,
                    0.65,
                );
                draw_text_centered(ctx, dwrite, "Clear", clear_r, 9.8, 600, text_sec);
                hits.push(WidgetHit {
                    rect: clear_r,
                    action: WidgetHitAction::NoteClear,
                });
            }

            let note_top = iy + 34.0;
            let note_h = (iy + ih - note_top).max(60.0);
            let note_r = [ix, note_top, iw, note_h];
            let note_focused = ui.focus == TodoInputFocus::QuickNote;
            draw_glass_pill(
                ctx,
                note_r,
                12.0,
                surface_fill(tokens, if note_focused { 0.09 } else { 0.05 }),
                if note_focused { accent } else { line },
                if note_focused { 1.0 } else { 0.65 },
            );

            let (note_display, note_col) = if note.is_empty() && !note_focused {
                (
                    "Click to write a note...".to_string(),
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.65],
                )
            } else if note_focused {
                (format!("{note}|"), text_pri)
            } else {
                (
                    note.to_string(),
                    [text_pri[0], text_pri[1], text_pri[2], text_pri[3] * 0.90],
                )
            };
            draw_text(
                ctx,
                dwrite,
                &note_display,
                [
                    note_r[0] + 10.0,
                    note_r[1] + 9.0,
                    note_r[2] - 20.0,
                    note_r[3] - 18.0,
                ],
                12.0,
                400,
                note_col,
                false,
                true,
            );
            hits.push(WidgetHit {
                rect: note_r,
                action: WidgetHitAction::NoteFocus,
            });
        }
    }
}
