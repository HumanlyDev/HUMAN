//! Persistent graphics and display settings for Human (`graphics_settings.json`).
//!
//! Stores display mode, output resolution, refresh rate, mutually-exclusive
//! anti-aliasing / upscaling pipeline, DLSS CNN/Transformer model presets,
//! Multi Frame Generation (MFG) / FSR Frame Generation, and texture mipmap LOD
//! controls. Exposes lock-free atomic fast-paths for hot sampler and texture
//! hooks.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

/// Output presentation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayMode {
    Fullscreen,
    Borderless,
    Windowed,
}

impl DisplayMode {
    pub(crate) const ALL: [Self; 3] = [Self::Fullscreen, Self::Borderless, Self::Windowed];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fullscreen => "Fullscreen (Exclusive)",
            Self::Borderless => "Borderless Windowed",
            Self::Windowed => "Windowed",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Fullscreen => "fullscreen",
            Self::Borderless => "borderless",
            Self::Windowed => "windowed",
        }
    }

    pub(crate) fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fullscreen" | "exclusive" => Some(Self::Fullscreen),
            "borderless" | "borderless_windowed" => Some(Self::Borderless),
            "windowed" => Some(Self::Windowed),
            _ => None,
        }
    }
}

/// Mutually-exclusive anti-aliasing / upscaling method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AaUpscalerMode {
    Off,
    NativeAa,
    NvidiaDlaa,
    NvidiaDlss,
    AmdFsr3,
    AmdFsr4,
}

impl AaUpscalerMode {
    pub(crate) const ALL: [Self; 6] = [
        Self::Off,
        Self::NativeAa,
        Self::NvidiaDlaa,
        Self::NvidiaDlss,
        Self::AmdFsr3,
        Self::AmdFsr4,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (No AA)",
            Self::NativeAa => "Native AA (Built-in)",
            Self::NvidiaDlaa => "NVIDIA DLAA",
            Self::NvidiaDlss => "NVIDIA DLSS Super Resolution",
            Self::AmdFsr3 => "AMD FSR 3",
            Self::AmdFsr4 => "AMD FSR 4",
        }
    }

    pub(crate) fn short_label(self) -> &'static str {
        match self {
            Self::Off => "AA OFF",
            Self::NativeAa => "NATIVE AA",
            Self::NvidiaDlaa => "DLAA",
            Self::NvidiaDlss => "DLSS",
            Self::AmdFsr3 => "FSR 3",
            Self::AmdFsr4 => "FSR 4",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NativeAa => "native_aa",
            Self::NvidiaDlaa => "nvidia_dlaa",
            Self::NvidiaDlss => "nvidia_dlss",
            Self::AmdFsr3 => "amd_fsr3",
            Self::AmdFsr4 => "amd_fsr4",
        }
    }

    pub(crate) fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "native_aa" | "native" | "taa" => Some(Self::NativeAa),
            "nvidia_dlaa" | "dlaa" => Some(Self::NvidiaDlaa),
            "nvidia_dlss" | "dlss" => Some(Self::NvidiaDlss),
            "amd_fsr3" | "fsr3" => Some(Self::AmdFsr3),
            "amd_fsr4" | "fsr4" => Some(Self::AmdFsr4),
            _ => None,
        }
    }
}

/// Upscaling quality tier (applicable to DLSS SR, FSR 3, FSR 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpscaleQuality {
    UltraQuality,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
    Custom,
}

impl UpscaleQuality {
    pub(crate) const ALL: [Self; 6] = [
        Self::UltraQuality,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
        Self::UltraPerformance,
        Self::Custom,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::UltraQuality => "Ultra Quality (77%)",
            Self::Quality => "Quality (67%)",
            Self::Balanced => "Balanced (58%)",
            Self::Performance => "Performance (50%)",
            Self::UltraPerformance => "Ultra Performance (33%)",
            Self::Custom => "Custom Render Scale",
        }
    }

    pub(crate) fn scale_percent(self, custom_pct: u32) -> u32 {
        match self {
            Self::UltraQuality => 77,
            Self::Quality => 67,
            Self::Balanced => 58,
            Self::Performance => 50,
            Self::UltraPerformance => 33,
            Self::Custom => custom_pct.clamp(33, 100),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::UltraQuality => "ultra_quality",
            Self::Quality => "quality",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
            Self::UltraPerformance => "ultra_performance",
            Self::Custom => "custom",
        }
    }

    pub(crate) fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ultra_quality" => Some(Self::UltraQuality),
            "quality" => Some(Self::Quality),
            "balanced" => Some(Self::Balanced),
            "performance" => Some(Self::Performance),
            "ultra_performance" => Some(Self::UltraPerformance),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

/// Streamline / NGX DLSS Super Resolution model preset hint (CNN & Transformer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DlssModelPreset {
    Auto,
    PresetC,
    PresetE,
    PresetF,
    PresetK,
    PresetL,
    PresetM,
}

impl DlssModelPreset {
    pub(crate) const ALL: [Self; 7] = [
        Self::Auto,
        Self::PresetC,
        Self::PresetE,
        Self::PresetF,
        Self::PresetK,
        Self::PresetL,
        Self::PresetM,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto / Driver Recommended",
            Self::PresetC => "Preset C (CNN)",
            Self::PresetE => "Preset E (CNN)",
            Self::PresetF => "Preset F (CNN)",
            Self::PresetK => "Preset K (Transformer)",
            Self::PresetL => "Preset L (Transformer)",
            Self::PresetM => "Preset M (Transformer)",
        }
    }

    /// Underlying Streamline / NGX `NVSDK_NGX_DLSS_Hint_Render_Preset` value.
    pub(crate) fn ngx_hint(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::PresetC => 3,
            Self::PresetE => 5,
            Self::PresetF => 6,
            Self::PresetK => 11,
            Self::PresetL => 12,
            Self::PresetM => 13,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::PresetC => "preset_c",
            Self::PresetE => "preset_e",
            Self::PresetF => "preset_f",
            Self::PresetK => "preset_k",
            Self::PresetL => "preset_l",
            Self::PresetM => "preset_m",
        }
    }

    pub(crate) fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "preset_c" | "c" => Some(Self::PresetC),
            "preset_e" | "e" => Some(Self::PresetE),
            "preset_f" | "f" => Some(Self::PresetF),
            "preset_k" | "k" => Some(Self::PresetK),
            "preset_l" | "l" => Some(Self::PresetL),
            "preset_m" | "m" => Some(Self::PresetM),
            _ => None,
        }
    }
}

/// Frame Generation mode (DLSS Multi Frame Generation 2x/3x/4x or FSR FG).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameGenMode {
    Off,
    DlssMfg2x,
    DlssMfg3x,
    DlssMfg4x,
    FsrFrameGen,
}

impl FrameGenMode {
    pub(crate) const ALL: [Self; 5] = [
        Self::Off,
        Self::DlssMfg2x,
        Self::DlssMfg3x,
        Self::DlssMfg4x,
        Self::FsrFrameGen,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::DlssMfg2x => "DLSS Multi Frame Gen: 2x",
            Self::DlssMfg3x => "DLSS Multi Frame Gen: 3x",
            Self::DlssMfg4x => "DLSS Multi Frame Gen: 4x",
            Self::FsrFrameGen => "FSR Frame Generation",
        }
    }

    pub(crate) fn badge(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::DlssMfg2x => Some("MFG 2X"),
            Self::DlssMfg3x => Some("MFG 3X"),
            Self::DlssMfg4x => Some("MFG 4X"),
            Self::FsrFrameGen => Some("FSR FG"),
        }
    }

    pub(crate) fn multiplier(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::DlssMfg2x | Self::FsrFrameGen => 2,
            Self::DlssMfg3x => 3,
            Self::DlssMfg4x => 4,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::DlssMfg2x => "dlss_mfg_2x",
            Self::DlssMfg3x => "dlss_mfg_3x",
            Self::DlssMfg4x => "dlss_mfg_4x",
            Self::FsrFrameGen => "fsr_fg",
        }
    }

    pub(crate) fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "dlss_mfg_2x" | "2x" => Some(Self::DlssMfg2x),
            "dlss_mfg_3x" | "3x" => Some(Self::DlssMfg3x),
            "dlss_mfg_4x" | "4x" => Some(Self::DlssMfg4x),
            "fsr_fg" | "fsr" => Some(Self::FsrFrameGen),
            _ => None,
        }
    }
}

/// Texture quality preset controlling mipmap LOD bias & top-mip streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextureQuality {
    Low,
    Medium,
    High,
}

impl TextureQuality {
    pub(crate) const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Low => "Low (+2.0 Mip Bias)",
            Self::Medium => "Medium (+1.0 Mip Bias)",
            Self::High => "High (0.0 Mip Bias)",
        }
    }

    pub(crate) fn default_mip_bias(self) -> f32 {
        match self {
            Self::High => 0.0,
            Self::Medium => 1.0,
            Self::Low => 2.0,
        }
    }

    pub(crate) fn drop_mips(self) -> u32 {
        match self {
            Self::High => 0,
            Self::Medium => 1,
            Self::Low => 2,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub(crate) fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

/// Complete graphics & display settings state.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GraphicsSettings {
    pub display_mode: DisplayMode,
    /// `0` means auto/native desktop resolution.
    pub output_width: u32,
    pub output_height: u32,
    /// `0` means auto/highest supported refresh rate.
    pub refresh_rate_hz: u32,
    pub aa_upscaler: AaUpscalerMode,
    pub upscale_quality: UpscaleQuality,
    pub custom_render_scale: u32,
    pub sharpness: u32,
    pub dlss_preset: DlssModelPreset,
    pub frame_gen: FrameGenMode,
    pub texture_quality: TextureQuality,
    pub mip_lod_bias_override: Option<f32>,
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            display_mode: DisplayMode::Windowed,
            output_width: 0,
            output_height: 0,
            refresh_rate_hz: 0,
            aa_upscaler: AaUpscalerMode::NativeAa,
            upscale_quality: UpscaleQuality::Quality,
            custom_render_scale: 67,
            sharpness: 50,
            dlss_preset: DlssModelPreset::Auto,
            frame_gen: FrameGenMode::Off,
            texture_quality: TextureQuality::High,
            mip_lod_bias_override: None,
        }
    }
}

impl GraphicsSettings {
    /// Automatically disables built-in AA whenever an external upscaler, DLAA,
    /// or `Off` is active so passes never double-process or conflict.
    pub(crate) fn built_in_aa_enabled(&self) -> bool {
        self.aa_upscaler == AaUpscalerMode::NativeAa
    }

    pub(crate) fn uses_dlss_presets(&self) -> bool {
        matches!(
            self.aa_upscaler,
            AaUpscalerMode::NvidiaDlss | AaUpscalerMode::NvidiaDlaa
        )
    }

    pub(crate) fn uses_quality_tiers(&self) -> bool {
        matches!(
            self.aa_upscaler,
            AaUpscalerMode::NvidiaDlss | AaUpscalerMode::AmdFsr3 | AaUpscalerMode::AmdFsr4
        )
    }

    pub(crate) fn uses_sharpness(&self) -> bool {
        matches!(
            self.aa_upscaler,
            AaUpscalerMode::NvidiaDlaa
                | AaUpscalerMode::NvidiaDlss
                | AaUpscalerMode::AmdFsr3
                | AaUpscalerMode::AmdFsr4
        )
    }

    pub(crate) fn effective_render_scale(&self) -> f32 {
        if !self.uses_quality_tiers() {
            return 1.0;
        }
        let pct = self.upscale_quality.scale_percent(self.custom_render_scale);
        pct as f32 / 100.0
    }

    pub(crate) fn internal_resolution(&self, output: (u32, u32)) -> (u32, u32) {
        let scale = self.effective_render_scale();
        if (scale - 1.0).abs() < 0.001 {
            return output;
        }
        let even = |v: f32, min_v: u32, max_v: u32| -> u32 {
            let rounded = (v.round() as u32).clamp(min_v, max_v);
            (rounded & !1).max(min_v)
        };
        (
            even(output.0 as f32 * scale, 320, output.0.max(320)),
            even(output.1 as f32 * scale, 180, output.1.max(180)),
        )
    }

    pub(crate) fn effective_mip_lod_bias(&self) -> f32 {
        self.mip_lod_bias_override
            .unwrap_or_else(|| self.texture_quality.default_mip_bias())
            .clamp(-2.0, 2.0)
    }

    pub(crate) fn effective_drop_mips(&self) -> u32 {
        self.texture_quality.drop_mips()
    }

    pub(crate) fn sanitize(&mut self) {
        self.custom_render_scale = self.custom_render_scale.clamp(33, 100);
        self.sharpness = self.sharpness.clamp(0, 100);
        if let Some(bias) = self.mip_lod_bias_override {
            if bias.is_nan() {
                self.mip_lod_bias_override = None;
            } else {
                self.mip_lod_bias_override = Some((bias.clamp(-2.0, 2.0) * 10.0).round() / 10.0);
            }
        }
        if (self.output_width == 0) != (self.output_height == 0) {
            self.output_width = 0;
            self.output_height = 0;
        }
    }

    pub(crate) fn to_json(&self) -> String {
        let bias = match self.mip_lod_bias_override {
            Some(v) => format!("{v:.1}"),
            None => "null".to_owned(),
        };
        format!(
            concat!(
                "{{\n",
                "  \"display_mode\": \"{}\",\n",
                "  \"output_width\": {},\n",
                "  \"output_height\": {},\n",
                "  \"refresh_rate_hz\": {},\n",
                "  \"aa_upscaler\": \"{}\",\n",
                "  \"upscale_quality\": \"{}\",\n",
                "  \"custom_render_scale\": {},\n",
                "  \"sharpness\": {},\n",
                "  \"dlss_preset\": \"{}\",\n",
                "  \"frame_gen\": \"{}\",\n",
                "  \"texture_quality\": \"{}\",\n",
                "  \"mip_lod_bias_override\": {}\n",
                "}}\n"
            ),
            self.display_mode.as_str(),
            self.output_width,
            self.output_height,
            self.refresh_rate_hz,
            self.aa_upscaler.as_str(),
            self.upscale_quality.as_str(),
            self.custom_render_scale,
            self.sharpness,
            self.dlss_preset.as_str(),
            self.frame_gen.as_str(),
            self.texture_quality.as_str(),
            bias,
        )
    }

    pub(crate) fn from_json(text: &str) -> Option<Self> {
        let mut s = Self::default();
        let mut any_key = false;
        for raw_line in text.lines() {
            let line = raw_line.trim().trim_end_matches(',');
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let key = k.trim().trim_matches('"');
            let val = v.trim();
            let unquoted = val.trim_matches('"');
            match key {
                "display_mode" => {
                    if let Some(m) = DisplayMode::from_str(unquoted) {
                        s.display_mode = m;
                        any_key = true;
                    }
                }
                "output_width" => {
                    if let Ok(n) = val.parse::<u32>() {
                        s.output_width = n;
                        any_key = true;
                    }
                }
                "output_height" => {
                    if let Ok(n) = val.parse::<u32>() {
                        s.output_height = n;
                        any_key = true;
                    }
                }
                "refresh_rate_hz" => {
                    if let Ok(n) = val.parse::<u32>() {
                        s.refresh_rate_hz = n;
                        any_key = true;
                    }
                }
                "aa_upscaler" => {
                    if let Some(m) = AaUpscalerMode::from_str(unquoted) {
                        s.aa_upscaler = m;
                        any_key = true;
                    }
                }
                "upscale_quality" => {
                    if let Some(q) = UpscaleQuality::from_str(unquoted) {
                        s.upscale_quality = q;
                        any_key = true;
                    }
                }
                "custom_render_scale" => {
                    if let Ok(n) = val.parse::<u32>() {
                        s.custom_render_scale = n;
                        any_key = true;
                    }
                }
                "sharpness" => {
                    if let Ok(n) = val.parse::<u32>() {
                        s.sharpness = n;
                        any_key = true;
                    }
                }
                "dlss_preset" => {
                    if let Some(p) = DlssModelPreset::from_str(unquoted) {
                        s.dlss_preset = p;
                        any_key = true;
                    }
                }
                "frame_gen" => {
                    if let Some(fg) = FrameGenMode::from_str(unquoted) {
                        s.frame_gen = fg;
                        any_key = true;
                    }
                }
                "texture_quality" => {
                    if let Some(tq) = TextureQuality::from_str(unquoted) {
                        s.texture_quality = tq;
                        any_key = true;
                    }
                }
                "mip_lod_bias_override" => {
                    if val == "null" {
                        s.mip_lod_bias_override = None;
                        any_key = true;
                    } else if let Ok(f) = val.parse::<f32>() {
                        s.mip_lod_bias_override = Some(f);
                        any_key = true;
                    }
                }
                _ => {}
            }
        }
        if !any_key {
            return None;
        }
        s.sanitize();
        Some(s)
    }
}

pub(crate) fn settings_path() -> PathBuf {
    if let Ok(custom) = std::env::var("VICTORY_SETTINGS_PATH") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app_data)
            .join("HUMAN")
            .join("graphics_settings.json");
    }
    PathBuf::from("graphics_settings.json")
}

pub(crate) fn load_or_default() -> GraphicsSettings {
    let path = settings_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => GraphicsSettings::from_json(&text).unwrap_or_default(),
        Err(_) => GraphicsSettings::default(),
    }
}

pub(crate) fn save_to_disk(settings: &GraphicsSettings) -> std::io::Result<()> {
    let path = settings_path();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, settings.to_json())?;
    std::fs::rename(&tmp, &path).or_else(|_| std::fs::write(&path, settings.to_json()))
}

static STATE: OnceLock<RwLock<GraphicsSettings>> = OnceLock::new();
static MIP_LOD_BIAS_BITS: AtomicU32 = AtomicU32::new(0);
static DROP_MIPS: AtomicU32 = AtomicU32::new(0);
static BUILT_IN_AA: AtomicBool = AtomicBool::new(true);
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn lock() -> &'static RwLock<GraphicsSettings> {
    STATE.get_or_init(|| {
        let loaded = load_or_default();
        sync_atomics(&loaded);
        RwLock::new(loaded)
    })
}

fn sync_atomics(s: &GraphicsSettings) {
    MIP_LOD_BIAS_BITS.store(s.effective_mip_lod_bias().to_bits(), Ordering::Relaxed);
    DROP_MIPS.store(s.effective_drop_mips(), Ordering::Relaxed);
    BUILT_IN_AA.store(s.built_in_aa_enabled(), Ordering::Relaxed);
    GENERATION.fetch_add(1, Ordering::Release);
}

pub(crate) fn init() {
    let _ = lock();
}

pub(crate) fn current() -> GraphicsSettings {
    lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub(crate) fn apply(mut next: GraphicsSettings, persist: bool) {
    next.sanitize();
    {
        let mut guard = lock().write().unwrap_or_else(|e| e.into_inner());
        *guard = next.clone();
    }
    sync_atomics(&next);
    if persist && let Err(err) = save_to_disk(&next) {
        tracing::warn!(%err, "failed to save graphics_settings.json");
    }
}

#[inline]
pub(crate) fn effective_mip_lod_bias() -> f32 {
    let _ = lock();
    f32::from_bits(MIP_LOD_BIAS_BITS.load(Ordering::Relaxed))
}

#[inline]
pub(crate) fn effective_drop_mips() -> u32 {
    let _ = lock();
    DROP_MIPS.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn built_in_aa_enabled() -> bool {
    let _ = lock();
    BUILT_IN_AA.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_preserves_all_fields() {
        let mut s = GraphicsSettings {
            display_mode: DisplayMode::Borderless,
            output_width: 3840,
            output_height: 2160,
            refresh_rate_hz: 120,
            aa_upscaler: AaUpscalerMode::NvidiaDlss,
            upscale_quality: UpscaleQuality::Balanced,
            custom_render_scale: 72,
            sharpness: 65,
            dlss_preset: DlssModelPreset::PresetK,
            frame_gen: FrameGenMode::DlssMfg3x,
            texture_quality: TextureQuality::Medium,
            mip_lod_bias_override: Some(-0.5),
        };
        s.sanitize();
        let json = s.to_json();
        let decoded = GraphicsSettings::from_json(&json).expect("valid json");
        assert_eq!(s, decoded);
    }

    #[test]
    fn built_in_aa_is_mutually_exclusive_with_upscalers() {
        let mut s = GraphicsSettings::default();
        assert!(s.built_in_aa_enabled());
        for mode in [
            AaUpscalerMode::Off,
            AaUpscalerMode::NvidiaDlaa,
            AaUpscalerMode::NvidiaDlss,
            AaUpscalerMode::AmdFsr3,
            AaUpscalerMode::AmdFsr4,
        ] {
            s.aa_upscaler = mode;
            assert!(
                !s.built_in_aa_enabled(),
                "built-in AA must be off when {mode:?} is active"
            );
        }
        s.aa_upscaler = AaUpscalerMode::NativeAa;
        assert!(s.built_in_aa_enabled());
    }

    #[test]
    fn internal_resolution_scales_cleanly_to_even_dims() {
        let mut s = GraphicsSettings {
            aa_upscaler: AaUpscalerMode::NvidiaDlss,
            upscale_quality: UpscaleQuality::Performance,
            ..Default::default()
        };
        assert_eq!(s.internal_resolution((3840, 2160)), (1920, 1080));
        s.aa_upscaler = AaUpscalerMode::NvidiaDlaa;
        assert_eq!(s.internal_resolution((3840, 2160)), (3840, 2160));
    }

    #[test]
    fn texture_quality_and_mip_bias_override() {
        let mut s = GraphicsSettings::default();
        assert_eq!(s.effective_mip_lod_bias(), 0.0);
        s.texture_quality = TextureQuality::Medium;
        assert_eq!(s.effective_mip_lod_bias(), 1.0);
        s.texture_quality = TextureQuality::Low;
        assert_eq!(s.effective_mip_lod_bias(), 2.0);
        s.mip_lod_bias_override = Some(-1.5);
        assert_eq!(s.effective_mip_lod_bias(), -1.5);
    }
}
