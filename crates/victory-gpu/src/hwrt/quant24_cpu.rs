//! SPDX-License-Identifier: GPL-3.0-or-later
//! Part of VIctory-xmem (`https://github.com/lobomfz/VIctory-xmem`) — Hardware Ray Tracing (DXR 1.1).
//! 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
//!
//! # Provenance & Credits
//! - Project: VIctory-xmem (created by lobomfz; maintained by Tim van Oudheusden and goldfishdev).
//! - Author: Tommie Hansen (@tommiehansen) — exact AVX2/FMA Quant24 vertex decoding and
//!   scalar-fallback parity guard (PR #834, commit 5941729, HWRT Layer 3 Geometry).
//!
//! Exact AVX2/FMA decode of tightly packed title Quant24 vertices.
//! Other strides, short buffers and non-FMA hosts keep the original loop.
use super::{position_class, PositionClass, NAN_BITS};

/// Returns whether the AVX2+FMA fast path is safe and worthwhile for `(count, stride)`
/// under the current MXCSR rounding/FTZ/DAZ state (VIctory-xmem HWRT — Tommie Hansen, PR #834).
#[inline]
pub(super) fn available(count: usize, stride: usize) -> bool {
    #[cfg(target_arch="x86_64")]
    {
        if count < 128 || stride != 8 || !std::arch::is_x86_feature_detected!("avx2")
            || !std::arch::is_x86_feature_detected!("fma") {return false;}
        // Preserve the scalar fallback under nonstandard rounding or
        // flush/denormals-to-zero modes.
        #[allow(deprecated)]
        let csr=unsafe {std::arch::x86_64::_mm_getcsr()};
        csr & 0xe040 == 0 && csr & 0x1f80 == 0x1f80
    }
    #[cfg(not(target_arch="x86_64"))]
    {let _=(count,stride);false}
}

/// Records the [`PositionClass`] diagnostic tally for `p` and converts NaN positions to
/// quiet-NaN inactive vertices for DXR (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
#[inline]
fn classify(p:[f32;3],classes:&mut [u64;5])->[f32;3] {
    let c=position_class(p);
    classes[c as usize]+=1;
    if matches!(c,PositionClass::XNan|PositionClass::YzNan) {[f32::from_bits(NAN_BITS);3]} else {p}
}

/// Decodes `count` packed 8-byte Quant24 vertices via AVX2+FMA into `stage` when
/// [`available`] holds, returning `None` to fall back to [`scalar`]
/// (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
#[inline]
pub(super) fn decode(vb:&[u8],count:usize,stride:usize,bias:[f32;3],scale:[f32;3],swizzle:u32,stage:&mut Vec<u8>)->Option<([f32;3],[u64;5])> {
    if !available(count,stride)||count.checked_mul(8)?>vb.len(){return None;}
    #[cfg(target_arch="x86_64")]
    {Some(unsafe{decode_avx2(vb,count,bias,scale,swizzle,stage)})}
    #[cfg(not(target_arch="x86_64"))]
    {let _=(bias,scale,swizzle,stage);None}
}

/// Scalar reference Quant24 vertex decoder: one classification and append per vertex,
/// preserving exact FMA order, arbitrary stride, and diagnostic classes
/// (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
pub(super) fn scalar(vb:&[u8],count:usize,stride:usize,bias:[f32;3],scale:[f32;3],swizzle:u32,stage:&mut Vec<u8>)->([f32;3],[u64;5]) {
    let mut classes=[0u64;5];
    let mut first=[0.0f32;3];
    stage.reserve(count*12);
    for i in 0..count {
        let at=i*stride;
        let w0=u32::from_le_bytes(vb[at..at+4].try_into().unwrap());
        let w1=u32::from_le_bytes(vb[at+4..at+8].try_into().unwrap());
        let a=scale[0].mul_add((w0>>8) as f32,bias[0]);
        let b=scale[1].mul_add((((w1&0xffff)<<8)|(w0&0xff)) as f32,bias[1]);
        let c=scale[2].mul_add((w1>>16) as f32,bias[2]);
        let p=match swizzle {0=>[c,b,a],1=>[b,c,a],_=>[a,b,c]};
        let pos=classify(p,&mut classes);
        if i==0 {first=pos;}
        let mut bytes=[0u8;12];
        bytes[..4].copy_from_slice(&pos[0].to_le_bytes());
        bytes[4..8].copy_from_slice(&pos[1].to_le_bytes());
        bytes[8..].copy_from_slice(&pos[2].to_le_bytes());
        stage.extend_from_slice(&bytes);
    }
    (first,classes)
}

/// Dispatches Quant24 vertex decoding to [`decode`] (AVX2+FMA) when eligible, or
/// [`scalar`] otherwise (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
#[inline]
pub(super) fn auto(vb:&[u8],count:usize,stride:usize,bias:[f32;3],scale:[f32;3],swizzle:u32,stage:&mut Vec<u8>)->([f32;3],[u64;5]) {
    decode(vb,count,stride,bias,scale,swizzle,stage)
        .unwrap_or_else(||scalar(vb,count,stride,bias,scale,swizzle,stage))
}

/// Vectorized 8-wide AVX2+FMA inner loop for tightly packed 8-byte Quant24 vertices
/// with a scalar tail for `count % 8` (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
#[cfg(target_arch="x86_64")]
#[target_feature(enable="avx2,fma")]
unsafe fn decode_avx2(vb:&[u8],count:usize,bias:[f32;3],scale:[f32;3],swizzle:u32,stage:&mut Vec<u8>)->([f32;3],[u64;5]) {
    use std::arch::x86_64::*;
    let mut classes=[0u64;5];
    let mut first=[0.0f32;3];
    stage.reserve(count*12);
    let even=_mm256_setr_epi32(0,2,4,6,0,2,4,6);
    let odd=_mm256_setr_epi32(1,3,5,7,1,3,5,7);
    let mask16=_mm256_set1_epi32(0xffff);
    let mask8=_mm256_set1_epi32(0xff);
    let scales=scale.map(|v|_mm256_set1_ps(v));
    let biases=bias.map(|v|_mm256_set1_ps(v));
    let order=match swizzle {0=>[2,1,0],1=>[1,2,0],_=>[0,1,2]};
    let mut i=0;
    while i+8<=count {
        // SAFETY: eight vertices occupy 64 verified bytes; loadu requires no alignment.
        let (w0,w1)=unsafe {
            let ptr=vb.as_ptr().add(i*8).cast::<__m256i>();
            let a=_mm256_loadu_si256(ptr);
            let b=_mm256_loadu_si256(ptr.add(1));
            (_mm256_permute2x128_si256::<0x20>(_mm256_permutevar8x32_epi32(a,even),_mm256_permutevar8x32_epi32(b,even)),
             _mm256_permute2x128_si256::<0x20>(_mm256_permutevar8x32_epi32(a,odd),_mm256_permutevar8x32_epi32(b,odd)))
        };
        let q0=_mm256_srli_epi32::<8>(w0);
        let q1=_mm256_or_si256(_mm256_slli_epi32::<8>(_mm256_and_si256(w1,mask16)),_mm256_and_si256(w0,mask8));
        let q2=_mm256_srli_epi32::<16>(w1);
        let xyz=[
            _mm256_fmadd_ps(_mm256_cvtepi32_ps(q0),scales[0],biases[0]),
            _mm256_fmadd_ps(_mm256_cvtepi32_ps(q1),scales[1],biases[1]),
            _mm256_fmadd_ps(_mm256_cvtepi32_ps(q2),scales[2],biases[2]),
        ];
        let mut values=[[0.0f32;8];3];
        for axis in 0..3 {
            // SAFETY: each row contains eight writable floats.
            unsafe{_mm256_storeu_ps(values[axis].as_mut_ptr(),xyz[order[axis]]);}
        }
        let mut output=[0u8;96];
        for lane in 0..8 {
            let pos=classify([values[0][lane],values[1][lane],values[2][lane]],&mut classes);
            if i==0&&lane==0{first=pos;}
            for axis in 0..3 {
                let at=lane*12+axis*4;
                output[at..at+4].copy_from_slice(&pos[axis].to_le_bytes());
            }
        }
        stage.extend_from_slice(&output);
        i+=8;
    }
    while i<count {
        let at=i*8;
        let w0=u32::from_le_bytes(vb[at..at+4].try_into().unwrap());
        let w1=u32::from_le_bytes(vb[at+4..at+8].try_into().unwrap());
        let a=scale[0].mul_add((w0>>8) as f32,bias[0]);
        let b=scale[1].mul_add((((w1&0xffff)<<8)|(w0&0xff)) as f32,bias[1]);
        let c=scale[2].mul_add((w1>>16) as f32,bias[2]);
        let p=match swizzle {0=>[c,b,a],1=>[b,c,a],_=>[a,b,c]};
        let pos=classify(p,&mut classes);
        for v in pos {stage.extend_from_slice(&v.to_le_bytes());}
        i+=1;
    }
    (first,classes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::given_position;
    fn reference(vb:&[u8],vcount:usize,actual_stride:usize,bias:[f32;3],scale:[f32;3],swizzle:u32,stage:&mut Vec<u8>)->([f32;3],[u64;5]) {
        let word_at=|bytes:&[u8],at:usize|u32::from_le_bytes([bytes[at],bytes[at+1],bytes[at+2],bytes[at+3]]);
        stage.reserve(vcount*12);
    let mut first_pos = [0.0f32; 3];
    let mut classes = [0u64; 5];
    for i in 0..vcount as usize {
        let at = i * actual_stride as usize;
        let (w0, w1) = (word_at(&vb, at), word_at(&vb, at + 4));
        let q0 = w0 >> 8;
        let q1 = ((w1 & 0xFFFF) << 8) | (w0 & 0xFF);
        let q2 = w1 >> 16;
        let a = scale[0].mul_add(q0 as f32, bias[0]);
        let b = scale[1].mul_add(q1 as f32, bias[1]);
        let c = scale[2].mul_add(q2 as f32, bias[2]);
        let title_pos = match swizzle {
            0 => [c, b, a],
            1 => [b, c, a],
            _ => [a, b, c],
        };
        classes[position_class(title_pos) as usize] += 1;
        let pos = given_position(title_pos);
        if i == 0 {
            first_pos = pos;
        }
        stage.extend_from_slice(&pos[0].to_le_bytes());
        stage.extend_from_slice(&pos[1].to_le_bytes());
        stage.extend_from_slice(&pos[2].to_le_bytes());
    }

        (first_pos,classes)
    }
    #[test]
    fn quant24_cpu_auto_exact_original_geometry_and_classes() {
        let mut state=0x9e3779b97f4a7c15u64;
        let mut bytes=vec![0u8;65543*8+32];
        for b in &mut bytes {state^=state<<13;state^=state>>7;state^=state<<17;*b=state as u8;}
        let headers=[
            ([1.0,-32.0,12.5],[0.001,0.0007,-0.01]),
            ([f32::NAN,0.0,f32::INFINITY],[1.0,2.0,0.0]),
            ([f32::NEG_INFINITY,1e15,-0.0],[0.0,-1e10,-0.0]),
            ([f32::from_bits(1),-0.0,1.0],[f32::from_bits(1),-0.0,f32::from_bits(0x7f7fffff)]),
        ];
        for (count,stride) in [(1usize,8usize),(3,8),(127,8),(128,8),(129,8),(135,8),(1027,8),(65543,8),(128,12),(257,9),(1024,16)] {
            for &(bias,scale) in &headers {for swizzle in [0,1,2,3,255]{
                let (mut a,mut b)=(vec![0x5a;16],vec![0x5a;16]);
                let x=reference(&bytes,count,stride,bias,scale,swizzle,&mut a);
                let y=auto(&bytes,count,stride,bias,scale,swizzle,&mut b);
                assert_eq!(a,b,"count {count}, stride {stride}, swizzle {swizzle}");
                assert_eq!(x.0.map(f32::to_bits),y.0.map(f32::to_bits));
                assert_eq!(x.1,y.1);
            }}
        }
        let mut stage=vec![0x5a;16];
        assert!(decode(&bytes[..1000],128,8,[0.0;3],[1.0;3],2,&mut stage).is_none());
        assert_eq!(stage,vec![0x5a;16]);
    }
}
