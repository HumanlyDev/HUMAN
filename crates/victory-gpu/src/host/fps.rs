//! Modern frosted-glass top-left FPS & telemetry overlay, toggleable with F2.
//! Shares the exact visual language, colors, typography, and backdrop-blur
//! rendering of the Graphics & Display Settings Menu.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F2;

use super::Host;
use super::textbox::key_pressed;
use super::ui_renderer::{UiLayer, UiRenderer, UiTheme};

const EVERY: Duration = Duration::from_millis(500);
const WINDOW: Duration = Duration::from_secs(10);
const MAX_SAMPLES: usize = 2000;

const OVERLAY_W: u32 = 246;
const OVERLAY_H: u32 = 164;

static SHOWN: AtomicBool = AtomicBool::new(false);
static LIVE_FPS_X10: AtomicU32 = AtomicU32::new(0);
static LIVE_FT_X10: AtomicU32 = AtomicU32::new(0);

/// Returns `(fps, frame_time_ms)` updated continuously for the Settings Menu telemetry bar.
pub(super) fn live_metrics() -> (f32, f32) {
    (
        LIVE_FPS_X10.load(Ordering::Relaxed) as f32 / 10.0,
        LIVE_FT_X10.load(Ordering::Relaxed) as f32 / 10.0,
    )
}

fn toggled() -> bool {
    static DOWN: AtomicBool = AtomicBool::new(false);
    key_pressed(VK_F2, &DOWN)
}

fn system_times() -> Option<(u64, u64, u64)> {
    let ft = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    // SAFETY: three valid out pointers.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    (ok != 0).then(|| (ft(idle), ft(kernel), ft(user)))
}

fn cpu_load_pct(prev: &mut Option<(u64, u64, u64)>) -> f64 {
    let Some(now) = system_times() else {
        return 0.0;
    };
    let Some(old) = prev.replace(now) else {
        return 0.0;
    };
    let d_idle = now.0.saturating_sub(old.0);
    let d_total = now.1.saturating_sub(old.1) + now.2.saturating_sub(old.2);
    if d_total == 0 {
        0.0
    } else {
        (d_total.saturating_sub(d_idle) as f64 / d_total as f64 * 100.0).clamp(0.0, 100.0)
    }
}

fn avg_fps(samples: &VecDeque<(Instant, f64)>) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let total_ms: f64 = samples.iter().map(|(_, dt)| dt).sum();
    1000.0 * samples.len() as f64 / total_ms.max(0.001)
}

fn one_percent_low(samples: &VecDeque<(Instant, f64)>) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = samples.iter().map(|(_, dt)| *dt).collect();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let count = (sorted.len() / 100).max(1);
    let avg_worst_ms = sorted[..count].iter().sum::<f64>() / count as f64;
    1000.0 / avg_worst_ms.max(0.001)
}

/// Top-left frosted-glass FPS & telemetry overlay.
pub(super) struct FpsOverlay {
    interval_since: Instant,
    interval_frames: u32,
    last: Option<Instant>,
    samples: VecDeque<(Instant, f64)>,
    cpu_prev: Option<(u64, u64, u64)>,
    cur_fps: f64,
    avg: f64,
    low_fps: f64,
    cur_ms: f64,
    gpu_pct: u32,
    cpu_pct: f64,
    has_data: bool,
    last_settings_gen: u64,
    layer: UiLayer,
}

impl FpsOverlay {
    pub(super) fn new() -> Self {
        Self {
            interval_since: Instant::now(),
            interval_frames: 0,
            last: None,
            samples: VecDeque::with_capacity(MAX_SAMPLES),
            cpu_prev: system_times(),
            cur_fps: 0.0,
            avg: 0.0,
            low_fps: 0.0,
            cur_ms: 0.0,
            gpu_pct: 0,
            cpu_pct: 0.0,
            has_data: false,
            last_settings_gen: 0,
            layer: UiLayer::new(OVERLAY_W, OVERLAY_H),
        }
    }

    pub(super) fn is_visible(&self) -> bool {
        SHOWN.load(Ordering::Relaxed)
    }

    fn reset(&mut self, now: Instant) {
        self.interval_since = now;
        self.interval_frames = 0;
        self.last = None;
        self.samples.clear();
        self.cpu_prev = system_times();
        self.has_data = false;
    }

    /// Called once per presented frame.
    pub(super) fn frame(&mut self) {
        if toggled() {
            let now_shown = !SHOWN.fetch_xor(true, Ordering::Relaxed);
            if now_shown {
                self.reset(Instant::now());
            }
        }
        let now = Instant::now();
        let Some(prev) = self.last.replace(now) else {
            self.interval_since = now;
            return;
        };
        let dt_ms = (now - prev).as_secs_f64() * 1000.0;
        while let Some(&(t, _)) = self.samples.front() {
            if now.saturating_duration_since(t) > WINDOW || self.samples.len() >= MAX_SAMPLES {
                self.samples.pop_front();
            } else {
                break;
            }
        }
        self.samples.push_back((now, dt_ms));
        self.interval_frames += 1;

        let elapsed = now - self.interval_since;
        let settings_gen = crate::settings::generation();
        if self.has_data && elapsed < EVERY && settings_gen == self.last_settings_gen {
            return;
        }
        if elapsed >= EVERY || !self.has_data {
            let cur_ms = elapsed.as_secs_f64() * 1000.0 / f64::from(self.interval_frames.max(1));
            let cur_fps = 1000.0 / cur_ms.max(0.001);
            LIVE_FPS_X10.store((cur_fps * 10.0).round() as u32, Ordering::Relaxed);
            LIVE_FT_X10.store((cur_ms * 10.0).round() as u32, Ordering::Relaxed);

            if SHOWN.load(Ordering::Relaxed) {
                self.cur_ms = cur_ms;
                self.cur_fps = cur_fps;
                self.avg = avg_fps(&self.samples);
                self.low_fps = one_percent_low(&self.samples);
                self.gpu_pct = super::gpu_load_pct();
                self.cpu_pct = cpu_load_pct(&mut self.cpu_prev);
                self.has_data = true;
                self.interval_since = now;
                self.interval_frames = 0;
                self.last_settings_gen = settings_gen;
                self.paint();
            } else {
                self.interval_since = now;
                self.interval_frames = 0;
            }
        } else if SHOWN.load(Ordering::Relaxed) && settings_gen != self.last_settings_gen {
            self.last_settings_gen = settings_gen;
            self.paint();
        }
    }

    fn paint(&mut self) {
        let settings = crate::settings::current();
        let c = &mut self.layer.canvas;
        c.clear();

        let w = OVERLAY_W as i32;
        let h = OVERLAY_H as i32;
        c.fill_rounded_rect(0, 0, w, h, 10, UiTheme::BG_GLASS);
        c.stroke_rounded_rect(0, 0, w, h, 10, 1.0, UiTheme::BORDER_GLASS);

        // Header bar
        c.fill_rounded_rect(1, 1, w - 2, 26, 9, UiTheme::BG_HEADER);
        c.draw_hline(10, 27, w - 20, UiTheme::BORDER_GLASS);
        c.draw_text(12, 10, 1, UiTheme::TEXT_SECONDARY, "TELEMETRY");

        // Active pipeline badge(s)
        let mut badge_x = w - 10;
        if let Some(fg_badge) = settings.frame_gen.badge() {
            let bw = UiCanvasWidth::pill_width(fg_badge);
            badge_x -= bw;
            c.draw_pill(
                badge_x,
                6,
                16,
                6,
                1,
                UiTheme::EMERALD_SOFT,
                UiTheme::EMERALD,
                UiTheme::EMERALD,
                fg_badge,
            );
            badge_x -= 6;
        }
        let aa_badge = settings.aa_upscaler.short_label();
        let aw = UiCanvasWidth::pill_width(aa_badge);
        c.draw_pill(
            badge_x - aw,
            6,
            16,
            6,
            1,
            UiTheme::ACCENT_SOFT,
            UiTheme::BORDER_ACCENT,
            UiTheme::ACCENT,
            aa_badge,
        );

        // Primary FPS readout
        let fps_color = if self.cur_fps >= 55.0 {
            UiTheme::EMERALD
        } else if self.cur_fps >= 30.0 {
            UiTheme::AMBER
        } else {
            UiTheme::CORAL
        };
        c.draw_text(14, 38, 2, fps_color, &format!("{:.1}", self.cur_fps));
        c.draw_text(14, 56, 1, UiTheme::TEXT_SECONDARY, "FPS");
        c.draw_text_right(
            w - 14,
            42,
            1,
            UiTheme::TEXT_PRIMARY,
            &format!("{:.1} ms", self.cur_ms),
        );
        c.draw_text_right(w - 14, 54, 1, UiTheme::TEXT_SECONDARY, "FRAME TIME");

        c.draw_hline(12, 72, w - 24, UiTheme::BORDER_GLASS);

        // Metric rows
        let rows = [
            ("AVG FPS", format!("{:.1}", self.avg), UiTheme::TEXT_PRIMARY),
            ("1% LOW", format!("{:.1}", self.low_fps), UiTheme::TEXT_PRIMARY),
            ("GPU LOAD", format!("{}%", self.gpu_pct), UiTheme::ACCENT),
            ("CPU LOAD", format!("{:.0}%", self.cpu_pct), UiTheme::TEXT_PRIMARY),
        ];
        for (idx, (label, val, val_col)) in rows.iter().enumerate() {
            let y = 82 + (idx as i32) * 19;
            c.draw_text(14, y, 1, UiTheme::TEXT_SECONDARY, label);
            c.draw_text_right(w - 14, y, 1, *val_col, val);
        }

        self.layer.mark_dirty();
    }

    /// Draws the frosted-glass FPS overlay onto `back` (in `D3D12_RESOURCE_STATE_RENDER_TARGET`).
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        ui: &mut UiRenderer,
        back: &ID3D12Resource,
        dims: (u32, u32),
    ) {
        if !SHOWN.load(Ordering::Relaxed) {
            return;
        }
        if !self.has_data {
            self.paint();
            self.has_data = true;
        }
        let scale = (dims.1 / 1080).max(1);
        let dst_w = (OVERLAY_W * scale).min(dims.0);
        let dst_h = (OVERLAY_H * scale).min(dims.1);
        ui.draw_layer(host, list, back, dims, &mut self.layer, (16, 16, dst_w, dst_h));
    }
}

struct UiCanvasWidth;
impl UiCanvasWidth {
    fn pill_width(text: &str) -> i32 {
        super::ui_renderer::UiCanvas::text_width(text, 1) + 12
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_percent_low_averages_slowest_frames() {
        let now = Instant::now();
        let mut samples: VecDeque<(Instant, f64)> = (0..198).map(|_| (now, 10.0)).collect();
        samples.push_back((now, 50.0));
        samples.push_back((now, 50.0));
        // 200 samples -> worst 1% is 2 samples (50.0 ms each) -> 20.0 FPS.
        let low = one_percent_low(&samples);
        assert!((low - 20.0).abs() < 1e-6);
    }

    #[test]
    fn rolling_avg_fps_from_samples() {
        let now = Instant::now();
        let samples = VecDeque::from([(now, 10.0), (now, 20.0), (now, 30.0)]);
        // 3 frames in 60 ms -> 50.0 FPS.
        assert!((avg_fps(&samples) - 50.0).abs() < 1e-6);
    }
}
