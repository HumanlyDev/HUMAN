//! Indirect mesh dispatches of pipelines drawn without mesh shaders (issue
//! #3). Each record's group count is on the GPU, so a pass of ours turns
//! the (clamped) records into two command lists for `ExecuteIndirect`:
//!
//! * for the mesh program run as compute: per record, the addresses of its
//!   `u0`-`u2` (root UAVs) in one buffer, then its dispatch;
//! * for the draw: per record, the address of its vertex records (`t0`),
//!   then an indexed draw of its triangles (or, for programs with
//!   per-primitive outputs, an unindexed draw of three vertices per
//!   primitive).
//!
//! Records follow each other in the buffer, so `t1` (indices) and `t2`
//! (per-primitive records) stay bound at the start of their regions: a
//! record's draw starts at its first index (`StartIndexLocation`) or its
//! first primitive's first vertex (`StartVertexLocation`, which
//! `SV_VertexID` includes).
//!
//! The pass is HLSL compiled by the system's compiler, like the argument
//! clamp ([`crate::indirect`]).
//!
//! shortcut: the buffer holds [`BYTES`] of output; records past it run
//! empty. The pass runs in one thread, so very long record lists cost.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

/// The output one indirect mesh dispatch may write (vertex, index and
/// per-primitive records of all its records' groups, with their regions'
/// alignment): a power of two, so the list's buffer is no bigger.
pub(crate) const BYTES: u64 = 32 << 20;
/// Bytes per compute command: three root UAV addresses, a dispatch, and
/// padding to keep addresses 8-byte aligned.
pub(crate) const COMPUTE_STRIDE: u32 = 40;
/// Bytes per draw command: a root SRV address and an indexed draw (padded)
/// or an unindexed one.
pub(crate) const fn draw_stride(expanded: bool) -> u32 {
    if expanded { 24 } else { 32 }
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), UAV(u0), UAV(u1), UAV(u2), UAV(u3)"
cbuffer Plan : register(b0) {
    uint records; uint stride; uint counted; uint capacity;
    uint vertex_bytes; uint primitives; uint prim_bytes; uint expanded;
    uint2 vertices; uint2 indices; uint2 prims; uint draws; uint unused;
};
// The title's records (clamped: x groups, then 1, 1) and their count.
RWByteAddressBuffer args : register(u0);
RWByteAddressBuffer count : register(u1);
RWByteAddressBuffer commands : register(u2);
// The list's budget buffer: words 4 and 8 hold the largest group count a
// record asked for and all the groups asked for (`host.rs` reads them), as
// the argument clamp of `indirect.rs` writes for records it bounds. This
// pass bypasses that clamp, so it must note its own records there.
RWByteAddressBuffer budget : register(u3);
uint2 at(uint2 base, uint offset) {
    uint lo = base.x + offset;
    return uint2(lo, base.y + (lo < base.x ? 1u : 0u));
}
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() {
    uint n = counted != 0 ? min(count[0], records) : records;
    // Groups of the records so far: where the next record's output starts.
    uint used = 0;
    uint largest = 0;
    uint all = 0;
    for (uint i = 0; i < records; i++) {
        uint asked = i < n ? args[i * stride] : 0u;
        uint g = asked;
        if (g > capacity - used) {
            g = 0;
        }
        if (i < n) {
            largest = max(largest, min(asked, 1u << 24));
            all = min(all + min(asked, 1u << 24), 0xffffffffu);
        }
        uint c = i * 40;
        commands.Store2(c, at(vertices, used * vertex_bytes));
        commands.Store2(c + 8, at(indices, used * primitives * 12));
        commands.Store2(c + 16, at(prims, used * prim_bytes));
        commands.Store3(c + 24, uint3(g, 1, 1));
        uint first = used * primitives * 3;
        uint d = draws + i * (expanded != 0 ? 24 : 32);
        commands.Store2(d, at(vertices, used * vertex_bytes));
        // Count, one instance, first index or vertex, then a base vertex
        // and first instance of 0 (indexed) or a first instance of 0.
        commands.Store4(d + 8, uint4(primitives * 3 * g, 1, first, 0));
        if (expanded == 0) {
            commands.Store(d + 24, 0);
        }
        used += g;
    }
    if (records > 0) {
        uint was;
        budget.InterlockedMax(4, largest, was);
        budget.InterlockedAdd(8, all, was);
    }
}
"#;

pub(crate) struct Convert {
    pub(crate) root: ID3D12RootSignature,
    pub(crate) pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Convert {}
// SAFETY: as above.
unsafe impl Sync for Convert {}

/// The conversion pass on the host device, made once.
pub(crate) fn convert() -> Option<&'static Convert> {
    static CONVERT: std::sync::OnceLock<Option<Convert>> = std::sync::OnceLock::new();
    CONVERT
        .get_or_init(|| {
            let device = &crate::host::host()?.device;
            match make(device) {
                Ok(c) => Some(c),
                Err(e) => {
                    tracing::warn!(error = %e, "no mesh fallback argument pass: indirect mesh dispatches dropped");
                    None
                }
            }
        })
        .as_ref()
}

fn make(device: &ID3D12Device) -> windows::core::Result<Convert> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            s!("mesh_indirect"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!(
                "mesh fallback argument pass: {}",
                String::from_utf8_lossy(text)
            );
        }
        return Err(e);
    }
    let code = code.ok_or_else(windows::core::Error::empty)?;
    let root = unsafe { root_signature(device)? };
    // SAFETY: the blob's own bytes, and the root signature above outlives the
    // description.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let pso = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        })?;
        Ok(Convert { root, pso })
    }
}

/// The pass's root signature, built here rather than taken from the shader's
/// `[RootSignature]`: Wine's compiler does not embed a signature that
/// `CreateRootSignature` accepts whole.
fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    let mut params = [D3D12_ROOT_PARAMETER1::default(); 5];
    params[0] = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: 0,
                RegisterSpace: 0,
                Num32BitValues: 16,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    for (i, param) in params.iter_mut().enumerate().skip(1) {
        *param = D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: i as u32 - 1,
                    RegisterSpace: 0,
                    Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
    }
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
            },
        },
    };
    // SAFETY: the description points at the array above, which lives through
    // the call; the blob's bytes are read before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if let Err(e) = D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)) {
            if let Some(error) = error {
                let text = std::slice::from_raw_parts(
                    error.GetBufferPointer().cast::<u8>(),
                    error.GetBufferSize(),
                );
                tracing::warn!(
                    "mesh fallback argument pass: {}",
                    String::from_utf8_lossy(text)
                );
            }
            return Err(e);
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes)
    }
}

/// The command signatures a fallback pipeline's indirect mesh dispatches
/// execute, under its root signature `root` (`outputs`: the root
/// parameters of `u0`-`u2`; `vertices`: of `t0`).
pub(crate) struct Signatures {
    pub(crate) compute: ID3D12CommandSignature,
    pub(crate) draw: ID3D12CommandSignature,
}

pub(crate) fn signatures(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    outputs: [u32; 3],
    vertices: u32,
    expanded: bool,
) -> windows::core::Result<Signatures> {
    let uav = |index| D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_UNORDERED_ACCESS_VIEW,
        Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
            UnorderedAccessView: D3D12_INDIRECT_ARGUMENT_DESC_0_4 {
                RootParameterIndex: index,
            },
        },
    };
    let plain = |kind| D3D12_INDIRECT_ARGUMENT_DESC {
        Type: kind,
        ..Default::default()
    };
    let compute = [
        uav(outputs[0]),
        uav(outputs[1]),
        uav(outputs[2]),
        plain(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH),
    ];
    let draw = [
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_SHADER_RESOURCE_VIEW,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                ShaderResourceView: D3D12_INDIRECT_ARGUMENT_DESC_0_3 {
                    RootParameterIndex: vertices,
                },
            },
        },
        plain(if expanded {
            D3D12_INDIRECT_ARGUMENT_TYPE_DRAW
        } else {
            D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED
        }),
    ];
    let make = |args: &[D3D12_INDIRECT_ARGUMENT_DESC], stride| {
        let desc = D3D12_COMMAND_SIGNATURE_DESC {
            ByteStride: stride,
            NumArgumentDescs: args.len() as u32,
            pArgumentDescs: args.as_ptr(),
            NodeMask: 0,
        };
        let mut signature: Option<ID3D12CommandSignature> = None;
        // SAFETY: the description points at live arguments.
        unsafe { device.CreateCommandSignature(&desc, root, &mut signature)? };
        signature.ok_or_else(windows::core::Error::empty)
    };
    Ok(Signatures {
        compute: make(&compute, COMPUTE_STRIDE)?,
        draw: make(&draw, draw_stride(expanded))?,
    })
}

/// Where an indirect mesh dispatch's output goes in its buffer, and how
/// many groups fit: vertex records at 0, indices at `indices`, per-primitive
/// records at `prims`; `bytes` in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Regions {
    pub(crate) capacity: u32,
    pub(crate) indices: u64,
    pub(crate) prims: u64,
    pub(crate) index_bytes: u64,
    pub(crate) bytes: u64,
}

pub(crate) fn regions(layout: &victory_shader::emit::MeshLayout) -> Regions {
    let per_group: u64 = layout.bytes(1).iter().sum();
    // Alignment adds at most 2 * 255 bytes, the end 16.
    let room = BYTES - 1024;
    let capacity = (room / per_group.max(1)).clamp(1, u64::from(u32::MAX)) as u32;
    let [v, i, p] = layout.bytes(capacity);
    let aligned = |n: u64| n.next_multiple_of(256);
    Regions {
        capacity,
        indices: aligned(v),
        prims: aligned(v) + aligned(i),
        index_bytes: i,
        // At least a little past `u2`'s start (see `draw`).
        bytes: aligned(v) + aligned(i) + p.max(16),
    }
}

/// The pass's root constants (see `SOURCE`'s `Plan`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan(
    (records, stride, counted): (u32, u32, bool),
    layout: &victory_shader::emit::MeshLayout,
    regions: &Regions,
    expanded: bool,
    data: u64,
    draws: u32,
) -> [u32; 16] {
    let split = |a: u64| [a as u32, (a >> 32) as u32];
    let [v, _, p] = layout.bytes(1);
    let [vl, vh] = split(data);
    let [il, ih] = split(data + regions.indices);
    let [pl, ph] = split(data + regions.prims);
    [
        records,
        stride,
        u32::from(counted),
        regions.capacity,
        v as u32,
        layout.max_primitives,
        p as u32,
        u32::from(expanded),
        vl,
        vh,
        il,
        ih,
        pl,
        ph,
        draws,
        0,
    ]
}

/// Records the pass: `records` title records `stride` bytes apart at
/// `args` (and their count at `count`, if the title gives one), both in
/// UNORDERED_ACCESS; the commands go to `commands`, in UNORDERED_ACCESS
/// too. Replaces the list's compute root signature and pipeline.
pub(crate) fn record(
    list: &ID3D12GraphicsCommandList,
    c: &Convert,
    plan: &[u32; 16],
    args: u64,
    count: Option<u64>,
    commands: u64,
    budget: u64,
) {
    // SAFETY: an open list; our root signature and pipeline, and buffers
    // the caller's list keeps alive.
    unsafe {
        list.SetComputeRootSignature(&c.root);
        list.SetPipelineState(&c.pso);
        list.SetComputeRoot32BitConstants(0, 16, plan.as_ptr().cast(), 0);
        list.SetComputeRootUnorderedAccessView(1, args);
        list.SetComputeRootUnorderedAccessView(2, count.unwrap_or(args));
        list.SetComputeRootUnorderedAccessView(3, commands);
        list.SetComputeRootUnorderedAccessView(4, budget);
        list.Dispatch(1, 1, 1);
    }
}

#[cfg(test)]
mod tests;
