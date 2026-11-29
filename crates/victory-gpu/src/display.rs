//! Display mode enumeration, Windowed/Borderless/Exclusive-Fullscreen switching,
//! and 15-second safety revert state machine.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_MODE_DESC, DXGI_RATIONAL};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, GWL_STYLE, GetWindowLongW, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPos, WS_OVERLAPPEDWINDOW, WS_POPUP,
    WS_VISIBLE,
};

use crate::settings::DisplayMode;

pub(crate) const REVERT_TIMEOUT: Duration = Duration::from_secs(15);

/// A supported monitor resolution and its available refresh rates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayModeInfo {
    pub width: u32,
    pub height: u32,
    pub refresh_rates: Vec<u32>,
}

impl DisplayModeInfo {
    pub(crate) fn label(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }
}

/// Enumerates all supported monitor modes (`>= 1280x720`, including ultrawide
/// and 4K) and returns `(sorted_modes, native_desktop_size)`.
pub(crate) fn enumerate_modes() -> (Vec<DisplayModeInfo>, (u32, u32)) {
    let mut map: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
    let mut native = (1920u32, 1080u32);
    let mut native_hz = 60u32;

    // SAFETY: zeroed DEVMODEW with dmSize initialized is valid for EnumDisplaySettingsW.
    unsafe {
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm).as_bool()
            && dm.dmPelsWidth >= 640
            && dm.dmPelsHeight >= 360
        {
            native = (dm.dmPelsWidth, dm.dmPelsHeight);
            if dm.dmDisplayFrequency > 1 {
                native_hz = dm.dmDisplayFrequency;
            }
            map.entry(native).or_default().push(native_hz);
        }

        let mut index = 0u32;
        loop {
            let mut mode = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if !EnumDisplaySettingsW(
                None,
                windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(index),
                &mut mode,
            )
            .as_bool()
            {
                break;
            }
            index = index.saturating_add(1);
            if mode.dmPelsWidth >= 1280 && mode.dmPelsHeight >= 720 {
                let hz = if mode.dmDisplayFrequency > 1 {
                    mode.dmDisplayFrequency
                } else {
                    60
                };
                let entry = map.entry((mode.dmPelsWidth, mode.dmPelsHeight)).or_default();
                if !entry.contains(&hz) {
                    entry.push(hz);
                }
            }
            if index > 4096 {
                break;
            }
        }
    }

    // Ensure native desktop resolution is always present.
    let native_rates = map.entry(native).or_default();
    if !native_rates.contains(&native_hz) {
        native_rates.push(native_hz);
    }

    let mut modes: Vec<DisplayModeInfo> = map
        .into_iter()
        .map(|((width, height), mut refresh_rates)| {
            refresh_rates.sort_unstable();
            refresh_rates.dedup();
            DisplayModeInfo {
                width,
                height,
                refresh_rates,
            }
        })
        .collect();

    modes.sort_by_key(|m| (u64::from(m.width) * u64::from(m.height), m.width));
    (modes, native)
}

/// Snapshot of display settings for 15-second safety revert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DisplaySnapshot {
    pub mode: DisplayMode,
    pub output_width: u32,
    pub output_height: u32,
    pub refresh_rate_hz: u32,
}

/// Active 15-second confirmation countdown after changing resolution or display mode.
#[derive(Debug, Clone)]
pub(crate) struct RevertState {
    pub previous: DisplaySnapshot,
    pub started: Instant,
}

impl RevertState {
    pub(crate) fn new(previous: DisplaySnapshot) -> Self {
        Self {
            previous,
            started: Instant::now(),
        }
    }

    pub(crate) fn remaining_secs(&self) -> f32 {
        let elapsed = self.started.elapsed();
        if elapsed >= REVERT_TIMEOUT {
            0.0
        } else {
            (REVERT_TIMEOUT - elapsed).as_secs_f32()
        }
    }

    pub(crate) fn is_expired(&self) -> bool {
        self.started.elapsed() >= REVERT_TIMEOUT
    }
}

/// Applies display mode, output resolution, and refresh rate to `(HWND, IDXGISwapChain3)`.
pub(crate) struct DisplayController {
    pub modes: Vec<DisplayModeInfo>,
    pub native_size: (u32, u32),
    pub active_mode: DisplayMode,
    pub active_output: (u32, u32),
    pub active_refresh_hz: u32,
}

impl DisplayController {
    pub(crate) fn new(initial_output: (u32, u32)) -> Self {
        let (modes, native_size) = enumerate_modes();
        let default_hz = modes
            .iter()
            .find(|m| (m.width, m.height) == native_size)
            .and_then(|m| m.refresh_rates.last().copied())
            .unwrap_or(60);
        Self {
            modes,
            native_size,
            active_mode: DisplayMode::Windowed,
            active_output: initial_output,
            active_refresh_hz: default_hz,
        }
    }

    /// Resolves `(0, 0)` auto-resolution and `0` auto-refresh to concrete values.
    pub(crate) fn resolve_target(
        &self,
        req_w: u32,
        req_h: u32,
        req_hz: u32,
    ) -> ((u32, u32), u32) {
        let size = if req_w == 0 || req_h == 0 {
            self.native_size
        } else {
            (req_w, req_h)
        };
        let hz = if req_hz == 0 {
            self.modes
                .iter()
                .find(|m| (m.width, m.height) == size)
                .and_then(|m| m.refresh_rates.last().copied())
                .unwrap_or(60)
        } else {
            req_hz
        };
        (size, hz)
    }

    /// Applies display mode, window style/bounds, and swapchain fullscreen state.
    /// Returns the concrete target `(width, height)` for swapchain buffers.
    pub(crate) fn apply(
        &mut self,
        hwnd: HWND,
        swap_chain: &IDXGISwapChain3,
        format: DXGI_FORMAT,
        mode: DisplayMode,
        req_w: u32,
        req_h: u32,
        req_hz: u32,
    ) -> (u32, u32) {
        let ((target_w, target_h), target_hz) = self.resolve_target(req_w, req_h, req_hz);
        // SAFETY: valid HWND and live swapchain; errors are logged and non-fatal.
        unsafe {
            match mode {
                DisplayMode::Windowed => {
                    if self.active_mode == DisplayMode::Fullscreen {
                        let _ = swap_chain.SetFullscreenState(false, None);
                    }
                    let style = (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as i32;
                    if GetWindowLongW(hwnd, GWL_STYLE) != style {
                        SetWindowLongW(hwnd, GWL_STYLE, style);
                    }
                    let mut rect = RECT {
                        left: 0,
                        top: 0,
                        right: target_w as i32,
                        bottom: target_h as i32,
                    };
                    let _ = AdjustWindowRect(&mut rect, WS_OVERLAPPEDWINDOW, false);
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        64,
                        48,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
                    );
                }
                DisplayMode::Borderless => {
                    if self.active_mode == DisplayMode::Fullscreen {
                        let _ = swap_chain.SetFullscreenState(false, None);
                    }
                    let style = (WS_POPUP | WS_VISIBLE).0 as i32;
                    if GetWindowLongW(hwnd, GWL_STYLE) != style {
                        SetWindowLongW(hwnd, GWL_STYLE, style);
                    }
                    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let (x, y, w, h) = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        let r = info.rcMonitor;
                        (r.left, r.top, r.right - r.left, r.bottom - r.top)
                    } else {
                        (0, 0, target_w as i32, target_h as i32)
                    };
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        x,
                        y,
                        w,
                        h,
                        SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
                    );
                }
                DisplayMode::Fullscreen => {
                    let desc = DXGI_MODE_DESC {
                        Width: target_w,
                        Height: target_h,
                        RefreshRate: DXGI_RATIONAL {
                            Numerator: target_hz,
                            Denominator: 1,
                        },
                        Format: format,
                        ..Default::default()
                    };
                    let _ = swap_chain.ResizeTarget(&desc);
                    if let Err(err) = swap_chain.SetFullscreenState(true, None) {
                        tracing::warn!(%err, "exclusive fullscreen denied by DXGI; falling back");
                    }
                }
            }
        }
        self.active_mode = mode;
        self.active_output = (target_w, target_h);
        self.active_refresh_hz = target_hz;
        (target_w, target_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerate_modes_includes_native_and_is_sorted() {
        let (modes, native) = enumerate_modes();
        assert!(!modes.is_empty());
        assert!(modes.iter().any(|m| (m.width, m.height) == native));
        for pair in modes.windows(2) {
            let a = (u64::from(pair[0].width) * u64::from(pair[0].height), pair[0].width);
            let b = (u64::from(pair[1].width) * u64::from(pair[1].height), pair[1].width);
            assert!(a <= b);
        }
    }

    #[test]
    fn revert_state_counts_down_from_15s() {
        let snap = DisplaySnapshot {
            mode: DisplayMode::Windowed,
            output_width: 1920,
            output_height: 1080,
            refresh_rate_hz: 60,
        };
        let state = RevertState::new(snap);
        assert!(!state.is_expired());
        assert!(state.remaining_secs() <= 15.0 && state.remaining_secs() > 14.0);
    }
}
