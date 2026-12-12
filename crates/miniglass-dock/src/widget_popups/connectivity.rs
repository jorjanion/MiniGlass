use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;

use miniglass_core::NetworkKind;
use miniglass_render::{
    draw_bluetooth_icon, draw_ethernet_icon, draw_glass_pill, draw_hairline_v, draw_text,
    draw_text_centered, draw_toggle_switch, draw_wifi_icon, hairline_color, surface_fill,
};

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

pub(super) fn draw_connectivity_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    tab: u8,
    copied_ip: Option<&str>,
) {
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Network & Bluetooth",
        Some(("Refresh", PopupHitKind::RefreshConnectivity)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;
    let conn = input.connectivity;
    let muted_icon = [sec[0], sec[1], sec[2], sec[3] * 0.45];

    // Top 2 quick-toggle cards: Wi-Fi & Bluetooth
    let card_gap = 8.0;
    let card_w = (pw - card_gap) * 0.5;
    let card_h = 54.0;

    // Wi-Fi quick card
    let wifi_card = [px, py, card_w, card_h];
    let wifi_active_tab = tab == 0;
    let wifi_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, wifi_card));
    draw_glass_pill(
        s.ctx,
        wifi_card,
        12.0,
        if wifi_active_tab {
            [accent[0], accent[1], accent[2], if wifi_hov { 0.18 } else { 0.13 }]
        } else {
            surface_fill(input.tokens, if wifi_hov { 0.12 } else { 0.07 })
        },
        if wifi_active_tab {
            [accent[0], accent[1], accent[2], 0.36]
        } else {
            line
        },
        0.8,
    );
    draw_wifi_icon(
        s.ctx,
        s.d2d_factory,
        [wifi_card[0] + 10.0, wifi_card[1] + 11.0, 18.0, 18.0],
        conn.wifi.signal_percent,
        conn.wifi.connected_ssid.is_some(),
        conn.wifi.adapter_present && conn.wifi.enabled,
        if conn.wifi.enabled { pri } else { sec },
        muted_icon,
    );
    let wifi_toggle_r = [wifi_card[0] + card_w - 42.0, wifi_card[1] + 10.0, 32.0, 18.0];
    if conn.wifi.adapter_present {
        draw_toggle_switch(s.ctx, wifi_toggle_r, conn.wifi.enabled, accent, input.tokens);
    }
    draw_text(
        s.ctx,
        s.dwrite,
        "Wi-Fi",
        [wifi_card[0] + 32.0, wifi_card[1] + 9.0, card_w - 78.0, 16.0],
        11.2,
        600,
        pri,
        false,
        false,
    );
    let wifi_sub = if !conn.wifi.adapter_present {
        if conn.ethernet.as_ref().is_some_and(|e| e.connected) {
            "Ethernet".to_string()
        } else {
            "No adapter".to_string()
        }
    } else if !conn.wifi.enabled {
        "Off".to_string()
    } else if let Some(ssid) = &conn.wifi.connected_ssid {
        ssid.clone()
    } else {
        "Not connected".to_string()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &wifi_sub,
        [wifi_card[0] + 10.0, wifi_card[1] + 31.0, card_w - 20.0, 15.0],
        9.8,
        500,
        if conn.wifi.connected_ssid.is_some() {
            accent
        } else {
            sec
        },
        false,
        false,
    );
    s.hits.push(PopupHit {
        rect: wifi_card,
        kind: PopupHitKind::SelectConnectivityTab(0),
    });
    if conn.wifi.adapter_present {
        s.hits.push(PopupHit {
            rect: [
                wifi_toggle_r[0] - 4.0,
                wifi_toggle_r[1] - 4.0,
                wifi_toggle_r[2] + 8.0,
                wifi_toggle_r[3] + 8.0,
            ],
            kind: PopupHitKind::ToggleWifi(!conn.wifi.enabled),
        });
    }

    // Bluetooth quick card
    let bt_card = [px + card_w + card_gap, py, card_w, card_h];
    let bt_active_tab = tab == 1;
    let bt_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, bt_card));
    let bt_connected_cnt = conn.bluetooth.devices.iter().filter(|d| d.connected).count();
    draw_glass_pill(
        s.ctx,
        bt_card,
        12.0,
        if bt_active_tab {
            [accent[0], accent[1], accent[2], if bt_hov { 0.18 } else { 0.13 }]
        } else {
            surface_fill(input.tokens, if bt_hov { 0.12 } else { 0.07 })
        },
        if bt_active_tab {
            [accent[0], accent[1], accent[2], 0.36]
        } else {
            line
        },
        0.8,
    );
    draw_bluetooth_icon(
        s.ctx,
        s.d2d_factory,
        [bt_card[0] + 10.0, bt_card[1] + 10.0, 18.0, 18.0],
        conn.bluetooth.adapter_present && conn.bluetooth.enabled,
        bt_connected_cnt > 0,
        pri,
        accent,
    );
    let bt_toggle_r = [bt_card[0] + card_w - 42.0, bt_card[1] + 10.0, 32.0, 18.0];
    if conn.bluetooth.adapter_present {
        draw_toggle_switch(
            s.ctx,
            bt_toggle_r,
            conn.bluetooth.enabled,
            accent,
            input.tokens,
        );
    }
    draw_text(
        s.ctx,
        s.dwrite,
        "Bluetooth",
        [bt_card[0] + 32.0, bt_card[1] + 9.0, card_w - 78.0, 16.0],
        11.2,
        600,
        pri,
        false,
        false,
    );
    let bt_sub = if !conn.bluetooth.adapter_present {
        "No adapter".to_string()
    } else if !conn.bluetooth.enabled {
        "Off".to_string()
    } else if bt_connected_cnt > 0 {
        format!("{bt_connected_cnt} connected")
    } else {
        "On".to_string()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &bt_sub,
        [bt_card[0] + 10.0, bt_card[1] + 31.0, card_w - 20.0, 15.0],
        9.8,
        500,
        if bt_connected_cnt > 0 { accent } else { sec },
        false,
        false,
    );
    s.hits.push(PopupHit {
        rect: bt_card,
        kind: PopupHitKind::SelectConnectivityTab(1),
    });
    if conn.bluetooth.adapter_present {
        s.hits.push(PopupHit {
            rect: [
                bt_toggle_r[0] - 4.0,
                bt_toggle_r[1] - 4.0,
                bt_toggle_r[2] + 8.0,
                bt_toggle_r[3] + 8.0,
            ],
            kind: PopupHitKind::ToggleBluetooth(!conn.bluetooth.enabled),
        });
    }

    let mut cur_y = py + card_h + 8.0;

    if let Some(msg) = conn.status_message.as_deref() {
        let msg_r = [px, cur_y, pw, 22.0];
        draw_glass_pill(
            s.ctx,
            msg_r,
            8.0,
            [accent[0], accent[1], accent[2], 0.14],
            [accent[0], accent[1], accent[2], 0.28],
            0.7,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            msg,
            [msg_r[0] + 8.0, msg_r[1] + 4.0, pw - 16.0, 14.0],
            9.6,
            500,
            pri,
            false,
            false,
        );
        cur_y += 28.0;
    }

    // 2-segment tab switcher
    let seg_r = [px, cur_y, pw, 26.0];
    draw_glass_pill(s.ctx, seg_r, 9.0, soft, line, 0.7);
    let seg_w = (pw - 6.0) * 0.5;
    for (idx, lbl) in ["Network", "Bluetooth"].iter().enumerate() {
        let active = tab == idx as u8;
        let sr = [px + 3.0 + idx as f32 * seg_w, cur_y + 3.0, seg_w, 20.0];
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, sr));
        if active || hov {
            draw_glass_pill(
                s.ctx,
                sr,
                7.0,
                if active {
                    [accent[0], accent[1], accent[2], 0.24]
                } else {
                    surface_fill(input.tokens, 0.10)
                },
                if active {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                },
                if active { 0.7 } else { 0.0 },
            );
        }
        draw_text_centered(
            s.ctx,
            s.dwrite,
            lbl,
            sr,
            10.2,
            if active { 600 } else { 500 },
            if active { pri } else { sec },
        );
        s.hits.push(PopupHit {
            rect: sr,
            kind: PopupHitKind::SelectConnectivityTab(idx as u8),
        });
    }
    cur_y += 34.0;

    if tab == 0 {
        // Private IP + Public IP summary card
        let private_ip = conn
            .ethernet
            .as_ref()
            .filter(|e| e.connected)
            .and_then(|e| e.ipv4.as_deref())
            .or(conn.wifi.ipv4.as_deref());
        let public_ip = conn.public_ipv4.as_deref();
        let ip_card = [px, cur_y, pw, 44.0];
        let half_w = pw * 0.5;
        let priv_r = [px, cur_y, half_w, 44.0];
        let pub_r = [px + half_w, cur_y, half_w, 44.0];
        let priv_hov = private_ip.is_some() && s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, priv_r));
        let pub_hov = public_ip.is_some() && s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, pub_r));

        draw_glass_pill(s.ctx, ip_card, 11.0, soft, line, 0.75);
        if priv_hov {
            draw_glass_pill(s.ctx, [priv_r[0] + 2.0, priv_r[1] + 2.0, priv_r[2] - 4.0, priv_r[3] - 4.0], 9.0, surface_fill(input.tokens, 0.08), [0.0; 4], 0.0);
        }
        if pub_hov {
            draw_glass_pill(s.ctx, [pub_r[0] + 2.0, pub_r[1] + 2.0, pub_r[2] - 4.0, pub_r[3] - 4.0], 9.0, surface_fill(input.tokens, 0.08), [0.0; 4], 0.0);
        }
        draw_hairline_v(s.ctx, px + half_w, cur_y + 8.0, 28.0, line);

        let priv_copied = private_ip.is_some() && copied_ip == private_ip;
        let pub_copied = public_ip.is_some() && copied_ip == public_ip;

        draw_text(
            s.ctx,
            s.dwrite,
            if priv_copied { "PRIVATE IP · COPIED" } else { "PRIVATE IP" },
            [priv_r[0] + 10.0, priv_r[1] + 6.0, half_w - 18.0, 12.0],
            8.4,
            600,
            if priv_copied { accent } else { sec },
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            private_ip.unwrap_or("--"),
            [priv_r[0] + 10.0, priv_r[1] + 20.0, half_w - 18.0, 17.0],
            11.0,
            600,
            if private_ip.is_some() { pri } else { sec },
            false,
            false,
        );
        if let Some(ip) = private_ip {
            s.hits.push(PopupHit {
                rect: priv_r,
                kind: PopupHitKind::CopyIp(ip.to_string()),
            });
        }

        let public_display = if let Some(ip) = public_ip {
            ip
        } else if conn.primary_network == NetworkKind::Disconnected {
            "--"
        } else if conn.public_ip_loading {
            "Fetching..."
        } else {
            "Unavailable"
        };
        draw_text(
            s.ctx,
            s.dwrite,
            if pub_copied { "PUBLIC IP · COPIED" } else { "PUBLIC IP" },
            [pub_r[0] + 10.0, pub_r[1] + 6.0, half_w - 18.0, 12.0],
            8.4,
            600,
            if pub_copied { accent } else { sec },
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            public_display,
            [pub_r[0] + 10.0, pub_r[1] + 20.0, half_w - 18.0, 17.0],
            11.0,
            600,
            if public_ip.is_some() { pri } else { sec },
            false,
            false,
        );
        if let Some(ip) = public_ip {
            s.hits.push(PopupHit {
                rect: pub_r,
                kind: PopupHitKind::CopyIp(ip.to_string()),
            });
        }
        cur_y += 50.0;

        // Ethernet status card if connected
        if let Some(eth) = conn.ethernet.as_ref().filter(|e| e.connected) {
            let eth_r = [px, cur_y, pw, 44.0];
            draw_glass_pill(
                s.ctx,
                eth_r,
                11.0,
                [0.24, 0.86, 0.56, 0.10],
                [0.24, 0.86, 0.56, 0.30],
                0.75,
            );
            draw_ethernet_icon(
                s.ctx,
                s.d2d_factory,
                [eth_r[0] + 10.0, eth_r[1] + 12.0, 20.0, 20.0],
                true,
                [0.34, 0.92, 0.64, 0.98],
            );
            let title = if eth.interface_name.is_empty() {
                "Ethernet"
            } else {
                eth.interface_name.as_str()
            };
            draw_text(
                s.ctx,
                s.dwrite,
                title,
                [eth_r[0] + 36.0, eth_r[1] + 7.0, pw - 116.0, 16.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            let mut details = String::from("Connected");
            if let Some(ip) = &eth.ipv4 {
                details.push_str(&format!(" · {ip}"));
            }
            if let Some(sp) = eth.link_speed_mbps {
                if sp >= 1000 {
                    details.push_str(&format!(" · {:.1} Gbps", sp as f32 / 1000.0));
                } else {
                    details.push_str(&format!(" · {sp} Mbps"));
                }
            }
            draw_text(
                s.ctx,
                s.dwrite,
                &details,
                [eth_r[0] + 36.0, eth_r[1] + 24.0, pw - 48.0, 14.0],
                9.4,
                500,
                sec,
                false,
                false,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                "Active",
                [eth_r[0] + pw - 66.0, eth_r[1] + 7.0, 56.0, 16.0],
                9.6,
                600,
                [0.34, 0.92, 0.64, 0.98],
                true,
                false,
            );
            cur_y += 50.0;
        }

        // Wi-Fi section header + Scan + Settings buttons
        draw_text(
            s.ctx,
            s.dwrite,
            "Wi-Fi Networks",
            [px + 2.0, cur_y + 2.0, pw - 134.0, 16.0],
            10.6,
            600,
            sec,
            false,
            false,
        );
        let scan_btn = [px + pw - 124.0, cur_y, 56.0, 20.0];
        let scan_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, scan_btn));
        if conn.wifi.adapter_present && conn.wifi.enabled {
            draw_glass_pill(
                s.ctx,
                scan_btn,
                7.0,
                surface_fill(input.tokens, if scan_hov { 0.14 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                if conn.scanning_wifi { "Scan..." } else { "Scan" },
                scan_btn,
                9.6,
                600,
                pri,
            );
            s.hits.push(PopupHit {
                rect: scan_btn,
                kind: PopupHitKind::ScanWifi,
            });
        }
        let net_set_btn = [px + pw - 62.0, cur_y, 62.0, 20.0];
        let net_set_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, net_set_btn));
        draw_glass_pill(
            s.ctx,
            net_set_btn,
            7.0,
            surface_fill(input.tokens, if net_set_hov { 0.14 } else { 0.08 }),
            line,
            0.7,
        );
        draw_text_centered(s.ctx, s.dwrite, "Settings", net_set_btn, 9.6, 600, pri);
        s.hits.push(PopupHit {
            rect: net_set_btn,
            kind: PopupHitKind::OpenWindowsNetworkSettings,
        });
        cur_y += 26.0;

        let list_h = (py + ph - cur_y).max(60.0);
        if !conn.wifi.adapter_present {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 96.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No Wi-Fi adapter detected",
                [px + 12.0, cur_y + 18.0, pw - 24.0, 20.0],
                11.8,
                600,
                pri,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Ethernet status is shown above when connected",
                [px + 12.0, cur_y + 42.0, pw - 24.0, 18.0],
                9.8,
                400,
                sec,
            );
            return;
        }
        if !conn.wifi.enabled {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 108.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Wi-Fi is turned off",
                [px + 12.0, cur_y + 18.0, pw - 24.0, 20.0],
                12.0,
                600,
                pri,
            );
            let on_btn = [px + pw * 0.5 - 58.0, cur_y + 52.0, 116.0, 28.0];
            let on_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, on_btn));
            draw_glass_pill(
                s.ctx,
                on_btn,
                9.0,
                [accent[0], accent[1], accent[2], if on_hov { 0.28 } else { 0.18 }],
                [accent[0], accent[1], accent[2], 0.42],
                0.8,
            );
            draw_text_centered(s.ctx, s.dwrite, "Turn On Wi-Fi", on_btn, 10.6, 600, pri);
            s.hits.push(PopupHit {
                rect: on_btn,
                kind: PopupHitKind::ToggleWifi(true),
            });
            return;
        }

        let nets = &conn.wifi.available_networks;
        if nets.is_empty() {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 88.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No Wi-Fi networks found nearby",
                [px + 12.0, cur_y + 30.0, pw - 24.0, 22.0],
                11.0,
                500,
                sec,
            );
            return;
        }

        let row_h = 42.0;
        let row_gap = 6.0;
        let total_h = nets.len() as f32 * row_h + (nets.len().saturating_sub(1) as f32) * row_gap;
        *s.max_scroll_y = (total_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let clip_rect = D2D_RECT_F {
            left: px - 2.0,
            top: cur_y - 2.0,
            right: px + pw + 2.0,
            bottom: cur_y + list_h + 2.0,
        };
        unsafe {
            s.ctx
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let mut ry = cur_y - *s.scroll_y;
        for net in nets {
            if ry + row_h >= cur_y - 4.0 && ry <= cur_y + list_h + 4.0 {
                let rr = [px, ry, pw, row_h];
                let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
                draw_glass_pill(
                    s.ctx,
                    rr,
                    10.0,
                    if net.connected {
                        [accent[0], accent[1], accent[2], if hov { 0.20 } else { 0.14 }]
                    } else {
                        surface_fill(input.tokens, if hov { 0.13 } else { 0.06 })
                    },
                    if net.connected {
                        [accent[0], accent[1], accent[2], 0.36]
                    } else {
                        line
                    },
                    0.75,
                );
                draw_wifi_icon(
                    s.ctx,
                    s.d2d_factory,
                    [rr[0] + 10.0, rr[1] + 12.0, 18.0, 18.0],
                    net.signal_percent,
                    true,
                    true,
                    if net.connected { accent } else { pri },
                    muted_icon,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &net.ssid,
                    [rr[0] + 34.0, rr[1] + 6.0, pw - 122.0, 16.0],
                    11.0,
                    600,
                    pri,
                    false,
                    false,
                );
                let mut sub_parts = Vec::new();
                if net.connected {
                    sub_parts.push("Connected".to_string());
                    if let Some(ip) = &conn.wifi.ipv4 {
                        sub_parts.push(ip.clone());
                    }
                } else if net.has_profile {
                    sub_parts.push("Saved".to_string());
                }
                sub_parts.push(if net.secured { "Secured" } else { "Open" }.to_string());
                sub_parts.push(format!("{}%", net.signal_percent));
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &sub_parts.join(" · "),
                    [rr[0] + 34.0, rr[1] + 22.0, pw - 122.0, 14.0],
                    9.4,
                    400,
                    if net.connected { accent } else { sec },
                    false,
                    false,
                );

                let act_r = [rr[0] + pw - 82.0, rr[1] + 10.0, 74.0, 22.0];
                let act_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, act_r));
                draw_glass_pill(
                    s.ctx,
                    act_r,
                    7.0,
                    if net.connected {
                        [0.95, 0.40, 0.44, if act_hov { 0.24 } else { 0.14 }]
                    } else {
                        [accent[0], accent[1], accent[2], if act_hov { 0.26 } else { 0.16 }]
                    },
                    if net.connected {
                        [0.95, 0.40, 0.44, 0.34]
                    } else {
                        [accent[0], accent[1], accent[2], 0.34]
                    },
                    0.7,
                );
                draw_text_centered(
                    s.ctx,
                    s.dwrite,
                    if net.connected { "Disconnect" } else { "Connect" },
                    act_r,
                    9.5,
                    600,
                    pri,
                );
                if ry + row_h >= cur_y && ry <= cur_y + list_h {
                    s.hits.push(PopupHit {
                        rect: act_r,
                        kind: if net.connected {
                            PopupHitKind::DisconnectWifi
                        } else {
                            PopupHitKind::ConnectWifi {
                                ssid: net.ssid.clone(),
                                profile_name: net.profile_name.clone(),
                            }
                        },
                    });
                }
            }
            ry += row_h + row_gap;
        }

        unsafe {
            s.ctx.PopAxisAlignedClip();
        }
    } else {
        // Bluetooth tab
        draw_text(
            s.ctx,
            s.dwrite,
            "Paired Devices",
            [px + 2.0, cur_y + 2.0, pw - 122.0, 16.0],
            10.6,
            600,
            sec,
            false,
            false,
        );
        let bt_set_btn = [px + pw - 114.0, cur_y, 114.0, 20.0];
        let bt_set_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, bt_set_btn));
        draw_glass_pill(
            s.ctx,
            bt_set_btn,
            7.0,
            surface_fill(input.tokens, if bt_set_hov { 0.14 } else { 0.08 }),
            line,
            0.7,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Windows Settings",
            bt_set_btn,
            9.6,
            600,
            pri,
        );
        s.hits.push(PopupHit {
            rect: bt_set_btn,
            kind: PopupHitKind::OpenWindowsBluetoothSettings,
        });
        cur_y += 26.0;

        let list_h = (py + ph - cur_y).max(60.0);
        if !conn.bluetooth.adapter_present {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 96.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No Bluetooth adapter detected",
                [px + 12.0, cur_y + 34.0, pw - 24.0, 20.0],
                11.8,
                600,
                pri,
            );
            return;
        }
        if !conn.bluetooth.enabled {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 108.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Bluetooth is turned off",
                [px + 12.0, cur_y + 18.0, pw - 24.0, 20.0],
                12.0,
                600,
                pri,
            );
            let on_btn = [px + pw * 0.5 - 66.0, cur_y + 52.0, 132.0, 28.0];
            let on_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, on_btn));
            draw_glass_pill(
                s.ctx,
                on_btn,
                9.0,
                [accent[0], accent[1], accent[2], if on_hov { 0.28 } else { 0.18 }],
                [accent[0], accent[1], accent[2], 0.42],
                0.8,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Turn On Bluetooth",
                on_btn,
                10.6,
                600,
                pri,
            );
            s.hits.push(PopupHit {
                rect: on_btn,
                kind: PopupHitKind::ToggleBluetooth(true),
            });
            return;
        }

        let devs = &conn.bluetooth.devices;
        if devs.is_empty() {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 96.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No paired Bluetooth devices found",
                [px + 12.0, cur_y + 24.0, pw - 24.0, 20.0],
                11.4,
                600,
                pri,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Open Windows Settings above to pair a device",
                [px + 12.0, cur_y + 48.0, pw - 24.0, 18.0],
                9.8,
                400,
                sec,
            );
            return;
        }

        let row_h = 40.0;
        let row_gap = 6.0;
        let total_h = devs.len() as f32 * row_h + (devs.len().saturating_sub(1) as f32) * row_gap;
        *s.max_scroll_y = (total_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let clip_rect = D2D_RECT_F {
            left: px - 2.0,
            top: cur_y - 2.0,
            right: px + pw + 2.0,
            bottom: cur_y + list_h + 2.0,
        };
        unsafe {
            s.ctx
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let mut ry = cur_y - *s.scroll_y;
        for dev in devs {
            if ry + row_h >= cur_y - 4.0 && ry <= cur_y + list_h + 4.0 {
                let rr = [px, ry, pw, row_h];
                let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
                draw_glass_pill(
                    s.ctx,
                    rr,
                    10.0,
                    if dev.connected {
                        [accent[0], accent[1], accent[2], if hov { 0.20 } else { 0.14 }]
                    } else {
                        surface_fill(input.tokens, if hov { 0.13 } else { 0.06 })
                    },
                    if dev.connected {
                        [accent[0], accent[1], accent[2], 0.36]
                    } else {
                        line
                    },
                    0.75,
                );
                draw_bluetooth_icon(
                    s.ctx,
                    s.d2d_factory,
                    [rr[0] + 10.0, rr[1] + 11.0, 18.0, 18.0],
                    true,
                    dev.connected,
                    pri,
                    accent,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &dev.name,
                    [rr[0] + 34.0, rr[1] + 6.0, pw - 118.0, 16.0],
                    11.0,
                    600,
                    pri,
                    false,
                    false,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    if dev.is_ble { "Bluetooth LE" } else { "Bluetooth" },
                    [rr[0] + 34.0, rr[1] + 22.0, pw - 118.0, 14.0],
                    9.4,
                    400,
                    sec,
                    false,
                    false,
                );
                let badge_r = [rr[0] + pw - 80.0, rr[1] + 10.0, 72.0, 20.0];
                draw_glass_pill(
                    s.ctx,
                    badge_r,
                    7.0,
                    if dev.connected {
                        [0.24, 0.86, 0.56, 0.18]
                    } else {
                        surface_fill(input.tokens, 0.08)
                    },
                    if dev.connected {
                        [0.24, 0.86, 0.56, 0.36]
                    } else {
                        line
                    },
                    0.7,
                );
                draw_text_centered(
                    s.ctx,
                    s.dwrite,
                    if dev.connected { "Connected" } else { "Paired" },
                    badge_r,
                    9.3,
                    600,
                    if dev.connected {
                        [0.36, 0.94, 0.66, 0.98]
                    } else {
                        sec
                    },
                );
                if ry + row_h >= cur_y && ry <= cur_y + list_h {
                    s.hits.push(PopupHit {
                        rect: rr,
                        kind: PopupHitKind::OpenWindowsBluetoothSettings,
                    });
                }
            }
            ry += row_h + row_gap;
        }

        unsafe {
            s.ctx.PopAxisAlignedClip();
        }
    }
}
