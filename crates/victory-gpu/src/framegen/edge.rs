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

/// A complete DXBC container.
fn read_shader(path: &Path) -> Result<Vec<u8>, String> {
    let shader = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let length = shader
        .get(24..28)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if !shader.starts_with(b"DXBC") || length != Some(shader.len()) {
        return Err(format!("{}: not a complete DXBC container", path.display()));
    }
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
                        "FidelityFX frame generation: no screen-edge fade ({why}; run ./setup.sh fsr4)"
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
            let (Some(_), Some(code), Some(original)) = (making.get(), shader(), desc.as_ref())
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
}
