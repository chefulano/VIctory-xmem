//! Per-build title hooks: verified RVAs and expected entry bytes for known
//! title executables. Every hook compares the expected bytes before writing.

/// A title function to detour or replace.
#[derive(Debug, Clone, Copy)]
pub struct Function {
    /// Offset in the mapped image.
    pub rva: usize,
    /// First whole instructions (at least 5 bytes), verified before patching
    /// and relocated into the trampoline on a detour.
    pub entry: &'static [u8],
    /// Offsets within `entry` of 32-bit RIP-relative displacements.
    pub rip_relative: &'static [usize],
}

/// A direct 5-byte `call rel32` site in title code.
#[derive(Debug, Clone, Copy)]
pub struct CallSite {
    pub rva: usize,
    pub bytes: [u8; 5],
}

/// The rain collision volume's height range, read by
/// `pass_weathering_heightmap_build` after the next tick may have overwritten
/// it on the phase object.
#[derive(Debug, Clone, Copy)]
pub struct RainHeightRange {
    /// `pass_rain_collision_render_prepare_q(phase)` (copies view at sync).
    pub prepare: Function,
    /// Two `pass_rain_collision_phase_get()` calls in
    /// `pass_weathering_heightmap_build`, each followed by a load at
    /// `range_at` (top) and `range_at + 4` (bottom).
    pub reads: [CallSite; 2],
    /// Offset in the phase object of `[top, bottom]` (`[f32; 2]`).
    pub range_at: usize,
}

/// Shared per-frame global descriptor tables (`g_desc_global_tables`): the
/// first bind of a block in a frame rewrites every entry before setting its
/// byte in `g_desc_global_table_written`; concurrent recording threads race on
/// that first rewrite without a lock.
#[derive(Debug, Clone, Copy)]
pub struct GlobalTables {
    /// `desc_global_table_bind_gfx_q` and `desc_global_table_bind_compute_q`.
    pub binds: [Function; 2],
    /// Offset in the image of `g_desc_global_table_written` (1 byte per block).
    pub written: usize,
    /// Number of global blocks.
    pub blocks: usize,
}

/// The title's viewport records (`g_frame_viewports_q`), holding the active
/// frame camera matrix and perspective parameters for frame generation.
#[derive(Debug, Clone, Copy)]
pub struct Viewports {
    pub table: usize,
    pub record: usize,
    pub index: [usize; 2],
    pub thread_flags: usize,
    pub thread_mask: u32,
    pub camera: usize,
    pub perspective: usize,
}

/// Hooks verified for one exact executable build.
#[derive(Debug, Clone, Copy)]
pub struct Hooks {
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    /// Watchdog heartbeat timestamp (8 bytes) polled once a second by the
    /// title's 30 s GPU hang watchdog.
    pub watchdog_heartbeat: Option<usize>,
    pub rain_height_range: Option<RainHeightRange>,
    pub global_tables: Option<GlobalTables>,
    pub viewports: Option<Viewports>,
    /// `tex_stream_band_from_thresholds(d2, thresholds, n, scale) -> band`:
    /// leaf function choosing every streamed texture's mip band (0..=3).
    pub stream_band: Option<Function>,
    /// Re-entrant `CRITICAL_SECTION` detour on `title+0x5247960` serializing
    /// the 8-worker `fwPool` archetype load phase (Win64 ABI `fn(u32)`).
    pub fw_pool_guard: Option<Function>,
}

const HOOKS: &[Hooks] = &[Hooks {
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    watchdog_heartbeat: Some(0x71B_6338),
    rain_height_range: Some(RainHeightRange {
        // push rsi; push rdi; sub rsp, 38h.
        prepare: Function {
            rva: 0x200_E050,
            entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x38],
            rip_relative: &[],
        },
        reads: [
            CallSite {
                rva: 0x359_DEFD,
                bytes: [0xE8, 0x2E, 0xB5, 0xC0, 0xFD],
            },
            CallSite {
                rva: 0x359_DF10,
                bytes: [0xE8, 0x1B, 0xB5, 0xC0, 0xFD],
            },
        ],
        range_at: 0xF50,
    }),
    global_tables: Some(GlobalTables {
        // Each begins with push r15; push r14; push r13; push r12.
        binds: [
            Function {
                rva: 0x4D_5880,
                entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
                rip_relative: &[],
            },
            Function {
                rva: 0x10_2830,
                entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
                rip_relative: &[],
            },
        ],
        written: 0x765_1190,
        blocks: 62,
    }),
    viewports: Some(Viewports {
        table: 0xA94_BBB0,
        record: 0x730,
        index: [0xA21_0D10, 0xA21_0D14],
        thread_flags: 0x12D8,
        thread_mask: 0x26,
        camera: 0xC0,
        perspective: 0x6D0,
    }),
    // test r8d, r8d; jz short +0x2c (verified before full replacement).
    stream_band: Some(Function {
        rva: 0x4F5_0520,
        entry: &[0x45, 0x85, 0xC0, 0x74, 0x2C],
        rip_relative: &[],
    }),
    // push r15; push r14; push r13; push r12; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x48
    // Verified in game_scarlett_master.exe (.pdata [0x5247960..0x5248167), prolog_size=16,
    // 0 RIP-relative operands, 0 branch targets inside +1..+15, Win64 ABI fn(u32)).
    fw_pool_guard: Some(Function {
        rva: 0x524_7960,
        entry: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
            0xEC, 0x48,
        ],
        rip_relative: &[],
    }),
}];

/// Returns the verified hook table for an executable with this BLAKE3 hex hash.
pub fn hooks(blake3_hex: &str) -> Option<&'static Hooks> {
    HOOKS
        .iter()
        .find(|h| h.blake3.eq_ignore_ascii_case(blake3_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_known_build_hooks_case_insensitively() {
        let h = hooks("B99F876B74D4A77F03AF5F878223B27BD647B5C35A79D5DECD9F716504239E93")
            .expect("Series X 1.0.2.1 hooks present");
        assert_eq!(h.watchdog_heartbeat, Some(0x71B_6338));
        assert!(h.rain_height_range.is_some());
        assert!(h.global_tables.is_some());
        assert!(h.viewports.is_some());
        assert!(h.stream_band.is_some());
        assert!(h.fw_pool_guard.is_some());
        assert!(hooks("0000000000000000").is_none());
    }

    #[test]
    fn fw_pool_guard_retail_prologue_is_verified_16_bytes() {
        let f = hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
            .and_then(|h| h.fw_pool_guard)
            .expect("fw_pool_guard entry");
        assert_eq!(f.rva, 0x524_7960);
        assert_eq!(
            f.entry,
            &[
                0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
                0xEC, 0x48
            ]
        );
        assert!(f.rip_relative.is_empty());
    }
}
