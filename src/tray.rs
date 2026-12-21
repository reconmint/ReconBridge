//! System-tray (notification area) mode for `ReconBridge run`.
//!
//! The job loop runs on a worker thread; the main thread owns the tray icon
//! and its menu. Hiding/showing the console window is a thin Win32 wrapper.
//! On non-Windows platforms `run_tray` errors so callers fall back to the
//! plain blocking console loop.

use anyhow::Result;

/// Brand gradient (Light Website Edition): emerald #059669 -> teal #0D9488.
const BRAND_TOP: [u8; 3] = [5, 150, 105];
const BRAND_BOTTOM: [u8; 3] = [13, 148, 136];

/// Connection status shown as the tray icon's corner dot + tooltip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayStatus {
    Unknown,
    Connected { companies: usize },
    Disconnected,
}

static STATUS: std::sync::OnceLock<std::sync::Mutex<TrayStatus>> =
    std::sync::OnceLock::new();

fn status_cell() -> &'static std::sync::Mutex<TrayStatus> {
    STATUS.get_or_init(|| std::sync::Mutex::new(TrayStatus::Unknown))
}

/// Called from the heartbeat loop whenever Tally reachability changes.
pub fn set_status(reachable: bool, companies: usize) {
    let next = if reachable {
        TrayStatus::Connected { companies }
    } else {
        TrayStatus::Disconnected
    };
    if let Ok(mut guard) = status_cell().lock() {
        *guard = next;
    }
}

pub fn current_status() -> TrayStatus {
    status_cell().lock().map(|g| *g).unwrap_or(TrayStatus::Unknown)
}

pub fn tooltip_for(status: TrayStatus) -> String {
    match status {
        TrayStatus::Connected { companies } => format!(
            "ReconBridge — TallyPrime connected ({companies} compan{})",
            if companies == 1 { "y" } else { "ies" }
        ),
        TrayStatus::Disconnected => {
            "ReconBridge — TallyPrime not connected (check port 9000 setup)".to_string()
        }
        TrayStatus::Unknown => "ReconBridge — checking TallyPrime…".to_string(),
    }
}

/// 32x32 RGBA tray icon: brand-gradient shield with a white check, plus a
/// status dot at the bottom-right (green connected / amber disconnected /
/// grey unknown). `make_icon_rgba()` is the default (unknown/grey dot).
pub fn make_icon_rgba() -> (Vec<u8>, u32, u32) {
    make_icon_rgba_for(TrayStatus::Unknown)
}

pub fn make_icon_rgba_for(status: TrayStatus) -> (Vec<u8>, u32, u32) {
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
        let half = if y <= 14 {
            10
        } else {
            10 - (y - 14) * 10 / 14
        };
        let t = (y - 4) as f32 / 24.0;
        let c = [
            (BRAND_TOP[0] as f32 + (BRAND_BOTTOM[0] as f32 - BRAND_TOP[0] as f32) * t).round()
                as u8,
            (BRAND_TOP[1] as f32 + (BRAND_BOTTOM[1] as f32 - BRAND_TOP[1] as f32) * t).round()
                as u8,
            (BRAND_TOP[2] as f32 + (BRAND_BOTTOM[2] as f32 - BRAND_TOP[2] as f32) * t).round()
                as u8,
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
    // Status dot: filled circle centred (25,25), radius 4, white ring.
    let dot = match status {
        TrayStatus::Connected { .. } => [34u8, 197, 94, 255], // green-500
        TrayStatus::Disconnected => [245, 158, 11, 255],      // amber-500
        TrayStatus::Unknown => [148, 163, 184, 255],          // slate-400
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

/// Show or hide this process's console window (Windows; no-op elsewhere).
pub fn set_console_visible(visible: bool) {
    #[cfg(windows)]
    {
        // Minimal Win32 FFI declared locally to avoid a windows-sys feature maze.
        #[allow(non_snake_case)]
        mod ffi {
            use std::ffi::c_void;
            pub type HWND = *mut c_void;
            extern "system" {
                pub fn GetConsoleWindow() -> HWND;
                pub fn ShowWindow(hwnd: HWND, n_cmd_show: i32) -> i32;
                pub fn SetForegroundWindow(hwnd: HWND) -> i32;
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

/// Run the tray icon + menu on the current (main) thread until Exit.
/// `on_status` is invoked when the user picks **Status** from the menu.
#[cfg(windows)]
pub fn run_tray<F>(api_base: String, on_status: F) -> Result<()>
where
    F: Fn() + Send + Sync + 'static,
{
    use tao::event::Event;
    use tao::event_loop::{ControlFlow, EventLoop};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};

    let event_loop = EventLoop::new();

    let menu = Menu::new();
    let status_item = MenuItem::new("Status", true, None);
    let open_item = MenuItem::new("Open ReconMint page", true, None);
    let quit_item = MenuItem::new("Exit ReconBridge", true, None);
    menu.append(&status_item)?;
    menu.append(&open_item)?;
    menu.append(&quit_item)?;

    let initial = current_status();
    let (rgba, w, h) = make_icon_rgba_for(initial);
    let icon = Icon::from_rgba(rgba, w, h)?;
    let mut tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(tooltip_for(initial))
        .with_icon(icon)
        .build()?;
    let mut last_status = initial;

    let connect_url = format!("{}/connect", api_base.trim_end_matches('/'));
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Poll;
        if let Event::MainEventsCleared = event {
            // Reflect live TallyPrime connectivity in the tray icon + tooltip.
            let status = current_status();
            if status != last_status {
                last_status = status;
                let _ = tray.set_tooltip(Some(tooltip_for(status)));
                let (rgba, w, h) = make_icon_rgba_for(status);
                if let Ok(icon) = Icon::from_rgba(rgba, w, h) {
                    let _ = tray.set_icon(Some(icon));
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == quit_item.id() {
                    std::process::exit(0);
                } else if ev.id == open_item.id() {
                    let _ = crate::pairing::open_browser(&connect_url);
                } else if ev.id == status_item.id() {
                    set_console_visible(true);
                    on_status();
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } = ev
                {
                    set_console_visible(true);
                }
            }
        }
    });
}

#[cfg(not(windows))]
pub fn run_tray<F>(_api_base: String, _on_status: F) -> Result<()>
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
        // Outside the shield is transparent; top edge is brand emerald
        // (#059669), the shield point is brand teal (#0D9488), check is white.
        assert_eq!(at(0, 0)[3], 0);
        assert_eq!(at(2, 16)[3], 0);
        assert_eq!(at(16, 4), [5, 150, 105, 255]);
        assert_eq!(at(16, 28), [13, 148, 136, 255]);
        assert_eq!(at(20, 14), [255, 255, 255, 255]);
    }

    #[test]
    fn status_dot_colours_match_connection_state() {
        let centre = |status: TrayStatus| {
            let (rgba, w, _) = make_icon_rgba_for(status);
            let i = ((25 * w + 25) * 4) as usize;
            <[u8; 4]>::try_from(&rgba[i..i + 4]).unwrap()
        };
        assert_eq!(centre(TrayStatus::Connected { companies: 1 }), [34, 197, 94, 255]);
        assert_eq!(centre(TrayStatus::Disconnected), [245, 158, 11, 255]);
        assert_eq!(centre(TrayStatus::Unknown), [148, 163, 184, 255]);
    }

    #[test]
    fn tooltip_describes_status() {
        assert!(tooltip_for(TrayStatus::Connected { companies: 2 }).contains("connected (2 companies)"));
        assert!(tooltip_for(TrayStatus::Connected { companies: 1 }).contains("(1 company)"));
        assert!(tooltip_for(TrayStatus::Disconnected).contains("not connected"));
        assert!(tooltip_for(TrayStatus::Unknown).contains("checking"));
    }
}
