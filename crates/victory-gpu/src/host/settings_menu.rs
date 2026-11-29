//! Interactive Graphics & Display Settings Menu overlay (`F1` to toggle).
//! Supports Mouse, Keyboard (`WASD`/Arrows, `Enter`, `Esc`, `Tab`), and XInput
//! Gamepad navigation, with a 15-second Safety Revert Modal for display changes.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_F1, VK_LEFT, VK_LBUTTON, VK_RETURN, VK_RIGHT,
    VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::Host;
use super::fps;
use super::textbox::key_pressed;
use super::ui_renderer::{UiLayer, UiRenderer, UiTheme};
use crate::display::{DisplayController, DisplaySnapshot, RevertState};
use crate::settings::{
    AaUpscalerMode, DisplayMode, DlssModelPreset, FrameGenMode, GraphicsSettings, TextureQuality,
    UpscaleQuality,
};
use crate::upscaler::{GpuInfo, notify_settings_applied};

const MENU_W: u32 = 960;
const MENU_H: u32 = 620;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Display,
    Upscaling,
    Textures,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Display, Self::Upscaling, Self::Textures];

    fn label(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Upscaling => "Upscaling & AA",
            Self::Textures => "Textures",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingId {
    DisplayMode,
    OutputResolution,
    RefreshRate,
    AaUpscaler,
    BuiltInAaStatus,
    UpscaleQuality,
    CustomRenderScale,
    Sharpness,
    DlssPreset,
    FrameGen,
    TextureQuality,
    MipBiasOverride,
    MipBiasSlider,
}

impl SettingId {
    fn title(self) -> &'static str {
        match self {
            Self::DisplayMode => "Display Mode",
            Self::OutputResolution => "Output Resolution",
            Self::RefreshRate => "Refresh Rate",
            Self::AaUpscaler => "Anti-Aliasing / Upscaler",
            Self::BuiltInAaStatus => "Built-in AA Pipeline",
            Self::UpscaleQuality => "Upscaling Quality Tier",
            Self::CustomRenderScale => "Custom Render Scale",
            Self::Sharpness => "Post-Upscale Sharpness",
            Self::DlssPreset => "DLSS Model Preset",
            Self::FrameGen => "Frame Generation (MFG)",
            Self::TextureQuality => "Texture Quality",
            Self::MipBiasOverride => "Advanced Mip LOD Bias",
            Self::MipBiasSlider => "Mip LOD Bias Value",
        }
    }

    fn description(self, s: &GraphicsSettings) -> &'static str {
        match self {
            Self::DisplayMode => {
                "Selects how the game window is presented.\n\n\
                 Fullscreen (Exclusive): Direct display control for lowest latency.\n\
                 Borderless Windowed: Instant Alt-Tab with desktop composition.\n\
                 Windowed: Resizable desktop window.\n\n\
                 Changes trigger a 15-second safety revert confirmation."
            }
            Self::OutputResolution => {
                "Enumerates all supported monitor resolutions (720p up to 4K and ultrawide).\n\n\
                 Higher resolutions improve UI and edge clarity. Pair with DLSS or FSR to \
                 render the 3D scene at a lower internal resolution while keeping the HUD crisp.\n\n\
                 Changes trigger a 15-second safety revert confirmation."
            }
            Self::RefreshRate => {
                "Selects the target monitor refresh rate (Hz) for the chosen output resolution.\n\n\
                 Higher refresh rates reduce display scanout latency when running in Exclusive \
                 Fullscreen mode."
            }
            Self::AaUpscaler => {
                "Mutually exclusive anti-aliasing and upscaling pipeline.\n\n\
                 Built-in AA (TAA/FXAA/MSAA) is automatically disabled whenever an external \
                 upscaler or AI AA (DLAA, DLSS, FSR 3, FSR 4) is active so passes never \
                 double-process or conflict."
            }
            Self::BuiltInAaStatus => {
                "Read-only pipeline status.\n\n\
                 Automatically enabled only for Native AA, and disabled for Off, DLAA, DLSS, \
                 FSR 3, and FSR 4 to prevent temporal ghosting and double-filtering."
            }
            Self::UpscaleQuality => {
                "Controls the internal 3D render scale before upscaling to the output resolution.\n\n\
                 Ultra Quality (77%) | Quality (67%) | Balanced (58%) | Performance (50%) | \
                 Ultra Performance (33%) | Custom (33%-100%).\n\n\
                 Disabled when Native AA, Off, or DLAA is active."
            }
            Self::CustomRenderScale => {
                "Fine-grained internal render resolution percentage (33% to 100%).\n\n\
                 Only active when Upscaling Quality Tier is set to Custom Render Scale."
            }
            Self::Sharpness => {
                "Independent Contrast-Adaptive Sharpening (RCAS) applied after upscaling.\n\n\
                 0% leaves the upscaled image untouched; higher values restore fine texture \
                 micro-detail without affecting the crisp native-res HUD."
            }
            Self::DlssPreset => match s.dlss_preset {
                DlssModelPreset::Auto => {
                    "Auto / Driver Recommended:\nLets the NVIDIA Streamline/NGX driver select the \
                     optimal CNN or Transformer model for your active quality tier."
                }
                DlssModelPreset::PresetC => {
                    "Preset C (CNN):\nTuned for fast-paced motion stability with minimal temporal \
                     ghosting on high-speed cameras."
                }
                DlssModelPreset::PresetE => {
                    "Preset E (CNN):\nStandard CNN Super Resolution model for Quality, Balanced, \
                     and Performance tiers."
                }
                DlssModelPreset::PresetF => {
                    "Preset F (CNN):\nCNN model specifically tuned for native-resolution DLAA and \
                     Ultra Performance reconstruction."
                }
                DlssModelPreset::PresetK => {
                    "Preset K (Transformer - DLSS 4 Gen-1):\nBalanced temporal stability, sharper \
                     foliage/fences, and low overhead. Ideal for Quality, Balanced, and DLAA."
                }
                DlssModelPreset::PresetL => {
                    "Preset L (Transformer - DLSS 4.5 Gen-2):\nMaximum detail reconstruction \
                     tuned for 4K output and Ultra Performance scaling."
                }
                DlssModelPreset::PresetM => {
                    "Preset M (Transformer - DLSS 4.5 Gen-2):\nTuned for Performance mode with \
                     reduced temporal shimmer and disocclusion artifacts."
                }
            },
            Self::FrameGen => {
                "Multi Frame Generation (MFG) & FSR Frame Generation.\n\n\
                 DLSS MFG 2x/3x/4x inserts 1, 2, or 3 AI-generated frames per rendered frame.\n\
                 FSR Frame Generation provides optical-flow frame interpolation for FSR 3/4."
            }
            Self::TextureQuality => {
                "Controls texture mipmap streaming and default sampler LOD bias.\n\n\
                 High: 0.0 Mip Bias (full resolution textures).\n\
                 Medium: +1.0 Mip Bias (drops top mip to save VRAM).\n\
                 Low: +2.0 Mip Bias (aggressive VRAM reduction)."
            }
            Self::MipBiasOverride => {
                "Enables manual override of the global D3D12 sampler MipLODBias.\n\n\
                 When disabled, Mip LOD Bias is derived automatically from Texture Quality."
            }
            Self::MipBiasSlider => {
                "Manual Mipmap LOD Bias (-2.0 sharpest to +2.0 softest/lowest VRAM).\n\n\
                 Negative values sharpen distant textures (pair with DLSS/DLAA); positive \
                 values soften textures and reduce memory bandwidth."
            }
        }
    }
}

struct Row {
    id: SettingId,
    enabled: bool,
    kind: RowKind,
}

enum RowKind {
    Stepper(String),
    Slider { frac: f32, label: String },
    Badge { text: String, good: bool },
}

/// Action requested by the menu to be executed by `Presenter`.
pub(super) struct PendingDisplayApply {
    pub settings: GraphicsSettings,
    pub previous: DisplaySnapshot,
    pub needs_confirm: bool,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputGamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputState {
    packet_number: u32,
    gamepad: XInputGamepad,
}

type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

fn load_xinput() -> Option<XInputGetStateFn> {
    static FN: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let ptr = *FN.get_or_init(|| {
        for dll in ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"] {
            let wide: Vec<u16> = dll.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: NUL-terminated DLL name; module remains loaded for process lifetime.
            let h = unsafe { LoadLibraryW(wide.as_ptr()) };
            if !h.is_null() {
                // SAFETY: valid module handle and NUL-terminated proc name.
                let proc = unsafe { GetProcAddress(h, c"XInputGetState".as_ptr().cast()) };
                if let Some(p) = proc {
                    return Some(p as usize);
                }
            }
        }
        None
    });
    // SAFETY: pointer obtained from GetProcAddress("XInputGetState").
    ptr.map(|p| unsafe { std::mem::transmute::<usize, XInputGetStateFn>(p) })
}

struct InputEdge {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    tab: bool,
    q: bool,
    e: bool,
    enter: bool,
    esc: bool,
    mouse_down: bool,
    prev_pad_buttons: u16,
    last_repeat: Instant,
}

impl Default for InputEdge {
    fn default() -> Self {
        Self {
            up: false,
            down: false,
            left: false,
            right: false,
            tab: false,
            q: false,
            e: false,
            enter: false,
            esc: false,
            mouse_down: false,
            prev_pad_buttons: 0,
            last_repeat: Instant::now(),
        }
    }
}

fn is_foreground_ours() -> bool {
    let mut process = 0u32;
    // SAFETY: plain Win32 query.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

fn vk_down(vk: u16) -> bool {
    // SAFETY: plain Win32 query.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

fn edge(now: bool, prev: &mut bool) -> bool {
    let triggered = now && !*prev;
    *prev = now;
    triggered
}

pub(super) struct SettingsMenu {
    visible: bool,
    tab: Tab,
    focus_row: usize,
    hover_row: Option<usize>,
    hover_tab: Option<usize>,
    hover_footer: Option<usize>,
    hover_modal: Option<usize>,
    dragging_slider: Option<SettingId>,
    draft: GraphicsSettings,
    applied: GraphicsSettings,
    revert_modal: Option<RevertState>,
    modal_focus: usize,
    gpu: GpuInfo,
    input: InputEdge,
    last_paint: Instant,
    layer: UiLayer,
    dirty: bool,
}

impl SettingsMenu {
    pub(super) fn new(gpu: GpuInfo) -> Self {
        let current = crate::settings::current();
        Self {
            visible: false,
            tab: Tab::Display,
            focus_row: 0,
            hover_row: None,
            hover_tab: None,
            hover_footer: None,
            hover_modal: None,
            dragging_slider: None,
            draft: current.clone(),
            applied: current,
            revert_modal: None,
            modal_focus: 0,
            gpu,
            input: InputEdge::default(),
            last_paint: Instant::now(),
            layer: UiLayer::new(MENU_W, MENU_H),
            dirty: true,
        }
    }

    pub(super) fn is_visible(&self) -> bool {
        self.visible || self.revert_modal.is_some()
    }

    fn layout_rect(dims: (u32, u32)) -> (u32, u32, u32, u32) {
        let scale_w = (dims.0 as f32 * 0.86).round() as u32;
        let scale_h = (dims.1 as f32 * 0.86).round() as u32;
        let dst_w = MENU_W.min(scale_w.max(480)).min(dims.0);
        let dst_h = MENU_H.min(scale_h.max(360)).min(dims.1);
        let dst_x = dims.0.saturating_sub(dst_w) / 2;
        let dst_y = dims.1.saturating_sub(dst_h) / 2;
        (dst_x, dst_y, dst_w, dst_h)
    }

    fn build_rows(&self, display: &DisplayController) -> Vec<Row> {
        let s = &self.draft;
        match self.tab {
            Tab::Display => {
                let (res_w, res_h) = if s.output_width == 0 || s.output_height == 0 {
                    display.native_size
                } else {
                    (s.output_width, s.output_height)
                };
                let res_label = if s.output_width == 0 || s.output_height == 0 {
                    format!("Native ({}x{})", res_w, res_h)
                } else {
                    format!("{res_w}x{res_h}")
                };
                let hz_label = if s.refresh_rate_hz == 0 {
                    let max_hz = display
                        .modes
                        .iter()
                        .find(|m| (m.width, m.height) == (res_w, res_h))
                        .and_then(|m| m.refresh_rates.last().copied())
                        .unwrap_or(60);
                    format!("Auto ({max_hz} Hz)")
                } else {
                    format!("{} Hz", s.refresh_rate_hz)
                };
                vec![
                    Row {
                        id: SettingId::DisplayMode,
                        enabled: true,
                        kind: RowKind::Stepper(s.display_mode.label().to_owned()),
                    },
                    Row {
                        id: SettingId::OutputResolution,
                        enabled: true,
                        kind: RowKind::Stepper(res_label),
                    },
                    Row {
                        id: SettingId::RefreshRate,
                        enabled: true,
                        kind: RowKind::Stepper(hz_label),
                    },
                ]
            }
            Tab::Upscaling => {
                let mut rows = vec![
                    Row {
                        id: SettingId::AaUpscaler,
                        enabled: true,
                        kind: RowKind::Stepper(s.aa_upscaler.label().to_owned()),
                    },
                    Row {
                        id: SettingId::BuiltInAaStatus,
                        enabled: false,
                        kind: if s.built_in_aa_enabled() {
                            RowKind::Badge {
                                text: "Active (TAA/FXAA)".to_owned(),
                                good: true,
                            }
                        } else {
                            RowKind::Badge {
                                text: "Auto-Disabled (No Conflict)".to_owned(),
                                good: true,
                            }
                        },
                    },
                ];
                let q_enabled = s.uses_quality_tiers();
                rows.push(Row {
                    id: SettingId::UpscaleQuality,
                    enabled: q_enabled,
                    kind: RowKind::Stepper(if q_enabled {
                        s.upscale_quality.label().to_owned()
                    } else {
                        "Locked (Native Resolution)".to_owned()
                    }),
                });
                let custom_enabled = q_enabled && s.upscale_quality == UpscaleQuality::Custom;
                rows.push(Row {
                    id: SettingId::CustomRenderScale,
                    enabled: custom_enabled,
                    kind: RowKind::Slider {
                        frac: (s.custom_render_scale.saturating_sub(33)) as f32 / 67.0,
                        label: format!("{}%", s.upscale_quality.scale_percent(s.custom_render_scale)),
                    },
                });
                rows.push(Row {
                    id: SettingId::Sharpness,
                    enabled: s.uses_sharpness(),
                    kind: RowKind::Slider {
                        frac: s.sharpness as f32 / 100.0,
                        label: format!("{}%", s.sharpness),
                    },
                });
                if s.uses_dlss_presets() {
                    rows.push(Row {
                        id: SettingId::DlssPreset,
                        enabled: true,
                        kind: RowKind::Stepper(s.dlss_preset.label().to_owned()),
                    });
                }
                rows.push(Row {
                    id: SettingId::FrameGen,
                    enabled: true,
                    kind: RowKind::Stepper(s.frame_gen.label().to_owned()),
                });
                rows
            }
            Tab::Textures => {
                let bias_override_on = s.mip_lod_bias_override.is_some();
                let bias = s.effective_mip_lod_bias();
                vec![
                    Row {
                        id: SettingId::TextureQuality,
                        enabled: true,
                        kind: RowKind::Stepper(s.texture_quality.label().to_owned()),
                    },
                    Row {
                        id: SettingId::MipBiasOverride,
                        enabled: true,
                        kind: RowKind::Stepper(if bias_override_on {
                            "Custom Override".to_owned()
                        } else {
                            "Off (Follows Preset)".to_owned()
                        }),
                    },
                    Row {
                        id: SettingId::MipBiasSlider,
                        enabled: bias_override_on,
                        kind: RowKind::Slider {
                            frac: (bias + 2.0) / 4.0,
                            label: format!("{bias:+.1}"),
                        },
                    },
                ]
            }
        }
    }

    fn step_setting(&mut self, id: SettingId, dir: i32, display: &DisplayController) {
        let s = &mut self.draft;
        match id {
            SettingId::DisplayMode => {
                let idx = DisplayMode::ALL
                    .iter()
                    .position(|&m| m == s.display_mode)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize)
                    .rem_euclid(DisplayMode::ALL.len() as isize) as usize;
                s.display_mode = DisplayMode::ALL[next];
            }
            SettingId::OutputResolution => {
                let mut options: Vec<(u32, u32)> = vec![(0, 0)];
                options.extend(display.modes.iter().map(|m| (m.width, m.height)));
                let idx = options
                    .iter()
                    .position(|&(w, h)| w == s.output_width && h == s.output_height)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize).rem_euclid(options.len() as isize) as usize;
                (s.output_width, s.output_height) = options[next];
                s.refresh_rate_hz = 0;
            }
            SettingId::RefreshRate => {
                let target = if s.output_width == 0 || s.output_height == 0 {
                    display.native_size
                } else {
                    (s.output_width, s.output_height)
                };
                let mut rates = vec![0u32];
                if let Some(m) = display
                    .modes
                    .iter()
                    .find(|m| (m.width, m.height) == target)
                {
                    rates.extend(&m.refresh_rates);
                }
                let idx = rates
                    .iter()
                    .position(|&r| r == s.refresh_rate_hz)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize).rem_euclid(rates.len() as isize) as usize;
                s.refresh_rate_hz = rates[next];
            }
            SettingId::AaUpscaler => {
                let idx = AaUpscalerMode::ALL
                    .iter()
                    .position(|&m| m == s.aa_upscaler)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize)
                    .rem_euclid(AaUpscalerMode::ALL.len() as isize) as usize;
                s.aa_upscaler = AaUpscalerMode::ALL[next];
            }
            SettingId::UpscaleQuality => {
                let idx = UpscaleQuality::ALL
                    .iter()
                    .position(|&q| q == s.upscale_quality)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize)
                    .rem_euclid(UpscaleQuality::ALL.len() as isize) as usize;
                s.upscale_quality = UpscaleQuality::ALL[next];
            }
            SettingId::CustomRenderScale => {
                let next = (s.custom_render_scale as i32 + dir * 2).clamp(33, 100);
                s.custom_render_scale = next as u32;
            }
            SettingId::Sharpness => {
                let next = (s.sharpness as i32 + dir * 5).clamp(0, 100);
                s.sharpness = next as u32;
            }
            SettingId::DlssPreset => {
                let idx = DlssModelPreset::ALL
                    .iter()
                    .position(|&p| p == s.dlss_preset)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize)
                    .rem_euclid(DlssModelPreset::ALL.len() as isize) as usize;
                s.dlss_preset = DlssModelPreset::ALL[next];
            }
            SettingId::FrameGen => {
                let idx = FrameGenMode::ALL
                    .iter()
                    .position(|&f| f == s.frame_gen)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize)
                    .rem_euclid(FrameGenMode::ALL.len() as isize) as usize;
                s.frame_gen = FrameGenMode::ALL[next];
            }
            SettingId::TextureQuality => {
                let idx = TextureQuality::ALL
                    .iter()
                    .position(|&t| t == s.texture_quality)
                    .unwrap_or(0);
                let next = (idx as isize + dir as isize)
                    .rem_euclid(TextureQuality::ALL.len() as isize) as usize;
                s.texture_quality = TextureQuality::ALL[next];
            }
            SettingId::MipBiasOverride => {
                s.mip_lod_bias_override = if s.mip_lod_bias_override.is_some() {
                    None
                } else {
                    Some(s.texture_quality.default_mip_bias())
                };
            }
            SettingId::MipBiasSlider => {
                if let Some(bias) = s.mip_lod_bias_override {
                    let next = ((bias + dir as f32 * 0.1).clamp(-2.0, 2.0) * 10.0).round() / 10.0;
                    s.mip_lod_bias_override = Some(next);
                }
            }
            SettingId::BuiltInAaStatus => {}
        }
        self.dirty = true;
    }

    fn set_slider_frac(&mut self, id: SettingId, frac: f32) {
        let f = frac.clamp(0.0, 1.0);
        match id {
            SettingId::CustomRenderScale => {
                self.draft.custom_render_scale = (33.0 + f * 67.0).round() as u32;
            }
            SettingId::Sharpness => {
                self.draft.sharpness = (f * 100.0).round() as u32;
            }
            SettingId::MipBiasSlider => {
                if self.draft.mip_lod_bias_override.is_some() {
                    let val = ((-2.0 + f * 4.0) * 10.0).round() / 10.0;
                    self.draft.mip_lod_bias_override = Some(val.clamp(-2.0, 2.0));
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn apply_draft(&mut self, display: &DisplayController) -> Option<PendingDisplayApply> {
        self.draft.sanitize();
        let display_changed = self.draft.display_mode != self.applied.display_mode
            || self.draft.output_width != self.applied.output_width
            || self.draft.output_height != self.applied.output_height
            || self.draft.refresh_rate_hz != self.applied.refresh_rate_hz;

        let previous = DisplaySnapshot {
            mode: display.active_mode,
            output_width: self.applied.output_width,
            output_height: self.applied.output_height,
            refresh_rate_hz: self.applied.refresh_rate_hz,
        };

        self.applied = self.draft.clone();
        crate::settings::apply(self.applied.clone(), !display_changed);
        notify_settings_applied(&self.applied, &self.gpu);
        self.dirty = true;

        if display_changed {
            self.revert_modal = Some(RevertState::new(previous));
            self.modal_focus = 0;
            Some(PendingDisplayApply {
                settings: self.applied.clone(),
                previous,
                needs_confirm: true,
            })
        } else {
            None
        }
    }

    fn confirm_modal(&mut self) {
        if self.revert_modal.take().is_some() {
            crate::settings::apply(self.applied.clone(), true);
            self.dirty = true;
        }
    }

    fn trigger_revert(&mut self) -> Option<PendingDisplayApply> {
        let modal = self.revert_modal.take()?;
        let prev = modal.previous;
        self.draft.display_mode = prev.mode;
        self.draft.output_width = prev.output_width;
        self.draft.output_height = prev.output_height;
        self.draft.refresh_rate_hz = prev.refresh_rate_hz;
        self.applied = self.draft.clone();
        crate::settings::apply(self.applied.clone(), true);
        self.dirty = true;
        Some(PendingDisplayApply {
            settings: self.applied.clone(),
            previous: prev,
            needs_confirm: false,
        })
    }

    /// Polls keyboard, mouse, and XInput gamepad; returns a display change if triggered.
    pub(super) fn update(
        &mut self,
        hwnd: HWND,
        dims: (u32, u32),
        display: &DisplayController,
    ) -> Option<PendingDisplayApply> {
        static F1_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if key_pressed(VK_F1 as u16, &F1_DOWN) {
            self.visible = !self.visible;
            self.dirty = true;
            if self.visible {
                self.applied = crate::settings::current();
                self.draft = self.applied.clone();
            }
        }

        // Check 15-second Safety Revert Modal timeout even if menu was closed.
        if let Some(modal) = &self.revert_modal {
            if modal.is_expired() {
                return self.trigger_revert();
            }
            if self.last_paint.elapsed() >= Duration::from_millis(200) {
                self.dirty = true;
            }
        }

        if !self.is_visible() {
            return None;
        }

        if !is_foreground_ours() {
            return None;
        }

        // Refresh telemetry bar twice a second while menu is open.
        if self.last_paint.elapsed() >= Duration::from_millis(500) {
            self.dirty = true;
        }

        let mut pending: Option<PendingDisplayApply> = None;

        // Keyboard edges
        let k_up = edge(vk_down(VK_UP as u16) || vk_down(b'W' as u16), &mut self.input.up);
        let k_down = edge(vk_down(VK_DOWN as u16) || vk_down(b'S' as u16), &mut self.input.down);
        let k_left = edge(vk_down(VK_LEFT as u16) || vk_down(b'A' as u16), &mut self.input.left);
        let k_right = edge(vk_down(VK_RIGHT as u16) || vk_down(b'D' as u16), &mut self.input.right);
        let k_tab = edge(vk_down(VK_TAB as u16), &mut self.input.tab);
        let k_q = edge(vk_down(b'Q' as u16), &mut self.input.q);
        let k_e = edge(vk_down(b'E' as u16), &mut self.input.e);
        let k_enter = edge(
            vk_down(VK_RETURN as u16) || vk_down(VK_SPACE as u16),
            &mut self.input.enter,
        );
        let k_esc = edge(vk_down(VK_ESCAPE as u16), &mut self.input.esc);

        // XInput Gamepad polling (slot 0)
        let mut g_up = false;
        let mut g_down = false;
        let mut g_left = false;
        let mut g_right = false;
        let mut g_lb = false;
        let mut g_rb = false;
        let mut g_a = false;
        let mut g_b = false;
        let mut g_x = false;
        let mut g_y = false;

        if let Some(xinput_get) = load_xinput() {
            let mut st = XInputState::default();
            // SAFETY: valid XInputState pointer.
            if unsafe { xinput_get(0, &mut st) } == 0 {
                let b = st.gamepad.buttons;
                let prev = self.input.prev_pad_buttons;
                let just = b & !prev;
                self.input.prev_pad_buttons = b;

                g_up = (just & 0x0001) != 0;
                g_down = (just & 0x0002) != 0;
                g_left = (just & 0x0004) != 0;
                g_right = (just & 0x0008) != 0;
                g_lb = (just & 0x0100) != 0;
                g_rb = (just & 0x0200) != 0;
                g_a = (just & 0x1000) != 0;
                g_b = (just & 0x2000) != 0;
                g_x = (just & 0x4000) != 0;
                g_y = (just & 0x8000) != 0;

                if self.input.last_repeat.elapsed() >= Duration::from_millis(160) {
                    const DEADZONE: i16 = 12000;
                    if st.gamepad.thumb_ly > DEADZONE {
                        g_up = true;
                        self.input.last_repeat = Instant::now();
                    } else if st.gamepad.thumb_ly < -DEADZONE {
                        g_down = true;
                        self.input.last_repeat = Instant::now();
                    }
                    if st.gamepad.thumb_lx < -DEADZONE {
                        g_left = true;
                        self.input.last_repeat = Instant::now();
                    } else if st.gamepad.thumb_lx > DEADZONE {
                        g_right = true;
                        self.input.last_repeat = Instant::now();
                    }
                }
            }
        }

        // Modal input takes priority
        if self.revert_modal.is_some() {
            if k_left || k_right || g_left || g_right || k_tab {
                self.modal_focus = 1 - self.modal_focus;
                self.dirty = true;
            }
            if k_enter || g_a {
                if self.modal_focus == 0 {
                    self.confirm_modal();
                } else {
                    pending = self.trigger_revert();
                }
            } else if k_esc || g_b {
                pending = self.trigger_revert();
            }
        } else if self.visible {
            let rows = self.build_rows(display);
            if !rows.is_empty() && self.focus_row >= rows.len() {
                self.focus_row = rows.len() - 1;
            }

            if k_esc || g_b {
                self.visible = false;
                self.dirty = true;
                return None;
            }
            if k_tab || k_e || g_rb {
                let idx = Tab::ALL.iter().position(|&t| t == self.tab).unwrap_or(0);
                self.tab = Tab::ALL[(idx + 1) % Tab::ALL.len()];
                self.focus_row = 0;
                self.dirty = true;
            } else if k_q || g_lb {
                let idx = Tab::ALL.iter().position(|&t| t == self.tab).unwrap_or(0);
                self.tab = Tab::ALL[(idx + Tab::ALL.len() - 1) % Tab::ALL.len()];
                self.focus_row = 0;
                self.dirty = true;
            }

            if (k_up || g_up) && !rows.is_empty() {
                self.focus_row = (self.focus_row + rows.len() - 1) % rows.len();
                self.dirty = true;
            }
            if (k_down || g_down) && !rows.is_empty() {
                self.focus_row = (self.focus_row + 1) % rows.len();
                self.dirty = true;
            }

            if let Some(row) = rows.get(self.focus_row)
                && row.enabled
            {
                if k_left || g_left {
                    self.step_setting(row.id, -1, display);
                } else if k_right || g_right || k_enter || g_a {
                    self.step_setting(row.id, 1, display);
                }
            }

            if g_x {
                pending = self.apply_draft(display);
            } else if g_y {
                self.draft = GraphicsSettings::default();
                self.dirty = true;
            }
        }

        // Mouse hit-testing (mapped to MENU_W x MENU_H canvas coordinates)
        let mouse_down = vk_down(VK_LBUTTON as u16);
        let mouse_clicked = mouse_down && !self.input.mouse_down;
        if !mouse_down {
            self.dragging_slider = None;
        }
        self.input.mouse_down = mouse_down;

        if let Some((mx, my)) = cursor_in_menu(hwnd, dims) {
            if self.revert_modal.is_some() {
                let btn_keep = (310, 345, 160, 36);
                let btn_rev = (490, 345, 160, 36);
                let new_hover = if hit(mx, my, btn_keep) {
                    Some(0)
                } else if hit(mx, my, btn_rev) {
                    Some(1)
                } else {
                    None
                };
                if new_hover != self.hover_modal {
                    self.hover_modal = new_hover;
                    self.dirty = true;
                }
                if mouse_clicked {
                    match new_hover {
                        Some(0) => self.confirm_modal(),
                        Some(1) => pending = self.trigger_revert(),
                        _ => {}
                    }
                }
            } else if self.visible {
                // Tabs at y = 84..116
                let mut new_tab_hover = None;
                for i in 0..Tab::ALL.len() {
                    let tx = 24 + (i as i32) * 164;
                    if hit(mx, my, (tx, 84, 154, 32)) {
                        new_tab_hover = Some(i);
                        if mouse_clicked {
                            self.tab = Tab::ALL[i];
                            self.focus_row = 0;
                            self.dirty = true;
                        }
                    }
                }
                if new_tab_hover != self.hover_tab {
                    self.hover_tab = new_tab_hover;
                    self.dirty = true;
                }

                // Setting rows: left column x = 24..610, y starts at 136, height 48, step 54
                let rows = self.build_rows(display);
                let mut new_row_hover = None;
                for (i, row) in rows.iter().enumerate() {
                    let ry = 136 + (i as i32) * 54;
                    if hit(mx, my, (24, ry, 586, 48)) {
                        new_row_hover = Some(i);
                        if mouse_clicked && row.enabled {
                            self.focus_row = i;
                            match row.kind {
                                RowKind::Stepper(_) => {
                                    let dir = if mx < 460 { -1 } else { 1 };
                                    self.step_setting(row.id, dir, display);
                                }
                                RowKind::Slider { .. } => {
                                    self.dragging_slider = Some(row.id);
                                }
                                RowKind::Badge { .. } => {}
                            }
                        }
                    }
                }
                if let Some(drag_id) = self.dragging_slider
                    && mouse_down
                {
                    let frac = (mx - 360) as f32 / 180.0;
                    self.set_slider_frac(drag_id, frac);
                }
                if new_row_hover != self.hover_row {
                    self.hover_row = new_row_hover;
                    self.dirty = true;
                }

                // Footer buttons: Apply (610), Revert (728), Reset (846) at y = 562..598
                let footer_rects = [
                    (574, 564, 114, 34),
                    (698, 564, 110, 34),
                    (818, 564, 118, 34),
                ];
                let mut new_footer_hover = None;
                for (i, &rect) in footer_rects.iter().enumerate() {
                    if hit(mx, my, rect) {
                        new_footer_hover = Some(i);
                        if mouse_clicked {
                            match i {
                                0 => pending = self.apply_draft(display),
                                1 => {
                                    self.draft = self.applied.clone();
                                    self.dirty = true;
                                }
                                2 => {
                                    self.draft = GraphicsSettings::default();
                                    self.dirty = true;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                if new_footer_hover != self.hover_footer {
                    self.hover_footer = new_footer_hover;
                    self.dirty = true;
                }
            }
        }

        pending
    }

    fn paint(&mut self, dims: (u32, u32), display: &DisplayController) {
        self.last_paint = Instant::now();
        self.dirty = false;
        let rows = self.build_rows(display);
        let (fps_val, ft_val) = fps::live_metrics();
        let out_res = display.active_output;
        let int_res = self.draft.internal_resolution(out_res);

        let c = &mut self.layer.canvas;
        c.clear();
        let w = MENU_W as i32;
        let h = MENU_H as i32;

        // Main frosted glass container
        c.fill_rounded_rect(0, 0, w, h, 14, UiTheme::BG_GLASS);
        c.stroke_rounded_rect(0, 0, w, h, 14, 1.0, UiTheme::BORDER_GLASS);

        // Top Live Telemetry & Feedback Header
        c.fill_rounded_rect(1, 1, w - 2, 70, 13, UiTheme::BG_HEADER);
        c.draw_hline(16, 71, w - 32, UiTheme::BORDER_GLASS);
        c.draw_text(24, 16, 2, UiTheme::TEXT_PRIMARY, "GRAPHICS & DISPLAY");
        c.draw_text(24, 42, 1, UiTheme::ACCENT, &self.gpu.name);

        // Resolution & FPS telemetry pills on top-right
        let res_readout = format!(
            "{}x{} -> {}x{}",
            int_res.0, int_res.1, out_res.0, out_res.1
        );
        let fps_readout = format!("{fps_val:.1} FPS  |  {ft_val:.1} ms");
        c.draw_text_right(w - 24, 18, 1, UiTheme::TEXT_PRIMARY, &res_readout);
        c.draw_text_right(w - 24, 34, 1, UiTheme::TEXT_SECONDARY, "INTERNAL -> OUTPUT");
        let fps_col = if fps_val >= 55.0 {
            UiTheme::EMERALD
        } else if fps_val >= 30.0 {
            UiTheme::AMBER
        } else {
            UiTheme::CORAL
        };
        c.draw_text_right(w - 24, 50, 1, fps_col, &fps_readout);

        // Tab bar
        for (i, &tab) in Tab::ALL.iter().enumerate() {
            let tx = 24 + (i as i32) * 164;
            let active = tab == self.tab;
            let hovered = self.hover_tab == Some(i);
            let bg = if active {
                UiTheme::ACCENT_SOFT
            } else if hovered {
                [255, 255, 255, 18]
            } else {
                UiTheme::BG_CARD
            };
            let border = if active {
                UiTheme::BORDER_ACCENT
            } else {
                UiTheme::BORDER_GLASS
            };
            let fg = if active {
                UiTheme::ACCENT
            } else {
                UiTheme::TEXT_SECONDARY
            };
            c.fill_rounded_rect(tx, 84, 154, 32, 8, bg);
            c.stroke_rounded_rect(tx, 84, 154, 32, 8, 1.0, border);
            c.draw_text_centered(tx + 77, 96, 1, fg, tab.label());
        }

        // Settings rows (left pane)
        for (i, row) in rows.iter().enumerate() {
            let ry = 136 + (i as i32) * 54;
            let focused = i == self.focus_row;
            let hovered = self.hover_row == Some(i);
            let bg = if focused {
                [30, 41, 59, 235]
            } else if hovered {
                [26, 33, 48, 225]
            } else {
                UiTheme::BG_CARD
            };
            let border = if focused {
                UiTheme::BORDER_ACCENT
            } else {
                UiTheme::BORDER_GLASS
            };
            c.fill_rounded_rect(24, ry, 586, 48, 8, bg);
            c.stroke_rounded_rect(24, ry, 586, 48, 8, 1.0, border);

            let label_col = if row.enabled {
                UiTheme::TEXT_PRIMARY
            } else {
                UiTheme::TEXT_DISABLED
            };
            c.draw_text(40, ry + 20, 1, label_col, row.id.title());

            match &row.kind {
                RowKind::Stepper(val) => {
                    let val_col = if row.enabled {
                        UiTheme::ACCENT
                    } else {
                        UiTheme::TEXT_DISABLED
                    };
                    c.draw_text(340, ry + 20, 1, UiTheme::TEXT_SECONDARY, "<");
                    c.draw_text_centered(468, ry + 20, 1, val_col, val);
                    c.draw_text(588, ry + 20, 1, UiTheme::TEXT_SECONDARY, ">");
                }
                RowKind::Slider { frac, label } => {
                    c.draw_slider(360, ry + 12, 180, 24, *frac, row.enabled, focused);
                    c.draw_text_right(594, ry + 20, 1, label_col, label);
                }
                RowKind::Badge { text, good } => {
                    let (bg_b, brd_b, fg_b) = if *good {
                        (UiTheme::EMERALD_SOFT, UiTheme::EMERALD, UiTheme::EMERALD)
                    } else {
                        (UiTheme::AMBER_SOFT, UiTheme::AMBER, UiTheme::AMBER)
                    };
                    let bw = crate::host::ui_renderer::UiCanvas::text_width(text, 1) + 16;
                    c.draw_pill(594 - bw, ry + 14, 20, 8, 1, bg_b, brd_b, fg_b, text);
                }
            }
        }

        // Right-side Contextual Description Panel
        c.fill_rounded_rect(628, 136, 308, 404, 10, UiTheme::BG_CARD);
        c.stroke_rounded_rect(628, 136, 308, 404, 10, 1.0, UiTheme::BORDER_GLASS);
        let desc_idx = self.hover_row.unwrap_or(self.focus_row);
        if let Some(row) = rows.get(desc_idx) {
            c.draw_text(644, 154, 1, UiTheme::ACCENT, row.id.title());
            c.draw_hline(644, 170, 276, UiTheme::BORDER_GLASS);
            c.draw_text_wrapped(
                644,
                184,
                276,
                14,
                1,
                UiTheme::TEXT_SECONDARY,
                row.id.description(&self.draft),
            );
        }

        // Footer bar
        c.draw_hline(24, 552, w - 48, UiTheme::BORDER_GLASS);
        c.draw_text(
            24,
            576,
            1,
            UiTheme::TEXT_SECONDARY,
            "F1: Menu  |  F2: FPS  |  Arrows/WASD  |  Q/E: Tabs  |  Esc: Close",
        );

        let dirty_changes = self.draft != self.applied;
        let buttons = [
            ("Apply", 574, 114, dirty_changes),
            ("Revert", 698, 110, dirty_changes),
            ("Defaults", 818, 118, true),
        ];
        for (i, (label, bx, bw, active)) in buttons.iter().enumerate() {
            let hovered = self.hover_footer == Some(i);
            let bg = if i == 0 && *active {
                UiTheme::ACCENT_SOFT
            } else if hovered {
                [255, 255, 255, 24]
            } else {
                UiTheme::BG_CARD
            };
            let border = if i == 0 && *active {
                UiTheme::BORDER_ACCENT
            } else {
                UiTheme::BORDER_GLASS
            };
            let fg = if !*active {
                UiTheme::TEXT_DISABLED
            } else if i == 0 {
                UiTheme::ACCENT
            } else {
                UiTheme::TEXT_PRIMARY
            };
            c.fill_rounded_rect(*bx, 564, *bw, 34, 8, bg);
            c.stroke_rounded_rect(*bx, 564, *bw, 34, 8, 1.0, border);
            c.draw_text_centered(*bx + *bw / 2, 577, 1, fg, label);
        }

        // 15-Second Safety Revert Modal
        if let Some(modal) = &self.revert_modal {
            c.fill_rounded_rect(0, 0, w, h, 14, [8, 10, 14, 165]);
            c.fill_rounded_rect(260, 210, 440, 196, 12, UiTheme::BG_MODAL);
            c.stroke_rounded_rect(260, 210, 440, 196, 12, 1.5, UiTheme::BORDER_ACCENT);
            c.draw_text_centered(480, 232, 2, UiTheme::TEXT_PRIMARY, "KEEP DISPLAY SETTINGS?");
            let rem = modal.remaining_secs().ceil() as u32;
            c.draw_text_centered(
                480,
                268,
                1,
                UiTheme::AMBER,
                &format!("Reverting to previous display mode in {rem}s..."),
            );
            c.draw_progress_bar(
                300,
                296,
                360,
                8,
                modal.remaining_secs() / 15.0,
                UiTheme::TRACK_BG,
                UiTheme::ACCENT,
            );
            let modal_btns = [("Keep Changes", 310), ("Revert", 490)];
            for (i, (label, bx)) in modal_btns.iter().enumerate() {
                let sel = self.modal_focus == i || self.hover_modal == Some(i);
                let bg = if sel {
                    UiTheme::ACCENT_SOFT
                } else {
                    UiTheme::BG_CARD
                };
                let brd = if sel {
                    UiTheme::BORDER_ACCENT
                } else {
                    UiTheme::BORDER_GLASS
                };
                c.fill_rounded_rect(*bx, 345, 160, 36, 8, bg);
                c.stroke_rounded_rect(*bx, 345, 160, 36, 8, 1.0, brd);
                c.draw_text_centered(*bx + 80, 359, 1, UiTheme::TEXT_PRIMARY, label);
            }
        }

        let _ = dims;
        self.layer.mark_dirty();
    }

    /// Draws the frosted-glass Settings Menu / Safety Revert Modal onto `back`.
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        ui: &mut UiRenderer,
        back: &ID3D12Resource,
        dims: (u32, u32),
        display: &DisplayController,
    ) {
        if !self.is_visible() {
            return;
        }
        if self.dirty {
            self.paint(dims, display);
        }
        let rect = Self::layout_rect(dims);
        ui.draw_layer(host, list, back, dims, &mut self.layer, rect);
    }
}

fn hit(mx: i32, my: i32, (x, y, w, h): (i32, i32, i32, i32)) -> bool {
    mx >= x && mx < x + w && my >= y && my < y + h
}

fn cursor_in_menu(hwnd: HWND, dims: (u32, u32)) -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    let mut client = windows::Win32::Foundation::RECT::default();
    // SAFETY: valid HWND and out pointers.
    unsafe {
        GetCursorPos(&mut pt).ok()?;
        if !ScreenToClient(hwnd, &mut pt).as_bool() {
            return None;
        }
        GetClientRect(hwnd, &mut client).ok()?;
        let cw = (client.right - client.left).max(1) as f32;
        let ch = (client.bottom - client.top).max(1) as f32;
        let px = (pt.x as f32 / cw) * dims.0 as f32;
        let py = (pt.y as f32 / ch) * dims.1 as f32;
        let (rx, ry, rw, rh) = SettingsMenu::layout_rect(dims);
        let mx = ((px - rx as f32) / rw.max(1) as f32) * MENU_W as f32;
        let my = ((py - ry as f32) / rh.max(1) as f32) * MENU_H as f32;
        if mx < 0.0 || my < 0.0 || mx >= MENU_W as f32 || my >= MENU_H as f32 {
            return None;
        }
        Some((mx.round() as i32, my.round() as i32))
    }
}
