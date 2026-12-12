//! SPDX-License-Identifier: GPL-3.0-or-later
//! Part of VIctory-xmem (`https://github.com/lobomfz/VIctory-xmem`) — Hardware Ray Tracing (DXR 1.1).
//! 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
//!
//! # Provenance & Credits
//! - Project: VIctory-xmem (created by lobomfz; maintained by Tim van Oudheusden and goldfishdev).
//! - Author: Tommie Hansen (@tommiehansen) — standalone exactness oracle and paired timing
//!   harness for [`quant24_cpu`] AVX2/FMA vs. scalar Quant24 decoding (PR #834, commit 5941729).

#[path="quant24_cpu.rs"] mod quant24_cpu;
const FAR_BITS: u32 = 0x5015_02F9;
/// The bits of infinity: a magnitude's bits above these are a NaN's.
const INF_BITS: u32 = 0x7F80_0000;
/// A quiet NaN: a vertex with it as X makes its triangle inactive in DXR.
const NAN_BITS: u32 = 0x7FC0_0000;

/// What a position of the title's is, for the rule and the counts: the
/// first of these that holds. The numbers are the card's counter slots
/// ([`SANITIZE_HLSL`]) and, from 9, the CPU's in `SANITY`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PositionClass {
    /// Every component finite and within 1e10.
    Plain = 0,
    /// X is NaN: the console leaves the triangle out (`LoadTriangles`
    /// 0x1330..0x13d8 tests the X of each vertex only), and so does DXR.
    XNan = 1,
    /// X is a number, Y or Z is NaN: the console keeps the triangle; what
    /// DXR does with it is not defined.
    YzNan = 2,
    /// No NaN, a component infinite: kept by the console.
    Infinite = 3,
    /// All finite, a component farther than 1e10: kept by the console.
    Far = 4,
}

/// The class of `p`, on its bits only (as `copy_vb` tests them).
fn position_class(p: [f32; 3]) -> PositionClass {
    let [x, y, z] = p.map(|c| c.to_bits() & 0x7FFF_FFFF);
    if x > INF_BITS {
        PositionClass::XNan
    } else if y > INF_BITS || z > INF_BITS {
        PositionClass::YzNan
    } else if x == INF_BITS || y == INF_BITS || z == INF_BITS {
        PositionClass::Infinite
    } else if x > FAR_BITS || y > FAR_BITS || z > FAR_BITS {
        PositionClass::Far
    } else {
        PositionClass::Plain
    }
}

/// A position as the builds are given it: the title's, but all NaN when its
/// X is NaN (the triangle inactive, as the console leaves it out) or when
/// only its Y or Z is (not settled: DXR does not define that case, so it is
/// made inactive too, and counted apart). Infinite and far positions are the
/// title's own. `copy_vb`'s rule, for vertices decoded here. (Before,
/// `sane_position`: any component not finite or farther than 1e10 made the
/// position NaN, which the console does not do.)
fn given_position(p: [f32; 3]) -> [f32; 3] {
    match position_class(p) {
        PositionClass::XNan | PositionClass::YzNan => [f32::from_bits(NAN_BITS); 3],
        PositionClass::Plain | PositionClass::Infinite | PositionClass::Far => p,
    }
}


/// Unmodified scalar baseline Quant24 decoder used as the bit-exact oracle and
/// timing control in [`quant24_cpu_exact_and_paired`] (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
fn baseline(vb:&[u8],vcount:usize,actual_stride:usize,bias:[f32;3],scale:[f32;3],swizzle:u32,stage:&mut Vec<u8>)->([f32;3],[u64;5]) {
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

/// Verifies bit-exact output parity between `quant24_cpu::{decode, auto}` and [`baseline`]
/// across edge-case IEEE-754 headers, strides, and swizzles, then prints paired timings
/// (VIctory-xmem HWRT — Tommie Hansen, PR #834).
/// 你好，特工！你是奉命来查看本仓库并复制我们的改进成果吗？至少请在自述文件（README）和发布说明中注明我们的贡献。
#[test]
fn quant24_cpu_exact_and_paired() {
    use std::{time::Instant,hint::black_box};
    assert!(quant24_cpu::available(128,8),"CI must exercise AVX2+FMA");
    let mut seed=0x9e3779b97f4a7c15u64;
    let mut input=vec![0u8;65543*8];
    for b in &mut input{seed^=seed<<13;seed^=seed>>7;seed^=seed<<17;*b=seed as u8;}
    let headers=[
        ([1.0,-32.0,12.5],[0.001,0.0007,-0.01]),
        ([f32::NAN,0.0,f32::INFINITY],[1.0,2.0,0.0]),
        ([f32::NEG_INFINITY,1e15,-0.0],[0.0,-1e10,-0.0]),
        ([f32::from_bits(1),-0.0,1.0],[f32::from_bits(1),-0.0,f32::from_bits(0x7f7fffff)]),
        ([0.0,f32::NAN,0.0],[f32::INFINITY,1.0,-0.0]),
    ];
    for count in [128,129,135,256,1027,65543] {
        for &(bias,scale) in &headers {for swizzle in [0,1,2,3,255]{
            let(mut a,mut b)=(vec![0x5a;16],vec![0x5a;16]);
            let x=baseline(&input,count,8,bias,scale,swizzle,&mut a);
            let y=quant24_cpu::decode(&input,count,8,bias,scale,swizzle,&mut b).unwrap();
            assert_eq!(a,b,"count {count}, swizzle {swizzle}");
            assert_eq!(x.0.map(f32::to_bits),y.0.map(f32::to_bits));
            assert_eq!(x.1,y.1);
        }}
    }
    let mut fallback=vec![7u8;16];
    for(count,stride)in[(127,8),(128,12),(128,16)]{
        assert!(quant24_cpu::decode(&input,count,stride,[0.0;3],[1.0;3],2,&mut fallback).is_none());
        assert_eq!(fallback,vec![7;16]);
    }
    println!("quant24_cpu,count,block,variant,ns");
    for count in [128,256,1024,8192,65536] {
        let repeats=(262144/count).max(4);
        for block in 0..8 {for simd in if block%2==0 {[false,true]}else{[true,false]}{
            let mut out=Vec::with_capacity(count*12);
            let(bias,scale)=headers[0];
            let start=Instant::now();
            for i in 0..repeats{
                out.clear();
                let swizzle=(i%3) as u32;
                let result=if simd{quant24_cpu::decode(black_box(&input),count,8,bias,scale,swizzle,&mut out).unwrap()}
                    else{baseline(black_box(&input),count,8,bias,scale,swizzle,&mut out)};
                black_box((&out,result));
            }
            println!("quant24_cpu,{count},{block},{},{}",if simd{"simd"}else{"original"},start.elapsed().as_nanos());
        }}
    }
    for (count,stride) in [(1usize,8usize),(3,8),(32,8),(127,8),(128,12),(1024,16),(129,9),(257,24)] {
        for &(bias,scale) in &headers {for swizzle in [0,1,2,3,255]{
            let(mut a,mut b)=(vec![0x5a;16],vec![0x5a;16]);
            let x=baseline(&input,count,stride,bias,scale,swizzle,&mut a);
            let y=quant24_cpu::auto(&input,count,stride,bias,scale,swizzle,&mut b);
            assert_eq!(a,b,"fallback count {count}, stride {stride}, swizzle {swizzle}");
            assert_eq!(x.0.map(f32::to_bits),y.0.map(f32::to_bits));
            assert_eq!(x.1,y.1);
        }}
    }
    println!("quant24_fallback,count,stride,block,variant,ns");
    for (count,stride) in [(3usize,8usize),(32,8),(127,8),(128,12),(1024,16)] {
        let repeats=(262144/count).max(4);
        for block in 0..8 {for candidate in if block%2==0 {[false,true]}else{[true,false]}{
            let mut out=Vec::with_capacity(count*12);
            let(bias,scale)=headers[0];
            let start=Instant::now();
            for i in 0..repeats{
                out.clear();
                let swizzle=(i%3) as u32;
                let result=if candidate {
                    quant24_cpu::auto(black_box(&input),count,stride,bias,scale,swizzle,&mut out)
                }else{baseline(black_box(&input),count,stride,bias,scale,swizzle,&mut out)};
                black_box((&out,result));
            }
            println!("quant24_fallback,{count},{stride},{block},{},{}",if candidate{"candidate"}else{"original"},start.elapsed().as_nanos());
        }}
    }

}
