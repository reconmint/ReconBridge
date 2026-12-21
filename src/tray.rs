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
        TrayStatus::Connected { .. } => [6u8, 118, 71, 255], // theme success
        TrayStatus::Disconnected => [217, 45, 32, 255],      // danger red
        TrayStatus::Unknown => [90, 106, 118, 255],          // theme muted
    };
    for y in 17..=31i32 {
        for x in 17..=31i32 {
            let d2 = (x - 24) * (x - 24) + (y - 24) * (y - 24);
            let c = if d2 <= 25 {
                dot
            } else if d2 <= 42 {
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
    // Status dot: filled circle centred (24,24), radius 5, white ring radius ~6.5.
    let dot = match status {
        TrayStatus::Connected { .. } => [6u8, 118, 71, 255], // theme success #067647
        TrayStatus::Disconnected => [217, 45, 32, 255],      // danger red
        TrayStatus::Unknown => [90, 106, 118, 255],          // theme muted #5A6A76
    };
    for y in 17..=31i32 {
        for x in 17..=31i32 {
            let d2 = (x - 24) * (x - 24) + (y - 24) * (y - 24);
            if d2 <= 25 {
                set(x, y, dot);
            } else if d2 <= 42 {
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
    pub const BRAND_MID: Color32 = Color32::from_rgb(0x0F, 0x8A, 0x72);
    pub const SLATE_BG: Color32 = Color32::from_rgb(0xEE, 0xF2, 0xF6);
    pub const SLATE_TEXT: Color32 = Color32::from_rgb(0x47, 0x55, 0x69);
    pub const RED_ARC: Color32 = Color32::from_rgb(0xE5, 0x48, 0x4D);

    struct TrayApp {
        info: PanelInfo,
        on_refresh: Arc<dyn Fn() + Send + Sync>,
        header_tex: Option<egui::TextureHandle>,
        control: Arc<TrayControl>,
        tray: Option<TrayIcon>,
        last_status: TrayStatus,
        show_steps: bool,
        last_h: f32,
        refresh_started: Option<std::time::Instant>,
    }

    impl TrayApp {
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
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Ok,
        Bad,
        Pending,
        Idle,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum GaugeKind {
        Connected,
        Disconnected,
        Connecting,
    }

    /// Logical window size of the flyout (must match NativeOptions below).
    const PANEL_W: f32 = 380.0;
    const PANEL_H: f32 = 710.0;

    // --- Win32 window control (visibility owned by the tray thread) ---
    #[allow(non_snake_case)]
    mod win {
        use std::ffi::c_void;
        pub type HWND = *mut c_void;
        #[repr(C)]
        pub struct RECT {
            pub left: i32,
            pub top: i32,
            pub right: i32,
            pub bottom: i32,
        }
        #[repr(C)]
        pub struct POINT {
            pub x: i32,
            pub y: i32,
        }
        #[repr(C)]
        pub struct MONITORINFOEXW {
            pub cb_size: u32,
            pub rc_monitor: RECT,
            pub rc_work: RECT,
            pub dw_flags: u32,
            pub sz_device: [u16; 32],
        }
        extern "system" {
            pub fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> HWND;
            pub fn ShowWindow(hwnd: HWND, n_cmd_show: i32) -> i32;
            pub fn SetWindowPos(
                hwnd: HWND,
                hwnd_insert_after: HWND,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                u_flags: u32,
            ) -> i32;
            pub fn SetForegroundWindow(hwnd: HWND) -> i32;
            pub fn GetForegroundWindow() -> HWND;
            pub fn GetWindowRect(hwnd: HWND, lp_rect: *mut RECT) -> i32;
            pub fn MonitorFromPoint(pt: POINT, dw_flags: u32) -> *mut c_void;
            pub fn GetMonitorInfoW(h_monitor: *mut c_void, lpmi: *mut MONITORINFOEXW) -> i32;
            pub fn GetCursorPos(lp_point: *mut POINT) -> i32;
        }
        pub const SW_HIDE: i32 = 0;
        pub const SW_SHOW: i32 = 5;
        pub const HWND_TOPMOST: HWND = -1_isize as *mut c_void;
        pub const SWP_NOSIZE: u32 = 0x0001;
        pub const SWP_SHOWWINDOW: u32 = 0x0040;
        pub const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
    }

    /// Owns tray-icon events + panel visibility on a dedicated thread, so
    /// clicks work even while the egui window is hidden (egui may stop
    /// pumping frames for hidden windows, which broke click handling).
    pub struct TrayControl {
        hwnd: std::sync::Mutex<isize>,
        shown: std::sync::atomic::AtomicBool,
        shown_at: std::sync::Mutex<Option<std::time::Instant>>,
        tray_rect: std::sync::Mutex<Option<(i32, i32, i32, i32)>>,
        connect_url: String,
        status_id: tray_icon::menu::MenuId,
        open_id: tray_icon::menu::MenuId,
        quit_id: tray_icon::menu::MenuId,
        show_on_start: bool,
    }

    impl TrayControl {
        fn hwnd(&self) -> win::HWND {
            self.hwnd.lock().map(|g| *g as win::HWND).unwrap_or(std::ptr::null_mut())
        }

        fn find_hwnd(&self) -> win::HWND {
            let known = self.hwnd();
            if !known.is_null() {
                return known;
            }
            let title: Vec<u16> =
                "ReconBridge".encode_utf16().chain(std::iter::once(0)).collect();
            let h = unsafe { win::FindWindowW(std::ptr::null(), title.as_ptr()) };
            if !h.is_null() {
                if let Ok(mut g) = self.hwnd.lock() {
                    *g = h as isize;
                }
            }
            h
        }

        pub fn hide(&self) {
            let h = self.hwnd();
            if !h.is_null() {
                unsafe {
                    win::ShowWindow(h, win::SW_HIDE);
                }
            }
            self.shown.store(false, std::sync::atomic::Ordering::SeqCst);
        }

        pub fn show(&self) {
            let h = self.find_hwnd();
            if h.is_null() {
                return;
            }
            let mut wr = win::RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe {
                win::GetWindowRect(h, &mut wr);
            }
            let win_w = wr.right - wr.left;
            let win_h = wr.bottom - wr.top;
            let tray_rect = *self.tray_rect.lock().unwrap();
            let (cx, cy) = match tray_rect {
                Some((l, t, r, b)) => ((l + r) / 2, (t + b) / 2),
                // No tray rect yet: use the cursor's monitor (the tray is
                // typically where the cursor just was).
                None => cursor_pos(),
            };
            let work = work_area_at(cx, cy);
            // Always 10 physical px from the right edge of that monitor's
            // work area, and 30px above the tray icon's top edge. The
            // initial position uses the same anchor (icon sits in the
            // taskbar, ~36px above the work-area bottom), so first show
            // == click show.
            let mut x = work.2 - win_w - 10;
            let mut y = match tray_rect {
                Some((_, ty, _, _)) => ty - win_h - 30,
                None => work.3 - win_h - 66,
            };
            x = x.clamp(work.0, (work.2 - win_w).max(work.0));
            y = y.clamp(work.1, (work.3 - win_h).max(work.1));
            unsafe {
                win::SetWindowPos(
                    h,
                    win::HWND_TOPMOST,
                    x,
                    y,
                    0,
                    0,
                    win::SWP_NOSIZE | win::SWP_SHOWWINDOW,
                );
                win::SetForegroundWindow(h);
            }
            self.shown.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Ok(mut g) = self.shown_at.lock() {
                *g = Some(std::time::Instant::now());
            }
        }

        fn toggle(&self) {
            if self.shown.load(std::sync::atomic::Ordering::SeqCst) {
                self.hide();
            } else {
                self.show();
            }
        }
    }

    fn cursor_pos() -> (i32, i32) {
        let mut pt = win::POINT { x: 0, y: 0 };
        unsafe {
            win::GetCursorPos(&mut pt);
        }
        (pt.x, pt.y)
    }

    fn work_area_at(x: i32, y: i32) -> (i32, i32, i32, i32) {
        unsafe {
            let mon = win::MonitorFromPoint(win::POINT { x, y }, win::MONITOR_DEFAULTTOPRIMARY);
            let mut info = win::MONITORINFOEXW {
                cb_size: std::mem::size_of::<win::MONITORINFOEXW>() as u32,
                rc_monitor: win::RECT { left: 0, top: 0, right: 0, bottom: 0 },
                rc_work: win::RECT { left: 0, top: 0, right: 0, bottom: 0 },
                dw_flags: 0,
                sz_device: [0; 32],
            };
            if win::GetMonitorInfoW(mon, &mut info) != 0 {
                return (
                    info.rc_work.left,
                    info.rc_work.top,
                    info.rc_work.right,
                    info.rc_work.bottom,
                );
            }
        }
        (0, 0, 1920, 1080)
    }

    fn tray_event_thread(control: Arc<TrayControl>) {
        use std::sync::atomic::Ordering;
        let mut started = false;
        loop {
            if control.find_hwnd().is_null() {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            if !started {
                started = true;
                if control.show_on_start {
                    control.show();
                } else {
                    control.hide();
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                debug_log(&format!("menu event: {ev:?}"));
                if ev.id == control.quit_id {
                    std::process::exit(0);
                } else if ev.id == control.open_id {
                    let _ = crate::pairing::open_browser(&control.connect_url);
                } else if ev.id == control.status_id {
                    control.show();
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                debug_log(&format!(
                    "tray event: {ev:?} shown={}",
                    control.shown.load(Ordering::SeqCst)
                ));
                let rect = match &ev {
                    TrayIconEvent::Click { rect, .. }
                    | TrayIconEvent::DoubleClick { rect, .. }
                    | TrayIconEvent::Enter { rect, .. }
                    | TrayIconEvent::Move { rect, .. }
                    | TrayIconEvent::Leave { rect, .. } => Some((
                        rect.position.x as i32,
                        rect.position.y as i32,
                        (rect.position.x + rect.size.width as f64) as i32,
                        (rect.position.y + rect.size.height as f64) as i32,
                    )),
                    _ => None,
                };
                if let Some(r) = rect {
                    if let Ok(mut g) = control.tray_rect.lock() {
                        *g = Some(r);
                    }
                }
                if let TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } = ev
                {
                    control.toggle();
                }
            }
            // Focus-loss auto-hide with 1.5s grace.
            if control.shown.load(Ordering::SeqCst)
                && std::env::var_os("RECONBRIDGE_TRAY_NO_AUTOHIDE").is_none()
            {
                let elapsed_ok = control
                    .shown_at
                    .lock()
                    .map(|g| g.is_some_and(|t| t.elapsed() > Duration::from_millis(1500)))
                    .unwrap_or(false);
                if elapsed_ok {
                    let fg = unsafe { win::GetForegroundWindow() };
                    if fg != control.hwnd() {
                        control.hide();
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(16));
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

    /// Small circular-arrow refresh icon button; spins while `phase` is Some.
    fn refresh_button(ui: &mut egui::Ui, phase: Option<f32>) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(42.0, 40.0), egui::Sense::click());
        let painter = ui.painter();
        let fill = if resp.hovered() { BRAND_LIGHT } else { PAPER_LIGHT };
        painter.rect_filled(rect, CornerRadius::same(10), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0, LINE),
            egui::StrokeKind::Inside,
        );
        let fg = if phase.is_some() { BRAND } else { MUTED };
        let c = rect.center();
        // Arc ends at the top-right (-1.2 rad); arrowhead points along the
        // clockwise tangent there (classic refresh glyph).
        let end_a = phase.unwrap_or(0.0) - 1.2;
        let start = end_a - 4.4;
        let pts: Vec<egui::Pos2> = (0..=24)
            .map(|i| {
                let a = start + (i as f32 / 24.0) * 4.4;
                c + Vec2::new(a.cos() * 9.0, a.sin() * 9.0)
            })
            .collect();
        painter.add(egui::Shape::line(pts, Stroke::new(2.4, fg)));
        let end = c + Vec2::new(end_a.cos() * 9.0, end_a.sin() * 9.0);
        let tangent = Vec2::new(-end_a.sin(), end_a.cos());
        let radial = Vec2::new(end_a.cos(), end_a.sin());
        let tip = end + tangent * 5.0;
        let base = end - tangent * 1.5;
        painter.add(egui::Shape::convex_polygon(
            vec![tip, base + radial * 4.4, base - radial * 4.4],
            fg,
            Stroke::NONE,
        ));
        resp
    }

    #[derive(Clone, Copy, PartialEq)]
    enum IconKind {
        Open,
        Hide,
        Exit,
    }

    /// Icon-only button: `width` x 40, brand-filled when `primary`.
    fn icon_button(
        ui: &mut egui::Ui,
        kind: IconKind,
        primary: bool,
        width: f32,
        phase: Option<f32>,
    ) -> egui::Response {
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(width, 40.0), egui::Sense::click());
        let painter = ui.painter();
        let fill = if primary {
            if resp.hovered() { BRAND_DARK } else { BRAND }
        } else if resp.hovered() {
            BRAND_LIGHT
        } else {
            PAPER_LIGHT
        };
        painter.rect_filled(rect, CornerRadius::same(10), fill);
        if !primary {
            painter.rect_stroke(
                rect,
                CornerRadius::same(10),
                Stroke::new(1.0, LINE),
                egui::StrokeKind::Inside,
            );
        }
        let fg = if primary {
            Color32::WHITE
        } else if matches!(kind, IconKind::Exit) {
            DANGER
        } else {
            INK
        };
        let c = rect.center();
        let _ = phase;
        match kind {
            IconKind::Open => {
                // External-link: box (open at top-right) + NE arrow.
                let box_pts = vec![
                    c + Vec2::new(-7.0, -2.0),
                    c + Vec2::new(-7.0, 7.0),
                    c + Vec2::new(7.0, 7.0),
                    c + Vec2::new(7.0, 1.0),
                ];
                painter.add(egui::Shape::line(box_pts, Stroke::new(2.0, fg)));
                painter.line_segment(
                    [c + Vec2::new(-1.0, 1.0), c + Vec2::new(7.0, -7.0)],
                    Stroke::new(2.0, fg),
                );
                painter.add(egui::Shape::line(
                    vec![
                        c + Vec2::new(1.0, -7.0),
                        c + Vec2::new(7.0, -7.0),
                        c + Vec2::new(7.0, -1.0),
                    ],
                    Stroke::new(2.0, fg),
                ));
            }
            IconKind::Hide => {
                // Chevron-down.
                painter.add(egui::Shape::line(
                    vec![
                        c + Vec2::new(-7.0, -3.0),
                        c + Vec2::new(0.0, 4.0),
                        c + Vec2::new(7.0, -3.0),
                    ],
                    Stroke::new(2.2, fg),
                ));
            }
            IconKind::Exit => {
                // Power symbol: arc with top gap + vertical stem.
                let start = -std::f32::consts::FRAC_PI_2 + 0.7;
                let pts: Vec<egui::Pos2> = (0..=20)
                    .map(|i| {
                        let a = start + (i as f32 / 20.0) * (std::f32::consts::TAU - 1.4);
                        c + Vec2::new(a.cos() * 8.0, a.sin() * 8.0)
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, Stroke::new(2.2, fg)));
                painter.line_segment(
                    [c + Vec2::new(0.0, -10.0), c + Vec2::new(0.0, -2.0)],
                    Stroke::new(2.2, fg),
                );
            }
        }
        let label = match kind {
            IconKind::Open => "Open ReconMint",
            IconKind::Hide => "Hide",
            IconKind::Exit => "Exit ReconBridge",
        };
        resp.on_hover_text(label)
    }

    fn mark(ui: &mut egui::Ui, state: Mark) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::hover());
        let painter = ui.painter();
        let c = rect.center();
        match state {
            Mark::Ok => {
                painter.circle_filled(c, 11.0, SUCCESS);
                // Drawn check (the default font lacks a checkmark glyph).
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
                // Danger circle with drawn X.
                painter.circle_filled(c, 11.0, DANGER);
                for (a, b) in [
                    (Vec2::new(-3.5, -3.5), Vec2::new(3.5, 3.5)),
                    (Vec2::new(-3.5, 3.5), Vec2::new(3.5, -3.5)),
                ] {
                    painter.line_segment([c + a, c + b], Stroke::new(2.0, Color32::WHITE));
                }
            }
            Mark::Pending => {
                // Rotating arc spinner on a faint track.
                painter.circle_stroke(c, 9.0, Stroke::new(2.0, LINE));
                let t = ui.ctx().input(|i| i.time);
                let start = t * 4.0;
                let pts: Vec<egui::Pos2> = (0..=10)
                    .map(|i| {
                        let a = start + (i as f64 / 10.0) * 4.2;
                        c + Vec2::new(a.cos() as f32 * 9.0, a.sin() as f32 * 9.0)
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, Stroke::new(2.5, BRAND)));
            }
            Mark::Idle => {
                painter.circle_filled(c, 11.0, PAPER_DEEP);
                painter.circle_filled(c, 4.0, MUTED);
            }
        }
    }

    fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
    }

    /// Semicircle gauge (Samsung-style) with the big status word centred.
    /// Connected: full gradient arc with hollow endpoint dots.
    /// Connecting: partial gradient arc, trail dots + knob at the head,
    /// small rotating spinner above the word.
    /// Disconnected: full red arc with a warning triangle above the word.
    fn gauge(
        ui: &mut egui::Ui,
        fraction: f32,
        c1: Color32,
        c2: Color32,
        word: &str,
        sub: &str,
        kind: GaugeKind,
    ) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 132.0), egui::Sense::hover());
        let painter = ui.painter();
        // Arc baseline sits 86px from the top of the allocation; word sits
        // inside the arc just above the baseline, subtext just below it
        // (matching the reference: endpoint dots level with the word).
        let center = egui::Pos2::new(rect.center().x, rect.top() + 86.0);
        let radius = (width / 2.0 - 14.0).min(56.0).max(36.0);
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
        match kind {
            GaugeKind::Connected => {
                for end in [pt(0.0), pt(1.0)] {
                    painter.circle_filled(end, 7.0, Color32::WHITE);
                    painter.circle_stroke(end, 7.0, Stroke::new(2.5, SUCCESS));
                }
            }
            GaugeKind::Connecting => {
                // Trail dots behind the head + white knob with coloured ring.
                for i in 1..=6u32 {
                    let t = fraction - (i as f32) * 0.035;
                    if t <= 0.0 {
                        break;
                    }
                    let alpha = (200u8).saturating_sub((i as u8) * 28);
                    let c = lerp_color(c1, c2, t);
                    painter.circle_filled(
                        pt(t),
                        4.5 - (i as f32) * 0.4,
                        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha),
                    );
                }
                let head = pt(fraction);
                painter.circle_filled(head, 8.0, Color32::WHITE);
                painter.circle_stroke(head, 8.0, Stroke::new(3.0, c2));
                // Small rotating spinner above the word.
                let sc = center + Vec2::new(0.0, -42.0);
                let t = ui.ctx().input(|i| i.time);
                let start = t * 4.5;
                let pts: Vec<egui::Pos2> = (0..=12)
                    .map(|i| {
                        let a = start + (i as f64 / 12.0) * 4.2;
                        sc + Vec2::new(a.cos() as f32 * 9.0, a.sin() as f32 * 9.0)
                    })
                    .collect();
                painter.circle_stroke(sc, 9.0, Stroke::new(2.0, LINE));
                painter.add(egui::Shape::line(pts, Stroke::new(2.5, BRAND_MID)));
            }
            GaugeKind::Disconnected => {
                // Warning triangle above the word.
                let tc = center + Vec2::new(0.0, -38.0);
                let tri = [
                    tc + Vec2::new(0.0, -11.0),
                    tc + Vec2::new(10.0, 8.0),
                    tc + Vec2::new(-10.0, 8.0),
                    tc + Vec2::new(0.0, -11.0),
                ];
                painter.add(egui::Shape::line(tri.to_vec(), Stroke::new(2.5, RED_ARC)));
                painter.text(
                    tc + Vec2::new(0.0, 2.0),
                    egui::Align2::CENTER_CENTER,
                    "!",
                    egui::FontId::proportional(13.0),
                    RED_ARC,
                );
            }
        }
        let word_y = match kind {
            GaugeKind::Connected => -16.0,
            GaugeKind::Connecting => -18.0,
            GaugeKind::Disconnected => -14.0,
        };
        // Fit the word inside the arc: shrink the font until its measured
        // width fits the chord at the top of the glyphs (no overlap).
        let mut word_size: f32 = match kind {
            GaugeKind::Connected => 20.0,
            GaugeKind::Connecting => 19.0,
            GaugeKind::Disconnected => 18.0,
        };
        loop {
            let top_dy = (word_y - word_size * 0.4).abs();
            let half_chord = (radius * radius - top_dy * top_dy).max(100.0).sqrt();
            let max_w = half_chord * 2.0 - 10.0;
            let galley = painter.layout_no_wrap(
                word.to_string(),
                egui::FontId::proportional(word_size),
                Color32::TRANSPARENT,
            );
            if galley.rect.width() <= max_w || word_size <= 11.0 {
                break;
            }
            word_size -= 1.0;
        }
        painter.text(
            center + Vec2::new(0.0, word_y),
            egui::Align2::CENTER_CENTER,
            word,
            egui::FontId::proportional(word_size),
            INK,
        );
        // Subtext: shrink to fit the allocation width.
        let mut sub_size: f32 = 11.5;
        loop {
            let galley = painter.layout_no_wrap(
                sub.to_string(),
                egui::FontId::proportional(sub_size),
                Color32::TRANSPARENT,
            );
            if galley.rect.width() <= width - 16.0 || sub_size <= 9.0 {
                break;
            }
            sub_size -= 0.5;
        }
        painter.text(
            center + Vec2::new(0.0, word_y + 32.0),
            egui::Align2::CENTER_CENTER,
            sub,
            egui::FontId::proportional(sub_size),
            MUTED,
        );
    }

    fn pill(ui: &mut egui::Ui, ok: Option<bool>, label: &str) {
        let (fill, fg) = match ok {
            Some(true) => (BRAND_LIGHT, BRAND_DARK),
            Some(false) => (MARIGOLD_LIGHT, MARIGOLD_DARK),
            None => (SLATE_BG, SLATE_TEXT),
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(7.0, 7.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.5, fg);
                    ui.label(RichText::new(label).size(11.5).strong().color(fg));
                });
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
            Mark::Bad => DANGER,
            Mark::Pending => MARIGOLD_DARK,
            Mark::Idle => MUTED,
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
        /// Fully transparent clear colour so the flyout's rounded corners
        /// show the desktop instead of black.
        fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
            [0.0, 0.0, 0.0, 0.0]
        }

        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            let status = current_status();
            let refreshing = self
                .refresh_started
                .is_some_and(|t| t.elapsed() < Duration::from_millis(900));
            ctx.request_repaint_after(Duration::from_millis(
                if matches!(status, TrayStatus::Unknown) || refreshing {
                    50
                } else {
                    400
                },
            ));
            self.apply_status_to_tray(&status);
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.control.hide();
            }

            // Company NAMES are deliberately not shown in the panel (privacy:
            // shoulder-surfing / screenshot sharing). Counts only.
            let (names, connected) = match &status {
                TrayStatus::Connected { names, .. } => (names.clone(), true),
                _ => (Vec::new(), false),
            };

            let mut measured_h: f32 = 0.0;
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
                        .inner_margin(Margin::same(14)),
                )
                .show(ctx, |ui| {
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
                    let (frac, gc1, gc2, hero_word, hero_sub, kind) = match &status {
                        TrayStatus::Connected { .. } => (
                            1.0f32,
                            BRAND,
                            SUCCESS,
                            "Connected".to_string(),
                            if names.is_empty() {
                                "Port 9000 is open — no company reported yet".to_string()
                            } else {
                                format!(
                                    "Port 9000 is open · {} compan{} loaded",
                                    names.len(),
                                    if names.len() == 1 { "y" } else { "ies" }
                                )
                            },
                            GaugeKind::Connected,
                        ),
                        TrayStatus::Disconnected => (
                            1.0f32,
                            RED_ARC,
                            DANGER,
                            "Disconnected".to_string(),
                            if !self.info.installed {
                                "TallyPrime not found · Port 9000 closed".to_string()
                            } else if !self.info.running {
                                "TallyPrime not running · Port 9000 closed".to_string()
                            } else {
                                "Port 9000 closed — enable the HTTP server".to_string()
                            },
                            GaugeKind::Disconnected,
                        ),
                        TrayStatus::Unknown => (
                            0.62f32,
                            BRAND_MID,
                            MARIGOLD,
                            "Connecting…".to_string(),
                            "Verifying Port 9000 · checking TallyPrime…".to_string(),
                            GaugeKind::Connecting,
                        ),
                    };
                    egui::Frame::new()
                        .fill(PAPER_LIGHT)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(CornerRadius::same(16))
                        .inner_margin(Margin::symmetric(14, 10))
                        .shadow(egui::Shadow {
                            offset: [0, 3],
                            blur: 12,
                            spread: 0,
                            color: Color32::from_black_alpha(18),
                        })
                        .show(ui, |ui| {
                            gauge(ui, frac, gc1, gc2, &hero_word, &hero_sub, kind);
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                match &status {
                                    TrayStatus::Connected { .. } => {
                                        pill(ui, Some(true), "Found");
                                        pill(ui, Some(true), "Running");
                                        pill(ui, Some(true), "Port 9000 open");
                                    }
                                    TrayStatus::Disconnected => {
                                        pill(ui, Some(self.info.installed), if self.info.installed { "Found" } else { "Not found" });
                                        pill(ui, Some(self.info.running), if self.info.running { "Running" } else if self.info.installed { "Stopped" } else { "Not running" });
                                        pill(ui, Some(false), "Port 9000 closed");
                                    }
                                    TrayStatus::Unknown => {
                                        pill(ui, None, "Checking…");
                                        pill(ui, None, "Verifying…");
                                        pill(ui, None, "Scanning Port 9000");
                                    }
                                }
                            });
                        });
                    ui.add_space(14.0);

                    // Three-step checklist: found → running → port 9000 open.
                    egui::Frame::new()
                        .fill(PAPER_LIGHT)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 10))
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
                                // A reachable port means Tally is running
                                // somewhere answering — don't contradict the
                                // Connected hero with the local process check.
                                if connected || self.info.running {
                                    Mark::Ok
                                } else if self.info.installed {
                                    Mark::Bad
                                } else {
                                    Mark::Idle
                                },
                                "2 · TallyPrime running",
                                if connected || self.info.running {
                                    "TallyPrime is open"
                                } else if self.info.installed {
                                    "TallyPrime is not open or running"
                                } else {
                                    "Open TallyPrime when you want to push"
                                },
                                if connected || self.info.running {
                                    "Running"
                                } else if self.info.installed {
                                    "Stopped"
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
                                        TrayStatus::Unknown => Mark::Idle,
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
                            row(
                                ui,
                                "DEVICE",
                                &format!(
                                    "{} · {}",
                                    self.info.device_name,
                                    if connected {
                                        "paired"
                                    } else if matches!(status, TrayStatus::Unknown) {
                                        "checking…"
                                    } else {
                                        "disconnected"
                                    }
                                ),
                            );
                            if matches!(status, TrayStatus::Disconnected) {
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let (rect, _) = ui.allocate_exact_size(
                                        Vec2::new(16.0, 16.0),
                                        egui::Sense::hover(),
                                    );
                                    let p = ui.painter();
                                    let c = rect.center();
                                    p.add(egui::Shape::line(
                                        vec![
                                            c + Vec2::new(0.0, -7.0),
                                            c + Vec2::new(7.0, 6.0),
                                            c + Vec2::new(-7.0, 6.0),
                                            c + Vec2::new(0.0, -7.0),
                                        ],
                                        Stroke::new(1.8, MARIGOLD_DARK),
                                    ));
                                    p.text(
                                        c + Vec2::new(0.0, 1.0),
                                        egui::Align2::CENTER_CENTER,
                                        "!",
                                        egui::FontId::proportional(9.0),
                                        MARIGOLD_DARK,
                                    );
                                    ui.label(
                                        RichText::new(if self.info.installed {
                                            "Please open TallyPrime and ensure Port 9000 is enabled."
                                        } else {
                                            "Please install TallyPrime, then enable Port 9000."
                                        })
                                        .size(12.0)
                                        .color(INK),
                                    );
                                });
                            }
                        });
                    ui.add_space(10.0);

                    if matches!(status, TrayStatus::Disconnected) && self.show_steps {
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
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.label(RichText::new("Enable port 9000:").size(12.5).strong().color(INK));
                                ui.add_space(3.0);
                                for (i, step) in steps.iter().enumerate() {
                                    ui.label(RichText::new(format!("{}. {}", i + 1, step)).size(11.5).color(INK));
                                }
                            });
                        ui.add_space(10.0);
                    }

                    // Actions: one line — primary (flex) + refresh + hide + exit icons.
                    let full_w = ui.available_width();
                    let refresh_phase = self
                        .refresh_started
                        .and_then(|t| {
                            let e = t.elapsed();
                            (e < Duration::from_millis(900)).then_some(e.as_secs_f32() * 10.0)
                        });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        match &status {
                            TrayStatus::Unknown => {
                                let b = Button::new(RichText::new("Connecting…").size(13.5).strong().color(Color32::WHITE))
                                    .fill(BRAND)
                                    .min_size(Vec2::new(full_w - 100.0, 40.0))
                                    .corner_radius(CornerRadius::same(10));
                                ui.add(b);
                            }
                            TrayStatus::Connected { .. } => {
                                if icon_button(ui, IconKind::Open, true, full_w - 150.0, None)
                                    .clicked()
                                {
                                    let url = format!("{}/connect", self.info.api_base.trim_end_matches('/'));
                                    let _ = crate::pairing::open_browser(&url);
                                }
                            }
                            TrayStatus::Disconnected => {
                                let retry = Button::new(RichText::new("Retry Connection").size(13.5).strong().color(Color32::WHITE))
                                    .fill(BRAND)
                                    .min_size(Vec2::new(full_w - 150.0, 40.0))
                                    .corner_radius(CornerRadius::same(10));
                                if ui.add(retry).clicked() {
                                    self.refresh_started = Some(std::time::Instant::now());
                                    (self.on_refresh)();
                                }
                            }
                        }
                        if !matches!(status, TrayStatus::Unknown)
                            && refresh_button(ui, refresh_phase)
                                .on_hover_text("Check again")
                                .clicked()
                        {
                            self.refresh_started = Some(std::time::Instant::now());
                            (self.on_refresh)();
                        }
                        if icon_button(ui, IconKind::Hide, false, 42.0, None).clicked() {
                            self.control.hide();
                        }
                        if icon_button(ui, IconKind::Exit, false, 42.0, None).clicked() {
                            std::process::exit(0);
                        }
                    });
                    if matches!(status, TrayStatus::Disconnected) {
                        ui.add_space(8.0);
                        let trouble = Button::new(
                            RichText::new(if self.show_steps { "Hide steps" } else { "Troubleshoot" })
                                .size(13.5)
                                .color(MARIGOLD_DARK),
                        )
                        .fill(PAPER_LIGHT)
                        .stroke(Stroke::new(1.0, MARIGOLD))
                        .min_size(Vec2::new(full_w, 38.0))
                        .corner_radius(CornerRadius::same(10));
                        if ui.add(trouble).clicked() {
                            self.show_steps = !self.show_steps;
                        }
                    }
                    ui.add_space(10.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        // Mini shield-check (DPDP trust mark).
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(14.0, 16.0),
                            egui::Sense::hover(),
                        );
                        let p = ui.painter();
                        let c = rect.center();
                        p.add(egui::Shape::line(
                            vec![
                                c + Vec2::new(-6.0, -6.0),
                                c + Vec2::new(6.0, -6.0),
                                c + Vec2::new(6.0, 1.0),
                                c + Vec2::new(0.0, 7.0),
                                c + Vec2::new(-6.0, 1.0),
                                c + Vec2::new(-6.0, -6.0),
                            ],
                            Stroke::new(1.6, BRAND),
                        ));
                        p.line_segment(
                            [c + Vec2::new(-3.0, 0.0), c + Vec2::new(-1.0, 2.5)],
                            Stroke::new(1.6, BRAND),
                        );
                        p.line_segment(
                            [c + Vec2::new(-1.0, 2.5), c + Vec2::new(3.5, -2.5)],
                            Stroke::new(1.6, BRAND),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "v{} · DPDP-aware: Tally data stays on this PC — only push results (counts & errors) are sent to ReconMint.",
                                    self.info.app_version
                                ))
                                .size(11.0)
                                .color(MUTED),
                            )
                            .wrap(),
                        );
                    });
                    measured_h = ui.min_rect().height();
                });
            // Auto-size to measured content (capped by work area): no
            // wasted space at the bottom, no scrolling, no clipping.
            if measured_h > 0.0 {
                let (cx, cy) = self
                    .control
                    .tray_rect
                    .lock()
                    .ok()
                    .and_then(|g| *g)
                    .map(|(l, t, r, b)| ((l + r) / 2, (t + b) / 2))
                    .unwrap_or((0, 0));
                let work = work_area_at(cx, cy);
                let scale = ctx.pixels_per_point();
                let max_h = ((work.3 - work.1) as f32 / scale) - 16.0;
                let desired_h = (measured_h + 30.0).min(max_h).max(480.0);
                if (desired_h - self.last_h).abs() > 2.0 {
                    self.last_h = desired_h;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                        PANEL_W,
                        desired_h,
                    )));
                    if self
                        .control
                        .shown
                        .load(std::sync::atomic::Ordering::SeqCst)
                    {
                        self.control.show();
                    }
                }
            }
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
        let control = Arc::new(TrayControl {
            hwnd: std::sync::Mutex::new(0),
            shown: std::sync::atomic::AtomicBool::new(false),
            shown_at: std::sync::Mutex::new(None),
            tray_rect: std::sync::Mutex::new(None),
            connect_url: format!("{}/connect", info.api_base.trim_end_matches('/')),
            status_id: status_item.id().clone(),
            open_id: open_item.id().clone(),
            quit_id: quit_item.id().clone(),
            show_on_start,
        });
        {
            let c = control.clone();
            std::thread::spawn(move || tray_event_thread(c));
        }
        let mut app = TrayApp {
            info,
            on_refresh: Arc::new(on_refresh),
            header_tex: None,
            control,
            tray: Some(tray),
            last_status: initial,
            show_steps: false,
            last_h: PANEL_H,
            refresh_started: None,
        };

        let (init_x, init_y) = {
            let (cur_x, cur_y) = cursor_pos();
            let work = work_area_at(cur_x, cur_y);
            #[allow(non_snake_case)]
            mod dpi_ffi {
                extern "system" {
                    pub fn GetDpiForSystem() -> u32;
                }
            }
            let scale = (unsafe { dpi_ffi::GetDpiForSystem() } as f64) / 96.0;
            let scale = if scale > 0.0 { scale } else { 1.0 };
            (
                (work.2 as f64 / scale - PANEL_W as f64 - 10.0 / scale) as f32,
                (work.3 as f64 / scale - PANEL_H as f64 - 10.0 / scale) as f32,
            )
        };
        let options = eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_inner_size([PANEL_W, PANEL_H])
                .with_resizable(false)
                .with_decorations(false)
                .with_transparent(true)
                .with_window_level(egui::WindowLevel::AlwaysOnTop)
                .with_position(egui::Pos2::new(init_x, init_y))
                // Created hidden (egui may stop pumping frames for hidden
                // windows, but the tray thread owns real visibility via
                // Win32 and egui resumes when shown). The window therefore
                // never flashes at a default position: its first appearance
                // is the anchored click-show position.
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
                style.spacing.item_spacing = Vec2::new(8.0, 4.0);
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
            let i = ((24 * w + 24) * 4) as usize;
            <[u8; 4]>::try_from(&rgba[i..i + 4]).unwrap()
        };
        assert_eq!(
            centre(TrayStatus::Connected { names: vec!["Co".into()], active: "Co".into() }),
            [6, 118, 71, 255]
        );
        assert_eq!(centre(TrayStatus::Disconnected), [217, 45, 32, 255]);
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
