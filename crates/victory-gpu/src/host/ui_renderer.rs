//! Shared dark-themed translucent UI renderer (`backdrop-blur`) and crisp
//! anti-aliased RGBA8 canvas used by both the Graphics & Display Settings Menu
//! and the in-game Framerate Overlay.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use super::{Host, transition};

/// Shared visual language for the Settings Menu and Framerate Overlay.
pub(super) struct UiTheme;

impl UiTheme {
    pub(super) const BG_GLASS: [u8; 4] = [14, 17, 23, 208];
    pub(super) const BG_CARD: [u8; 4] = [22, 27, 38, 224];
    pub(super) const BG_HEADER: [u8; 4] = [18, 23, 33, 232];
    pub(super) const BG_MODAL: [u8; 4] = [16, 20, 28, 242];
    pub(super) const BORDER_GLASS: [u8; 4] = [255, 255, 255, 34];
    pub(super) const BORDER_ACCENT: [u8; 4] = [56, 189, 248, 160];
    pub(super) const ACCENT: [u8; 4] = [56, 189, 248, 255];
    pub(super) const ACCENT_SOFT: [u8; 4] = [56, 189, 248, 48];
    pub(super) const TEXT_PRIMARY: [u8; 4] = [241, 245, 249, 255];
    pub(super) const TEXT_SECONDARY: [u8; 4] = [148, 163, 184, 255];
    pub(super) const TEXT_DISABLED: [u8; 4] = [82, 96, 117, 255];
    pub(super) const EMERALD: [u8; 4] = [52, 211, 153, 255];
    pub(super) const EMERALD_SOFT: [u8; 4] = [52, 211, 153, 42];
    pub(super) const AMBER: [u8; 4] = [251, 191, 36, 255];
    pub(super) const AMBER_SOFT: [u8; 4] = [251, 191, 36, 42];
    pub(super) const CORAL: [u8; 4] = [248, 113, 113, 255];
    pub(super) const CORAL_SOFT: [u8; 4] = [248, 113, 113, 42];
    pub(super) const TRACK_BG: [u8; 4] = [45, 55, 72, 220];
}

#[inline]
fn blend_pixel(dst: &mut [u8], src: [u8; 4], alpha_override: u8) {
    let sa = ((u16::from(src[3]) * u16::from(alpha_override)) / 255) as u32;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
        dst[3] = 255;
        return;
    }
    let da = u32::from(dst[3]);
    let inv_sa = 255 - sa;
    let out_a = sa + (da * inv_sa) / 255;
    if out_a == 0 {
        return;
    }
    for c in 0..3 {
        let sc = u32::from(src[c]);
        let dc = u32::from(dst[c]);
        let premul = sc * sa + (dc * da * inv_sa) / 255;
        dst[c] = (premul / out_a).min(255) as u8;
    }
    dst[3] = out_a.min(255) as u8;
}

/// Crisp 5x7 bitmap glyph table covering printable ASCII (`0x20..=0x7E`),
/// including lowercase letters, digits, punctuation, and UI symbols.
#[rustfmt::skip]
fn glyph_5x7(c: u8) -> [u8; 7] {
    match c {
        b'a'..=b'z' => match c {
            b'a' => [0b00000, 0b00000, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111],
            b'b' => [0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110],
            b'c' => [0b00000, 0b00000, 0b01110, 0b10000, 0b10000, 0b10001, 0b01110],
            b'd' => [0b00001, 0b00001, 0b01111, 0b10001, 0b10001, 0b10001, 0b01111],
            b'e' => [0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110],
            b'f' => [0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000],
            b'g' => [0b00000, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110],
            b'h' => [0b10000, 0b10000, 0b10110, 0b11001, 0b10001, 0b10001, 0b10001],
            b'i' => [0b00100, 0b00000, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110],
            b'j' => [0b00010, 0b00000, 0b00110, 0b00010, 0b00010, 0b10010, 0b01100],
            b'k' => [0b10000, 0b10000, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010],
            b'l' => [0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
            b'm' => [0b00000, 0b00000, 0b11010, 0b10101, 0b10101, 0b10001, 0b10001],
            b'n' => [0b00000, 0b00000, 0b10110, 0b11001, 0b10001, 0b10001, 0b10001],
            b'o' => [0b00000, 0b00000, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110],
            b'p' => [0b00000, 0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000],
            b'q' => [0b00000, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001],
            b'r' => [0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000],
            b's' => [0b00000, 0b00000, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110],
            b't' => [0b01000, 0b01000, 0b11100, 0b01000, 0b01000, 0b01001, 0b00110],
            b'u' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101],
            b'v' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
            b'w' => [0b00000, 0b00000, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010],
            b'x' => [0b00000, 0b00000, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001],
            b'y' => [0b00000, 0b10001, 0b10001, 0b01111, 0b00001, 0b10001, 0b01110],
            b'z' => [0b00000, 0b00000, 0b11111, 0b00010, 0b00100, 0b01000, 0b11111],
            _ => [0; 7],
        },
        b'+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        b'!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        b'?' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100],
        b'&' => [0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101],
        b'\'' => [0b00100, 0b00100, 0b01000, 0b00000, 0b00000, 0b00000, 0b00000],
        b';' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b01000],
        b'*' => [0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000],
        _ => super::textbox::glyph(c),
    }
}

/// CPU-side RGBA8 drawing surface for crisp UI panels.
pub(super) struct UiCanvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl UiCanvas {
    pub(super) fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    pub(super) fn resize(&mut self, width: u32, height: u32) {
        if (self.width, self.height) != (width, height) {
            self.width = width;
            self.height = height;
            self.pixels.resize((width * height * 4) as usize, 0);
        }
    }

    pub(super) fn clear(&mut self) {
        self.pixels.fill(0);
    }

    pub(super) fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: [u8; 4]) {
        if w <= 0 || h <= 0 || color[3] == 0 {
            return;
        }
        let x0 = x.max(0) as u32;
        let y0 = y.max(0) as u32;
        let x1 = (x + w).min(self.width as i32).max(0) as u32;
        let y1 = (y + h).min(self.height as i32).max(0) as u32;
        for py in y0..y1 {
            let row = (py * self.width) as usize;
            for px in x0..x1 {
                let idx = (row + px as usize) * 4;
                blend_pixel(&mut self.pixels[idx..idx + 4], color, 255);
            }
        }
    }

    pub(super) fn fill_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: [u8; 4],
    ) {
        if w <= 0 || h <= 0 || color[3] == 0 {
            return;
        }
        let r = radius.min(w / 2).min(h / 2).max(0) as f32;
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        let cx0 = x as f32 + r;
        let cy0 = y as f32 + r;
        let cx1 = (x + w) as f32 - r;
        let cy1 = (y + h) as f32 - r;

        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let row = (py as u32 * self.width) as usize;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let dx = if fx < cx0 {
                    cx0 - fx
                } else if fx > cx1 {
                    fx - cx1
                } else {
                    0.0
                };
                let dy = if fy < cy0 {
                    cy0 - fy
                } else if fy > cy1 {
                    fy - cy1
                } else {
                    0.0
                };
                let dist = (dx * dx + dy * dy).sqrt() - r;
                if dist <= 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0);
                    let alpha = (cov * 255.0).round() as u8;
                    let idx = (row + px as usize) * 4;
                    blend_pixel(&mut self.pixels[idx..idx + 4], color, alpha);
                }
            }
        }
    }

    pub(super) fn stroke_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        thickness: f32,
        color: [u8; 4],
    ) {
        if w <= 0 || h <= 0 || color[3] == 0 {
            return;
        }
        let r = radius.min(w / 2).min(h / 2).max(0) as f32;
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        let cx0 = x as f32 + r;
        let cy0 = y as f32 + r;
        let cx1 = (x + w) as f32 - r;
        let cy1 = (y + h) as f32 - r;

        for py in y0..y1 {
            let fy = py as f32 + 0.5;
            let row = (py as u32 * self.width) as usize;
            for px in x0..x1 {
                let fx = px as f32 + 0.5;
                let dx = if fx < cx0 {
                    cx0 - fx
                } else if fx > cx1 {
                    fx - cx1
                } else {
                    0.0
                };
                let dy = if fy < cy0 {
                    cy0 - fy
                } else if fy > cy1 {
                    fy - cy1
                } else {
                    0.0
                };
                let dist = (dx * dx + dy * dy).sqrt() - r;
                if dist <= 0.5 && dist >= -thickness - 0.5 {
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (dist + thickness + 0.5).clamp(0.0, 1.0);
                    let cov = outer.min(inner);
                    if cov > 0.01 {
                        let alpha = (cov * 255.0).round() as u8;
                        let idx = (row + px as usize) * 4;
                        blend_pixel(&mut self.pixels[idx..idx + 4], color, alpha);
                    }
                }
            }
        }
    }

    pub(super) fn draw_hline(&mut self, x: i32, y: i32, w: i32, color: [u8; 4]) {
        self.fill_rect(x, y, w, 1, color);
    }

    pub(super) fn text_width(text: &str, scale: u32) -> i32 {
        (text.len() as i32) * 6 * scale as i32
    }

    pub(super) fn draw_text(&mut self, x: i32, y: i32, scale: u32, color: [u8; 4], text: &str) {
        let s = scale.max(1) as i32;
        for (i, &byte) in text.as_bytes().iter().enumerate() {
            let gx = x + (i as i32) * 6 * s;
            if gx + 5 * s <= 0 || gx >= self.width as i32 {
                continue;
            }
            let bits = glyph_5x7(byte);
            for (row, &pattern) in bits.iter().enumerate() {
                for col in 0..5 {
                    if (pattern >> (4 - col)) & 1 != 0 {
                        self.fill_rect(gx + col * s, y + (row as i32) * s, s, s, color);
                    }
                }
            }
        }
    }

    pub(super) fn draw_text_right(
        &mut self,
        right_x: i32,
        y: i32,
        scale: u32,
        color: [u8; 4],
        text: &str,
    ) {
        let w = Self::text_width(text, scale);
        self.draw_text(right_x - w, y, scale, color, text);
    }

    pub(super) fn draw_text_centered(
        &mut self,
        cx: i32,
        y: i32,
        scale: u32,
        color: [u8; 4],
        text: &str,
    ) {
        let w = Self::text_width(text, scale);
        self.draw_text(cx - w / 2, y, scale, color, text);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_text_wrapped(
        &mut self,
        x: i32,
        mut y: i32,
        max_w: i32,
        line_h: i32,
        scale: u32,
        color: [u8; 4],
        text: &str,
    ) {
        let max_chars = (max_w / (6 * scale.max(1) as i32)).max(8) as usize;
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                if !line.is_empty() && line.len() + 1 + word.len() > max_chars {
                    self.draw_text(x, y, scale, color, &line);
                    y += line_h;
                    line.clear();
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            if !line.is_empty() {
                self.draw_text(x, y, scale, color, &line);
                y += line_h;
            } else {
                y += line_h / 2;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_pill(
        &mut self,
        x: i32,
        y: i32,
        h: i32,
        pad_x: i32,
        scale: u32,
        bg: [u8; 4],
        border: [u8; 4],
        fg: [u8; 4],
        text: &str,
    ) -> i32 {
        let w = Self::text_width(text, scale) + pad_x * 2;
        let r = h / 2;
        self.fill_rounded_rect(x, y, w, h, r, bg);
        self.stroke_rounded_rect(x, y, w, h, r, 1.0, border);
        let text_y = y + (h - 7 * scale.max(1) as i32) / 2;
        self.draw_text(x + pad_x, text_y, scale, fg, text);
        w
    }

    pub(super) fn draw_slider(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        frac: f32,
        enabled: bool,
        focused: bool,
    ) {
        let track_h = 6;
        let track_y = y + (h - track_h) / 2;
        self.fill_rounded_rect(x, track_y, w, track_h, 3, UiTheme::TRACK_BG);
        let f = frac.clamp(0.0, 1.0);
        let fill_w = ((w as f32) * f).round() as i32;
        let fill_col = if !enabled {
            UiTheme::TEXT_DISABLED
        } else {
            UiTheme::ACCENT
        };
        if fill_w > 0 {
            self.fill_rounded_rect(x, track_y, fill_w.max(4).min(w), track_h, 3, fill_col);
        }
        let knob_r = if focused { 7 } else { 6 };
        let knob_x = x + fill_w - knob_r;
        let knob_y = y + h / 2 - knob_r;
        let knob_col = if !enabled {
            UiTheme::TEXT_DISABLED
        } else if focused {
            UiTheme::TEXT_PRIMARY
        } else {
            [210, 224, 240, 255]
        };
        self.fill_rounded_rect(knob_x, knob_y, knob_r * 2, knob_r * 2, knob_r, knob_col);
    }

    pub(super) fn draw_progress_bar(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        frac: f32,
        bg: [u8; 4],
        fill: [u8; 4],
    ) {
        self.fill_rounded_rect(x, y, w, h, h / 2, bg);
        let fill_w = ((w as f32) * frac.clamp(0.0, 1.0)).round() as i32;
        if fill_w > 0 {
            self.fill_rounded_rect(x, y, fill_w.min(w), h, h / 2, fill);
        }
    }
}

const UI_UPLOAD_SLOTS: usize = 4;

/// GPU-backed RGBA8 UI surface with ring-buffered upload heaps.
pub(super) struct UiLayer {
    pub canvas: UiCanvas,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    texture: Option<ID3D12Resource>,
    turn: usize,
    needs_upload: bool,
    failed: bool,
}

// SAFETY: D3D12 resources are free-threaded; mapped pointers are only written under Presenter lock.
unsafe impl Send for UiLayer {}

impl UiLayer {
    pub(super) fn new(width: u32, height: u32) -> Self {
        Self {
            canvas: UiCanvas::new(width, height),
            pitch: 0,
            uploads: Vec::new(),
            texture: None,
            turn: 0,
            needs_upload: true,
            failed: false,
        }
    }

    pub(super) fn mark_dirty(&mut self) {
        self.needs_upload = true;
    }

    fn ensure_gpu(&mut self, host: &Host) -> bool {
        if self.failed {
            return false;
        }
        let w = self.canvas.width;
        let h = self.canvas.height;
        if self.texture.is_some() {
            return true;
        }
        let pitch = (w * 4).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(h);
        let Some(uploads) = (0..UI_UPLOAD_SLOTS)
            .map(|_| host.upload_buffer(bytes))
            .collect::<Option<Vec<_>>>()
        else {
            self.failed = true;
            return false;
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let mut tex: Option<ID3D12Resource> = None;
        // SAFETY: plain texture creation.
        let ok = unsafe {
            host.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    None,
                    &mut tex,
                )
                .is_ok()
        };
        if !ok || tex.is_none() {
            self.failed = true;
            return false;
        }
        self.pitch = pitch;
        self.uploads = uploads;
        self.texture = tex;
        self.needs_upload = true;
        true
    }
}

const BLUR_UI_HLSL: &str = r#"
Texture2D<float4> backdrop : register(t0);
Texture2D<float4> uiTex    : register(t1);
SamplerState sampLinear    : register(s0);

cbuffer UiParams : register(b0) {
    float2 uvMin;
    float2 uvSize;
    float2 texelSize;
    float  blurStrength;
    float  _pad;
};

struct VSOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

VSOut vs(uint id : SV_VertexID) {
    VSOut o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

float4 ps(VSOut i) : SV_Target {
    float4 ui = uiTex.SampleLevel(sampLinear, i.uv, 0);
    if (ui.a < 0.004) {
        discard;
    }
    float2 backUv = uvMin + i.uv * uvSize;
    float2 o = texelSize * blurStrength;
    float3 bg = 0.0;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2(-o.x, -o.y), 0).rgb * 0.075;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2( 0.0, -o.y), 0).rgb * 0.125;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2( o.x, -o.y), 0).rgb * 0.075;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2(-o.x,  0.0), 0).rgb * 0.125;
    bg += backdrop.SampleLevel(sampLinear, backUv,                       0).rgb * 0.200;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2( o.x,  0.0), 0).rgb * 0.125;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2(-o.x,  o.y), 0).rgb * 0.075;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2( 0.0,  o.y), 0).rgb * 0.125;
    bg += backdrop.SampleLevel(sampLinear, backUv + float2( o.x,  o.y), 0).rgb * 0.075;

    float3 outRgb = lerp(bg, ui.rgb, saturate(ui.a));
    return float4(outRgb, 1.0);
}
"#;

fn compile_ui(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: static HLSL source and NUL-terminated names.
    unsafe {
        D3DCompile(
            BLUR_UI_HLSL.as_ptr().cast(),
            BLUR_UI_HLSL.len(),
            s!("ui_blur"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            None,
        )?;
    }
    code.ok_or_else(windows::core::Error::empty)
}

/// D3D12 frosted-glass UI compositor (`backdrop-blur` + crisp alpha-blended canvas).
pub(super) struct UiRenderer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    format: DXGI_FORMAT,
    backdrop: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
    views: Vec<ID3D12DescriptorHeap>,
    step: u32,
    draw_seq: usize,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for UiRenderer {}

impl UiRenderer {
    pub(super) fn new(host: &Host, format: DXGI_FORMAT) -> windows::core::Result<Self> {
        let (vs, ps) = (
            compile_ui(s!("vs"), s!("vs_5_1"))?,
            compile_ui(s!("ps"), s!("ps_5_1"))?,
        );
        // SAFETY: valid device and compiled shaders.
        unsafe {
            let bytes = |b: &ID3DBlob| {
                std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize())
            };
            let device = &host.device;
            let range = D3D12_DESCRIPTOR_RANGE1 {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 2,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                    | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
            };
            let params = [
                D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: 0,
                            Num32BitValues: 8,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
                D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                            NumDescriptorRanges: 1,
                            pDescriptorRanges: &range,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
            ];
            let sampler = D3D12_STATIC_SAMPLER_DESC {
                Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
                MaxLOD: D3D12_FLOAT32_MAX,
                ShaderRegister: 0,
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                ..Default::default()
            };
            let root_desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
                Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
                Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                    Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                        NumParameters: params.len() as u32,
                        pParameters: params.as_ptr(),
                        NumStaticSamplers: 1,
                        pStaticSamplers: &sampler,
                        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
                    },
                },
            };
            let mut root_blob: Option<ID3DBlob> = None;
            D3D12SerializeVersionedRootSignature(&root_desc, &mut root_blob, None)?;
            let root_blob = root_blob.ok_or_else(windows::core::Error::empty)?;
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&root_blob))?;
            let pso = build_ui_pso(device, &root, &vs, &ps, format)?;
            Ok(Self {
                root,
                pso,
                format,
                backdrop: None,
                views: Vec::new(),
                step: device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
                draw_seq: 0,
            })
        }
    }

    pub(super) fn ensure_format(
        &mut self,
        host: &Host,
        format: DXGI_FORMAT,
    ) -> windows::core::Result<()> {
        if self.format == format {
            return Ok(());
        }
        let (vs, ps) = (
            compile_ui(s!("vs"), s!("vs_5_1"))?,
            compile_ui(s!("ps"), s!("ps_5_1"))?,
        );
        self.pso = build_ui_pso(&host.device, &self.root, &vs, &ps, format)?;
        self.format = format;
        Ok(())
    }

    pub(super) fn begin_frame(&mut self, slot_base: usize) {
        self.draw_seq = slot_base * 4;
    }

    /// Snapshots `back` (which must be in `COPY_SOURCE`) into the internal
    /// backdrop texture for frosted-glass `backdrop-blur` sampling.
    pub(super) fn snapshot_backdrop(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        let need_new = self
            .backdrop
            .as_ref()
            .is_none_or(|(_, w, h, f)| (*w, *h, *f) != (width, height, format));
        if need_new {
            if let Some((old, ..)) = self.backdrop.take() {
                super::retire(super::Retired::Resource(old));
            }
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(width),
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            let mut res: Option<ID3D12Resource> = None;
            // SAFETY: plain texture creation.
            let ok = unsafe {
                host.device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                        None,
                        &mut res,
                    )
                    .is_ok()
            };
            if !ok {
                return false;
            }
            if let Some(r) = res {
                self.backdrop = Some((r, width, height, format));
            } else {
                return false;
            }
        }
        let Some((backdrop_tex, ..)) = &self.backdrop else {
            return false;
        };
        // SAFETY: open command list, live resources.
        unsafe {
            list.ResourceBarrier(&[transition(
                backdrop_tex,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
            list.CopyResource(backdrop_tex, back);
            list.ResourceBarrier(&[transition(
                backdrop_tex,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            )]);
        }
        true
    }

    /// Draws `layer` onto `back` (which must be in `D3D12_RESOURCE_STATE_RENDER_TARGET`)
    /// at `(dst_x, dst_y)` with size `(dst_w, dst_h)` in output pixels.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_layer(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        (back_w, back_h): (u32, u32),
        layer: &mut UiLayer,
        (dst_x, dst_y, dst_w, dst_h): (u32, u32, u32, u32),
    ) {
        if !layer.ensure_gpu(host) {
            return;
        }
        let Some((backdrop_tex, ..)) = &self.backdrop else {
            return;
        };
        let Some(ui_tex) = &layer.texture else {
            return;
        };
        let (lw, lh) = (layer.canvas.width, layer.canvas.height);

        // SAFETY: open command list and live resources.
        unsafe {
            if std::mem::take(&mut layer.needs_upload) {
                layer.turn = (layer.turn + 1) % UI_UPLOAD_SLOTS;
                let (upload_res, mapped) = &layer.uploads[layer.turn];
                let src_row_bytes = (lw * 4) as usize;
                let dst_pitch = layer.pitch as usize;
                for y in 0..lh as usize {
                    let src_off = y * src_row_bytes;
                    let dst_off = y * dst_pitch;
                    std::ptr::copy_nonoverlapping(
                        layer.canvas.pixels.as_ptr().add(src_off),
                        mapped.add(dst_off),
                        src_row_bytes,
                    );
                }
                list.ResourceBarrier(&[transition(
                    ui_tex,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(upload_res),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                                Width: lw,
                                Height: lh,
                                Depth: 1,
                                RowPitch: layer.pitch,
                            },
                        },
                    },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(ui_tex),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                list.ResourceBarrier(&[transition(
                    ui_tex,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                )]);
            }

            let heap_idx = self.draw_seq;
            self.draw_seq += 1;
            while self.views.len() <= heap_idx {
                let Ok(heap) = host.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                }) else {
                    return;
                };
                self.views.push(heap);
            }
            let views = &self.views[heap_idx];
            let cpu = views.GetCPUDescriptorHandleForHeapStart();
            let gpu = views.GetGPUDescriptorHandleForHeapStart();

            let srv_back = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: self.format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            let srv_ui = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            host.device
                .CreateShaderResourceView(Some(backdrop_tex), Some(&srv_back), cpu);
            host.device.CreateShaderResourceView(
                Some(ui_tex),
                Some(&srv_ui),
                D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: cpu.ptr + self.step as usize,
                },
            );

            let constants: [u32; 8] = [
                (dst_x as f32 / back_w.max(1) as f32).to_bits(),
                (dst_y as f32 / back_h.max(1) as f32).to_bits(),
                (dst_w as f32 / back_w.max(1) as f32).to_bits(),
                (dst_h as f32 / back_h.max(1) as f32).to_bits(),
                (1.0 / back_w.max(1) as f32).to_bits(),
                (1.0 / back_h.max(1) as f32).to_bits(),
                3.2f32.to_bits(),
                0,
            ];

            let rtv = host.rtv(Some(back), None);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(&self.pso);
            list.SetGraphicsRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
            list.SetGraphicsRootDescriptorTable(1, gpu);
            list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: dst_x as f32,
                TopLeftY: dst_y as f32,
                Width: dst_w as f32,
                Height: dst_h as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: dst_x as i32,
                top: dst_y as i32,
                right: (dst_x + dst_w).min(back_w) as i32,
                bottom: (dst_y + dst_h).min(back_h) as i32,
            }]);
            list.DrawInstanced(3, 1, 0, 0);
        }
    }
}

fn build_ui_pso(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    vs: &ID3DBlob,
    ps: &ID3DBlob,
    format: DXGI_FORMAT,
) -> windows::core::Result<ID3D12PipelineState> {
    // SAFETY: valid device, root signature, and shader blobs.
    unsafe {
        let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE {
            pShaderBytecode: b.GetBufferPointer(),
            BytecodeLength: b.GetBufferSize(),
        };
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(root),
            VS: code(vs),
            PS: code(ps),
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        desc.RTVFormats[0] = format;
        desc.BlendState.RenderTarget[0].RenderTargetWriteMask =
            D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        device.CreateGraphicsPipelineState(&desc)
    }
}
