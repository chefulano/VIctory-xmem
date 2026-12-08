//! Opt-in hook on RAGE 9's `frame_settings_mgr_apply` (`title+0x1D7_0C40`)
//! to dump or override fields in the native `0x6F8`-byte graphics settings block.
//!
//! Strictly opt-in behind `VICTORY_RAGE_SETTINGS=dump|key=val,...` (default unset/OFF,
//! zero hook installed when unset). Every override is clamped to its valid enum or
//! range table before touching the block, and the 12-byte prologue at `+0x1D7_0C40`
//! is byte-verified before patching (fail-closed on mismatch).

#[cfg(windows)]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
#[cfg(windows)]
use std::sync::atomic::AtomicUsize;

/// Size of RAGE 9's `frame_settings_mgr_apply` settings block (`0x6F8` bytes).
pub const BLOCK_SIZE: usize = 0x6F8;

/// Image RVA of `frame_settings_mgr_apply(manager, settings, flag)` (build 1.0.2.1).
pub const APPLY_RVA: usize = 0x1D7_0C40;

/// Verified 12-byte entry prologue (`push r15..rbx`, zero RIP-relative ops).
pub const APPLY_PROLOGUE: [u8; 12] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
];

/// Maximum number of `frame_settings_mgr_apply` calls dumped when `dump` is set
/// (covers both the boot preset and the loaded profile apply without log spam).
const MAX_DUMPS: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Bool,
    U32,
    I32,
    F32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Allowed {
    Int(&'static [i32]),
    Float(&'static [f32]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldDef {
    pub key: &'static str,
    pub offset: usize,
    pub kind: FieldKind,
    pub allowed: Allowed,
}

const SWITCH: Allowed = Allowed::Int(&[0, 1]);
const QUALITY: Allowed = Allowed::Int(&[0, 1, 2, 3]);
const FPS_CHOICES: Allowed = Allowed::Int(&[30, 40, 60]);
const TEX_UPGRADES: Allowed = Allowed::Int(&[1, 2, 5, 10, 20, 40]);
const SSRO_SAMPLES: Allowed = Allowed::Int(&[1, 2, 4, 8]);
const SHIFT_0_3: Allowed = Allowed::Int(&[0, 1, 2, 3]);
const SHIFT_0_4: Allowed = Allowed::Int(&[0, 1, 2, 3, 4]);
const TAA_MODES: Allowed = Allowed::Int(&[0, 1, 2]);
const SYNC_INTERVALS: Allowed = Allowed::Int(&[1, 2, 3, 4]);
const SCALING_MODES: Allowed = Allowed::Int(&[0, 1, 2, 3, 4, 5]);
const VEHICLE_HD: Allowed = Allowed::Int(&[0, 1, 2, 3, 4, 6, 8]);
const WATER_RES_X: Allowed = Allowed::Int(&[256, 512, 1024, 2048]);
const WATER_RES_Y: Allowed = Allowed::Int(&[128, 256, 512, 1024]);
const LOD_SCALES: Allowed = Allowed::Float(&[0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0]);
const SMALL_CULL: Allowed = Allowed::Float(&[0.0, 0.5, 1.0, 2.0, 4.0]);
const QUALITY_F32: Allowed = Allowed::Float(&[0.0, 1.0, 2.0, 3.0]);
const VEH_BIAS: Allowed = Allowed::Float(&[-1.0, -0.5, 0.0, 0.5, 1.0]);
const MIP_BIAS: Allowed = Allowed::Float(&[-2.0, -1.0, -0.5, 0.0, 0.5, 1.0]);
const MBLUR_LIMIT: Allowed = Allowed::Float(&[4.0, 8.0, 12.0, 16.0, 24.0, 32.0]);
const MBLUR_SCALE: Allowed = Allowed::Float(&[0.25, 0.5, 0.75, 1.0, 1.5, 2.0]);

const fn f(key: &'static str, offset: usize, kind: FieldKind, allowed: Allowed) -> FieldDef {
    FieldDef {
        key,
        offset,
        kind,
        allowed,
    }
}

/// Known fields of the `0x6F8` RAGE 9 graphics settings block (build 1.0.2.1).
pub const FIELDS: &[FieldDef] = &[
    f("desired_fps", 0x49c, FieldKind::U32, FPS_CHOICES),
    f("directional_shadow_quality", 0x4a0, FieldKind::I32, QUALITY),
    f("global_illumination_quality", 0x4a8, FieldKind::I32, QUALITY),
    f("graphics_quality_preset", 0x4ac, FieldKind::F32, QUALITY_F32),
    f("lighting_quality", 0x4b4, FieldKind::I32, QUALITY),
    f("local_shadow_quality", 0x4b8, FieldKind::I32, QUALITY),
    f("mirror_quality", 0x4bc, FieldKind::I32, QUALITY),
    f("particle_quality", 0x4c0, FieldKind::I32, QUALITY),
    f("reflection_quality", 0x4c4, FieldKind::I32, QUALITY),
    f("subsurface_scatter_quality", 0x4c8, FieldKind::I32, QUALITY),
    f("taa", 0x4cc, FieldKind::I32, TAA_MODES),
    f("tessellation", 0x4d0, FieldKind::I32, QUALITY),
    f("texture_quality", 0x4d4, FieldKind::I32, QUALITY),
    f("volumetrics_quality", 0x4d8, FieldKind::I32, QUALITY),
    f("water_quality", 0x4dc, FieldKind::I32, QUALITY),
    f("async_compute_enabled", 0x4f0, FieldKind::Bool, SWITCH),
    f("alpha_transmission", 0x4f4, FieldKind::I32, QUALITY),
    f("bvh_quality", 0x4f8, FieldKind::I32, QUALITY),
    f("damage_models_enabled", 0x4fc, FieldKind::Bool, SWITCH),
    f("decal_quality", 0x500, FieldKind::I32, QUALITY),
    f("decoration_resolution_shift", 0x504, FieldKind::I32, SHIFT_0_3),
    f("deepsurface_quality", 0x508, FieldKind::I32, QUALITY),
    f("directional_screen_space_shadow_quality", 0x50c, FieldKind::F32, QUALITY_F32),
    f("fur_display_quality", 0x514, FieldKind::I32, QUALITY),
    f("grass_lod", 0x518, FieldKind::F32, LOD_SCALES),
    f("hair_gpu_memory_budget", 0x51c, FieldKind::I32, QUALITY),
    f("hair_simulation_quality", 0x520, FieldKind::I32, QUALITY),
    f("lod_scale", 0x524, FieldKind::F32, LOD_SCALES),
    f("tex_lod_scale_global", 0x528, FieldKind::F32, LOD_SCALES),
    f("small_cull_threshold", 0x55c, FieldKind::F32, SMALL_CULL),
    f("max_tex_upgrades_per_frame", 0x560, FieldKind::I32, TEX_UPGRADES),
    f("texture_streaming_quality", 0x564, FieldKind::I32, QUALITY),
    f("lens_flares_screen_res_div_exponent", 0x568, FieldKind::I32, SHIFT_0_4),
    f("motion_blur", 0x56c, FieldKind::Bool, SWITCH),
    f("motion_blur_limit", 0x570, FieldKind::F32, MBLUR_LIMIT),
    f("motion_blur_scale", 0x574, FieldKind::F32, MBLUR_SCALE),
    f("ped_max_texture_quality", 0x57c, FieldKind::I32, QUALITY),
    f("ped_prop_max_texture_quality", 0x580, FieldKind::I32, QUALITY),
    f("pom_quality", 0x584, FieldKind::I32, QUALITY),
    f("rt_directional_shadows", 0x588, FieldKind::I32, QUALITY),
    f("rt_local_shadows", 0x58c, FieldKind::I32, QUALITY),
    f("rt_lod_light_shadows", 0x590, FieldKind::Bool, SWITCH),
    f("rt_dynamic_shadows", 0x591, FieldKind::Bool, SWITCH),
    f("scaling_mode", 0x594, FieldKind::I32, SCALING_MODES),
    f("shadow_alpha_shadow_quality", 0x59c, FieldKind::I32, QUALITY),
    f("shadow_alpha_tinted_shadows", 0x5a0, FieldKind::Bool, SWITCH),
    f("shadow_grass_shadows", 0x5a4, FieldKind::I32, QUALITY),
    f("shadow_long_shadows", 0x5a8, FieldKind::Bool, SWITCH),
    f("shadow_particle_shadows", 0x5a9, FieldKind::Bool, SWITCH),
    f("shadow_soft_shadows", 0x5ac, FieldKind::I32, QUALITY),
    f("ssro_sample_count", 0x5b8, FieldKind::I32, SSRO_SAMPLES),
    f("transfer_queues_enabled", 0x5c4, FieldKind::Bool, SWITCH),
    f("tree_quality", 0x5c8, FieldKind::I32, QUALITY),
    f("tree_tessellation_enabled", 0x5cc, FieldKind::Bool, SWITCH),
    f("imposter_quality", 0x5d0, FieldKind::I32, QUALITY),
    f("vehicle_lod_bias", 0x5d4, FieldKind::F32, VEH_BIAS),
    f("vehicle_max_texture_quality", 0x5d8, FieldKind::I32, QUALITY),
    f("vehicle_hd_count", 0x5dc, FieldKind::I32, VEHICLE_HD),
    f("volumetrics_lighting_quality", 0x5e0, FieldKind::I32, QUALITY),
    f("volumetrics_raymarch_resolution_unclamped", 0x5e8, FieldKind::Bool, SWITCH),
    f("water_lighting_quality", 0x5ec, FieldKind::I32, QUALITY),
    f("water_reflection_res_x", 0x5f0, FieldKind::I32, WATER_RES_X),
    f("water_reflection_res_y", 0x5f4, FieldKind::I32, WATER_RES_Y),
    f("water_reflection_ssr", 0x5f8, FieldKind::Bool, SWITCH),
    f("water_simulation_quality", 0x604, FieldKind::I32, QUALITY),
    f("water_surface_wave_sim_quality", 0x608, FieldKind::I32, QUALITY),
    f("water_tessellation_quality", 0x60c, FieldKind::I32, QUALITY),
    f("weapon_max_texture_quality", 0x610, FieldKind::I32, QUALITY),
    f("world_height_shadow_quality", 0x614, FieldKind::F32, QUALITY_F32),
    f("map_msaa", 0x618, FieldKind::Bool, SWITCH),
    f("vrs_enabled", 0x619, FieldKind::Bool, SWITCH),
    f("timecycle_quality", 0x61c, FieldKind::I32, QUALITY),
    f("manual_mip_bias", 0x620, FieldKind::F32, MIP_BIAS),
    f("frame_rate", 0x660, FieldKind::U32, FPS_CHOICES),
    f("sync_interval", 0x664, FieldKind::U32, SYNC_INTERVALS),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClampedValue {
    Bool(bool),
    U32(u32),
    I32(i32),
    F32(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Override {
    pub field: &'static FieldDef,
    pub value: ClampedValue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub dump: bool,
    pub overrides: Vec<Override>,
}

fn clamp_int(v: i32, allowed: &[i32]) -> i32 {
    let mut best = allowed[0];
    let mut best_dist = (i64::from(v) - i64::from(best)).unsigned_abs();
    for &c in &allowed[1..] {
        let d = (i64::from(v) - i64::from(c)).unsigned_abs();
        if d < best_dist {
            best = c;
            best_dist = d;
        }
    }
    best
}

fn clamp_float(v: f32, allowed: &[f32]) -> f32 {
    if !v.is_finite() {
        return allowed[0];
    }
    let mut best = allowed[0];
    let mut best_dist = (v - best).abs();
    for &c in &allowed[1..] {
        let d = (v - c).abs();
        if d < best_dist {
            best = c;
            best_dist = d;
        }
    }
    best
}

fn parse_field_value(field: &'static FieldDef, raw: &str) -> Option<ClampedValue> {
    let token = raw.trim().to_ascii_lowercase();
    match (field.kind, field.allowed) {
        (FieldKind::Bool, Allowed::Int(allowed)) => {
            let n = match token.as_str() {
                "0" | "false" | "off" | "no" => 0,
                "1" | "true" | "on" | "yes" => 1,
                _ => token.parse::<i32>().ok()?,
            };
            Some(ClampedValue::Bool(clamp_int(n, allowed) != 0))
        }
        (FieldKind::I32, Allowed::Int(allowed)) => {
            let quality_word = if field.allowed == QUALITY {
                match token.as_str() {
                    "low" => Some(0),
                    "medium" | "med" => Some(1),
                    "high" => Some(2),
                    "ultra" => Some(3),
                    _ => None,
                }
            } else {
                None
            };
            let n = match quality_word {
                Some(q) => q,
                None => token.parse::<i32>().ok()?,
            };
            Some(ClampedValue::I32(clamp_int(n, allowed)))
        }
        (FieldKind::U32, Allowed::Int(allowed)) => {
            let n = token.parse::<i32>().ok()?;
            Some(ClampedValue::U32(clamp_int(n, allowed).max(0) as u32))
        }
        (FieldKind::F32, Allowed::Float(allowed)) => {
            let v = token.parse::<f32>().ok()?;
            Some(ClampedValue::F32(clamp_float(v, allowed)))
        }
        _ => None,
    }
}

/// Parses `VICTORY_RAGE_SETTINGS=dump|key=val,...`. Returns `None` when empty or
/// containing no valid directives (default OFF).
pub fn parse_spec(spec: &str) -> Option<Config> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut dump = false;
    let mut overrides = Vec::new();
    for part in trimmed.split(',') {
        let item = part.trim();
        if item.is_empty() {
            continue;
        }
        if item.eq_ignore_ascii_case("dump") {
            dump = true;
            continue;
        }
        let Some((key, val)) = item.split_once('=') else {
            tracing::warn!(entry = %item, "rage_settings: ignoring malformed token (expected dump or key=val)");
            continue;
        };
        let key = key.trim();
        let Some(field) = FIELDS.iter().find(|f| f.key.eq_ignore_ascii_case(key)) else {
            tracing::warn!(key = %key, "rage_settings: ignoring unknown field");
            continue;
        };
        let Some(value) = parse_field_value(field, val) else {
            tracing::warn!(key = %field.key, val = %val.trim(), "rage_settings: ignoring unparseable value");
            continue;
        };
        if let Some(existing) = overrides
            .iter_mut()
            .find(|o: &&mut Override| o.field.offset == field.offset)
        {
            existing.value = value;
        } else {
            overrides.push(Override { field, value });
        }
    }
    if !dump && overrides.is_empty() {
        None
    } else {
        Some(Config { dump, overrides })
    }
}

fn read_field_display(block: &[u8], f: &FieldDef) -> String {
    match f.kind {
        FieldKind::Bool => format!("{}", block[f.offset] != 0),
        FieldKind::U32 => {
            let v = u32::from_le_bytes(block[f.offset..f.offset + 4].try_into().unwrap());
            format!("{v}")
        }
        FieldKind::I32 => {
            let v = i32::from_le_bytes(block[f.offset..f.offset + 4].try_into().unwrap());
            format!("{v}")
        }
        FieldKind::F32 => {
            let v = f32::from_le_bytes(block[f.offset..f.offset + 4].try_into().unwrap());
            format!("{v:.3}")
        }
    }
}

/// Logs all known fields of a `0x6F8`-byte settings block without mutating it.
/// Returns `true` if a dump was emitted.
pub fn dump_block(block: &[u8], flag: u32, dump_counter: Option<&AtomicU32>) -> bool {
    if block.len() < BLOCK_SIZE {
        return false;
    }
    let idx = match dump_counter {
        Some(counter) => {
            let prev = counter.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_DUMPS).then_some(n + 1)
            });
            match prev {
                Ok(n) => n,
                Err(_) => return false,
            }
        }
        None => 0,
    };
    let mut pairs = Vec::with_capacity(FIELDS.len());
    for f in FIELDS {
        pairs.push(format!("{}={}", f.key, read_field_display(block, f)));
    }
    tracing::info!(
        apply_index = idx,
        flag,
        block_size = BLOCK_SIZE,
        fields = %pairs.join(" "),
        "rage_settings: 0x6F8 block dump"
    );
    true
}

/// Dumps (if requested) and applies clamped overrides to a `0x6F8`-byte settings block.
pub fn apply_to_block(block: &mut [u8], cfg: &Config, flag: u32, dump_counter: Option<&AtomicU32>) {
    if block.len() < BLOCK_SIZE {
        return;
    }
    if cfg.dump {
        dump_block(block, flag, dump_counter);
    }
    for ov in &cfg.overrides {
        let at = ov.field.offset;
        match ov.value {
            ClampedValue::Bool(b) => block[at] = u8::from(b),
            ClampedValue::U32(v) => block[at..at + 4].copy_from_slice(&v.to_le_bytes()),
            ClampedValue::I32(v) => block[at..at + 4].copy_from_slice(&v.to_le_bytes()),
            ClampedValue::F32(v) => block[at..at + 4].copy_from_slice(&v.to_le_bytes()),
        }
    }
}

#[cfg(windows)]
static CONFIG: OnceLock<Config> = OnceLock::new();
#[cfg(windows)]
static APPLY_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static DUMP_COUNT: AtomicU32 = AtomicU32::new(0);

#[cfg(windows)]
extern "system" fn settings_applied(manager: usize, settings: usize, flag: u32) -> u64 {
    if settings != 0
        && let Some(cfg) = CONFIG.get()
    {
        if cfg.overrides.is_empty() {
            if cfg.dump {
                // SAFETY: `frame_settings_mgr_apply` receives a readable `0x6F8`-byte settings block.
                let block = unsafe { std::slice::from_raw_parts(settings as *const u8, BLOCK_SIZE) };
                dump_block(block, flag, Some(&DUMP_COUNT));
            }
        } else {
            // SAFETY: `frame_settings_mgr_apply` receives a writable `0x6F8`-byte settings block.
            let block = unsafe { std::slice::from_raw_parts_mut(settings as *mut u8, BLOCK_SIZE) };
            apply_to_block(block, cfg, flag, Some(&DUMP_COUNT));
        }
    }
    let orig_addr = APPLY_ORIGINAL.load(Ordering::Acquire);
    // SAFETY: `orig_addr` points to our executable trampoline for `frame_settings_mgr_apply`.
    let original: extern "system" fn(usize, usize, u32) -> u64 =
        unsafe { std::mem::transmute(orig_addr) };
    original(manager, settings, flag)
}

/// Hooks `frame_settings_mgr_apply` (`title+0x1D7_0C40`) when `VICTORY_RAGE_SETTINGS`
/// is set. Fail-closed on prologue mismatch or out-of-range image.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{
        PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualProtect,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let Some(raw) = std::env::var("VICTORY_RAGE_SETTINGS").ok() else {
        return;
    };
    let Some(cfg) = parse_spec(&raw) else {
        return;
    };
    if APPLY_RVA + APPLY_PROLOGUE.len() > size {
        tracing::warn!(
            rva = format_args!("{APPLY_RVA:#x}"),
            size = format_args!("{size:#x}"),
            "rage_settings: hook skipped (RVA outside image)"
        );
        return;
    }
    let at = base + APPLY_RVA;
    // SAFETY: checked within `[base, base + size)`.
    let found = unsafe { std::slice::from_raw_parts(at as *const u8, APPLY_PROLOGUE.len()) };
    if found != APPLY_PROLOGUE {
        tracing::warn!(
            rva = format_args!("{APPLY_RVA:#x}"),
            expected = ?APPLY_PROLOGUE,
            found = ?found,
            "rage_settings: fail-closed, prologue at +0x1D7_0C40 does not match expected bytes (another build?)"
        );
        return;
    }
    let page = match crate::tls::near(base, size) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "rage_settings: fail-closed, could not allocate near thunk page");
            return;
        }
    };
    let relay = page as usize;
    let rel = (relay as isize) - ((at + 5) as isize);
    let Ok(rel32) = i32::try_from(rel) else {
        tracing::warn!(
            rel,
            "rage_settings: fail-closed, near thunk page outside rel32 reach"
        );
        return;
    };
    let abs_jmp = |target: usize| -> [u8; 14] {
        let mut j = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        j[6..].copy_from_slice(&(target as u64).to_le_bytes());
        j
    };
    let relay_code = abs_jmp(settings_applied as *const () as usize);
    let tramp = relay + 32;
    let back_code = abs_jmp(at + APPLY_PROLOGUE.len());
    // SAFETY: `page` is a fresh 4096-byte writable page from `tls::near`.
    unsafe {
        std::ptr::copy_nonoverlapping(relay_code.as_ptr(), page, relay_code.len());
        std::ptr::copy_nonoverlapping(APPLY_PROLOGUE.as_ptr(), page.add(32), APPLY_PROLOGUE.len());
        std::ptr::copy_nonoverlapping(
            back_code.as_ptr(),
            page.add(32 + APPLY_PROLOGUE.len()),
            back_code.len(),
        );
        let mut old = 0u32;
        if VirtualProtect(page.cast(), 4096, PAGE_EXECUTE_READ, &mut old) == 0 {
            tracing::warn!("rage_settings: fail-closed, VirtualProtect(thunk) failed");
            return;
        }
        FlushInstructionCache(GetCurrentProcess(), page.cast(), 64);
    }
    let _ = CONFIG.set(cfg.clone());
    APPLY_ORIGINAL.store(tramp, Ordering::Release);

    let mut patch = [0x90u8; 12];
    patch[0] = 0xE9;
    patch[1..5].copy_from_slice(&rel32.to_le_bytes());
    let mut old = 0u32;
    // SAFETY: verified 12-byte prologue in mapped image; no title thread runs yet.
    unsafe {
        if VirtualProtect(at as *const _, patch.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            tracing::warn!("rage_settings: fail-closed, VirtualProtect(+0x1D7_0C40) failed");
            return;
        }
        std::ptr::copy_nonoverlapping(patch.as_ptr(), at as *mut u8, patch.len());
        VirtualProtect(at as *const _, patch.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, patch.len());
    }
    tracing::info!(
        rva = format_args!("{APPLY_RVA:#x}"),
        dump = cfg.dump,
        overrides = cfg.overrides.len(),
        "rage_settings: hooked frame_settings_mgr_apply (+0x1D7_0C40)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rage_settings_default_off_clamping_and_dump_cap() {
        assert_eq!(parse_spec(""), None);
        assert_eq!(parse_spec("   "), None);

        let dump_only = parse_spec("dump").unwrap();
        assert!(dump_only.dump);
        assert!(dump_only.overrides.is_empty());

        // Quality words are accepted only on QUALITY fields, not arbitrary integer enums.
        assert_eq!(parse_spec("max_tex_upgrades_per_frame=high"), None);
        let q = parse_spec("volumetrics_quality=high").unwrap();
        assert_eq!(q.overrides[0].value, ClampedValue::I32(2));

        for (input, expected) in [
            ("0", 1),
            ("1", 1),
            ("2", 2),
            ("3", 2),
            ("4", 5),
            ("10", 10),
            ("20", 20),
            ("40", 40),
            ("999", 40),
        ] {
            let cfg = parse_spec(&format!("max_tex_upgrades_per_frame={input}")).unwrap();
            assert_eq!(cfg.overrides.len(), 1);
            assert_eq!(cfg.overrides[0].value, ClampedValue::I32(expected));
        }

        for (input, expected) in [("0", 1), ("1", 1), ("2", 2), ("3", 2), ("4", 4), ("8", 8), ("32", 8)]
        {
            let cfg = parse_spec(&format!("ssro_sample_count={input}")).unwrap();
            assert_eq!(cfg.overrides.len(), 1);
            assert_eq!(cfg.overrides[0].value, ClampedValue::I32(expected));
        }

        let cfg = parse_spec(
            "dump,max_tex_upgrades_per_frame=10,ssro_sample_count=2,volumetrics_quality=low,vrs_enabled=on,unknown_key=99",
        )
        .unwrap();
        assert!(cfg.dump);
        assert_eq!(cfg.overrides.len(), 4);

        let mut block = vec![0xAAu8; BLOCK_SIZE];
        let counter = AtomicU32::new(0);
        for i in 0..MAX_DUMPS {
            assert!(dump_block(&block, i, Some(&counter)));
        }
        assert!(!dump_block(&block, MAX_DUMPS, Some(&counter)));

        apply_to_block(&mut block, &cfg, 0, None);
        assert_eq!(i32::from_le_bytes(block[0x560..0x564].try_into().unwrap()), 10);
        assert_eq!(i32::from_le_bytes(block[0x5b8..0x5bc].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(block[0x4d8..0x4dc].try_into().unwrap()), 0);
        assert_eq!(block[0x619], 1);
        // Untouched sentinel bytes remain intact.
        assert_eq!(block[0], 0xAA);
        assert_eq!(block[BLOCK_SIZE - 1], 0xAA);
    }

    #[test]
    fn all_fields_fit_inside_block() {
        for f in FIELDS {
            let width = match f.kind {
                FieldKind::Bool => 1,
                FieldKind::U32 | FieldKind::I32 | FieldKind::F32 => 4,
            };
            assert!(
                f.offset + width <= BLOCK_SIZE,
                "field {} overflows 0x6F8",
                f.key
            );
        }
    }
}
