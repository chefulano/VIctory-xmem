use std::collections::HashMap;
use std::ffi::OsStr;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};
use std::sync::{LazyLock, Mutex};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DIMENSION_BUFFER, ID3D12Heap, ID3D12Resource,
};
use windows::core::Interface;

/// Which newly allocated committed resources must wait on in-flight graphics
/// submissions before being written into a shared GPU-visible descriptor heap.
///
/// - Committed buffers (`shared_buffer`, `uav_buffer`) are ALWAYS guarded by
///   default because RADV's `RADEON_FLAG_UM_IMAGE_WAIT` excludes buffer BOs
///   (`DEVICE_ADDRESS_BIT` / GTT) and non-local `GTT >= 4 MiB` BOs (such as
///   `shadow::two_sided`) do not even map GPU PTEs until a subsequent submit.
/// - Committed textures skip per-image host fence waits only when the loaded
///   RADV explicitly confirms `VK_MEMORY_ALIAS_IMAGE_WAIT_BIT_RADV` (inline
///   `RADEON_FLAG_UM_IMAGE_WAIT` on both large image chunks and dedicated
///   application VRAM images). Older or un-rebuilt Mesa builds and stock
///   drivers return `false` and automatically keep full image fencing active.
/// - `VICTORY_IMAGE_FENCE=1` forces both on; `VICTORY_IMAGE_FENCE=0` disables
///   both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Policy {
    images: bool,
    buffers: bool,
}

impl Policy {
    fn resolve(env: Option<&OsStr>, um_image_wait: bool) -> Self {
        match env {
            Some(v) if v == "0" => Self {
                images: false,
                buffers: false,
            },
            Some(_) => Self {
                images: true,
                buffers: true,
            },
            None => Self {
                images: !um_image_wait,
                buffers: true,
            },
        }
    }

    fn any(self) -> bool {
        self.images || self.buffers
    }

    fn guards(self, is_buffer: bool) -> bool {
        if is_buffer { self.buffers } else { self.images }
    }
}

fn policy() -> Policy {
    static POL: std::sync::OnceLock<Policy> = std::sync::OnceLock::new();
    *POL.get_or_init(|| {
        let env = std::env::var_os("VICTORY_IMAGE_FENCE");
        Policy::resolve(env.as_deref(), crate::um::image_vm_wait())
    })
}

struct BirthTable {
    latest: AtomicU64,
    shards: [Mutex<HashMap<usize, (u64, bool)>>; 32],
}

impl BirthTable {
    fn new() -> Self {
        Self {
            latest: AtomicU64::new(0),
            shards: std::array::from_fn(|_| Mutex::default()),
        }
    }

    fn shard(&self, raw: usize) -> &Mutex<HashMap<usize, (u64, bool)>> {
        &self.shards[(raw >> 4 ^ raw >> 12) % self.shards.len()]
    }

    fn record(&self, raw: usize, cut: u64, completed: u64, guarded: bool) -> bool {
        if cut <= completed {
            return false;
        }
        let mut map = self.shard(raw).lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (v, _)| *v > completed);
        map.insert(raw, (cut, guarded));
        self.latest.fetch_max(cut, Release);
        true
    }

    fn lookup_entry(&self, raw: usize, last_done: u64) -> Option<(u64, bool)> {
        if self.latest.load(Acquire) <= last_done {
            return None;
        }
        let (cut, guarded) = self
            .shard(raw)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&raw)
            .copied()?;
        (cut > last_done).then_some((cut, guarded))
    }

    fn lookup(&self, raw: usize, last_done: u64, require_guarded: bool) -> Option<u64> {
        let (cut, guarded) = self.lookup_entry(raw, last_done)?;
        if require_guarded && !guarded {
            return None;
        }
        Some(cut)
    }

    /// Removes `raw` once `completed` has reached its recorded birth cut (after
    /// any wait finishes, so concurrent readers cannot slip past an active wait).
    fn clear_settled(&self, raw: usize, completed: u64) {
        let mut map = self.shard(raw).lock().unwrap_or_else(|e| e.into_inner());
        if map.get(&raw).is_some_and(|&(cut, _)| cut <= completed) {
            map.remove(&raw);
        }
    }
}

static AUDIT: LazyLock<bool> = LazyLock::new(|| crate::switch::on("VICTORY_IMAGE_FENCE_AUDIT"));
static SENT: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
static BIRTH: LazyLock<BirthTable> = LazyLock::new(BirthTable::new);
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(super) fn sending(value: u64) {
    SENT.store(value, Release);
}

fn done(host: &super::Host) -> u64 {
    let value = unsafe { host.fence.GetCompletedValue() };
    if value == u64::MAX {
        super::fail(format_args!("device removed at image publication"));
    }
    DONE.fetch_max(value, AcqRel);
    value
}

pub(super) fn allocated(object: &impl Interface) {
    let pol = policy();
    let audit = *AUDIT;
    if !pol.any() && !audit {
        return;
    }
    let cut = SENT.load(Acquire);
    if cut <= DONE.load(Acquire) {
        return;
    }
    let Some(host) = super::HOST.get().and_then(Option::as_ref) else {
        return;
    };
    let completed = done(host);
    if cut <= completed {
        return;
    }
    let (raw, is_buffer) = if let Ok(resource) = object.cast::<ID3D12Resource>() {
        let is_buffer =
            unsafe { resource.GetDesc() }.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER;
        (resource.as_raw() as usize, is_buffer)
    } else if let Ok(heap) = object.cast::<ID3D12Heap>() {
        (heap.as_raw() as usize, false)
    } else {
        return;
    };
    let guarded = pol.guards(is_buffer);
    if !guarded && !audit {
        return;
    }
    if BIRTH.record(raw, cut, completed, guarded) {
        STATS[0].fetch_add(1, Relaxed);
    }
}

/// Propagates an unripe backing `ID3D12Heap`'s birth cut onto a newly created
/// placed `ID3D12Resource` so `image_fence::before` waits for the heap's VM
/// publication when image fencing is active (or records it under audit).
pub(crate) fn placed_from(resource: &ID3D12Resource, heap: &ID3D12Heap) {
    let pol = policy();
    let audit = *AUDIT;
    if !pol.any() && !audit {
        return;
    }
    let last = DONE.load(Acquire);
    let heap_raw = heap.as_raw() as usize;
    let Some((cut, guarded)) = BIRTH.lookup_entry(heap_raw, last) else {
        return;
    };
    if !guarded && !audit {
        return;
    }
    let Some(host) = super::HOST.get().and_then(Option::as_ref) else {
        return;
    };
    let completed = done(host);
    if cut <= completed {
        BIRTH.clear_settled(heap_raw, completed);
        return;
    }
    if BIRTH.record(resource.as_raw() as usize, cut, completed, guarded) {
        STATS[0].fetch_add(1, Relaxed);
    }
}

fn pending(
    resource: &ID3D12Resource,
    require_guarded: bool,
) -> Option<(&'static super::Host, u64)> {
    let last = DONE.load(Acquire);
    let raw = resource.as_raw() as usize;
    let cut = BIRTH.lookup(raw, last, require_guarded)?;
    let host = super::HOST.get()?.as_ref()?;
    let completed = done(host);
    if cut > completed {
        Some((host, cut))
    } else {
        if require_guarded {
            BIRTH.clear_settled(raw, completed);
        }
        None
    }
}

pub(crate) fn before(resource: &ID3D12Resource) {
    if !policy().any() {
        return;
    }
    let Some((host, cut)) = pending(resource, true) else {
        return;
    };
    let at = std::time::Instant::now();
    if let Err(e) = unsafe { host.fence.SetEventOnCompletion(cut, HANDLE::default()) } {
        super::fail(format_args!("could not wait for image publication: {e}"));
    }
    let completed = done(host);
    if completed < cut {
        super::fail(format_args!("image publication fence incomplete"));
    }
    BIRTH.clear_settled(resource.as_raw() as usize, completed);
    let us = at.elapsed().as_micros() as u64;
    STATS[1].fetch_add(1, Relaxed);
    STATS[2].fetch_add(us, Relaxed);
    STATS[3].fetch_max(us, Relaxed);
}

pub(crate) fn published(resource: Option<&ID3D12Resource>) {
    if !*AUDIT {
        return;
    }
    if let Some(resource) = resource {
        STATS[4].fetch_add(1, Relaxed);
        if pending(resource, false).is_some() {
            STATS[5].fetch_add(1, Relaxed);
        }
    }
}

pub(super) fn status() {
    if !*AUDIT {
        return;
    }
    let [births, waits, wait_us, max_us, observed, exposed] =
        STATS.each_ref().map(|x| x.load(Relaxed));
    tracing::info!(
        births,
        waits,
        wait_us,
        max_us,
        observed,
        exposed,
        "shared descriptor image fences"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_guards_all_without_radv_image_wait_and_always_guards_buffers() {
        // Older / un-rebuilt Mesa or stock drivers without the RADV probe:
        // guard both committed textures and committed buffers.
        assert_eq!(
            Policy::resolve(None, false),
            Policy {
                images: true,
                buffers: true,
            }
        );
        // Rebuilt RADV with inline VM wait on image chunks + dedicated images:
        // skip per-image fence drains, still guard committed buffers (e.g.
        // non-local GTT >= 4 MiB shadow::two_sided buffers).
        assert_eq!(
            Policy::resolve(None, true),
            Policy {
                images: false,
                buffers: true,
            }
        );
        // Explicit overrides.
        assert_eq!(
            Policy::resolve(Some(OsStr::new("1")), true),
            Policy {
                images: true,
                buffers: true,
            }
        );
        assert_eq!(
            Policy::resolve(Some(OsStr::new("0")), false),
            Policy {
                images: false,
                buffers: false,
            }
        );
    }

    #[test]
    fn birth_table_tracks_buffers_and_images_and_clears_after_settle() {
        let table = BirthTable::new();
        let buf = 0x1000_0040usize;
        let tex = 0x2000_0080usize;

        // Already completed cut is ignored.
        assert!(!table.record(buf, 5, 5, true));
        assert_eq!(table.lookup(buf, 4, true), None);

        // In-flight committed buffer (guarded) and unguarded audited texture.
        assert!(table.record(buf, 10, 7, true));
        assert!(table.record(tex, 11, 7, false));

        assert_eq!(table.lookup(buf, 7, true), Some(10));
        assert_eq!(table.lookup(tex, 7, true), None);
        assert_eq!(table.lookup(tex, 7, false), Some(11));

        // Once submission 10 completes, buffer is no longer pending and clears.
        assert_eq!(table.lookup(buf, 10, true), None);
        table.clear_settled(buf, 10);
        assert_eq!(table.lookup(buf, 7, true), None);

        // Reusing the same COM pointer for a newer birth is preserved when an
        // older completion tries to clear it.
        assert!(table.record(buf, 20, 10, true));
        table.clear_settled(buf, 15);
        assert_eq!(table.lookup(buf, 15, true), Some(20));
        table.clear_settled(buf, 20);
        assert_eq!(table.lookup(buf, 15, true), None);
    }

    #[test]
    fn birth_table_lookup_entry_supports_heap_to_placed_inheritance() {
        let table = BirthTable::new();
        let heap = 0x3000_0000usize;
        let tex = 0x3000_1000usize;

        assert!(table.record(heap, 42, 40, true));
        let (cut, guarded) = table.lookup_entry(heap, 40).expect("unripe heap present");
        assert_eq!((cut, guarded), (42, true));
        assert!(table.record(tex, cut, 40, guarded));
        assert_eq!(table.lookup(tex, 40, true), Some(42));
        assert_eq!(table.lookup(tex, 42, true), None);
        assert_eq!(table.lookup_entry(heap, 42), None);
    }

    #[test]
    fn radv_um_advertises_inline_image_wait_when_active() {
        if crate::um::active() {
            assert!(
                crate::um::image_vm_wait(),
                "rebuilt RADV with unified memory should answer VK_MEMORY_ALIAS_IMAGE_WAIT_BIT_RADV"
            );
        }
    }
}
