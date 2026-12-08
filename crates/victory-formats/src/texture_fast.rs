//! Fast bit-exact texture layout, offset, detile, and tile paths
//! (`VICTORY_DSTORAGE_FAST=1`, default OFF).
//!
//! Targets the real PGO hot spots in `victory_formats::texture`:
//! - `Layout::tiled` (450M block counts): O(1) precomputed `Flips` lookup table
//!   (eliminating the 160-pattern linear scan + 672-iter triple loop) + stack
//!   mip-size scratch (no `Vec` allocation).
//! - `Layout::offset` / `row` / `column` (293M block counts): 4-nibble LUT
//!   for `flip()` (4 table lookups vs 14-iter loop) + incremental GF(2) XOR
//!   stepping (`prefix_xor[c.trailing_ones()]`).
//! - `Layout::tile` & `Layout::detile` (479M block counts): thread-local 64-entry
//!   `WalkPlan` LRU cache (zero `Vec` allocs on hit) + upfront bounds proof +
//!   AVX-512 / AVX2 gather-store (`detile`) and load-scatter (`tile`) kernels.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// Precomputed bit-flip tables for one hardware swizzle pattern.
struct PrecomputedPattern {
    flips: Flips,
    /// Bitwise OR of all column flip masks (`flips[0]`).
    columns_mask: u32,
    /// Incremental GF(2) XOR table: `prefix_xor[axis][k] = flips[axis][0] ^ ... ^ flips[axis][k]`.
    /// Stepping coordinate `c -> c + 1` flips `prefix_xor[axis][c.trailing_ones()]`.
    prefix_xor: [[u32; COORD_BITS]; 3],
    /// 4-nibble lookup tables for O(1) random-access `flip(axis, c)` on 14-bit coords.
    nibble_lut: [[[u32; 16]; 4]; 3],
}

impl PrecomputedPattern {
    fn from_pattern(p: &Pattern) -> Self {
        let mut flips = [[0u32; COORD_BITS]; 3];
        for (bit, &coords) in p.bits.iter().enumerate() {
            for (axis, f) in flips.iter_mut().enumerate() {
                let mask = (coords >> (16 * axis)) & 0xffff;
                for (c, slot) in f.iter_mut().enumerate() {
                    if (mask >> c) & 1 != 0 {
                        *slot |= 1 << bit;
                    }
                }
            }
        }
        Self::from_flips(flips)
    }

    fn from_flips(flips: Flips) -> Self {
        let columns_mask = flips[0].iter().fold(0u32, |a, &f| a | f);
        let mut prefix_xor = [[0u32; COORD_BITS]; 3];
        let mut nibble_lut = [[[0u32; 16]; 4]; 3];
        for axis in 0..3 {
            let mut acc = 0u32;
            for k in 0..COORD_BITS {
                acc ^= flips[axis][k];
                prefix_xor[axis][k] = acc;
            }
            for nib in 0..4 {
                let base_bit = nib * 4;
                for val in 0..16usize {
                    let mut out = 0u32;
                    for b in 0..4 {
                        let bit = base_bit + b;
                        if bit < COORD_BITS && ((val >> b) & 1) != 0 {
                            out ^= flips[axis][bit];
                        }
                    }
                    nibble_lut[axis][nib][val] = out;
                }
            }
        }
        Self {
            flips,
            columns_mask,
            prefix_xor,
            nibble_lut,
        }
    }

    #[inline(always)]
    fn flip_coord(&self, axis: usize, c: u32) -> u32 {
        let lut = &self.nibble_lut[axis];
        lut[0][(c & 0xf) as usize]
            ^ lut[1][((c >> 4) & 0xf) as usize]
            ^ lut[2][((c >> 8) & 0xf) as usize]
            ^ lut[3][((c >> 12) & 0x3) as usize]
    }
}

/// Compact O(1) index table over `(swizzle 0..32, thick 0..2, element_log2 0..5, pipe_idx 0..2)`.
struct PatternCache {
    patterns: Box<[PrecomputedPattern]>,
    /// Index into `patterns`, or `u16::MAX` if no pattern exists for that tuple.
    index: [u16; 32 * 2 * 5 * 2],
}

impl PatternCache {
    fn build() -> Self {
        let patterns: Box<[PrecomputedPattern]> = patterns::PATTERNS
            .iter()
            .map(PrecomputedPattern::from_pattern)
            .collect();
        let mut index = [u16::MAX; 32 * 2 * 5 * 2];
        for (i, p) in patterns::PATTERNS.iter().enumerate() {
            let sw = p.swizzle.0 as usize;
            let el = p.element_log2 as usize;
            if sw >= 32 || el >= 5 {
                continue;
            }
            let th = usize::from(p.thick);
            let fill = |pipe_idx: usize, idx: &mut [u16]| {
                let slot = ((sw * 2 + th) * 5 + el) * 2 + pipe_idx;
                if idx[slot] == u16::MAX {
                    idx[slot] = i as u16;
                }
            };
            match p.pipes {
                None => {
                    fill(0, &mut index);
                    fill(1, &mut index);
                }
                Some(q) if q == Pipes::SERIES_X => fill(0, &mut index),
                Some(q) if q == Pipes::SERIES_S => fill(1, &mut index),
                Some(_) => {}
            }
        }
        Self { patterns, index }
    }

    #[inline]
    fn get(
        &self,
        swizzle: Swizzle,
        thick: bool,
        element_log2: u32,
        pipes: Pipes,
    ) -> Option<&PrecomputedPattern> {
        let pipe_idx = if pipes == Pipes::SERIES_X {
            0usize
        } else if pipes == Pipes::SERIES_S {
            1usize
        } else {
            return None;
        };
        let sw = swizzle.0 as usize;
        let el = element_log2 as usize;
        if sw >= 32 || el >= 5 {
            return None;
        }
        let slot = ((sw * 2 + usize::from(thick)) * 5 + el) * 2 + pipe_idx;
        let idx = self.index[slot];
        if idx == u16::MAX {
            None
        } else {
            Some(&self.patterns[idx as usize])
        }
    }
}

fn pattern_cache() -> &'static PatternCache {
    static CACHE: OnceLock<PatternCache> = OnceLock::new();
    CACHE.get_or_init(PatternCache::build)
}

#[inline]
fn lookup_pattern(
    swizzle: Swizzle,
    thick: bool,
    element_log2: u32,
    pipes: Pipes,
) -> Option<&'static PrecomputedPattern> {
    pattern_cache().get(swizzle, thick, element_log2, pipes)
}

/// Fast `Layout::tiled` using O(1) precomputed `Flips` and stack mip-size array.
pub(super) fn tiled_fast(d: Desc, block_log2: u32, pipes: Pipes, pipe_bank_xor: u32) -> Layout {
    let element_log2 = d.element_bytes.trailing_zeros();
    let bpe = u64::from(d.element_bytes);
    let block_bytes = 1u64 << block_log2;
    let thick = d.dimension == Dimension::Tex3d && (d.swizzle.standard() || d.swizzle.display());
    let block = if thick {
        let amp = (block_log2 - 10) / 3;
        let rest = (block_log2 - 10) % 3;
        let b = BLOCK_1K_3D[element_log2 as usize];
        [
            b[0] << amp,
            b[1] << (amp + rest / 2),
            b[2] << (amp + u32::from(rest != 0)),
        ]
    } else {
        let samples_log2 = d.samples.trailing_zeros();
        let elements_log2 = block_log2 - element_log2 - samples_log2;
        let wide = samples_log2 & 1 == 0 || block_log2 & 1 != 0;
        let w = (elements_log2 + u32::from(wide)) / 2;
        [1 << w, 1 << (elements_log2 - w), 1]
    };
    let slices = d.depth.next_multiple_of(block[2]);
    let three_d = d.dimension == Dimension::Tex3d;
    // `block[0]`, `block[1]`, `block[2]`, and `d.block` (1 or 4) are all powers of two.
    let bw_mask = block[0] - 1;
    let bh_mask = block[1] - 1;
    let bd_mask = block[2] - 1;
    let bd_shift = block[2].trailing_zeros();
    let dblock_shift = d.block.trailing_zeros();
    let dblock_mask = d.block - 1;
    let w0_els = (d.width.max(1) + dblock_mask) >> dblock_shift;
    let h0_els = (d.height.max(1) + dblock_mask) >> dblock_shift;
    let d0_els = d.depth.max(1);
    let align_pow2 = |v: u32, mask: u32| (v + mask) & !mask;
    let mip_depth = |i: u32| {
        if thick {
            (d0_els + (1u32 << i) - 1) >> i
        } else {
            1
        }
    };
    let depth_of = |i: u32| if three_d { (d.depth >> i).max(1) } else { 1 };
    let width = |i: u32| ((d.width >> i).max(1) + dblock_mask) >> dblock_shift;
    let height = |i: u32| ((d.height >> i).max(1) + dblock_mask) >> dblock_shift;
    let padded = |i: u32| {
        let add = (1u32 << i) - 1;
        ((w0_els + add) >> i, (h0_els + add) >> i)
    };
    let mut mips = Vec::with_capacity(d.mips as usize);
    let mut first_tail_mip = d.mips;
    let mut slice_size = 0u64;
    if d.mips == 1 {
        let w0 = width(0);
        let h0 = height(0);
        let pitch = align_pow2(w0, bw_mask);
        let rows = align_pow2(h0, bh_mask);
        mips.push(Mip {
            width: w0,
            height: h0,
            depth: depth_of(0),
            pitch,
            rows,
            depth_pitch: if three_d { slices } else { 1 },
            offset: 0,
            tail: None,
        });
        slice_size = u64::from(pitch) * u64::from(rows) * bpe * u64::from(d.samples);
    } else {
        let mut tail_max = block;
        if thick {
            match block_log2 % 3 {
                0 => tail_max[1] >>= 1,
                1 => tail_max[0] >>= 1,
                _ => tail_max[2] >>= 1,
            }
        } else {
            tail_max[0] >>= 1;
        }
        let effective = if thick {
            block_log2 - (block_log2 - 8) / 3
        } else {
            block_log2
        };
        let max_in_tail = match effective {
            8 => 0,
            9..=11 => 1 + (1 << (effective - 9)),
            _ => effective - 4,
        };
        let mut fixed = tail_max;
        if d.swizzle.z_order() && element_log2 <= 1 {
            let b = BLOCK_256_2D[element_log2 as usize];
            fixed[0] /= b[0] / BLOCK_256_2D[2][0];
            fixed[1] /= b[1] / BLOCK_256_2D[2][1];
        }
        let mut sizes = [0u64; MAX_MIPS as usize];
        for i in 0..d.mips {
            let (w, h) = padded(i);
            if w <= fixed[0] && h <= fixed[1] && d.mips - i <= max_in_tail {
                first_tail_mip = i;
                slice_size += block_bytes >> bd_shift;
                break;
            }
            let pitch = align_pow2(w, bw_mask);
            let rows = align_pow2(h, bh_mask);
            let depth = align_pow2(mip_depth(i), bd_mask);
            let one = u64::from(pitch) * u64::from(rows) * bpe;
            slice_size += one;
            sizes[i as usize] = one << bd_shift;
            mips.push(Mip {
                width: width(i),
                height: height(i),
                depth: depth_of(i),
                pitch,
                rows,
                depth_pitch: if three_d { depth } else { 1 },
                offset: 0,
                tail: None,
            });
        }
        let mut offset = if first_tail_mip < d.mips {
            block_bytes
        } else {
            0
        };
        for i in (0..first_tail_mip as usize).rev() {
            mips[i].offset = offset;
            offset += sizes[i];
        }
        let micro = if thick {
            let b = BLOCK_256_3D[element_log2 as usize];
            [b[0], b[1]]
        } else {
            BLOCK_256_2D[element_log2 as usize]
        };
        let thick_d_mask = BLOCK_256_3D[element_log2 as usize][2] - 1;
        let (mut pitch, mut rows) = (tail_max[0], tail_max[1]);
        for i in first_tail_mip..d.mips {
            let m = max_in_tail - 1 - (i - first_tail_mip);
            let offset = if m > 6 { 16 << m } else { m << 8 };
            let bits = |from: u32| {
                let mut v = offset >> from;
                // Extract 6 even bits (bits 0, 2, 4, 6, 8, 10) into bits 0..6.
                v &= 0x555;
                v = (v | (v >> 1)) & 0x333;
                v = (v | (v >> 2)) & 0x0f0f;
                (v | (v >> 4)) & 0x3f
            };
            let (mut x, mut y): (u32, u32) = (bits(9), bits(8));
            if block_log2 & 1 != 0 {
                std::mem::swap(&mut x, &mut y);
                if element_log2 & 1 != 0 {
                    y = (y << 1) | (x & 1);
                    x >>= 1;
                }
            }
            mips.push(Mip {
                width: width(i),
                height: height(i),
                depth: depth_of(i),
                pitch,
                rows,
                depth_pitch: if thick {
                    align_pow2(mip_depth(i), thick_d_mask)
                } else {
                    1
                },
                offset: 0,
                tail: Some(Tail {
                    offset,
                    x: x * micro[0],
                    y: y * micro[1],
                }),
            });
            pitch = (pitch >> 1).max(micro[0]);
            rows = (rows >> 1).max(micro[1]);
        }
    }
    let slice_size = slice_size << bd_shift;
    let slices = slices >> bd_shift;
    let flips = if d.samples == 1 {
        lookup_pattern(d.swizzle, thick, element_log2, pipes)
            .map(|p| p.flips)
            .or_else(|| flips(d.swizzle, thick, element_log2, pipes))
    } else {
        None
    };
    let xor = if d.swizzle.xor() {
        let p = pipes.pipes_log2;
        let banks = block_log2.saturating_sub(8 + p + 2).min(4);
        let mask = ((1 << p) - 1) | (((1 << banks) - 1) << (p + 2));
        ((pipe_bank_xor & mask) << 8) & ((1 << block_log2) - 1)
    } else {
        0
    };
    Layout {
        desc: d,
        block,
        thick,
        slices,
        slice_size,
        size: slice_size * u64::from(slices),
        alignment: block_bytes,
        first_tail_mip,
        mips,
        pipes,
        pipe_bank_xor: if d.swizzle.xor() { pipe_bank_xor } else { 0 },
        flips,
        xor,
    }
}

/// Fast `Layout::offset` using the precomputed 4-nibble LUT.
pub(super) fn offset_fast(layout: &Layout, mip: u32, x: u32, y: u32, z: u32) -> Result<u64, Error> {
    let m = layout.mips.get(mip as usize).ok_or(Error::Invalid)?;
    let depth = if layout.desc.dimension == Dimension::Tex3d {
        m.depth
    } else {
        layout.slices
    };
    let inside = x < m.width && y < m.height && z < depth;
    if !inside || !layout.addressable() {
        return Err(if inside {
            Error::Unsupported
        } else {
            Error::Invalid
        });
    }
    let (slice, _) = layout.split(z);
    let base = u64::from(slice) * layout.slice_size + m.offset;
    let Some(flips) = &layout.flips else {
        let row = u64::from(y) * u64::from(m.pitch) + u64::from(x);
        return Ok(base + row * u64::from(layout.desc.element_bytes));
    };
    let element_log2 = layout.desc.element_bytes.trailing_zeros();
    if let Some(pat) = lookup_pattern(layout.desc.swizzle, layout.thick, element_log2, layout.pipes)
    {
        let [bw, bh, _] = layout.block;
        let log2 = layout.alignment.trailing_zeros();
        let (tx, ty) = m.tail.map_or((0, 0), |t| (t.x, t.y));
        let yy = y + ty;
        let xx = x + tx;
        let row_blocks = u64::from(yy / bh) * u64::from(m.pitch / bw);
        let row_xor = pat.flip_coord(1, yy) ^ pat.flip_coord(2, z) ^ layout.xor;
        let col = (u64::from(xx / bw) << log2) | u64::from(pat.flip_coord(0, xx));
        return Ok(base + (row_blocks << log2) + (col ^ u64::from(row_xor)));
    }
    let (row, xor) = layout.row(flips, m, y, z);
    Ok(base + row + (layout.column(flips, m, x) ^ u64::from(xor)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WalkPlanKey {
    swizzle: u32,
    thick: bool,
    pipes_log2: u8,
    packers_log2: u8,
    element_bytes: u8,
    width: u32,
    height: u32,
    pitch: u32,
    bw: u32,
    bh: u32,
    alignment: u32,
    tail_x: u32,
    tail_y: u32,
}

struct WalkPlan {
    columns_mask: u32,
    chunk: Option<usize>,
    body: Vec<(usize, usize, usize)>,
    body_offsets: Vec<u32>,
    max_body_offset: usize,
    last: (usize, usize, usize),
    /// Per row `y`: `(row_byte_offset_in_mip, y_flip_xor)`.
    row_offsets: Vec<(usize, u32)>,
    max_row_bytes: usize,
    row_xor_or: u32,
    /// True iff `chunk` is a power of two and every offset in `body_offsets` is aligned to `chunk`
    /// (checked explicitly rather than assumed from table contents).
    body_offsets_aligned: bool,
}

/// Global byte budget across all threads for cached [`WalkPlan`] entries (16 MiB hard cap).
pub(super) const WALK_PLAN_CACHE_GLOBAL_MAX_BYTES: usize = 16 << 20;

/// Per-thread byte budget for cached [`WalkPlan`] entries (4 MiB; 4 workers <= 16 MiB).
pub(super) const WALK_PLAN_CACHE_MAX_BYTES: usize = 4 << 20;

static WALK_PLAN_CACHE_GLOBAL_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Current total bytes cached across all threads in the walk-plan LRU cache.
pub(super) fn walk_plan_cache_global_bytes() -> usize {
    WALK_PLAN_CACHE_GLOBAL_BYTES.load(Ordering::Relaxed)
}

struct WalkPlanCache {
    entries: Vec<(WalkPlanKey, Rc<WalkPlan>, usize)>,
    total_bytes: usize,
}

impl Drop for WalkPlanCache {
    fn drop(&mut self) {
        if self.total_bytes > 0 {
            WALK_PLAN_CACHE_GLOBAL_BYTES.fetch_sub(self.total_bytes, Ordering::Relaxed);
            self.total_bytes = 0;
        }
    }
}

impl WalkPlan {
    fn heap_bytes(&self) -> usize {
        self.body.capacity() * size_of::<(usize, usize, usize)>()
            + self.body_offsets.capacity() * size_of::<u32>()
            + self.row_offsets.capacity() * size_of::<(usize, u32)>()
    }
}

thread_local! {
    static WALK_PLAN_CACHE: RefCell<WalkPlanCache> = const {
        RefCell::new(WalkPlanCache {
            entries: Vec::new(),
            total_bytes: 0,
        })
    };
}

#[cfg(test)]
pub(super) fn walk_plan_cache_bytes() -> usize {
    WALK_PLAN_CACHE.with(|cell| cell.borrow().total_bytes)
}

fn try_reserve_global_walk_plan_bytes(bytes: usize) -> bool {
    let mut cur = WALK_PLAN_CACHE_GLOBAL_BYTES.load(Ordering::Relaxed);
    loop {
        if cur.saturating_add(bytes) > WALK_PLAN_CACHE_GLOBAL_MAX_BYTES {
            return false;
        }
        match WALK_PLAN_CACHE_GLOBAL_BYTES.compare_exchange_weak(
            cur,
            cur + bytes,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(next) => cur = next,
        }
    }
}

fn walk_plan_lookup(
    key: WalkPlanKey,
    build: impl FnOnce() -> WalkPlan,
) -> Rc<WalkPlan> {
    const CAP: usize = 128;
    WALK_PLAN_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(pos) = cache.entries.iter().position(|(k, _, _)| *k == key) {
            if pos != 0 {
                let entry = cache.entries.remove(pos);
                cache.entries.insert(0, entry);
            }
            return Rc::clone(&cache.entries[0].1);
        }
        let built = Rc::new(build());
        let bytes = built.heap_bytes();
        // Skip caching a single oversized plan so one huge geometry cannot flush or bloat the LRU.
        if bytes > WALK_PLAN_CACHE_MAX_BYTES / 2 {
            return built;
        }
        while cache.entries.len() >= CAP
            || ((cache.total_bytes + bytes > WALK_PLAN_CACHE_MAX_BYTES
                || WALK_PLAN_CACHE_GLOBAL_BYTES.load(Ordering::Relaxed) + bytes
                    > WALK_PLAN_CACHE_GLOBAL_MAX_BYTES)
                && !cache.entries.is_empty())
        {
            if let Some((_, _, evicted)) = cache.entries.pop() {
                cache.total_bytes = cache.total_bytes.saturating_sub(evicted);
                WALK_PLAN_CACHE_GLOBAL_BYTES.fetch_sub(evicted, Ordering::Relaxed);
            }
        }
        if cache.total_bytes + bytes <= WALK_PLAN_CACHE_MAX_BYTES
            && try_reserve_global_walk_plan_bytes(bytes)
        {
            cache.total_bytes += bytes;
            cache.entries.insert(0, (key, Rc::clone(&built), bytes));
        }
        built
    })
}

fn build_walk_plan(layout: &Layout, flips: &Flips, m: &Mip, pat: Option<&PrecomputedPattern>) -> WalkPlan {
    let n = layout.desc.element_bytes as usize;
    let bytes = m.width as usize * n;
    let [bw, bh, _] = layout.block;
    let bw_shift = bw.trailing_zeros();
    let bh_shift = bh.trailing_zeros();
    let log2 = layout.alignment.trailing_zeros();
    let (tx, ty) = m.tail.map_or((0, 0), |t| (t.x, t.y));
    let pitch_blocks = (m.pitch >> bw_shift) as usize;

    let owned_pat;
    let pat = match pat {
        Some(p) => p,
        None => {
            owned_pat = PrecomputedPattern::from_flips(*flips);
            &owned_pat
        }
    };

    // Build column runs using O(1) incremental GF(2) XOR stepping!
    let mut runs = Vec::new();
    let mut x_coord = tx;
    let mut x_flip = pat.flip_coord(0, x_coord);
    let mut first_linear = 0usize;
    let mut first_tiled = (((x_coord >> bw_shift) as usize) << log2) | (x_flip as usize);
    let prefix_x = &pat.prefix_xor[0];
    for x in 1..m.width {
        let tz = x_coord.trailing_ones() as usize;
        x_coord += 1;
        x_flip ^= prefix_x[tz];
        let offset = (((x_coord >> bw_shift) as usize) << log2) | (x_flip as usize);
        let at = x as usize * n;
        if offset != first_tiled + (at - first_linear) {
            runs.push((first_tiled, first_linear, at - first_linear));
            first_tiled = offset;
            first_linear = at;
        }
    }
    runs.push((first_tiled, first_linear, bytes - first_linear));
    let last = runs.pop().unwrap();
    let chunk = runs.first().map(|r| r.2).filter(|&size| {
        matches!(size, 8 | 16 | 32 | 64)
            && runs
                .iter()
                .all(|&(at, _, len)| len == size && at.is_multiple_of(size))
    });
    let mut body_offsets = Vec::with_capacity(runs.len());
    let mut max_body_offset = 0usize;
    for &(at, _, _) in &runs {
        body_offsets.push(at as u32);
        max_body_offset = max_body_offset.max(at);
    }

    // Build per-row `(row_bytes, y_flip)` using O(1) incremental GF(2) XOR stepping!
    let mut row_offsets = Vec::with_capacity(m.height as usize);
    let mut y_coord = ty;
    let mut y_flip = pat.flip_coord(1, y_coord);
    let prefix_y = &pat.prefix_xor[1];
    let mut max_row_bytes = 0usize;
    let mut row_xor_or = 0u32;
    for y in 0..m.height {
        if y != 0 {
            let tz = y_coord.trailing_ones() as usize;
            y_coord += 1;
            y_flip ^= prefix_y[tz];
        }
        let row_bytes = (((y_coord >> bh_shift) as usize) * pitch_blocks) << log2;
        row_offsets.push((row_bytes, y_flip));
        max_row_bytes = max_row_bytes.max(row_bytes);
        row_xor_or |= y_flip;
    }

    let body_offsets_aligned = chunk.is_some_and(|c| {
        c.is_power_of_two() && body_offsets.iter().all(|&off| (off as usize & (c - 1)) == 0)
    });
    WalkPlan {
        columns_mask: pat.columns_mask,
        chunk,
        body: runs,
        body_offsets,
        max_body_offset,
        last,
        row_offsets,
        max_row_bytes,
        row_xor_or,
        body_offsets_aligned,
    }
}

/// Fast bit-exact `Layout::walk<DETILE>` for both `detile` and `tile`.
#[allow(clippy::too_many_arguments)]
pub(super) fn walk_fast<const DETILE: bool>(
    layout: &Layout,
    src: &[u8],
    dst: &mut [u8],
    mip: u32,
    slice: u32,
    row_pitch: usize,
    depth_pitch: usize,
) -> Result<(), Error> {
    let m = layout.mips.get(mip as usize).ok_or(Error::Invalid)?;
    let depth = m.depth;
    let first = if layout.desc.dimension == Dimension::Tex3d {
        if slice != 0 {
            return Err(Error::Invalid);
        }
        0
    } else {
        slice
    };
    if first >= layout.slices {
        return Err(Error::Invalid);
    }
    if !layout.addressable() {
        return Err(Error::Unsupported);
    }
    let n = layout.desc.element_bytes as usize;
    let bytes = m.width as usize * n;
    let slice_bytes = (m.height as usize - 1)
        .checked_mul(row_pitch)
        .and_then(|offset| offset.checked_add(bytes))
        .ok_or(Error::TooSmall)?;

    if depth > 1 && depth_pitch < slice_bytes {
        return Err(Error::TooSmall);
    }

    let need = (depth as usize - 1)
        .checked_mul(depth_pitch)
        .and_then(|offset| offset.checked_add(slice_bytes))
        .ok_or(Error::TooSmall)?;
    let (tiled_len, linear_len) = if DETILE {
        (src.len(), dst.len())
    } else {
        (dst.len(), src.len())
    };
    let tiled_need = if DETILE {
        layout.bytes_from(mip)
    } else {
        layout.size
    };
    if tiled_len < tiled_need as usize || linear_len < need || row_pitch < bytes {
        return Err(Error::TooSmall);
    }

    let Some(flips) = &layout.flips else {
        // Linear layout: one bulk memcpy per row.
        for z in 0..depth {
            let (s, _) = layout.split(first + z);
            let base = (u64::from(s) * layout.slice_size + m.offset) as usize;
            let row_stride = m.pitch as usize * n;
            let z_lin = z as usize * depth_pitch;
            for y in 0..m.height as usize {
                let tiled_row = base + y * row_stride;
                let linear_row = z_lin + y * row_pitch;
                copy_run::<DETILE>(src, dst, tiled_row, linear_row, bytes);
            }
        }
        return Ok(());
    };

    let element_log2 = layout.desc.element_bytes.trailing_zeros();
    let pat = lookup_pattern(layout.desc.swizzle, layout.thick, element_log2, layout.pipes);
    let (tx, ty) = m.tail.map_or((0, 0), |t| (t.x, t.y));
    let key = WalkPlanKey {
        swizzle: layout.desc.swizzle.0,
        thick: layout.thick,
        pipes_log2: layout.pipes.pipes_log2 as u8,
        packers_log2: layout.pipes.packers_log2 as u8,
        element_bytes: layout.desc.element_bytes as u8,
        width: m.width,
        height: m.height,
        pitch: m.pitch,
        bw: layout.block[0],
        bh: layout.block[1],
        alignment: layout.alignment as u32,
        tail_x: tx,
        tail_y: ty,
    };
    let plan = walk_plan_lookup(key, || build_walk_plan(layout, flips, m, pat));
    let align_usize = layout.alignment as usize;

    for z in 0..depth {
        let (s, _) = layout.split(first + z);
        let base = (u64::from(s) * layout.slice_size + m.offset) as usize;
        let z_flip = match pat {
            Some(p) => p.flip_coord(2, first + z),
            None => flip(&flips[2], first + z),
        };
        let z_xor = z_flip ^ layout.xor;
        let z_lin = z as usize * depth_pitch;

        // Check whether every row in this slice is non-XOR against column bits.
        let any_col_xor = ((plan.row_xor_or | z_xor) & plan.columns_mask) != 0;

        if !any_col_xor {
            // Non-XOR fast path: every row's xor adds cleanly to every column offset!
            let max_xor = (plan.row_xor_or | z_xor) as usize;
            let max_row_base = base + plan.max_row_bytes + max_xor;
            let body_safe = match plan.chunk {
                Some(c) if !plan.body_offsets.is_empty() => {
                    max_row_base
                        .checked_add(plan.max_body_offset)
                        .and_then(|v| v.checked_add(c))
                        .is_some_and(|end| end <= tiled_len)
                        && plan.body_offsets.len() * c <= bytes
                }
                _ => false,
            };
            let last_safe = max_row_base
                .checked_add(plan.last.0)
                .and_then(|v| v.checked_add(plan.last.2))
                .is_some_and(|end| end <= tiled_len)
                && plan.last.1 + plan.last.2 <= bytes;

            if body_safe && last_safe {
                let chunk = plan.chunk.unwrap();
                let last_tiled = plan.last.0;
                let last_linear = plan.last.1;
                let last_len = plan.last.2;
                let offsets = &plan.body_offsets;
                let rows = &plan.row_offsets;
                let mut y = 0usize;
                // Pair consecutive rows (y, y+1) so both halves of every 64-byte micro-tile
                // cache line are read/written back-to-back while hot in L1 cache!
                while y + 2 <= rows.len() {
                    let (rb0, yf0) = rows[y];
                    let (rb1, yf1) = rows[y + 1];
                    let tr0 = base + rb0 + (yf0 ^ z_xor) as usize;
                    let tr1 = base + rb1 + (yf1 ^ z_xor) as usize;
                    let lr0 = z_lin + y * row_pitch;
                    let lr1 = lr0 + row_pitch;
                    // SAFETY: `body_safe`, `last_safe`, and `linear_len >= need` guarantee bounds.
                    unsafe {
                        if DETILE {
                            detile_2rows_simd(
                                src.as_ptr().add(tr0),
                                src.as_ptr().add(tr1),
                                dst.as_mut_ptr().add(lr0),
                                dst.as_mut_ptr().add(lr1),
                                offsets,
                                chunk,
                            );
                            std::ptr::copy_nonoverlapping(
                                src.as_ptr().add(tr0 + last_tiled),
                                dst.as_mut_ptr().add(lr0 + last_linear),
                                last_len,
                            );
                            std::ptr::copy_nonoverlapping(
                                src.as_ptr().add(tr1 + last_tiled),
                                dst.as_mut_ptr().add(lr1 + last_linear),
                                last_len,
                            );
                        } else {
                            tile_2rows_simd(
                                src.as_ptr().add(lr0),
                                src.as_ptr().add(lr1),
                                dst.as_mut_ptr().add(tr0),
                                dst.as_mut_ptr().add(tr1),
                                offsets,
                                chunk,
                            );
                            std::ptr::copy_nonoverlapping(
                                src.as_ptr().add(lr0 + last_linear),
                                dst.as_mut_ptr().add(tr0 + last_tiled),
                                last_len,
                            );
                            std::ptr::copy_nonoverlapping(
                                src.as_ptr().add(lr1 + last_linear),
                                dst.as_mut_ptr().add(tr1 + last_tiled),
                                last_len,
                            );
                        }
                    }
                    y += 2;
                }
                while y < rows.len() {
                    let (row_bytes, y_flip) = rows[y];
                    let tiled_row = base + row_bytes + (y_flip ^ z_xor) as usize;
                    let linear_row = z_lin + y * row_pitch;
                    // SAFETY: `body_safe`, `last_safe`, and `linear_len >= need` guarantee bounds.
                    unsafe {
                        if DETILE {
                            let src_p = src.as_ptr().add(tiled_row);
                            let dst_p = dst.as_mut_ptr().add(linear_row);
                            detile_row_temporal_simd(src_p, dst_p, offsets, chunk);
                            std::ptr::copy_nonoverlapping(
                                src_p.add(last_tiled),
                                dst_p.add(last_linear),
                                last_len,
                            );
                        } else {
                            let src_p = src.as_ptr().add(linear_row);
                            let dst_p = dst.as_mut_ptr().add(tiled_row);
                            tile_row_simd(src_p, dst_p, offsets, chunk);
                            std::ptr::copy_nonoverlapping(
                                src_p.add(last_linear),
                                dst_p.add(last_tiled),
                                last_len,
                            );
                        }
                    }
                    y += 1;
                }
                continue;
            }
            // Non-XOR fallback when chunk is irregular or single-run (e.g. tiny mip).
            let last_slice = [plan.last];
            for (y, &(row_bytes, y_flip)) in plan.row_offsets.iter().enumerate() {
                let tiled_row = base + row_bytes + (y_flip ^ z_xor) as usize;
                let linear_row = z_lin + y * row_pitch;
                copy_runs::<0, DETILE>(src, dst, &plan.body, tiled_row, linear_row);
                copy_runs::<0, DETILE>(src, dst, &last_slice, tiled_row, linear_row);
            }
            continue;
        }

        // XOR path (SW_64KB_R_X, SW_64KB_Z_X, etc.): row xor flips column bits too.
        // Explicitly prove every invariant in code rather than relying on
        // unchecked table properties:
        // 1. `align_usize` is a power of two and `combined_xor < align_usize`, so `off ^ xor`
        //    never leaves `off`'s `align_usize` block (`<= max_col_block`).
        // 2. `c` is a power of two `<= align_usize`, `combined_xor` is aligned to `c`, and every
        //    offset in `body_offsets` is aligned to `c` (`plan.body_offsets_aligned`), so
        //    `(off ^ xor) + c <= ((off ^ xor) & !(align_usize - 1)) + align_usize <= max_col_block`.
        // 3. For `plan.last`, either `last.2 == 0` or `last_align = last.2.next_power_of_two() <= align_usize`,
        //    `combined_xor` is aligned to `last_align`, and `(last.0 & (last_align - 1)) + last.2 <= last_align`,
        //    so `(last.0 ^ xor) + last.2` stays inside the same `last_align` sub-block inside `max_col_block`.
        let combined_xor = (plan.row_xor_or | z_xor) as usize;
        let max_col_block = align_usize
            .is_power_of_two()
            .then(|| {
                (plan.max_body_offset.max(plan.last.0) & !(align_usize - 1))
                    .checked_add(align_usize)
            })
            .flatten();
        let xor_block_safe = max_col_block.is_some_and(|mcb| {
            combined_xor < align_usize
                && base
                    .checked_add(plan.max_row_bytes)
                    .and_then(|v| v.checked_add(mcb))
                    .is_some_and(|end| end <= tiled_len)
        });
        let last_xor_safe = plan.last.2 == 0 || {
            let la = plan.last.2.next_power_of_two();
            la <= align_usize
                && (combined_xor & (la - 1)) == 0
                && (plan.last.0 & (la - 1)) + plan.last.2 <= la
                && plan.last.1.checked_add(plan.last.2).is_some_and(|end| end <= bytes)
        };
        let xor_chunk_ok = plan.chunk.filter(|&c| {
            !plan.body_offsets.is_empty()
                && c.is_power_of_two()
                && c <= align_usize
                && plan.body_offsets_aligned
                && plan.body_offsets.len().checked_mul(c).is_some_and(|n| n <= bytes)
                && (combined_xor & (c - 1)) == 0
                && last_xor_safe
        });

        if xor_block_safe && let Some(chunk) = xor_chunk_ok {
            let last_tiled = plan.last.0;
            let last_linear = plan.last.1;
            let last_len = plan.last.2;
            let offsets = &plan.body_offsets;
            for (y, &(row_bytes, y_flip)) in plan.row_offsets.iter().enumerate() {
                let xor = (y_flip ^ z_xor) as usize;
                let tiled_row = base + row_bytes;
                let linear_row = z_lin + y * row_pitch;
                // SAFETY: `xor < align_usize` and `xor` is aligned to `chunk`, so
                // `(off ^ xor)` stays within the same aligned `chunk` slot inside the same
                // `align_usize` block, bounded by `base + max_row_bytes + max_col_block <= tiled_len`.
                unsafe {
                    if DETILE {
                        let src_p = src.as_ptr().add(tiled_row);
                        let dst_p = dst.as_mut_ptr().add(linear_row);
                        detile_row_xor_simd(src_p, dst_p, offsets, xor, chunk);
                        std::ptr::copy_nonoverlapping(
                            src_p.add(last_tiled ^ xor),
                            dst_p.add(last_linear),
                            last_len,
                        );
                    } else {
                        let src_p = src.as_ptr().add(linear_row);
                        let dst_p = dst.as_mut_ptr().add(tiled_row);
                        tile_row_xor_simd(src_p, dst_p, offsets, xor, chunk);
                        std::ptr::copy_nonoverlapping(
                            src_p.add(last_linear),
                            dst_p.add(last_tiled ^ xor),
                            last_len,
                        );
                    }
                }
            }
        } else {
            for (y, &(row_bytes, y_flip)) in plan.row_offsets.iter().enumerate() {
                let xor = (y_flip ^ z_xor) as usize;
                let tiled_row = base + row_bytes;
                let linear_row = z_lin + y * row_pitch;
                for &(tiled, linear, len) in &plan.body {
                    copy_run::<DETILE>(src, dst, tiled_row + (tiled ^ xor), linear_row + linear, len);
                }
                let (tiled, linear, len) = plan.last;
                copy_run::<DETILE>(src, dst, tiled_row + (tiled ^ xor), linear_row + linear, len);
            }
        }
    }
    Ok(())
}

/// Fast 2-row paired SIMD detiler: visits both halves of every 64-byte micro-tile
/// cache line back-to-back, halving cache-line reloads on 16B/32B chunks.
#[inline]
unsafe fn detile_2rows_simd(
    src0: *const u8,
    src1: *const u8,
    mut dst0: *mut u8,
    mut dst1: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    unsafe {
        match chunk {
            32 => {
                #[cfg(target_arch = "x86_64")]
                if std::arch::is_x86_feature_detected!("avx2") {
                    detile_2rows_32_avx2(src0, src1, dst0, dst1, offsets);
                    return;
                }
                for &off in offsets {
                    let o = off as usize;
                    std::ptr::copy_nonoverlapping(src0.add(o), dst0, 32);
                    std::ptr::copy_nonoverlapping(src1.add(o), dst1, 32);
                    dst0 = dst0.add(32);
                    dst1 = dst1.add(32);
                }
            }
            16 => {
                for &off in offsets {
                    let o = off as usize;
                    let v0 = src0.add(o).cast::<u128>().read_unaligned();
                    let v1 = src1.add(o).cast::<u128>().read_unaligned();
                    dst0.cast::<u128>().write_unaligned(v0);
                    dst1.cast::<u128>().write_unaligned(v1);
                    dst0 = dst0.add(16);
                    dst1 = dst1.add(16);
                }
            }
            8 => {
                for &off in offsets {
                    let o = off as usize;
                    let v0 = src0.add(o).cast::<u64>().read_unaligned();
                    let v1 = src1.add(o).cast::<u64>().read_unaligned();
                    dst0.cast::<u64>().write_unaligned(v0);
                    dst1.cast::<u64>().write_unaligned(v1);
                    dst0 = dst0.add(8);
                    dst1 = dst1.add(8);
                }
            }
            _ => {
                detile_row_temporal_simd(src0, dst0, offsets, chunk);
                detile_row_temporal_simd(src1, dst1, offsets, chunk);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn detile_2rows_32_avx2(
    src0: *const u8,
    src1: *const u8,
    mut dst0: *mut u8,
    mut dst1: *mut u8,
    offsets: &[u32],
) {
    use std::arch::x86_64::*;
    unsafe {
        for &off in offsets {
            let o = off as usize;
            let a = _mm256_loadu_si256(src0.add(o).cast());
            let b = _mm256_loadu_si256(src1.add(o).cast());
            _mm256_storeu_si256(dst0.cast(), a);
            _mm256_storeu_si256(dst1.cast(), b);
            dst0 = dst0.add(32);
            dst1 = dst1.add(32);
        }
    }
}

/// Fast 2-row paired SIMD tiler: writes both 32-byte halves of every micro-tile
/// cache line back-to-back, eliminating split-line RFO misses on `SW_64KB_D`!
#[inline]
unsafe fn tile_2rows_simd(
    mut src0: *const u8,
    mut src1: *const u8,
    dst0: *mut u8,
    dst1: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    unsafe {
        match chunk {
            32 => {
                #[cfg(target_arch = "x86_64")]
                if std::arch::is_x86_feature_detected!("avx2") {
                    tile_2rows_32_avx2(src0, src1, dst0, dst1, offsets);
                    return;
                }
                for &off in offsets {
                    let o = off as usize;
                    std::ptr::copy_nonoverlapping(src0, dst0.add(o), 32);
                    std::ptr::copy_nonoverlapping(src1, dst1.add(o), 32);
                    src0 = src0.add(32);
                    src1 = src1.add(32);
                }
            }
            16 => {
                for &off in offsets {
                    let o = off as usize;
                    let v0 = src0.cast::<u128>().read_unaligned();
                    let v1 = src1.cast::<u128>().read_unaligned();
                    dst0.add(o).cast::<u128>().write_unaligned(v0);
                    dst1.add(o).cast::<u128>().write_unaligned(v1);
                    src0 = src0.add(16);
                    src1 = src1.add(16);
                }
            }
            8 => {
                for &off in offsets {
                    let o = off as usize;
                    let v0 = src0.cast::<u64>().read_unaligned();
                    let v1 = src1.cast::<u64>().read_unaligned();
                    dst0.add(o).cast::<u64>().write_unaligned(v0);
                    dst1.add(o).cast::<u64>().write_unaligned(v1);
                    src0 = src0.add(8);
                    src1 = src1.add(8);
                }
            }
            _ => {
                tile_row_simd(src0, dst0, offsets, chunk);
                tile_row_simd(src1, dst1, offsets, chunk);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn tile_2rows_32_avx2(
    mut src0: *const u8,
    mut src1: *const u8,
    dst0: *mut u8,
    dst1: *mut u8,
    offsets: &[u32],
) {
    use std::arch::x86_64::*;
    unsafe {
        for &off in offsets {
            let o = off as usize;
            let a = _mm256_loadu_si256(src0.cast());
            let b = _mm256_loadu_si256(src1.cast());
            _mm256_storeu_si256(dst0.add(o).cast(), a);
            _mm256_storeu_si256(dst1.add(o).cast(), b);
            src0 = src0.add(32);
            src1 = src1.add(32);
        }
    }
}

/// Fast temporal SIMD row detiler (tiled -> linear) for fixed chunk sizes {8, 16, 32, 64}.
///
/// # Safety
/// Every `src_row + offsets[i] .. + chunk` and `dst_ptr .. + offsets.len() * chunk` must be valid.
#[inline]
unsafe fn detile_row_temporal_simd(
    src_row: *const u8,
    dst_ptr: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx512f") {
            unsafe {
                detile_row_temporal_avx512(src_row, dst_ptr, offsets, chunk);
            }
            return;
        }
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                detile_row_temporal_avx2(src_row, dst_ptr, offsets, chunk);
            }
            return;
        }
    }
    for (i, &off) in offsets.iter().enumerate() {
        unsafe {
            std::ptr::copy_nonoverlapping(src_row.add(off as usize), dst_ptr.add(i * chunk), chunk);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn detile_row_temporal_avx512(
    src_row: *const u8,
    mut dst: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    use std::arch::x86_64::*;
    unsafe {
        let mut idx = 0usize;
        let len = offsets.len();
        match chunk {
            64 => {
                while idx < len {
                    let v = _mm512_loadu_si512(src_row.add(*offsets.get_unchecked(idx) as usize).cast());
                    _mm512_storeu_si512(dst.cast(), v);
                    dst = dst.add(64);
                    idx += 1;
                }
            }
            32 => {
                while idx + 2 <= len {
                    let a = _mm256_loadu_si256(src_row.add(*offsets.get_unchecked(idx) as usize).cast());
                    let b = _mm256_loadu_si256(src_row.add(*offsets.get_unchecked(idx + 1) as usize).cast());
                    let v = _mm512_inserti64x4(_mm512_castsi256_si512(a), b, 1);
                    _mm512_storeu_si512(dst.cast(), v);
                    dst = dst.add(64);
                    idx += 2;
                }
            }
            16 => {
                while idx + 4 <= len {
                    let v0 = _mm_loadu_si128(src_row.add(*offsets.get_unchecked(idx) as usize).cast());
                    let v1 = _mm_loadu_si128(src_row.add(*offsets.get_unchecked(idx + 1) as usize).cast());
                    let v2 = _mm_loadu_si128(src_row.add(*offsets.get_unchecked(idx + 2) as usize).cast());
                    let v3 = _mm_loadu_si128(src_row.add(*offsets.get_unchecked(idx + 3) as usize).cast());
                    let lo = _mm256_set_m128i(v1, v0);
                    let hi = _mm256_set_m128i(v3, v2);
                    let v = _mm512_inserti64x4(_mm512_castsi256_si512(lo), hi, 1);
                    _mm512_storeu_si512(dst.cast(), v);
                    dst = dst.add(64);
                    idx += 4;
                }
            }
            8 => {
                while idx + 8 <= len {
                    let q0 = src_row.add(*offsets.get_unchecked(idx) as usize).cast::<i64>().read_unaligned();
                    let q1 = src_row.add(*offsets.get_unchecked(idx + 1) as usize).cast::<i64>().read_unaligned();
                    let q2 = src_row.add(*offsets.get_unchecked(idx + 2) as usize).cast::<i64>().read_unaligned();
                    let q3 = src_row.add(*offsets.get_unchecked(idx + 3) as usize).cast::<i64>().read_unaligned();
                    let q4 = src_row.add(*offsets.get_unchecked(idx + 4) as usize).cast::<i64>().read_unaligned();
                    let q5 = src_row.add(*offsets.get_unchecked(idx + 5) as usize).cast::<i64>().read_unaligned();
                    let q6 = src_row.add(*offsets.get_unchecked(idx + 6) as usize).cast::<i64>().read_unaligned();
                    let q7 = src_row.add(*offsets.get_unchecked(idx + 7) as usize).cast::<i64>().read_unaligned();
                    let v = _mm512_set_epi64(q7, q6, q5, q4, q3, q2, q1, q0);
                    _mm512_storeu_si512(dst.cast(), v);
                    dst = dst.add(64);
                    idx += 8;
                }
            }
            _ => {}
        }
        while idx < len {
            let off = *offsets.get_unchecked(idx) as usize;
            std::ptr::copy_nonoverlapping(src_row.add(off), dst, chunk);
            dst = dst.add(chunk);
            idx += 1;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn detile_row_temporal_avx2(
    src_row: *const u8,
    mut dst: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    use std::arch::x86_64::*;
    unsafe {
        let mut idx = 0usize;
        let len = offsets.len();
        match chunk {
            64 => {
                while idx < len {
                    let s = src_row.add(*offsets.get_unchecked(idx) as usize);
                    let a = _mm256_loadu_si256(s.cast());
                    let b = _mm256_loadu_si256(s.add(32).cast());
                    _mm256_storeu_si256(dst.cast(), a);
                    _mm256_storeu_si256(dst.add(32).cast(), b);
                    dst = dst.add(64);
                    idx += 1;
                }
            }
            32 => {
                while idx < len {
                    let a = _mm256_loadu_si256(src_row.add(*offsets.get_unchecked(idx) as usize).cast());
                    _mm256_storeu_si256(dst.cast(), a);
                    dst = dst.add(32);
                    idx += 1;
                }
            }
            16 => {
                while idx + 2 <= len {
                    let v0 = _mm_loadu_si128(src_row.add(*offsets.get_unchecked(idx) as usize).cast());
                    let v1 = _mm_loadu_si128(src_row.add(*offsets.get_unchecked(idx + 1) as usize).cast());
                    let v = _mm256_set_m128i(v1, v0);
                    _mm256_storeu_si256(dst.cast(), v);
                    dst = dst.add(32);
                    idx += 2;
                }
            }
            8 => {
                while idx + 4 <= len {
                    let q0 = src_row.add(*offsets.get_unchecked(idx) as usize).cast::<i64>().read_unaligned();
                    let q1 = src_row.add(*offsets.get_unchecked(idx + 1) as usize).cast::<i64>().read_unaligned();
                    let q2 = src_row.add(*offsets.get_unchecked(idx + 2) as usize).cast::<i64>().read_unaligned();
                    let q3 = src_row.add(*offsets.get_unchecked(idx + 3) as usize).cast::<i64>().read_unaligned();
                    let v = _mm256_set_epi64x(q3, q2, q1, q0);
                    _mm256_storeu_si256(dst.cast(), v);
                    dst = dst.add(32);
                    idx += 4;
                }
            }
            _ => {}
        }
        while idx < len {
            let off = *offsets.get_unchecked(idx) as usize;
            std::ptr::copy_nonoverlapping(src_row.add(off), dst, chunk);
            dst = dst.add(chunk);
            idx += 1;
        }
    }
}

/// Fast SIMD row tiler (linear -> tiled) for fixed chunk sizes {8, 16, 32, 64}.
///
/// # Safety
/// Every `src_ptr .. + offsets.len() * chunk` and `dst_row + offsets[i] .. + chunk` must be valid.
#[inline]
unsafe fn tile_row_simd(
    src_ptr: *const u8,
    dst_row: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                tile_row_avx2(src_ptr, dst_row, offsets, chunk);
            }
            return;
        }
    }
    for (i, &off) in offsets.iter().enumerate() {
        unsafe {
            std::ptr::copy_nonoverlapping(src_ptr.add(i * chunk), dst_row.add(off as usize), chunk);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn tile_row_avx2(
    mut src: *const u8,
    dst_row: *mut u8,
    offsets: &[u32],
    chunk: usize,
) {
    use std::arch::x86_64::*;
    unsafe {
        let len = offsets.len();
        let mut idx = 0usize;
        match chunk {
            64 => {
                while idx < len {
                    let d = dst_row.add(*offsets.get_unchecked(idx) as usize);
                    let a = _mm256_loadu_si256(src.cast());
                    let b = _mm256_loadu_si256(src.add(32).cast());
                    _mm256_storeu_si256(d.cast(), a);
                    _mm256_storeu_si256(d.add(32).cast(), b);
                    src = src.add(64);
                    idx += 1;
                }
            }
            32 => {
                while idx + 2 <= len {
                    let a = _mm256_loadu_si256(src.cast());
                    let b = _mm256_loadu_si256(src.add(32).cast());
                    _mm256_storeu_si256(dst_row.add(*offsets.get_unchecked(idx) as usize).cast(), a);
                    _mm256_storeu_si256(
                        dst_row.add(*offsets.get_unchecked(idx + 1) as usize).cast(),
                        b,
                    );
                    src = src.add(64);
                    idx += 2;
                }
            }
            16 => {
                while idx + 4 <= len {
                    let a = _mm_loadu_si128(src.cast());
                    let b = _mm_loadu_si128(src.add(16).cast());
                    let c = _mm_loadu_si128(src.add(32).cast());
                    let d = _mm_loadu_si128(src.add(48).cast());
                    _mm_storeu_si128(dst_row.add(*offsets.get_unchecked(idx) as usize).cast(), a);
                    _mm_storeu_si128(dst_row.add(*offsets.get_unchecked(idx + 1) as usize).cast(), b);
                    _mm_storeu_si128(dst_row.add(*offsets.get_unchecked(idx + 2) as usize).cast(), c);
                    _mm_storeu_si128(dst_row.add(*offsets.get_unchecked(idx + 3) as usize).cast(), d);
                    src = src.add(64);
                    idx += 4;
                }
            }
            8 => {
                while idx + 4 <= len {
                    let q0 = src.cast::<u64>().read_unaligned();
                    let q1 = src.add(8).cast::<u64>().read_unaligned();
                    let q2 = src.add(16).cast::<u64>().read_unaligned();
                    let q3 = src.add(24).cast::<u64>().read_unaligned();
                    dst_row.add(*offsets.get_unchecked(idx) as usize).cast::<u64>().write_unaligned(q0);
                    dst_row.add(*offsets.get_unchecked(idx + 1) as usize).cast::<u64>().write_unaligned(q1);
                    dst_row.add(*offsets.get_unchecked(idx + 2) as usize).cast::<u64>().write_unaligned(q2);
                    dst_row.add(*offsets.get_unchecked(idx + 3) as usize).cast::<u64>().write_unaligned(q3);
                    src = src.add(32);
                    idx += 4;
                }
            }
            _ => {}
        }
        while idx < len {
            let off = *offsets.get_unchecked(idx) as usize;
            std::ptr::copy_nonoverlapping(src, dst_row.add(off), chunk);
            src = src.add(chunk);
            idx += 1;
        }
    }
}

/// Fast XOR-mode row detiler (tiled -> linear) with `off ^ xor`.
#[inline]
unsafe fn detile_row_xor_simd(
    src_row: *const u8,
    mut dst: *mut u8,
    offsets: &[u32],
    xor: usize,
    chunk: usize,
) {
    unsafe {
        match chunk {
            64 => {
                for &off in offsets {
                    std::ptr::copy_nonoverlapping(src_row.add((off as usize) ^ xor), dst, 64);
                    dst = dst.add(64);
                }
            }
            32 => {
                for &off in offsets {
                    std::ptr::copy_nonoverlapping(src_row.add((off as usize) ^ xor), dst, 32);
                    dst = dst.add(32);
                }
            }
            16 => {
                for &off in offsets {
                    let v = src_row.add((off as usize) ^ xor).cast::<u128>().read_unaligned();
                    dst.cast::<u128>().write_unaligned(v);
                    dst = dst.add(16);
                }
            }
            8 => {
                for &off in offsets {
                    let v = src_row.add((off as usize) ^ xor).cast::<u64>().read_unaligned();
                    dst.cast::<u64>().write_unaligned(v);
                    dst = dst.add(8);
                }
            }
            _ => {
                for &off in offsets {
                    std::ptr::copy_nonoverlapping(src_row.add((off as usize) ^ xor), dst, chunk);
                    dst = dst.add(chunk);
                }
            }
        }
    }
}

/// Fast XOR-mode row tiler (linear -> tiled) with `off ^ xor`.
#[inline]
unsafe fn tile_row_xor_simd(
    mut src: *const u8,
    dst_row: *mut u8,
    offsets: &[u32],
    xor: usize,
    chunk: usize,
) {
    unsafe {
        match chunk {
            64 => {
                for &off in offsets {
                    std::ptr::copy_nonoverlapping(src, dst_row.add((off as usize) ^ xor), 64);
                    src = src.add(64);
                }
            }
            32 => {
                for &off in offsets {
                    std::ptr::copy_nonoverlapping(src, dst_row.add((off as usize) ^ xor), 32);
                    src = src.add(32);
                }
            }
            16 => {
                for &off in offsets {
                    let v = src.cast::<u128>().read_unaligned();
                    dst_row.add((off as usize) ^ xor).cast::<u128>().write_unaligned(v);
                    src = src.add(16);
                }
            }
            8 => {
                for &off in offsets {
                    let v = src.cast::<u64>().read_unaligned();
                    dst_row.add((off as usize) ^ xor).cast::<u64>().write_unaligned(v);
                    src = src.add(8);
                }
            }
            _ => {
                for &off in offsets {
                    std::ptr::copy_nonoverlapping(src, dst_row.add((off as usize) ^ xor), chunk);
                    src = src.add(chunk);
                }
            }
        }
    }
}
