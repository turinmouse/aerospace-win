use aerospace_core::keys::KeyCode;
use aerospace_core::model::{Point, Rect};
use aerospace_win32::border::{is_rect_native_fullscreen, render_rounded_border_band};
use aerospace_win32::cursor_trail::{
    render_kitty_quad_bgra, render_kitty_quad_into_u32, KittyCursorTrail,
};
use aerospace_win32::hotkeys::vk_to_keycode;
use aerospace_win32::monitors::{enumerate_monitors, subtract_docked_bar};
use aerospace_win32::scroll_animator::{compute_clipped_thumbnail_rects, niri_ease_out};
use aerospace_win32::tray::render_text_icon_bgra;
use aerospace_win32::windows_api::{
    apply_dwm_insets, are_bounds_capturable, enumerate_windows, should_float_window,
    validate_dwm_insets,
};
use std::collections::HashSet;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_H, VK_OEM_1, VK_OEM_2, VK_RETURN};

#[test]
fn enumerates_real_windows_monitors_and_windows() {
    let monitors = enumerate_monitors();
    assert!(!monitors.is_empty(), "Expected at least one Windows display monitor");
    assert!(monitors[0].rect.width > 0.0 && monitors[0].rect.height > 0.0);
    assert!(monitors.iter().any(|m| m.is_main));

    // Must not crash when enumerating live top-level windows on this Windows host.
    let _windows = enumerate_windows(&HashSet::new());
}

#[test]
fn subtract_docked_bar_handles_external_top_taskbar_and_other_edges() {
    let mon = Rect::new(2560.0, 0.0, 3840.0, 2160.0);
    // Secondary top taskbar when rcWork has not been updated yet (rcWork == rcMonitor).
    let top_bar = Rect::new(2560.0, 0.0, 3840.0, 48.0);
    assert_eq!(
        subtract_docked_bar(mon, mon, top_bar),
        Rect::new(2560.0, 48.0, 3840.0, 2112.0)
    );
    // Already-accounted rcWork is unchanged.
    let already = Rect::new(2560.0, 48.0, 3840.0, 2112.0);
    assert_eq!(subtract_docked_bar(mon, already, top_bar), already);
    // Bottom taskbar reduces height cleanly.
    let bottom_bar = Rect::new(2560.0, 2112.0, 3840.0, 48.0);
    assert_eq!(
        subtract_docked_bar(mon, mon, bottom_bar),
        Rect::new(2560.0, 0.0, 3840.0, 2112.0)
    );
    // Taskbar belonging to primary monitor does not affect external monitor.
    let primary_bar = Rect::new(0.0, 0.0, 2560.0, 48.0);
    assert_eq!(subtract_docked_bar(mon, mon, primary_bar), mon);
}

#[test]
fn vk_mapping_matches_aerospace_keycodes() {
    assert_eq!(vk_to_keycode(VK_H.0, false), Some(KeyCode::H));
    assert_eq!(vk_to_keycode(VK_OEM_1.0, false), Some(KeyCode::Semicolon));
    assert_eq!(vk_to_keycode(VK_RETURN.0, false), Some(KeyCode::Enter));
    assert_eq!(vk_to_keycode(VK_RETURN.0, true), Some(KeyCode::KeypadEnter));
    assert_eq!(vk_to_keycode(VK_OEM_2.0, false), Some(KeyCode::Slash));
}

#[test]
fn per_window_rounded_border_renderer_and_native_fullscreen_detection() {
    let w = 64usize;
    let h = 48usize;
    let mut buf = vec![0u32; w * h];
    let band = render_rounded_border_band(&mut buf, w, h, 0x40BECF, 3, 8, 0);
    assert!(band >= 10);
    // Interior center pixel remains fully transparent so windows show through cleanly.
    assert_eq!(buf[(h / 2) * w + (w / 2)], 0);
    // Straight top edge (middle X, rows 0..3) is solid focused cyan (#40BECF).
    for y in 0..3 {
        assert_eq!(buf[y * w + (w / 2)], 0xFF40BECF);
    }
    assert_eq!(buf[3 * w + (w / 2)], 0);
    // Outer corner (0, 0) is clipped transparent by the 8px rounded radius.
    assert_eq!(buf[0], 0);

    // Focus switch repaints only the perimeter ring to the unfocused color without touching interior.
    let _ = render_rounded_border_band(&mut buf, w, h, 0x3E4652, 3, 8, band);
    assert_eq!(buf[(h / 2) * w + (w / 2)], 0);
    assert_eq!(buf[w + (w / 2)], 0xFF3E4652);

    // Native fullscreen detection (HTML5 video / F11 covers full monitor including taskbar).
    let mon = Rect::new(0.0, 0.0, 3840.0, 2160.0);
    let work = Rect::new(0.0, 48.0, 3840.0, 2112.0);
    // Single tiled window filling work area (below taskbar) is NOT native fullscreen.
    assert!(!is_rect_native_fullscreen(work, mon, work, true));
    // Browser HTML5 / F11 video fullscreen covers full monitor (including taskbar).
    assert!(is_rect_native_fullscreen(mon, mon, work, true));
    // Auto-hidden taskbar (work == mon): normal resizable tiled window is not fullscreen, borderless is.
    assert!(!is_rect_native_fullscreen(mon, mon, mon, true));
    assert!(is_rect_native_fullscreen(mon, mon, mon, false));
}

#[test]
fn kitty_cursor_trail_4corner_physics_and_quad_rasterizer() {
    let mut trail = KittyCursorTrail::default();
    assert!(!trail.trigger(Point::new(10.0, 10.0), Point::new(15.0, 10.0), 12.0, 24.0));

    // Diagonal move (+1000, +600): BR (corner 1) leads fastest, TR/BL (0,2) middle, TL (3) slowest.
    assert!(trail.trigger(
        Point::new(100.0, 100.0),
        Point::new(1100.0, 700.0),
        12.0,
        24.0
    ));
    // Cursor tip aligns with top-left corner of the cursor box.
    assert!((trail.cursor_edge_x[0] - 1100.0).abs() < 1e-6);
    assert!((trail.cursor_edge_y[0] - 700.0).abs() < 1e-6);
    assert!(trail.step(1.0 / 60.0, 100, 400));
    assert_eq!(trail.effective_opacity(205), 205);

    let prog_br = trail.corner_x[1] - 112.0;
    let prog_tr = trail.corner_x[0] - 112.0;
    let prog_tl = trail.corner_x[3] - 100.0;
    assert!(prog_br > prog_tr && prog_tr > prog_tl);

    // Converges cleanly to target cursor box with smooth end-of-flight fade.
    let mut saw_fade = false;
    for _ in 0..200 {
        if !trail.step(1.0 / 60.0, 100, 400) {
            break;
        }
        let op = trail.effective_opacity(205);
        if op > 0 && op < 205 {
            saw_fade = true;
        }
    }
    assert!(saw_fade, "Expected smooth opacity fade near convergence");
    assert!(!trail.needs_render);
    assert_eq!(trail.effective_opacity(205), 0);
    // Top-left corner (index 3) converges within 1.5px of cursor arrow tip (1100, 700).
    assert!((trail.corner_x[3] - 1100.0).abs() < 1.5);
    assert!((trail.corner_y[3] - 700.0).abs() < 1.5);

    // Upward move: top-left corner leads directly to arrow tip (500, 400).
    let mut up = KittyCursorTrail::default();
    assert!(up.trigger(Point::new(500.0, 1200.0), Point::new(500.0, 400.0), 18.0, 27.0));
    for _ in 0..10 {
        up.step(1.0 / 120.0, 60, 240);
    }
    assert!(
        (up.corner_y[3] - 400.0).abs() < 2.0,
        "Top-left corner should reach cursor arrow tip quickly on upward jump"
    );
    assert!(
        up.corner_y[2] > 427.0,
        "Bottom-left corner should still trail behind while top-left is locked to arrow tip"
    );

    // Crisp flat-opacity quad rasterization (matches Kitty trail.slang).
    let bgra = render_kitty_quad_bgra(
        [180.0, 180.0, 20.0, 20.0],
        [10.0, 30.0, 30.0, 10.0],
        200,
        40,
        0x8FA6C2,
        200,
    );
    assert_eq!(bgra[3], 0); // Outside corner (0,0) is transparent
    let top_left_px = (10 * 200 + 20) * 4;
    assert_eq!(bgra[top_left_px + 3], 200); // Exact top-left tip pixel (20,10) is painted
    let mid = (20 * 200 + 100) * 4;
    assert_eq!(bgra[mid + 3], 200); // Uniform flat opacity inside quad

    // Benchmark horizontal (1920x40) and diagonal (1920x1080) zero-alloc quad rasterization.
    let mut dst = vec![0u32; 2048 * 1080];
    let mut dirty = vec![(0usize, 0usize); 1080];

    let t0 = std::time::Instant::now();
    for _ in 0..100 {
        render_kitty_quad_into_u32(
            &mut dst,
            2048,
            1920,
            40,
            [1910.0, 1910.0, 10.0, 10.0],
            [4.0, 31.0, 31.0, 4.0],
            None,
            0x8FA6C2,
            205,
            Some(&mut dirty),
        );
    }
    let horiz_us = t0.elapsed().as_micros() as f64 / 100.0;
    // Unmasked trail renders continuously all the way to the destination top-left pixel.
    assert_ne!(dst[4 * 2048 + 10], 0);
    assert_ne!(dst[20 * 2048 + 1900], 0);
    assert_ne!(dst[20 * 2048 + 500], 0);

    let t1 = std::time::Instant::now();
    for _ in 0..100 {
        render_kitty_quad_into_u32(
            &mut dst,
            2048,
            1920,
            1080,
            [1900.0, 1910.0, 1000.0, 10.0],
            [1000.0, 1060.0, 600.0, 10.0],
            None,
            0x8FA6C2,
            205,
            Some(&mut dirty),
        );
    }
    let diag_us = t1.elapsed().as_micros() as f64 / 100.0;
    println!("quad rasterizer avg: horiz(1920x40)={horiz_us:.1}us, diag(1920x1080)={diag_us:.1}us");

    // Verify borderless tray text icon keeps transparent background and colors glyph pixels.
    let mut mask = vec![0u8; 32 * 32];
    mask[16 * 32 + 16] = 255;
    let icon = render_text_icon_bgra(&mask, 0xF1F5F9);
    assert_eq!(icon.len(), 32 * 32 * 4);
    assert_eq!(icon[3], 0); // transparent background, no border/box
    let center = (16 * 32 + 16) * 4;
    assert_eq!(&icon[center..center + 4], &[0xF9, 0xF5, 0xF1, 255]);
}

#[test]
fn legacy_uncapturable_and_uipi_windows_default_to_floating() {
    let raw = Some(Rect::new(-8.0, 0.0, 1016.0, 808.0));
    let ext = Some(Rect::new(0.0, 0.0, 1000.0, 800.0));
    assert!(are_bounds_capturable(raw, ext));
    assert!(!are_bounds_capturable(raw, None));
    assert!(!are_bounds_capturable(raw, Some(Rect::new(0.0, 0.0, 0.0, 0.0))));
    // Implausible inset (100px mismatch) treated as uncapturable.
    assert!(!are_bounds_capturable(
        raw,
        Some(Rect::new(100.0, 0.0, 800.0, 800.0))
    ));

    // Normal resizable window with valid bounds & same integrity level tiles.
    assert!(!should_float_window("Chrome_WidgetWin_1", true, true, false));
    // Hyper-V Manager (MMCMainFrame), uncapturable bounds, or UIPI-elevated process float.
    assert!(should_float_window("MMCMainFrame", true, true, false));
    assert!(should_float_window("#32770", true, true, false));
    assert!(should_float_window("SomeLegacyApp", true, false, false));
    assert!(should_float_window("Chrome_WidgetWin_1", true, true, true));

    // Critically-damped spring curve starts gently (`v(0) = 0`), stays monotonic, and lands at 1.
    assert!((niri_ease_out(0.0) - 0.0).abs() < 1e-9);
    assert!(niri_ease_out(0.05) < 0.06, "First frame should launch gently without teleporting");
    assert!(niri_ease_out(0.5) > 0.8);
    assert!((niri_ease_out(1.0) - 1.0).abs() < 1e-9);

    // DWM thumbnail viewport clipping keeps peeking columns 1:1 without stretching and shifts
    // rcSource by DWM invisible border insets so thumbnails align pixel-for-pixel on handoff.
    let vp = Rect::new(0.0, 48.0, 3840.0, 2113.0);
    let insets = (9, 0, 9, 9);
    // Left-peeking half-visible window (-962..954) clips left half of source texture at 1:1 pixels.
    let (dst, src) = compute_clipped_thumbnail_rects(
        vp,
        Rect::new(-962.0, 48.0, 1916.0, 2113.0),
        (1916, 2113),
        insets,
    )
    .expect("left peeking window should be visible");
    assert_eq!(dst.left, 0);
    assert_eq!(dst.right, 954);
    let src = src.expect("source rect should be computed");
    assert_eq!(src.left, 9 + 962);
    assert_eq!(src.right, 9 + 1916);
    assert_eq!(src.right - src.left, dst.right - dst.left);
    // Shrinking window crops 1:1 without squishing text.
    let (dst_shrink, src_shrink) = compute_clipped_thumbnail_rects(
        vp,
        Rect::new(0.0, 48.0, 1916.0, 1053.0),
        (1916, 2113),
        insets,
    )
    .expect("shrinking window should be mapped");
    let src_shrink = src_shrink.expect("source rect should be computed");
    assert_eq!(dst_shrink.bottom - dst_shrink.top, 1053);
    assert_eq!(src_shrink.bottom - src_shrink.top, 1053);
    // Fully visible window maps exact extended frame [bl..bl+sw].
    let (dst_full, src_full) = compute_clipped_thumbnail_rects(
        vp,
        Rect::new(0.0, 48.0, 1916.0, 2113.0),
        (1916, 2113),
        insets,
    )
    .expect("visible window should be mapped");
    assert_eq!((dst_full.left, dst_full.right), (0, 1916));
    let src_full = src_full.expect("source rect should be computed");
    assert_eq!((src_full.left, src_full.right), (9, 9 + 1916));
    // Fully off-screen window returns None (hidden).
    assert!(compute_clipped_thumbnail_rects(
        vp,
        Rect::new(-2000.0, 48.0, 1916.0, 2113.0),
        (1916, 2113),
        insets,
    )
    .is_none());

    // DWM inset validation accepts same-frame symmetric shadow insets and rejects stale async-move frames.
    assert_eq!(
        validate_dwm_insets(
            RECT { left: -9, top: 48, right: 1925, bottom: 2170 },
            RECT { left: 0, top: 48, right: 1916, bottom: 2161 },
        ),
        Some((9, 0, 9, 9))
    );
    assert_eq!(
        validate_dwm_insets(
            RECT { left: 1275, top: 48, right: 2569, bottom: 830 },
            RECT { left: 0, top: 48, right: 1276, bottom: 821 },
        ),
        None
    );
    assert_eq!(
        validate_dwm_insets(
            RECT { left: -9, top: 48, right: 1285, bottom: 830 },
            RECT { left: 4080, top: 48, right: 5356, bottom: 821 },
        ),
        None
    );
}

#[test]
fn apply_dwm_insets_tracks_live_moves_and_rejects_degenerate_bounds() {
    // 1. Exact parity with DWMWA_EXTENDED_FRAME_BOUNDS when stationary.
    let raw_stationary = RECT {
        left: -9,
        top: 48,
        right: 1925,
        bottom: 2170,
    };
    let ext_stationary = RECT {
        left: 0,
        top: 48,
        right: 1916,
        bottom: 2161,
    };
    let insets = validate_dwm_insets(raw_stationary, ext_stationary)
        .expect("stationary frame should produce valid insets");
    assert_eq!(insets, (9, 0, 9, 9));
    assert_eq!(
        apply_dwm_insets(raw_stationary, insets),
        Some(Rect::new(0.0, 48.0, 1916.0, 2113.0))
    );

    // 2. Immediate tracking when `raw` moves (+420, +135) while `ext` still lags at old position.
    let raw_moved = RECT {
        left: raw_stationary.left + 420,
        top: raw_stationary.top + 135,
        right: raw_stationary.right + 420,
        bottom: raw_stationary.bottom + 135,
    };
    assert_eq!(validate_dwm_insets(raw_moved, ext_stationary), None);
    assert_eq!(
        apply_dwm_insets(raw_moved, insets),
        Some(Rect::new(420.0, 183.0, 1916.0, 2113.0))
    );

    // 3. Negative multi-monitor coordinates (monitor to the left/above primary).
    let raw_neg = RECT {
        left: -1929,
        top: -1080,
        right: 9,
        bottom: 9,
    };
    assert_eq!(
        apply_dwm_insets(raw_neg, (9, 0, 9, 9)),
        Some(Rect::new(-1920.0, -1080.0, 1920.0, 1080.0))
    );

    // 4. Reject degenerate dimensions (width < 1 or height < 1).
    let raw_zero_width = RECT {
        left: 100,
        top: 100,
        right: 118,
        bottom: 500,
    };
    assert_eq!(apply_dwm_insets(raw_zero_width, (9, 0, 9, 9)), None);

    let raw_neg_height = RECT {
        left: 100,
        top: 100,
        right: 500,
        bottom: 105,
    };
    assert_eq!(apply_dwm_insets(raw_neg_height, (9, 0, 9, 9)), None);
}

#[test]
fn mouse_lock_clamps_points_to_focused_monitor_bounds() {
    use aerospace_win32::mouse_lock::clamp_point_to_bounds;

    assert_eq!(clamp_point_to_bounds(1280, 800, 0, 0, 2560, 1600), None);
    assert_eq!(clamp_point_to_bounds(2559, 1599, 0, 0, 2560, 1600), None);
    assert_eq!(
        clamp_point_to_bounds(2560, 800, 0, 0, 2560, 1600),
        Some((2559, 800))
    );
    assert_eq!(
        clamp_point_to_bounds(2500, 1080, 2560, 0, 6400, 2160),
        Some((2560, 1080))
    );
    assert_eq!(clamp_point_to_bounds(100, 100, 0, 0, 0, 0), None);
}

#[test]
fn workspace_bar_layout_hit_test_and_origin() {
    use aerospace_core::config::WorkspaceBarPosition;
    use aerospace_win32::workspace_bar::{
        compute_bar_child_origin, compute_bar_layout, compute_bar_window_origin,
        hit_test_bar_chips, WorkspaceBarItem, WorkspaceChipState,
    };

    let items = vec![
        WorkspaceBarItem {
            label: "1".into(),
            workspace_target: Some("1".into()),
            state: WorkspaceChipState::Occupied,
        },
        WorkspaceBarItem {
            label: String::new(),
            workspace_target: None,
            state: WorkspaceChipState::Separator,
        },
        WorkspaceBarItem {
            label: "3".into(),
            workspace_target: Some("3".into()),
            state: WorkspaceChipState::Focused,
        },
        WorkspaceBarItem {
            label: "SERVICE".into(),
            workspace_target: None,
            state: WorkspaceChipState::ModeBadge,
        },
    ];
    let (bar_w, chips) = compute_bar_layout(&items, 32);
    assert_eq!(chips.len(), 4);
    assert_eq!(bar_w, chips[3].x + chips[3].width);
    assert!(chips[1].width < chips[0].width);

    assert_eq!(
        hit_test_bar_chips(&chips, chips[0].x + 2, chips[0].y + 2),
        Some("1")
    );
    assert_eq!(
        hit_test_bar_chips(&chips, chips[1].x + 2, chips[1].y + 2),
        None
    );
    assert_eq!(
        hit_test_bar_chips(&chips, chips[2].x + 2, chips[2].y + 2),
        Some("3")
    );
    assert_eq!(
        hit_test_bar_chips(&chips, chips[3].x + 2, chips[3].y + 2),
        None
    );

    let tb = Rect::new(2560.0, 0.0, 3840.0, 48.0);
    assert_eq!(
        compute_bar_window_origin(tb, bar_w, 34, WorkspaceBarPosition::Left, 8),
        (2568, 7)
    );
    assert_eq!(
        compute_bar_window_origin(tb, bar_w, 34, WorkspaceBarPosition::Right, 12),
        (6400 - bar_w - 12, 7)
    );
    assert_eq!(
        compute_bar_child_origin(tb, bar_w, 34, WorkspaceBarPosition::Left, 8),
        (8, 7)
    );
    assert_eq!(
        compute_bar_child_origin(tb, bar_w, 34, WorkspaceBarPosition::Right, 12),
        (3840 - bar_w - 12, 7)
    );
    let neg_tb = Rect::new(-469.0, -2160.0, 3840.0, 48.0);
    assert_eq!(
        compute_bar_child_origin(neg_tb, bar_w, 34, WorkspaceBarPosition::Left, 8),
        (8, 7)
    );
}
