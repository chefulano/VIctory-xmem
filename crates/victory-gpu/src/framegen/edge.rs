//! AMD's frame-interpolation pass swapped for a patched one while the
//! generator is made ([`create`]). The pipeline is found by the DXBC
//! checksum of the bytecode the DLL creates it from; its root signature is
//! AMD's own.
//!
//! The patched interpolation shader (`<VICTORY_FIDELITYFX_DIR>/fg-edge/interpolation.dxil`,
//! built from `patches/fsr3-framegen-edge-antighost.patch`):
//! - Screen-edge fade: near a screen edge the half-way warp samples past the
//!   frame and smears or inpaints a band while the camera moves. The patched
//!   pass blends toward the current real frame where the warp distance reaches
//!   the edge (a feather of at most 12 px); a still border is left untouched.
//! - Driving anti-ghosting: checks motion-vector and depth-priority consistency
//!   at both warp endpoints and preserves local ground shadow illumination on
//!   one-sided disocclusions.
//! Off by default; opt in via `VICTORY_FG_FIX_EDGE=1` (or alias
//! `VICTORY_FIDELITYFX_FRAMEGEN_FIX_EDGE=1`).

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12Device, ID3D12Device_Vtbl,
};
use windows::core::{GUID, HRESULT, Interface};

use crate::hook;

/// DXBC container checksums of the interpolation pass's permutations in
/// `amd_fidelityfx_framegeneration_dx12.dll` of FidelityFX SDK v2.4.0
/// (sha256 e6843252...), the DLL `setup.sh fsr4` fetches.
const INTERPOLATION: [u128; 4] = [
    0x42087d2125b40d15faf70440a3b81524,
    0xb95690a05f2a575a6b8dc591b5f24ee4,
    0x857e089c7bff8ca919a3ef6d20f5458c,
    0x28d8b64d8cde6d69353fda45537b1c44,
];

/// The folder frame generation's DLL was loaded from ([`super::load`]).
/// Set after the host device is created.
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
/// Whether the host device's pipeline creation is hooked ([`install`]).
static HOOKED: AtomicBool = AtomicBool::new(false);
/// The replacement bytecode, read when the first generator is made.
static SHADER: OnceLock<Option<Vec<u8>>> = OnceLock::new();

thread_local! {
    /// While a generator is made on this thread: whether the interpolation pass
    /// was swapped.
    static MAKING: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Frame generation's DLL is in `dir`: the patched shader is looked for beside it.
pub(super) fn loaded(dir: &Path) {
    let _ = FOLDER.set(dir.to_path_buf());
}

/// Validates a DXBC container header, chunk offset table, chunk bounds, and
/// presence of a non-empty shader bytecode chunk (`DXIL`, `ILDB`, `SHDR`, or `SHEX`).
fn validate_dxbc(shader: &[u8]) -> Result<(), &'static str> {
    if shader.len() < 32 || !shader.starts_with(b"DXBC") {
        return Err("missing DXBC header");
    }
    let total_len = u32::from_le_bytes(shader[24..28].try_into().unwrap()) as usize;
    if total_len != shader.len() {
        return Err("DXBC length mismatch");
    }
    let chunk_count = u32::from_le_bytes(shader[28..32].try_into().unwrap()) as usize;
    if chunk_count == 0 {
        return Err("DXBC container has no chunks");
    }
    let Some(table_bytes) = chunk_count.checked_mul(4) else {
        return Err("DXBC chunk table overflow");
    };
    let Some(table_end) = 32usize.checked_add(table_bytes) else {
        return Err("DXBC chunk table overflow");
    };
    if table_end > shader.len() {
        return Err("truncated DXBC chunk offset table");
    }
    let mut has_shader_chunk = false;
    for i in 0..chunk_count {
        let entry = 32 + i * 4;
        let offset = u32::from_le_bytes(shader[entry..entry + 4].try_into().unwrap()) as usize;
        if offset < table_end {
            return Err("DXBC chunk offset overlaps header or offset table");
        }
        let Some(payload_start) = offset.checked_add(8) else {
            return Err("DXBC chunk header overflow");
        };
        if payload_start > shader.len() {
            return Err("DXBC chunk header out of bounds");
        }
        let fourcc = &shader[offset..offset + 4];
        let chunk_size =
            u32::from_le_bytes(shader[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let Some(payload_end) = payload_start.checked_add(chunk_size) else {
            return Err("DXBC chunk size overflow");
        };
        if payload_end > shader.len() {
            return Err("DXBC chunk payload out of bounds");
        }
        if matches!(fourcc, b"DXIL" | b"ILDB" | b"SHDR" | b"SHEX") && chunk_size > 0 {
            has_shader_chunk = true;
        }
    }
    if !has_shader_chunk {
        return Err("DXBC container has no shader bytecode chunk");
    }
    Ok(())
}

/// A complete DXBC container with a valid chunk table and shader bytecode chunk.
fn read_shader(path: &Path) -> Result<Vec<u8>, String> {
    let shader = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    validate_dxbc(&shader)
        .map_err(|why| format!("{}: not a valid DXBC shader ({why})", path.display()))?;
    Ok(shader)
}

fn parse_fix_switch(primary: Option<&str>, alias: Option<&str>) -> bool {
    let val = primary
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| alias.map(str::trim).filter(|v| !v.is_empty()));
    matches!(val, Some("1" | "on" | "true"))
}

/// Screen-edge fade switch (default OFF; opt-in via `VICTORY_FG_FIX_EDGE=1`
/// or `VICTORY_FIDELITYFX_FRAMEGEN_FIX_EDGE=1`).
fn edge_switch() -> bool {
    parse_fix_switch(
        std::env::var("VICTORY_FG_FIX_EDGE").ok().as_deref(),
        std::env::var("VICTORY_FIDELITYFX_FRAMEGEN_FIX_EDGE")
            .ok()
            .as_deref(),
    )
}

/// Hooks the host device's compute pipeline creation, if the built-in
/// FSR 3.1 generator may be used (`VICTORY_FIDELITYFX_FRAMEGEN=1`, or `4`)
/// and the screen-edge fade is enabled. Before the device is used;
/// the hook passes every call through outside [`create`].
pub(crate) fn install(device: &ID3D12Device) {
    if !std::env::var_os("VICTORY_FIDELITYFX_FRAMEGEN").is_some_and(|v| v == "1" || v == "4") {
        return;
    }
    if !edge_switch() {
        tracing::info!("FidelityFX frame generation: AMD's passes kept (VICTORY_FG_FIX_EDGE=0)");
        return;
    }
    // SAFETY: the host device, not yet used by any other thread. The entry
    // has the type of ID3D12Device::CreateComputePipelineState.
    let installed = unsafe {
        hook::install(device.as_raw(), std::ptr::null(), |table| {
            let _: fn(&ID3D12Device_Vtbl) = |v| {
                let _ = [v.CreateComputePipelineState, create_compute];
            };
            table[hook::method!(ID3D12Device_Vtbl.CreateComputePipelineState)] =
                create_compute as *const () as usize;
        })
    };
    HOOKED.store(installed, Ordering::Release);
    if !installed {
        tracing::warn!(
            "FidelityFX frame generation: AMD's passes kept (the host device is hooked already, by the D3D12 recorder)"
        );
    }
}

fn shader() -> Option<&'static [u8]> {
    SHADER
        .get_or_init(|| {
            let folder = FOLDER.get()?;
            read_shader(&folder.join("fg-edge").join("interpolation.dxil"))
                .inspect_err(|why| {
                    tracing::warn!(
                        "FidelityFX frame generation: no screen-edge fade ({why}; install the patched fg-edge/interpolation.dxil)"
                    )
                })
                .ok()
        })
        .as_deref()
}

/// Makes the generator with `f`, swapping its interpolation pass when the
/// screen-edge fade hook is active and the replacement bytecode is present.
pub(super) fn create<T>(f: impl FnOnce() -> T) -> T {
    if !HOOKED.load(Ordering::Acquire) || shader().is_none() {
        return f();
    }
    MAKING.with(|making| {
        making.set(Some(false));
        let made = f();
        let swapped = making.replace(None).unwrap_or(false);
        if swapped {
            tracing::info!("FidelityFX frame generation: screen-edge fade active");
        } else {
            tracing::warn!(
                "FidelityFX frame generation: the patched shader did not match the DLL's interpolation pass; AMD's is kept"
            );
        }
        made
    })
}

/// The DXBC checksum of a container's bytecode.
///
/// # Safety
/// `code` describes readable bytes, or none.
unsafe fn checksum(code: &D3D12_SHADER_BYTECODE) -> Option<u128> {
    if code.pShaderBytecode.is_null() || code.BytecodeLength < 32 {
        return None;
    }
    // SAFETY: the caller's; at least 32 bytes.
    let header = unsafe { &*code.pShaderBytecode.cast::<[u8; 20]>() };
    (header[..4] == *b"DXBC").then(|| u128::from_be_bytes(header[4..20].try_into().unwrap()))
}

unsafe extern "system" fn create_compute(
    this: *mut c_void,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: installed on the host device only; the caller owns the
    // description and the other pointers.
    unsafe {
        let create = hook::orig::<ID3D12Device_Vtbl>(this).CreateComputePipelineState;
        MAKING.with(|making| {
            let (Some(code), Some(original)) = (making.get().and_then(|_| shader()), desc.as_ref())
            else {
                return create(this, desc, iid, out);
            };
            let Some(hash) = checksum(&original.CS) else {
                return create(this, desc, iid, out);
            };
            if !INTERPOLATION.contains(&hash) {
                return create(this, desc, iid, out);
            }
            // AMD's root signature, borrowed; only the bytecode changes.
            let mut patched = ManuallyDrop::new(desc.read());
            patched.CS = D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            };
            let result = create(this, &*patched, iid, out);
            if result.is_ok() {
                making.set(Some(true));
                result
            } else {
                tracing::warn!(
                    hr = format_args!("{:#x}", result.0),
                    "FidelityFX frame generation: patched screen-edge interpolation pipeline was refused; AMD's is used"
                );
                create(this, desc, iid, out)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fg_fix_edge_defaults_off_and_enables_cleanly() {
        assert!(!parse_fix_switch(None, None));
        assert!(!parse_fix_switch(Some("0"), None));
        assert!(!parse_fix_switch(None, Some("0")));
        assert!(!parse_fix_switch(Some("0"), Some("1")));
        assert!(parse_fix_switch(Some("1"), None));
        assert!(parse_fix_switch(None, Some("1")));
        assert!(parse_fix_switch(Some("on"), None));
        assert!(parse_fix_switch(None, Some("true")));
    }

    fn make_dxbc(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let table_end = 32 + chunks.len() * 4;
        let mut offsets = Vec::with_capacity(chunks.len());
        let mut body = Vec::new();
        for (fourcc, payload) in chunks {
            offsets.push((table_end + body.len()) as u32);
            body.extend_from_slice(*fourcc);
            body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            body.extend_from_slice(payload);
        }
        let total_len = (table_end + body.len()) as u32;
        let mut out = Vec::with_capacity(total_len as usize);
        out.extend_from_slice(b"DXBC");
        out.extend_from_slice(&[0u8; 16]); // checksum
        out.extend_from_slice(&1u32.to_le_bytes()); // version
        out.extend_from_slice(&total_len.to_le_bytes());
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        for off in offsets {
            out.extend_from_slice(&off.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn dxbc_rejects_header_only_32_byte_container() {
        let mut header_only = vec![0u8; 32];
        header_only[0..4].copy_from_slice(b"DXBC");
        header_only[20..24].copy_from_slice(&1u32.to_le_bytes());
        header_only[24..28].copy_from_slice(&32u32.to_le_bytes());
        header_only[28..32].copy_from_slice(&0u32.to_le_bytes());
        assert!(validate_dxbc(&header_only).is_err());

        // Header claims 1 chunk but has no offset table.
        header_only[28..32].copy_from_slice(&1u32.to_le_bytes());
        assert!(validate_dxbc(&header_only).is_err());
    }

    #[test]
    fn dxbc_rejects_truncated_chunk_table_and_oob_chunks() {
        // Chunk table claims 2 chunks (needs 40 bytes), container is only 36 bytes.
        let mut trunc = vec![0u8; 36];
        trunc[0..4].copy_from_slice(b"DXBC");
        trunc[24..28].copy_from_slice(&36u32.to_le_bytes());
        trunc[28..32].copy_from_slice(&2u32.to_le_bytes());
        assert!(validate_dxbc(&trunc).is_err());

        // Chunk offset overlaps the header/chunk-offset table.
        let mut overlap = make_dxbc(&[(b"DXIL", &[1, 2, 3, 4])]);
        overlap[32..36].copy_from_slice(&16u32.to_le_bytes());
        assert!(validate_dxbc(&overlap).is_err());

        // Chunk offset points past EOF.
        let mut oob_off = make_dxbc(&[(b"DXIL", &[1, 2, 3, 4])]);
        oob_off[32..36].copy_from_slice(&999u32.to_le_bytes());
        assert!(validate_dxbc(&oob_off).is_err());

        // Chunk payload extends past container length.
        let mut oob_len = make_dxbc(&[(b"DXIL", &[1, 2, 3, 4])]);
        let off = u32::from_le_bytes(oob_len[32..36].try_into().unwrap()) as usize;
        oob_len[off + 4..off + 8].copy_from_slice(&64u32.to_le_bytes());
        assert!(validate_dxbc(&oob_len).is_err());
    }

    #[test]
    fn dxbc_rejects_non_shader_only_or_empty_shader_chunks() {
        let rdef_only = make_dxbc(&[(b"RDEF", &[0u8; 16]), (b"STAT", &[0u8; 8])]);
        assert!(validate_dxbc(&rdef_only).is_err());

        let empty_dxil = make_dxbc(&[(b"DXIL", &[])]);
        assert!(validate_dxbc(&empty_dxil).is_err());
    }

    #[test]
    fn dxbc_accepts_minimal_valid_shader_containers() {
        for fourcc in [b"DXIL", b"ILDB", b"SHDR", b"SHEX"] {
            let valid = make_dxbc(&[(b"RDEF", &[0xAA; 8]), (fourcc, &[0x01, 0x02, 0x03, 0x04])]);
            assert!(
                validate_dxbc(&valid).is_ok(),
                "expected {fourcc:?} to be accepted"
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interpolation.dxil");
        let valid = make_dxbc(&[(b"DXIL", &[0x10, 0x20, 0x30, 0x40])]);
        std::fs::write(&path, &valid).unwrap();
        assert_eq!(read_shader(&path).unwrap(), valid);

        let bad_path = dir.path().join("header-only.dxil");
        let mut hdr = vec![0u8; 32];
        hdr[0..4].copy_from_slice(b"DXBC");
        hdr[24..28].copy_from_slice(&32u32.to_le_bytes());
        std::fs::write(&bad_path, &hdr).unwrap();
        assert!(read_shader(&bad_path).is_err());
    }
}
