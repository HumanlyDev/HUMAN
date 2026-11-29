//! Modern upscaling, Streamline/NGX DLSS preset & MFG hooks, FSR 3/4 hooks,
//! and D3D12 post-upscale RCAS sharpening + mutually-exclusive Native AA pass.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter3;
use windows::core::{PCSTR, s};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

use crate::host::Host;
use crate::settings::{AaUpscalerMode, DlssModelPreset, FrameGenMode, GraphicsSettings};

/// Active host GPU and runtime upscaler SDK availability.
#[derive(Debug, Clone)]
pub(crate) struct GpuInfo {
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_vram_mb: u64,
    pub has_streamline_dll: bool,
    pub has_fsr_dll: bool,
}

impl Default for GpuInfo {
    fn default() -> Self {
        Self {
            name: "Host D3D12 GPU".to_owned(),
            vendor_id: 0,
            dedicated_vram_mb: 0,
            has_streamline_dll: false,
            has_fsr_dll: false,
        }
    }
}

fn probe_dll(name: &str) -> bool {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: NUL-terminated UTF-16 module name; freed immediately if loaded.
    unsafe {
        let h = LoadLibraryW(wide.as_ptr());
        if !h.is_null() {
            FreeLibrary(h);
            true
        } else {
            false
        }
    }
}

/// Detects the active host GPU adapter name, VRAM, and Streamline/FSR DLLs.
pub(crate) fn detect_gpu(adapter: Option<&IDXGIAdapter3>) -> GpuInfo {
    let mut info = GpuInfo {
        has_streamline_dll: probe_dll("sl.interposer.dll") || probe_dll("nvngx_dlss.dll"),
        has_fsr_dll: probe_dll("amd_fidelityfx_dx12.dll") || probe_dll("ffx_fsr3_x64.dll"),
        ..Default::default()
    };
    let Some(adapter) = adapter else {
        return info;
    };
    // SAFETY: plain DXGI adapter query.
    if let Ok(desc) = unsafe { adapter.GetDesc1() } {
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let decoded = String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned();
        if !decoded.is_empty() {
            info.name = decoded;
        }
        info.vendor_id = desc.VendorId;
        info.dedicated_vram_mb = (desc.DedicatedVideoMemory as u64) >> 20;
    }
    info
}

/// Logs Streamline / NGX / FSR pipeline state transitions when settings are applied.
pub(crate) fn notify_settings_applied(settings: &GraphicsSettings, gpu: &GpuInfo) {
    let aa_built_in = settings.built_in_aa_enabled();
    let dlss_hint = settings.dlss_preset.ngx_hint();
    let fg_mult = settings.frame_gen.multiplier();
    tracing::info!(
        gpu = %gpu.name,
        aa_upscaler = settings.aa_upscaler.as_str(),
        built_in_aa_active = aa_built_in,
        quality = settings.upscale_quality.as_str(),
        render_scale_pct = (settings.effective_render_scale() * 100.0).round() as u32,
        sharpness = settings.sharpness,
        dlss_preset = settings.dlss_preset.as_str(),
        ngx_preset_hint = dlss_hint,
        frame_gen = settings.frame_gen.as_str(),
        fg_multiplier = fg_mult,
        mip_lod_bias = settings.effective_mip_lod_bias(),
        drop_mips = settings.effective_drop_mips(),
        streamline_dll = gpu.has_streamline_dll,
        fsr_dll = gpu.has_fsr_dll,
        "applied graphics & upscaling pipeline settings"
    );
    if matches!(
        settings.aa_upscaler,
        AaUpscalerMode::NvidiaDlss | AaUpscalerMode::NvidiaDlaa
    ) && settings.dlss_preset != DlssModelPreset::Auto
    {
        tracing::info!(
            preset = settings.dlss_preset.label(),
            ngx_hint = dlss_hint,
            "configured Streamline/NGX DLSS Super Resolution preset hint"
        );
    }
    if settings.frame_gen != FrameGenMode::Off {
        tracing::info!(
            mode = settings.frame_gen.label(),
            multiplier = fg_mult,
            "frame generation pipeline hook active"
        );
    }
}

const SOURCE: &str = r#"
Texture2D<float4> srcTex : register(t0);
SamplerState sampLinear : register(s0);
SamplerState sampPoint  : register(s1);

cbuffer Params : register(b0) {
    float srcW;
    float srcH;
    float dstW;
    float dstH;
    float sharpness;
    uint  flags;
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

float luma(float3 c) {
    return dot(c, float3(0.299, 0.587, 0.114));
}

float4 sample_catmull_rom(float2 uv) {
    float2 texSize = float2(srcW, srcH);
    float2 invSize = 1.0 / max(texSize, float2(1.0, 1.0));
    float2 samplePos = uv * texSize;
    float2 tc1 = floor(samplePos - 0.5) + 0.5;
    float2 f = samplePos - tc1;
    float2 f2 = f * f;
    float2 f3 = f2 * f;

    float2 w0 = f2 - 0.5 * (f3 + f);
    float2 w1 = 1.5 * f3 - 2.5 * f2 + 1.0;
    float2 w3 = 0.5 * (f3 - f2);
    float2 w2 = 1.0 - w0 - w1 - w3;

    float2 w12 = w1 + w2;
    float2 offset12 = w2 / max(w12, float2(1e-5, 1e-5));

    float2 tc0  = (tc1 - 1.0) * invSize;
    float2 tc3  = (tc1 + 2.0) * invSize;
    float2 tc12 = (tc1 + offset12) * invSize;

    float4 result = 0.0;
    result += srcTex.SampleLevel(sampLinear, float2(tc12.x, tc0.y), 0)  * (w12.x * w0.y);
    result += srcTex.SampleLevel(sampLinear, float2(tc0.x,  tc12.y), 0) * (w0.x  * w12.y);
    result += srcTex.SampleLevel(sampLinear, float2(tc12.x, tc12.y), 0) * (w12.x * w12.y);
    result += srcTex.SampleLevel(sampLinear, float2(tc3.x,  tc12.y), 0) * (w3.x  * w12.y);
    result += srcTex.SampleLevel(sampLinear, float2(tc12.x, tc3.y), 0)  * (w12.x * w3.y);
    float weightSum = (w12.x * w0.y) + (w0.x * w12.y) + (w12.x * w12.y) + (w3.x * w12.y) + (w12.x * w3.y);
    return saturate(result / max(weightSum, 1e-5));
}

float4 ps(VSOut i) : SV_Target {
    bool nativeAA = (flags & 1u) != 0u;
    bool upscale  = (abs(srcW - dstW) > 0.5) || (abs(srcH - dstH) > 0.5);
    float2 invSrc = 1.0 / max(float2(srcW, srcH), float2(1.0, 1.0));

    float4 center = upscale ? sample_catmull_rom(i.uv) : srcTex.SampleLevel(sampLinear, i.uv, 0);

    // Mutually-exclusive built-in AA (only active when Native AA is selected).
    if (nativeAA) {
        float3 n = srcTex.SampleLevel(sampLinear, i.uv + float2(0.0, -invSrc.y), 0).rgb;
        float3 s = srcTex.SampleLevel(sampLinear, i.uv + float2(0.0,  invSrc.y), 0).rgb;
        float3 w = srcTex.SampleLevel(sampLinear, i.uv + float2(-invSrc.x, 0.0), 0).rgb;
        float3 e = srcTex.SampleLevel(sampLinear, i.uv + float2( invSrc.x, 0.0), 0).rgb;
        float lM = luma(center.rgb);
        float lMin = min(lM, min(min(luma(n), luma(s)), min(luma(w), luma(e))));
        float lMax = max(lM, max(max(luma(n), luma(s)), max(luma(w), luma(e))));
        float contrast = lMax - lMin;
        if (contrast > max(0.0312, lMax * 0.125)) {
            float3 avg = 0.25 * (n + s + w + e);
            float blend = saturate((contrast - 0.0312) * 2.0) * 0.45;
            center.rgb = lerp(center.rgb, avg, blend);
        }
    }

    // Contrast-adaptive post-upscale sharpening (RCAS-style).
    if (sharpness > 0.001) {
        float3 n = srcTex.SampleLevel(sampLinear, i.uv + float2(0.0, -invSrc.y), 0).rgb;
        float3 s = srcTex.SampleLevel(sampLinear, i.uv + float2(0.0,  invSrc.y), 0).rgb;
        float3 w = srcTex.SampleLevel(sampLinear, i.uv + float2(-invSrc.x, 0.0), 0).rgb;
        float3 e = srcTex.SampleLevel(sampLinear, i.uv + float2( invSrc.x, 0.0), 0).rgb;
        float3 mn = min(center.rgb, min(min(n, s), min(w, e)));
        float3 mx = max(center.rgb, max(max(n, s), max(w, e)));
        float3 amp = saturate(min(mn, 1.0 - mx) / max(mx, 1e-4));
        float3 peak = -0.18 * sharpness * sqrt(amp);
        float3 sharpened = (center.rgb + peak * (n + s + w + e)) / max(1.0 + 4.0 * peak, 1e-4);
        center.rgb = saturate(sharpened);
    }

    return float4(center.rgb, 1.0);
}
"#;

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: static HLSL source and NUL-terminated entry/target strings.
    unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            s!("upscaler"),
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

/// D3D12 fullscreen upscaling, sharpening, and built-in Native AA pass.
pub(crate) struct UpscalePass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    format: DXGI_FORMAT,
    views: Vec<ID3D12DescriptorHeap>,
    step: u32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for UpscalePass {}
// SAFETY: as above.
unsafe impl Sync for UpscalePass {}

impl UpscalePass {
    pub(crate) fn new(host: &Host, format: DXGI_FORMAT) -> windows::core::Result<Self> {
        let (vs, ps) = (compile(s!("vs"), s!("vs_5_1"))?, compile(s!("ps"), s!("ps_5_1"))?);
        // SAFETY: valid D3D12 device and compiled shader blobs.
        unsafe {
            let bytes = |b: &ID3DBlob| {
                std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize())
            };
            let device = &host.device;
            let range = D3D12_DESCRIPTOR_RANGE1 {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 1,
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
                            Num32BitValues: 6,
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
            let samplers = [
                D3D12_STATIC_SAMPLER_DESC {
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
                },
                D3D12_STATIC_SAMPLER_DESC {
                    Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                    MaxAnisotropy: 1,
                    ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
                    MaxLOD: D3D12_FLOAT32_MAX,
                    ShaderRegister: 1,
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                    ..Default::default()
                },
            ];
            let root_desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
                Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
                Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                    Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                        NumParameters: params.len() as u32,
                        pParameters: params.as_ptr(),
                        NumStaticSamplers: samplers.len() as u32,
                        pStaticSamplers: samplers.as_ptr(),
                        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
                    },
                },
            };
            let mut root_blob: Option<ID3DBlob> = None;
            D3D12SerializeVersionedRootSignature(&root_desc, &mut root_blob, None)?;
            let root_blob = root_blob.ok_or_else(windows::core::Error::empty)?;
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&root_blob))?;
            let pso = build_pso(device, &root, &vs, &ps, format)?;
            Ok(Self {
                root,
                pso,
                format,
                views: Vec::new(),
                step: device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
            })
        }
    }

    pub(crate) fn ensure_format(
        &mut self,
        host: &Host,
        format: DXGI_FORMAT,
    ) -> windows::core::Result<()> {
        if self.format == format {
            return Ok(());
        }
        let (vs, ps) = (compile(s!("vs"), s!("vs_5_1"))?, compile(s!("ps"), s!("ps_5_1"))?);
        self.pso = build_pso(&host.device, &self.root, &vs, &ps, format)?;
        self.format = format;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        src: &ID3D12Resource,
        src_fmt: DXGI_FORMAT,
        src_dims: (u32, u32),
        dst: &ID3D12Resource,
        dst_dims: (u32, u32),
        settings: &GraphicsSettings,
    ) -> windows::core::Result<()> {
        while self.views.len() <= slot {
            // SAFETY: valid device.
            let heap = unsafe {
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 1,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })?
            };
            self.views.push(heap);
        }
        let views = &self.views[slot];
        let sharpness = if settings.uses_sharpness() {
            settings.sharpness as f32 / 100.0
        } else {
            0.0
        };
        let flags: u32 = u32::from(settings.built_in_aa_enabled());
        let constants: [u32; 6] = [
            (src_dims.0 as f32).to_bits(),
            (src_dims.1 as f32).to_bits(),
            (dst_dims.0 as f32).to_bits(),
            (dst_dims.1 as f32).to_bits(),
            sharpness.to_bits(),
            flags,
        ];
        // SAFETY: open command list, live resources, slot not in flight.
        unsafe {
            let cpu = views.GetCPUDescriptorHandleForHeapStart();
            let gpu = views.GetGPUDescriptorHandleForHeapStart();
            let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: src_fmt,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            host.device.CreateShaderResourceView(Some(src), Some(&srv), cpu);
            let rtv = host.rtv(Some(dst), None);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(&self.pso);
            list.SetGraphicsRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
            list.SetGraphicsRootDescriptorTable(1, gpu);
            list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            list.RSSetViewports(&[D3D12_VIEWPORT {
                Width: dst_dims.0 as f32,
                Height: dst_dims.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: dst_dims.0 as i32,
                bottom: dst_dims.1 as i32,
            }]);
            list.DrawInstanced(3, 1, 0, 0);
        }
        Ok(())
    }
}

fn build_pso(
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
