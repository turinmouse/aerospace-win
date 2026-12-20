use aerospace_core::keys::KeyCode;
use aerospace_core::model::{Point, Rect};
use aerospace_win32::border::{is_rect_native_fullscreen, render_rounded_border_bgra};
use aerospace_win32::cursor_trail::{
    render_kitty_quad_bgra, render_kitty_quad_into_u32, KittyCursorTrail,
};
use aerospace_win32::hotkeys::vk_to_keycode;
use aerospace_win32::monitors::enumerate_monitors;
use aerospace_win32::scroll_animator::niri_ease_out;
use aerospace_win32::tray::render_text_icon_bgra;
use aerospace_win32::windows_api::{
    are_bounds_capturable, enumerate_windows, should_float_window,
};
use std::collections::HashSet;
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
fn vk_mapping_matches_aerospace_keycodes() {
    assert_eq!(vk_to_keycode(VK_H.0, false), Some(KeyCode::H));
    assert_eq!(vk_to_keycode(VK_OEM_1.0, false), Some(KeyCode::Semicolon));
    assert_eq!(vk_to_keycode(VK_RETURN.0, false), Some(KeyCode::Enter));
    assert_eq!(vk_to_keycode(VK_RETURN.0, true), Some(KeyCode::KeypadEnter));
    assert_eq!(vk_to_keycode(VK_OEM_2.0, false), Some(KeyCode::Slash));
}

#[test]
fn rounded_border_renderer_is_hollow_and_colored() {
    let w = 100usize;
    let h = 80usize;
    let bgra = render_rounded_border_bgra(w, h, 4, 8, 0x3B82F6, 255);
    assert_eq!(bgra.len(), w * h * 4);

    // Center pixel must be completely transparent.
    let center = ((h / 2) * w + (w / 2)) * 4;
    assert_eq!(&bgra[center..center + 4], &[0, 0, 0, 0]);

    // Top-center border pixel (y = 1, x = 50) must be opaque #3B82F6 in BGRA order.
    let edge = (w + w / 2) * 4;
    assert_eq!(bgra[edge], 0xF6);
    assert_eq!(bgra[edge + 1], 0x82);
    assert_eq!(bgra[edge + 2], 0x3B);
    assert_eq!(bgra[edge + 3], 255);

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

    // Niri ease-out curve starts at 0, moves fast early, and lands cleanly at 1.
    assert!((niri_ease_out(0.0) - 0.0).abs() < 1e-9);
    assert!(niri_ease_out(0.5) > 0.8);
    assert!((niri_ease_out(1.0) - 1.0).abs() < 1e-9);
}
