//! Two presented planes as one image: the console's display puts the second
//! (the interface) over the first (the scene), each scaled to the screen.
//! Grand Theft Auto VI presents so on Series S.
//!
//! From the codec-d/cool_fox fork (641835a4, 581b0cb9).

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use crate::host::Host;

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0, visibility=SHADER_VISIBILITY_PIXEL), DescriptorTable(SRV(t0, numDescriptors=2), visibility=SHADER_VISIBILITY_PIXEL), SRV(t2, visibility=SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
cbuffer Tone : register(b0) { float sharpen; float shadow_lift; uint tone; uint unused; };
Texture2D<float4> scene : register(t0);
Texture2D<float4> over : register(t1);
// The ambient stand-in's night gate (ambient.rs NIGHT_AT, x), or a zeroed buffer.
StructuredBuffer<float4> night : register(t2);
SamplerState smooth_ : register(s0);
struct V { float4 at : SV_Position; float2 uv : TEXCOORD0; };
[RootSignature(RS)]
V vs(uint id : SV_VertexID) {
    V v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.at = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    float4 s = scene.SampleLevel(smooth_, v.uv, 0);
    if (tone != 0 && sharpen > 0.0) {
        uint sw, sh;
        scene.GetDimensions(sw, sh);
        if (sw > 1 && sh > 1) {
            float2 px = float2(1.0 / sw, 1.0 / sh);
            float3 n = scene.SampleLevel(smooth_, v.uv + float2(0.0, -px.y), 0).rgb;
            float3 so = scene.SampleLevel(smooth_, v.uv + float2(0.0, px.y), 0).rgb;
            float3 e = scene.SampleLevel(smooth_, v.uv + float2(px.x, 0.0), 0).rgb;
            float3 w = scene.SampleLevel(smooth_, v.uv + float2(-px.x, 0.0), 0).rgb;
            float3 c = s.rgb;
            float3 mn = min(c, min(min(n, so), min(e, w)));
            float3 mx = max(c, max(max(n, so), max(e, w)));
            float3 amp = sqrt(saturate(min(mn, 1.0 - mx) / max(mx, 1e-4)));
            float3 weight = amp * (-sharpen * 0.2);
            // Attenuate in deep shadows to avoid sharpening grain in dark areas.
            weight *= smoothstep(0.03, 0.12, dot(c, float3(0.2126, 0.7152, 0.0722)));
            s.rgb = saturate((c + (n + so + e + w) * weight) / (1.0 + 4.0 * weight));
        }
    }
    if (tone != 0 && shadow_lift > 0.0) {
        // After CAS, before the interface goes over: pure black stays 0, highlights stay intact.
        float lift = shadow_lift * saturate(night[0].x);
        float l = dot(s.rgb, float3(0.2126, 0.7152, 0.0722));
        if (lift > 0.0 && l > 1e-5) s.rgb = saturate(s.rgb * (1.0 + lift * exp(-l / 0.14)));
    }
    float4 o = over.SampleLevel(smooth_, v.uv, 0);
    return float4(max(o.rgb + s.rgb * (1 - saturate(o.a)), 0), 1);
}
// The interface plane alone, scaled, its premultiplied alpha kept: for frame
// generation, which composes it over every frame itself.
[RootSignature(RS)]
float4 plane(V v) : SV_Target {
    return over.SampleLevel(smooth_, v.uv, 0);
}
"#;

/// Parses a `0.0..=1.0` display tone strength (default `0.0` when unset,
/// non-positive, or invalid).
fn parse_strength(val: &str) -> f32 {
    val.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(0.0, |v| v.clamp(0.0, 1.0))
}

/// Optional 5-tap dark-attenuated Contrast Adaptive Sharpening on the 3D scene
/// plane only (`VICTORY_SHARPEN=0.0..=1.0`, default `0.0`). Never touches the
/// native UI overlay plane (`over`).
fn sharpen() -> f32 {
    static SHARP: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SHARP.get_or_init(|| {
        let s = parse_strength(&std::env::var("VICTORY_SHARPEN").unwrap_or_default());
        if s > 0.0 {
            tracing::info!(
                sharpen = s,
                "scene CAS sharpening active in display composer (VICTORY_SHARPEN)"
            );
        }
        s
    })
}

/// Night-gated shadow toe on the scene plane (`VICTORY_SHADOW_LIFT=0.0..=1.0`,
/// default `0.0`): `gain = 1 + lift * night_gate * exp(-l / 0.14)`, after CAS.
fn shadow_lift() -> f32 {
    static LIFT: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *LIFT.get_or_init(|| {
        let v = parse_strength(&std::env::var("VICTORY_SHADOW_LIFT").unwrap_or_default());
        if v > 0.0 {
            tracing::info!(
                lift = v,
                "night-gated shadow toe active in display composer (VICTORY_SHADOW_LIFT)"
            );
        }
        v
    })
}

/// A zeroed buffer the night gate's root view points at when the stand-in is
/// inactive, so the composer never binds a null root descriptor.
fn zero_va(host: &Host) -> windows::core::Result<u64> {
    static ZERO: std::sync::OnceLock<Option<ID3D12Resource>> = std::sync::OnceLock::new();
    let buffer = ZERO
        .get_or_init(|| host.uav_buffer(256))
        .as_ref()
        .ok_or_else(windows::core::Error::empty)?;
    // SAFETY: a live buffer of ours.
    Ok(unsafe { buffer.GetGPUVirtualAddress() })
}

pub(crate) struct Composer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    plane: ID3D12PipelineState,
    views: Vec<ID3D12DescriptorHeap>,
    step: u32,
    zero: u64,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Composer {}
// SAFETY: as above.
unsafe impl Sync for Composer {}

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointer is
    // ours.
    unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            s!("compose"),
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

impl Composer {
    pub(crate) fn new(host: &Host, format: DXGI_FORMAT) -> windows::core::Result<Self> {
        let (vs, ps, plane) = (
            compile(s!("vs"), s!("vs_5_1"))?,
            compile(s!("ps"), s!("ps_5_1"))?,
            compile(s!("plane"), s!("ps_5_1"))?,
        );
        // SAFETY: the blobs' own bytes, alive through the calls.
        unsafe {
            let bytes = |b: &ID3DBlob| {
                std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize())
            };
            let device = &host.device;
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
            let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE {
                pShaderBytecode: b.GetBufferPointer(),
                BytecodeLength: b.GetBufferSize(),
            };
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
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
            let pso = device.CreateGraphicsPipelineState(&desc)?;
            desc.PS = code(&plane);
            let plane = device.CreateGraphicsPipelineState(&desc)?;
            Ok(Composer {
                root,
                pso,
                plane,
                views: Vec::new(),
                step: device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
                zero: zero_va(host)?,
            })
        }
    }

    /// Each presenter command-list slot owns its own pair of SRVs. The swap
    /// chain may have several outstanding presents; the slot is selected by
    /// the completion fence, and its descriptors are only overwritten on reuse.
    ///
    /// The planes go into `rect` (left, top, width, height) of `back`, a
    /// render target of `back_size`; outside it is black (the bars of
    /// [`crate::pillarbox`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        back: &ID3D12Resource,
        back_size: (u32, u32),
        rect: (u32, u32, u32, u32),
    ) -> windows::core::Result<()> {
        self.record_tone(host, slot, list, planes, back, back_size, rect, true)
    }

    /// [`record`](Self::record), applying scene CAS and shadow toe only when
    /// `tone` is true (so tone runs once on the scene, before UI composition).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_tone(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        back: &ID3D12Resource,
        back_size: (u32, u32),
        rect: (u32, u32, u32, u32),
        tone: bool,
    ) -> windows::core::Result<()> {
        let pso = self.pso.clone();
        let black = [0.0, 0.0, 0.0, 1.0];
        self.draw(
            host,
            slot,
            list,
            &pso,
            planes,
            (back, back_size),
            rect,
            black,
            tone,
        )
    }

    /// `plane` (pixel-shader readable) scaled into `rect` of `target` (a
    /// render target of `size`), alpha and all, transparent around it. Uses
    /// `slot`'s views like [`record`](Self::record).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resample(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        plane: (&ID3D12Resource, DXGI_FORMAT),
        target: &ID3D12Resource,
        size: (u32, u32),
        rect: (u32, u32, u32, u32),
    ) -> windows::core::Result<()> {
        let pso = self.plane.clone();
        let clear = [0.0; 4];
        self.draw(
            host,
            slot,
            list,
            &pso,
            [plane, plane],
            (target, size),
            rect,
            clear,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        pso: &ID3D12PipelineState,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        (back, (back_width, back_height)): (&ID3D12Resource, (u32, u32)),
        (left, top, width, height): (u32, u32, u32, u32),
        around: [f32; 4],
        tone: bool,
    ) -> windows::core::Result<()> {
        while self.views.len() <= slot {
            let heap = unsafe {
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 2,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })?
            };
            self.views.push(heap);
        }
        let views = &self.views[slot];
        // SAFETY: an open list; the views are made in slots no frame in flight
        // reads; live textures.
        unsafe {
            let (cpu, gpu) = (
                views.GetCPUDescriptorHandleForHeapStart(),
                views.GetGPUDescriptorHandleForHeapStart(),
            );
            for (i, plane) in planes.iter().enumerate() {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: cpu.ptr + (i * self.step as usize),
                };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: plane.1,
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
                    .CreateShaderResourceView(Some(plane.0), Some(&desc), at);
            }
            let rtv = host.rtv(Some(back), None);
            if (left, top, width, height) != (0, 0, back_width, back_height) {
                list.ClearRenderTargetView(rtv, &around, None);
            }
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(pso);
            let words = [
                sharpen().to_bits(),
                shadow_lift().to_bits(),
                u32::from(tone),
                0u32,
            ];
            list.SetGraphicsRoot32BitConstants(0, 4, words.as_ptr().cast(), 0);
            list.SetGraphicsRootDescriptorTable(1, gpu);
            list.SetGraphicsRootShaderResourceView(
                2,
                crate::ambient::night_gate_va().unwrap_or(self.zero),
            );
            list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: left as f32,
                TopLeftY: top as f32,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: left as i32,
                top: top as i32,
                right: (left + width) as i32,
                bottom: (top + height) as i32,
            }]);
            list.DrawInstanced(3, 1, 0, 0);
        }
        Ok(())
    }
}

/// Select a legal float-sampled view of a display plane, preserving a typed
/// resource's format. Typeless resources use the corresponding display type.
pub(crate) fn view(d: &D3D12_RESOURCE_DESC) -> Option<DXGI_FORMAT> {
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.SampleDesc.Count != 1
        || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
    {
        return None;
    }
    match d.Format.0 {
        9 => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        23 => Some(DXGI_FORMAT_R10G10B10A2_UNORM),
        27 => Some(DXGI_FORMAT_R8G8B8A8_UNORM),
        90 => Some(DXGI_FORMAT_B8G8R8A8_UNORM),
        10 | 11 | 13 | 24 | 26 | 28 | 29 | 31 | 67 | 87 | 91 => Some(d.Format),
        _ => None,
    }
}

#[cfg(all(test, feature = "diagnostics"))]
mod tests {
    use super::*;

    #[test]
    fn composes_scaled_premultiplied_plane_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping display-plane readback: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut compositor = Composer::new(host, format).unwrap();
        let list = host.new_list().unwrap();
        let texture = |width: u64| -> ID3D12Resource {
            let mut resource = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_DEFAULT,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        None,
                        &mut resource,
                    )
                    .unwrap()
            };
            resource.unwrap()
        };
        // A half-red base at one resolution. The overlay at output resolution
        // contains transparent, half-opaque green and fully opaque blue pixels.
        let base = texture(1);
        let overlay = texture(3);
        let output = texture(3);
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let cmds = &list.list;
        unsafe {
            cmds.ClearRenderTargetView(host.rtv(Some(&base), None), &[0.5, 0.0, 0.0, 1.0], None);
            let overlay_rtv = host.rtv(Some(&overlay), None);
            let colors = [
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.5, 0.0, 0.5],
                [0.0, 0.0, 1.0, 1.0],
            ];
            for (i, color) in colors.iter().enumerate() {
                let rect = windows::Win32::Foundation::RECT {
                    left: i as i32,
                    right: i as i32 + 1,
                    top: 0,
                    bottom: 1,
                };
                cmds.ClearRenderTargetView(overlay_rtv, color, Some(&[rect]));
            }
            cmds.ResourceBarrier(&[
                crate::host::transition(&base, target, read),
                crate::host::transition(&overlay, target, read),
            ]);
            compositor
                .record(
                    host,
                    0,
                    cmds,
                    [(&base, format), (&overlay, format)],
                    &output,
                    (3, 1),
                    (0, 0, 3, 1),
                )
                .unwrap();
            cmds.ResourceBarrier(&[crate::host::transition(
                &output,
                target,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (buffer, footprint) =
                crate::capture::read_back(&host.device, cmds, &output).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let start = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pixels: [u8; 12] = std::slice::from_raw_parts(start, 12).try_into().unwrap();
            buffer.Unmap(0, None);
            for (actual, expected) in pixels
                .iter()
                .zip([128, 0, 0, 255, 64, 128, 0, 255, 0, 0, 255, 255])
            {
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "unexpected composite {pixels:?}"
                );
            }
            eprintln!("D3D12 display-plane readback RGBA: {pixels:?}");
        }
    }

    #[test]
    fn compiles_all_composer_shaders() {
        compile(s!("vs"), s!("vs_5_1")).unwrap();
        compile(s!("ps"), s!("ps_5_1")).unwrap();
        compile(s!("plane"), s!("ps_5_1")).unwrap();
    }
}

#[cfg(test)]
mod tone_tests {
    use super::parse_strength;

    #[test]
    fn strength_setting_parses_defaults_and_clamps() {
        assert_eq!(parse_strength(""), 0.0);
        assert_eq!(parse_strength("0"), 0.0);
        assert_eq!(parse_strength("-0.5"), 0.0);
        assert_eq!(parse_strength("NaN"), 0.0);
        assert_eq!(parse_strength("inf"), 0.0);
        assert_eq!(parse_strength("0.35"), 0.35);
        assert_eq!(parse_strength(" 0.6 "), 0.6);
        assert_eq!(parse_strength("2.5"), 1.0);
    }
}
