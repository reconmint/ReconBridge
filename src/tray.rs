//! System-tray (notification area) mode for `ReconBridge run`.
//!
//! The job loop runs on a worker thread; the main thread owns the tray icon
//! and a small themed panel window (eframe/egui) that opens from the tray.
//! The panel answers three questions in order: is TallyPrime **found** on
//! this PC, is it **running**, and is **port 9000 open** (reachable, with
//! loaded companies). Colours mirror the ReconMint website theme
//! (frontend/tailwind.config.ts): paper #F7F4EC, brand #0B6E5B,
//! brand-mid #0F8A72, ink #0B1B2B, line #E3DCCD, muted #5A6A76,
//! marigold #C97B16, success #067647.
//! On non-Windows platforms `run_tray` errors so callers fall back to the
//! plain blocking console loop.

use anyhow::Result;
use std::sync::Arc;

/// Data shown in the tray panel (filled in by `cmd_run`).
#[derive(Debug, Clone)]
pub struct PanelInfo {
    pub device_name: String,
    pub api_base: String,
    pub tally_url: String,
    pub install_label: String,
    pub installed: bool,
    pub running: bool,
    pub app_version: String,
}

/// Brand gradient (website theme): brand #0B6E5B -> brand-mid #0F8A72.
const BRAND_TOP: [u8; 3] = [11, 110, 91];
const BRAND_BOTTOM: [u8; 3] = [15, 138, 114];

/// Live TallyPrime connection status (driven by heartbeat pings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayStatus {
    Unknown,
    Connected { names: Vec<String>, active: String },
    Disconnected,
}

static STATUS: std::sync::OnceLock<std::sync::Mutex<TrayStatus>> = std::sync::OnceLock::new();

fn status_cell() -> &'static std::sync::Mutex<TrayStatus> {
    STATUS.get_or_init(|| std::sync::Mutex::new(TrayStatus::Unknown))
}

/// Called whenever a Tally ping completes (heartbeat, startup, panel refresh).
pub fn set_status(reachable: bool, companies: Vec<String>, active: String) {
    let next = if reachable {
        TrayStatus::Connected { names: companies, active }
    } else {
        TrayStatus::Disconnected
    };
    if let Ok(mut guard) = status_cell().lock() {
        *guard = next;
    }
}

pub fn current_status() -> TrayStatus {
    status_cell()
        .lock()
        .map(|g| g.clone())
        .unwrap_or(TrayStatus::Unknown)
}

pub fn tooltip_for(status: &TrayStatus) -> String {
    match status {
        TrayStatus::Connected { names, .. } => format!(
            "ReconBridge — TallyPrime connected ({n} compan{})",
            if names.len() == 1 { "y" } else { "ies" },
            n = names.len()
        ),
        TrayStatus::Disconnected => {
            "ReconBridge — TallyPrime not connected (check port 9000 setup)".to_string()
        }
        TrayStatus::Unknown => "ReconBridge — checking TallyPrime…".to_string(),
    }
}

/// 32x32 RGBA tray icon: brand-gradient shield with a white check, plus a
/// status dot at the bottom-right (success connected / marigold
/// disconnected / muted unknown). `make_icon_rgba()` is the default.
pub fn make_icon_rgba() -> (Vec<u8>, u32, u32) {
    make_icon_rgba_for(&TrayStatus::Unknown)
}

/// ReconMint brand app icon (assets kit: R-loop-check-arrow mark), embedded
/// so the tray icon is the real brand asset, not a redrawn approximation.
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app-icon-256.png");

fn brand_icon_base_rgba() -> Option<Vec<u8>> {
    static CACHE: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| app_icon_rgba(32))
        .clone()
}

/// Decode the embedded brand app icon resized to `size`×`size` RGBA.
pub fn app_icon_rgba(size: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?;
    let rgba = img.to_rgba8();
    let resized =
        image::imageops::resize(&rgba, size, size, image::imageops::FilterType::Triangle);
    Some(resized.into_raw())
}

fn draw_status_dot(px: &mut [u8], status: &TrayStatus) {
    let white = [255u8, 255, 255, 255];
    let dot = match status {
        TrayStatus::Connected { .. } => [6u8, 118, 71, 255],
        TrayStatus::Disconnected => [201, 123, 22, 255],
        TrayStatus::Unknown => [90, 106, 118, 255],
    };
    for y in 20..=31i32 {
        for x in 20..=31i32 {
            let d2 = (x - 25) * (x - 25) + (y - 25) * (y - 25);
            let c = if d2 <= 16 {
                dot
            } else if d2 <= 25 {
                white
            } else {
                continue;
            };
            let i = ((y as u32 * 32 + x as u32) * 4) as usize;
            if i + 4 <= px.len() {
                px[i..i + 4].copy_from_slice(&c);
            }
        }
    }
}

pub fn make_icon_rgba_for(status: &TrayStatus) -> (Vec<u8>, u32, u32) {
    if let Some(mut px) = brand_icon_base_rgba() {
        draw_status_dot(&mut px, status);
        return (px, 32, 32);
    }
    make_shield_rgba_for(status)
}

fn make_shield_rgba_for(status: &TrayStatus) -> (Vec<u8>, u32, u32) {
    let (w, h) = (32u32, 32u32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    let white = [255u8, 255, 255, 255];
    let mut set = |x: i32, y: i32, c: [u8; 4]| {
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            px[i..i + 4].copy_from_slice(&c);
        }
    };
    // Shield: vertical sides until y=14, then taper to a point at (16,28).
    for y in 4..=28i32 {
        let half = if y <= 14 { 10 } else { 10 - (y - 14) * 10 / 14 };
        let t = (y - 4) as f32 / 24.0;
        let c = [
            (BRAND_TOP[0] as f32 + (BRAND_BOTTOM[0] as f32 - BRAND_TOP[0] as f32) * t).round() as u8,
            (BRAND_TOP[1] as f32 + (BRAND_BOTTOM[1] as f32 - BRAND_TOP[1] as f32) * t).round() as u8,
            (BRAND_TOP[2] as f32 + (BRAND_BOTTOM[2] as f32 - BRAND_TOP[2] as f32) * t).round() as u8,
            255,
        ];
        for x in (16 - half)..=(16 + half) {
            set(x, y, c);
        }
    }
    // Check mark: (10,16) -> (14,20) -> (22,11), thickness 3.
    let mut stroke = |mut x: i32, mut y: i32, dx: i32, dy: i32, steps: i32| {
        for _ in 0..=steps {
            for ox in -1..=1 {
                for oy in -1..=1 {
                    set(x + ox, y + oy, white);
                }
            }
            x += dx;
            y += dy;
        }
    };
    stroke(10, 16, 1, 1, 4);
    stroke(14, 20, 1, -1, 8);
    // Status dot: filled circle centred (25,25), radius 4, white ring radius 5.
    let dot = match status {
        TrayStatus::Connected { .. } => [6u8, 118, 71, 255], // theme success #067647
        TrayStatus::Disconnected => [201, 123, 22, 255],     // theme marigold #C97B16
        TrayStatus::Unknown => [90, 106, 118, 255],          // theme muted #5A6A76
    };
    for y in 20..=31i32 {
        for x in 20..=31i32 {
            let d2 = (x - 25) * (x - 25) + (y - 25) * (y - 25);
            if d2 <= 16 {
                set(x, y, dot);
            } else if d2 <= 25 {
                set(x, y, white);
            }
        }
    }
    (px, w, h)
}

/// Detach from the console entirely (Windows; no-op elsewhere). Used in tray
/// mode so no command-prompt window is ever shown to the user — including
/// when launched from Windows Terminal, where hiding fails (pseudo-console)
/// but detaching still works.
pub fn detach_console() {
    #[cfg(windows)]
    {
        #[allow(non_snake_case)]
        mod ffi {
            extern "system" {
                pub fn FreeConsole() -> i32;
            }
        }
        unsafe {
            ffi::FreeConsole();
        }
    }
}

/// Show or hide this process's console window (Windows; no-op elsewhere).
pub fn set_console_visible(visible: bool) {
    #[cfg(windows)]
    {
        #[allow(non_snake_case)]
        mod ffi {
            use std::ffi::c_void;
            pub type HWND = *mut c_void;
            extern "system" {
                pub fn GetConsoleWindow() -> HWND;
                pub fn ShowWindow(hwnd: HWND, n_cmd_show: i32) -> i32;
                pub fn SetForegroundWindow(hwnd: HWND) -> i32;
                pub fn FreeConsole() -> i32;
            }
            pub const SW_HIDE: i32 = 0;
            pub const SW_SHOW: i32 = 5;
        }
        unsafe {
            let hwnd = ffi::GetConsoleWindow();
            if !hwnd.is_null() {
                ffi::ShowWindow(hwnd, if visible { ffi::SW_SHOW } else { ffi::SW_HIDE });
                if visible {
                    ffi::SetForegroundWindow(hwnd);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = visible;
    }
}

// ---------------------------------------------------------------------------
// Tray + themed panel (Windows)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod panel {
    use super::{current_status, make_icon_rgba_for, tooltip_for, PanelInfo, TrayStatus};
    use anyhow::Result;
    use eframe::egui::{
        self, Button, Color32, CornerRadius, Margin, RichText, Stroke, Vec2, ViewportBuilder,
        ViewportCommand,
    };
    use std::sync::Arc;
    use std::time::Duration;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub const PAPER: Color32 = Color32::from_rgb(0xF7, 0xF4, 0xEC);
    pub const PAPER_LIGHT: Color32 = Color32::from_rgb(0xFC, 0xFA, 0xF5);
    pub const LINE: Color32 = Color32::from_rgb(0xE3, 0xDC, 0xCD);
    pub const BRAND: Color32 = Color32::from_rgb(0x0B, 0x6E, 0x5B);
    pub const BRAND_LIGHT: Color32 = Color32::from_rgb(0xE4, 0xF2, 0xEE);
    pub const INK: Color32 = Color32::from_rgb(0x0B, 0x1B, 0x2B);
    pub const MUTED: Color32 = Color32::from_rgb(0x5A, 0x6A, 0x76);
    pub const MARIGOLD: Color32 = Color32::from_rgb(0xC9, 0x7B, 0x16);
    pub const MARIGOLD_LIGHT: Color32 = Color32::from_rgb(0xFB, 0xEF, 0xD9);
    pub const MARIGOLD_DARK: Color32 = Color32::from_rgb(0x8F, 0x55, 0x10);
    pub const BRAND_DARK: Color32 = Color32::from_rgb(0x06, 0x4E, 0x40);
    pub const PAPER_DEEP: Color32 = Color32::from_rgb(0xEF, 0xE9, 0xDC);
    pub const DANGER: Color32 = Color32::from_rgb(0xB4, 0x23, 0x18);
    pub const SUCCESS: Color32 = Color32::from_rgb(0x06, 0x76, 0x47);

    struct TrayApp {
        info: PanelInfo,
        on_refresh: Arc<dyn Fn() + Send + Sync>,
        tray: Option<TrayIcon>,
        status_id: tray_icon::menu::MenuId,
        open_id: tray_icon::menu::MenuId,
        quit_id: tray_icon::menu::MenuId,
        visible: bool,
        ever_focused: bool,
        header_tex: Option<egui::TextureHandle>,
        shown_at: Option<std::time::Instant>,
        positioned: bool,
        last_status: TrayStatus,
    }

    /// Logical window size of the flyout (must match NativeOptions below).
    const PANEL_W: f32 = 400.0;
    const PANEL_H: f32 = 680.0;

    /// Bottom-right outer position (logical px, above the taskbar) from
    /// Win32 screen metrics. egui's screen_rect is unreliable before the
    /// window is first shown, so query the OS directly.
    fn bottom_right_outer_position() -> egui::Pos2 {
        #[allow(non_snake_case)]
        mod ffi {
            extern "system" {
                pub fn GetSystemMetrics(n_index: i32) -> i32;
                pub fn GetDpiForSystem() -> u32;
            }
            pub const SM_CXSCREEN: i32 = 0;
            pub const SM_CYSCREEN: i32 = 1;
        }
        unsafe {
            let cx = ffi::GetSystemMetrics(ffi::SM_CXSCREEN) as f32;
            let cy = ffi::GetSystemMetrics(ffi::SM_CYSCREEN) as f32;
            let scale = (ffi::GetDpiForSystem() as f32) / 96.0;
            if cx > 0.0 && cy > 0.0 && scale > 0.0 {
                let logical_w = cx / scale;
                let logical_h = cy / scale;
                return egui::Pos2::new(
                    (logical_w - PANEL_W - 14.0).max(0.0),
                    (logical_h - PANEL_H - 56.0).max(0.0),
                );
            }
        }
        egui::Pos2::new(80.0, 80.0)
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Ok,
        Bad,
        Pending,
    }

    impl TrayApp {
        fn set_visible(&mut self, ctx: &egui::Context, visible: bool) {
            self.visible = visible;
            self.shown_at = visible.then_some(std::time::Instant::now());
            if visible {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(
                    egui::WindowLevel::AlwaysOnTop,
                ));
            }
            if visible && !self.positioned {
                // Anchor bottom-right above the taskbar, like a flyout.
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(
                    bottom_right_outer_position(),
                ));
                self.positioned = true;
            }
            ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
            if visible {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            ctx.request_repaint();
        }

        fn apply_status_to_tray(&mut self, status: &TrayStatus) {
            if *status == self.last_status {
                return;
            }
            self.last_status = status.clone();
            if let Some(tray) = &self.tray {
                let _ = tray.set_tooltip(Some(tooltip_for(status)));
                let (rgba, w, h) = make_icon_rgba_for(status);
                if let Ok(icon) = Icon::from_rgba(rgba, w, h) {
                    let _ = tray.set_icon(Some(icon));
                }
            }
        }

        fn poll_tray_events(&mut self, ctx: &egui::Context) {
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                debug_log(&format!("menu event: {ev:?}"));
                if ev.id == self.quit_id {
                    std::process::exit(0);
                } else if ev.id == self.open_id {
                    let url = format!("{}/connect", self.info.api_base.trim_end_matches('/'));
                    let _ = crate::pairing::open_browser(&url);
                } else if ev.id == self.status_id {
                    self.set_visible(ctx, true);
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                debug_log(&format!("tray event: {ev:?} visible={}", self.visible));
                if let TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } = ev
                {
                    let next = !self.visible;
                    self.set_visible(ctx, next);
                }
            }
        }
    }

    /// Append a line to $RECONBRIDGE_DEBUG_LOG when set (tray-event diagnosis).
    fn debug_log(msg: &str) {
        if let Some(path) = std::env::var_os("RECONBRIDGE_DEBUG_LOG") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(f, "[{}] {msg}", chrono::Local::now().format("%H:%M:%S%.3f"));
            }
        }
    }

    fn mark(ui: &mut egui::Ui, state: Mark) {
        let fill = match state {
            Mark::Ok => SUCCESS,
            Mark::Bad => MARIGOLD,
            Mark::Pending => MUTED,
        };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::hover());
        let painter = ui.painter();
        let c = rect.center();
        painter.circle_filled(c, 11.0, fill);
        match state {
            Mark::Ok => {
                // Drawn check (the default font lacks a ✓ glyph).
                painter.line_segment(
                    [c + Vec2::new(-4.5, 0.5), c + Vec2::new(-1.5, 3.5)],
                    Stroke::new(2.0, Color32::WHITE),
                );
                painter.line_segment(
                    [c + Vec2::new(-1.5, 3.5), c + Vec2::new(4.5, -3.5)],
                    Stroke::new(2.0, Color32::WHITE),
                );
            }
            Mark::Bad => {
                painter.text(
                    c,
                    egui::Align2::CENTER_CENTER,
                    "!",
                    egui::FontId::proportional(12.0),
                    Color32::WHITE,
                );
            }
            Mark::Pending => {
                painter.text(
                    c,
                    egui::Align2::CENTER_CENTER,
                    "...",
                    egui::FontId::proportional(10.0),
                    Color32::WHITE,
                );
            }
        }
    }

    fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
    }

    /// Semicircle gauge (Samsung-style) with the big status word centred.
    fn gauge(ui: &mut egui::Ui, fraction: f32, c1: Color32, c2: Color32, word: &str, sub: &str) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 134.0), egui::Sense::hover());
        let painter = ui.painter();
        let center = egui::Pos2::new(rect.center().x, rect.bottom() - 24.0);
        let radius = (width / 2.0 - 16.0).min(66.0).max(40.0);
        let pt = |t: f32| {
            let a = std::f32::consts::PI + t * std::f32::consts::PI;
            center + Vec2::new(a.cos() * radius, a.sin() * radius)
        };
        let track: Vec<egui::Pos2> = (0..=48).map(|i| pt(i as f32 / 48.0)).collect();
        painter.add(egui::Shape::line(track, Stroke::new(11.0, LINE)));
        let segs = 72;
        for i in 0..segs {
            let t0 = i as f32 / segs as f32;
            if t0 >= fraction {
                break;
            }
            let t1 = ((i + 1) as f32 / segs as f32).min(fraction);
            painter.line_segment([pt(t0), pt(t1)], Stroke::new(11.0, lerp_color(c1, c2, t0)));
        }
        painter.text(
            center + Vec2::new(0.0, -14.0),
            egui::Align2::CENTER_CENTER,
            word,
            egui::FontId::proportional(21.0),
            INK,
        );
        painter.text(
            center + Vec2::new(0.0, 9.0),
            egui::Align2::CENTER_CENTER,
            sub,
            egui::FontId::proportional(11.5),
            MUTED,
        );
    }

    fn pill(ui: &mut egui::Ui, ok: Option<bool>, label: &str) {
        let (fill, fg) = match ok {
            Some(true) => (BRAND_LIGHT, BRAND_DARK),
            Some(false) => (MARIGOLD_LIGHT, MARIGOLD_DARK),
            None => (PAPER_DEEP, MUTED),
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.label(RichText::new(label).size(11.5).strong().color(fg));
            });
    }

    fn row(ui: &mut egui::Ui, label: &str, value: &str) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(10.5).strong().color(MUTED));
            ui.add_space(6.0);
            ui.label(RichText::new(value).size(12.5).color(INK));
        });
        ui.add_space(3.0);
    }

    fn check_row(ui: &mut egui::Ui, state: Mark, title: &str, detail: &str, right: &str) {
        let right_color = match state {
            Mark::Ok => SUCCESS,
            Mark::Bad => MARIGOLD_DARK,
            Mark::Pending => MUTED,
        };
        ui.horizontal(|ui| {
            mark(ui, state);
            ui.add_space(4.0);
            ui.label(RichText::new(title).size(13.5).strong().color(INK));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(right).size(12.5).strong().color(right_color));
            });
        });
        ui.horizontal(|ui| {
            ui.add_space(30.0);
            ui.add(
                egui::Label::new(RichText::new(detail).size(12.0).color(MUTED)).wrap(),
            );
        });
        ui.add_space(8.0);
    }

    impl eframe::App for TrayApp {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            ctx.request_repaint_after(Duration::from_millis(400));
            if self.visible && !self.positioned {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(
                    bottom_right_outer_position(),
                ));
                self.positioned = true;
            }
            self.poll_tray_events(ctx);
            let status = current_status();
            self.apply_status_to_tray(&status);

            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.set_visible(ctx, false);
            }
            // Flyout behaviour: clicking away hides the panel back to the tray.
            let focused = ctx.input(|i| i.viewport().focused);
            if focused == Some(true) {
                self.ever_focused = true;
            } else if focused == Some(false)
                && std::env::var_os("RECONBRIDGE_TRAY_NO_AUTOHIDE").is_none()
                && self.visible
                && self.ever_focused
                && self
                    .shown_at
                    .is_some_and(|t| t.elapsed() > Duration::from_millis(1500))
            {
                self.set_visible(ctx, false);
            }

            // Company NAMES are deliberately not shown in the panel (privacy:
            // shoulder-surfing / screenshot sharing). Counts only.
            let (names, connected) = match &status {
                TrayStatus::Connected { names, .. } => (names.clone(), true),
                _ => (Vec::new(), false),
            };

            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(PAPER)
                        .corner_radius(CornerRadius::same(16))
                        .stroke(Stroke::new(1.0, LINE))
                        .shadow(egui::Shadow {
                            offset: [0, 8],
                            blur: 28,
                            spread: 0,
                            color: Color32::from_black_alpha(70),
                        })
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                    // Header: shield badge + title (+ invisible drag handle).
                    ui.horizontal(|ui| {
                        if let Some(tex) = &self.header_tex {
                            ui.add(
                                egui::Image::new((tex.id(), Vec2::new(38.0, 38.0)))
                                    .corner_radius(CornerRadius::same(10)),
                            );
                        }
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("ReconBridge").size(21.0).strong().color(INK));
                            ui.label(RichText::new("ReconMint for TallyPrime helper").size(12.0).color(MUTED));
                        });
                        // Invisible drag handle (frameless window) + version pill.
                        let drag_w = (ui.available_width() - 86.0).max(30.0);
                        let (_rect, resp) =
                            ui.allocate_exact_size(Vec2::new(drag_w, 24.0), egui::Sense::drag());
                        if resp.drag_started() {
                            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                        }
                        pill(ui, None, &format!("v{}", self.info.app_version));
                    });
                    ui.add_space(12.0);

                    // Gauge hero (Samsung-style arc) + glanceable status pills.
                    let (frac, gc1, gc2, hero_word, hero_sub) = match &status {
                        TrayStatus::Connected { .. } => (
                            1.0f32,
                            BRAND,
                            SUCCESS,
                            "Connected".to_string(),
                            if names.is_empty() {
                                "Port 9000 is open — no company reported yet".to_string()
                            } else {
                                format!(
                                    "Port 9000 open · {} compan{} loaded",
                                    names.len(),
                                    if names.len() == 1 { "y" } else { "ies" }
                                )
                            },
                        ),
                        TrayStatus::Disconnected => (
                            0.3f32,
                            MARIGOLD,
                            MARIGOLD,
                            "Not connected".to_string(),
                            "TallyPrime not reachable — steps below".to_string(),
                        ),
                        TrayStatus::Unknown => (
                            0.12f32,
                            MUTED,
                            MUTED,
                            "Checking…".to_string(),
                            format!("Connecting to {}", self.info.tally_url),
                        ),
                    };
                    egui::Frame::new()
                        .fill(PAPER_LIGHT)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(CornerRadius::same(16))
                        .inner_margin(Margin::symmetric(16, 14))
                        .shadow(egui::Shadow {
                            offset: [0, 3],
                            blur: 12,
                            spread: 0,
                            color: Color32::from_black_alpha(18),
                        })
                        .show(ui, |ui| {
                            gauge(ui, frac, gc1, gc2, &hero_word, &hero_sub);
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                pill(
                                    ui,
                                    Some(self.info.installed),
                                    if self.info.installed {
                                        "Found"
                                    } else {
                                        "Not found"
                                    },
                                );
                                pill(
                                    ui,
                                    Some(self.info.running),
                                    if self.info.running {
                                        "Running"
                                    } else {
                                        "Not running"
                                    },
                                );
                                pill(
                                    ui,
                                    if connected {
                                        Some(true)
                                    } else if matches!(status, TrayStatus::Unknown) {
                                        None
                                    } else {
                                        Some(false)
                                    },
                                    if connected {
                                        "Port 9000 open"
                                    } else if matches!(status, TrayStatus::Unknown) {
                                        "Port 9000 …"
                                    } else {
                                        "Port 9000 closed"
                                    },
                                );
                            });
                        });
                    ui.add_space(14.0);

                    // Three-step checklist: found → running → port 9000 open.
                    egui::Frame::new()
                        .fill(PAPER_LIGHT)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(16, 14))
                        .shadow(egui::Shadow {
                            offset: [0, 3],
                            blur: 12,
                            spread: 0,
                            color: Color32::from_black_alpha(18),
                        })
                        .show(ui, |ui| {
                            ui.label(RichText::new("CONNECTION").size(10.5).strong().color(MUTED));
                            ui.add_space(8.0);
                            check_row(
                                ui,
                                if self.info.installed { Mark::Ok } else { Mark::Bad },
                                "1 · TallyPrime found on this PC",
                                &self.info.install_label,
                                if self.info.installed { "Installed" } else { "Not found" },
                            );
                            ui.separator();
                            ui.add_space(6.0);
                            check_row(
                                ui,
                                if self.info.running {
                                    Mark::Ok
                                } else if self.info.installed {
                                    Mark::Bad
                                } else {
                                    Mark::Pending
                                },
                                "2 · TallyPrime running",
                                if self.info.running {
                                    "TallyPrime is open"
                                } else {
                                    "Open TallyPrime when you want to push"
                                },
                                if self.info.running {
                                    "Running"
                                } else if self.info.installed {
                                    "Not running"
                                } else {
                                    "—"
                                },
                            );
                            ui.separator();
                            ui.add_space(6.0);
                            let port_detail = if connected {
                                format!("Reachable at {}", self.info.tally_url)
                            } else {
                                format!("Not reachable at {} yet", self.info.tally_url)
                            };
                            check_row(
                                ui,
                                if connected {
                                    Mark::Ok
                                } else {
                                    match status {
                                        TrayStatus::Unknown => Mark::Pending,
                                        _ => Mark::Bad,
                                    }
                                },
                                "3 · Port 9000 open",
                                &port_detail,
                                if connected {
                                    "Open"
                                } else if matches!(status, TrayStatus::Unknown) {
                                    "Checking"
                                } else {
                                    "Closed"
                                },
                            );
                            row(ui, "DEVICE", &format!("{} · paired", self.info.device_name));
                        });
                    ui.add_space(10.0);

                    if !connected {
                        let dummy = crate::tally_detect::TallyInstall {
                            exe_path: std::path::PathBuf::from("tally.exe"),
                            version: String::new(),
                        };
                        let steps = crate::tally_detect::enable_port_9000_steps(
                            self.info.installed.then_some(&dummy),
                        );
                        egui::Frame::new()
                            .fill(MARIGOLD_LIGHT)
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                ui.label(RichText::new("Enable port 9000:").size(12.5).strong().color(INK));
                                ui.add_space(3.0);
                                for (i, step) in steps.iter().enumerate() {
                                    ui.label(RichText::new(format!("{}. {}", i + 1, step)).size(12.0).color(INK));
                                }
                            });
                        ui.add_space(10.0);
                    }

                    // Actions: full-width primary, secondary check.
                    let full_w = ui.available_width();
                    let connect = Button::new(RichText::new("Open ReconMint").size(14.0).strong().color(Color32::WHITE))
                        .fill(BRAND)
                        .min_size(Vec2::new(full_w, 42.0))
                        .corner_radius(CornerRadius::same(10));
                    if ui.add(connect).clicked() {
                        let url = format!("{}/connect", self.info.api_base.trim_end_matches('/'));
                        let _ = crate::pairing::open_browser(&url);
                    }
                    ui.add_space(8.0);
                    let check = Button::new(RichText::new("Check again").size(13.5).color(INK))
                        .fill(PAPER_LIGHT)
                        .stroke(Stroke::new(1.0, LINE))
                        .min_size(Vec2::new(140.0, 40.0))
                        .corner_radius(CornerRadius::same(10));
                    if ui.add(check).clicked() {
                        (self.on_refresh)();
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Hide").size(12.5).color(MUTED)).frame(false)).clicked() {
                            self.set_visible(ctx, false);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(egui::Button::new(RichText::new("Exit ReconBridge").size(12.5).color(DANGER)).frame(false))
                                .clicked()
                            {
                                std::process::exit(0);
                            }
                        });
                    });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "v{} · Files are processed on this PC; only push results (counts & errors) are sent to ReconMint.",
                            self.info.app_version
                        ))
                        .size(11.0)
                        .color(MUTED),
                    );
                        });
                });
        }
    }

    pub fn run_tray_panel<F>(info: PanelInfo, on_refresh: F) -> Result<()>
    where
        F: Fn() + Send + Sync + 'static,
    {
        // Per-monitor DPI awareness so the panel renders sharp at the
        // display's scale instead of being bitmap-scaled by Windows.
        #[allow(non_snake_case)]
        mod dpi {
            use std::ffi::c_void;
            extern "system" {
                pub fn SetProcessDpiAwarenessContext(value: *const c_void) -> i32;
            }
            /// PER_MONITOR_AWARE_V2
            pub const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: *const c_void =
                -4_isize as *const c_void;
        }
        unsafe {
            dpi::SetProcessDpiAwarenessContext(dpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let menu = Menu::new();
        let status_item = MenuItem::new("Status", true, None);
        let open_item = MenuItem::new("Open ReconMint page", true, None);
        let quit_item = MenuItem::new("Exit ReconBridge", true, None);
        menu.append(&status_item)?;
        menu.append(&open_item)?;
        menu.append(&quit_item)?;

        let initial = current_status();
        let (rgba, w, h) = make_icon_rgba_for(&initial);
        let tray = TrayIconBuilder::new()
            .with_menu_on_left_click(false)
            .with_menu(Box::new(menu))
            .with_tooltip(tooltip_for(&initial))
            .with_icon(Icon::from_rgba(rgba, w, h)?)
            .build()?;

        let show_on_start = std::env::var_os("RECONBRIDGE_TRAY_SHOW").is_some_and(|v| v != "0");
        let header_rgba = super::app_icon_rgba(96);
        let mut app = TrayApp {
            info,
            on_refresh: Arc::new(on_refresh),
            tray: Some(tray),
            status_id: status_item.id().clone(),
            open_id: open_item.id().clone(),
            quit_id: quit_item.id().clone(),
            visible: show_on_start,
            ever_focused: false,
            header_tex: None,
            shown_at: show_on_start.then_some(std::time::Instant::now()),
            positioned: false,
            last_status: initial,
        };

        let options = eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_inner_size([PANEL_W, PANEL_H])
                .with_resizable(false)
                .with_decorations(false)
                .with_transparent(true)
                .with_window_level(egui::WindowLevel::AlwaysOnTop)
                .with_visible(show_on_start),
            ..Default::default()
        };
        // Tray is up: detach from any console so no command prompt is shown.
        super::detach_console();
        eframe::run_native(
            "ReconBridge",
            options,
            Box::new(move |cc| {
                if let Some(bytes) = &header_rgba {
                    let img = egui::ColorImage::from_rgba_unmultiplied([96, 96], bytes);
                    app.header_tex = Some(cc.egui_ctx.load_texture(
                        "reconmint-app-icon",
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                let mut style = (*cc.egui_ctx.style()).clone();
                style.visuals.panel_fill = PAPER;
                style.visuals.window_fill = PAPER_LIGHT;
                style.visuals.hyperlink_color = BRAND;
                style.visuals.selection.bg_fill = BRAND_LIGHT;
                style.visuals.selection.stroke = Stroke::new(1.0, BRAND);
                cc.egui_ctx.set_style(style);
                Ok(Box::new(app))
            }),
        )
        .map_err(|e| anyhow::anyhow!("tray panel failed: {e}"))?;
        Ok(())
    }
}

/// Run the tray icon + themed panel on the current (main) thread until Exit.
/// `on_refresh` is invoked by the panel's **Check again** button.
#[cfg(windows)]
pub fn run_tray<F>(info: PanelInfo, on_refresh: F) -> Result<()>
where
    F: Fn() + Send + Sync + 'static,
{
    panel::run_tray_panel(info, on_refresh)
}

#[cfg(not(windows))]
pub fn run_tray<F>(_info: PanelInfo, _on_refresh: F) -> Result<()>
where
    F: Fn() + Send + Sync + 'static,
{
    anyhow::bail!("system tray is only supported on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_buffer_has_expected_shape_and_brand_pixels() {
        let (rgba, w, h) = make_icon_rgba();
        assert_eq!((w, h), (32, 32));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            rgba[i..i + 4].try_into().unwrap()
        };
        // Brand app icon: rounded corner transparent, body opaque dark-green.
        assert_eq!(at(0, 0)[3], 0);
        let top = at(16, 8);
        assert_eq!(top[3], 255);
        assert!(top[1] > top[0], "app-icon background should be green-dominant: {top:?}");
    }

    #[test]
    fn shield_fallback_still_draws_brand_pixels() {
        let (rgba, w, _) = make_shield_rgba_for(&TrayStatus::Unknown);
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            rgba[i..i + 4].try_into().unwrap()
        };
        assert_eq!(at(0, 0)[3], 0);
        assert_eq!(at(2, 16)[3], 0);
        assert_eq!(at(16, 4), [11, 110, 91, 255]);
        assert_eq!(at(16, 28), [15, 138, 114, 255]);
        assert_eq!(at(20, 14), [255, 255, 255, 255]);
    }

    #[test]
    fn status_dot_colours_match_connection_state() {
        let centre = |status: TrayStatus| {
            let (rgba, w, _) = make_icon_rgba_for(&status);
            let i = ((25 * w + 25) * 4) as usize;
            <[u8; 4]>::try_from(&rgba[i..i + 4]).unwrap()
        };
        assert_eq!(
            centre(TrayStatus::Connected { names: vec!["Co".into()], active: "Co".into() }),
            [6, 118, 71, 255]
        );
        assert_eq!(centre(TrayStatus::Disconnected), [201, 123, 22, 255]);
        assert_eq!(centre(TrayStatus::Unknown), [90, 106, 118, 255]);
    }

    #[test]
    fn tooltip_describes_status() {
        assert!(tooltip_for(&TrayStatus::Connected { names: vec!["A".into(), "B".into()], active: "A".into() })
            .contains("connected (2 companies)"));
        assert!(tooltip_for(&TrayStatus::Connected { names: vec!["A".into()], active: "A".into() }).contains("(1 company)"));
        assert!(tooltip_for(&TrayStatus::Disconnected).contains("not connected"));
        assert!(tooltip_for(&TrayStatus::Unknown).contains("checking"));
    }
}
