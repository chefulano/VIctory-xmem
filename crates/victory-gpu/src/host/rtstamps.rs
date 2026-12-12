//! Diagnostics: how long the card works on each compute dispatch, by its own
//! timestamps (`VICTORY_RT_STAMPS=1`, diagnostics builds). A timestamp goes
//! in front of and behind every dispatch the title records (direct and
//! indirect). A list's stamps are resolved once, when it is closed (as
//! `super::tiles` does), so no dispatch waits for a copy of its pair, and
//! read back some frames later. The sums are kept by pipeline and by kind
//! (a stage of the ray-tracing structure builder, a program that walks the
//! structures, the others), each pipeline with a histogram of its single
//! dispatches ([`tally`]).
//!
//! What a pair measures: from the moment the work ahead of the first stamp
//! was done to the moment the dispatch's was. Work of other queues that runs
//! at the same time is in it; a dispatch that overlaps the one ahead of it is
//! counted from the end of that one.
//!
//! With the stamps on, the order of each list's dispatches, draws and title
//! barriers is kept too: for the compute-only stretches ([`stretch`]) and
//! the work each title queue carries ([`queued`]), option A of
//! `docs/ARCHITECTURE-PERF.md`.
//!
//! The host's own scopes (`VICTORY_PORT_TIMES=1`, `VICTORY_PASS_SAMPLE=1`)
//! use the same pairs and are summed apart from the title's pipelines.

mod stretch;
mod tally;

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Host;
use stretch::{LENGTHS, Step, Stretches};
pub(crate) use tally::Kind;
use tally::{BUCKETS, Per, Stamped, Tally};

/// Pairs of stamps in the ring: a list's are read or given up 30 frames
/// after it was recorded; a frame takes some 3,000 to 6,000 pairs and what
/// its lists' last runs leave unused, so they come round after some 100.
const PAIRS: usize = 1 << 19;
/// The pairs a list takes at a time, from the first run to the most; each
/// run is resolved in one call.
const FIRST: usize = 8;
const MOST: usize = 128;
const SHARDS: usize = 64;
/// Every how many frame lines the session's totals are written.
const SESSION_EVERY: u64 = 12;

struct Ring {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// The mapping of `back`: two tick counts a pair.
    data: usize,
    ticks_per_ms: f64,
}

// SAFETY: free-threaded objects, and a mapping read behind a lock.
unsafe impl Send for Ring {}
// SAFETY: as above.
unsafe impl Sync for Ring {}

static RING: std::sync::OnceLock<Option<Ring>> = std::sync::OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(0);

/// One thing recorded into a list, in order.
enum Ev {
    Dispatch {
        pair: usize,
        kind: Kind,
        pso: usize,
        groups: Option<u64>,
        waited: bool,
    },
    Scope {
        pair: usize,
        label: &'static str,
        weight: u64,
    },
    Draw,
    Barrier {
        stages: u8,
        finals: bool,
    },
}

/// A list being recorded.
#[derive(Default)]
struct Open {
    /// Its pairs: runs of the ring, first pair and pairs used.
    chunks: Vec<(usize, usize)>,
    room: usize,
    evs: Vec<Ev>,
    /// A waiting barrier since the last dispatch or draw.
    waited: bool,
    dispatches: u64,
    draws: u64,
}

/// A list closed and not read yet.
struct Closed {
    frame: u64,
    /// Its number among closed lists, for [`Sums::sent`].
    id: u64,
    /// It holds stamped dispatches: it is read once it was sent (or given
    /// up on), so that their time goes to its queue.
    routed: bool,
    evs: Vec<Ev>,
}

/// A closed host list not yet sent: what it carries, and the number of its
/// [`Closed`] if that waits to learn its queue.
#[derive(Clone, Copy, Default)]
struct Unsent {
    dispatches: u64,
    draws: u64,
    closed: Option<u64>,
}

type Lists = Mutex<Option<HashMap<usize, Open>>>;
static LISTS: [Lists; SHARDS] = [const { Mutex::new(None) }; SHARDS];

#[derive(Default)]
struct Sums {
    closed: Vec<Closed>,
    names: HashMap<usize, String>,
    /// Since the last frame line, and since the start.
    report: Tally,
    session: Tally,
    session_frames: f64,
    lines: u64,
    stretches: Stretches,
    /// Closed host lists not yet sent, by list.
    unsent: HashMap<usize, Unsent>,
    /// The number the next closed list gets ([`Closed::id`]).
    next_id: u64,
    /// The title queue each sent list went to, by [`Closed::id`], until
    /// the list is read.
    sent: HashMap<u64, usize>,
    /// The list type of each title queue that submitted, by its address.
    kinds: HashMap<usize, u32>,
    /// By title queue (its address).
    queues: HashMap<usize, Queued>,
}

/// What a title queue sent since the last frame line: runs (a submission,
/// or a part of one between its waits for memory values), host lists,
/// dispatches, draws.
#[derive(Default)]
struct Queued {
    runs: u64,
    lists: u64,
    dispatches: u64,
    draws: u64,
}

static SUMS: Mutex<Option<Sums>> = Mutex::new(None);

fn sums() -> std::sync::MutexGuard<'static, Option<Sums>> {
    SUMS.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    All,
    Rt,
}

fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var_os("VICTORY_RT_STAMPS").as_deref().and_then(|v| v.to_str()) {
        Some("1") => Mode::All,
        Some("rt") => Mode::Rt,
        _ => Mode::Off,
    })
}

pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

fn ring() -> Option<&'static Ring> {
    RING.get_or_init(|| {
        let host = super::host()?;
        host.make_rt_ring()
            .inspect_err(|e| tracing::warn!(error = %e, "no stamps around dispatches"))
            .ok()
    })
    .as_ref()
}

/// Whether the order of draws and barriers is kept: the stamps are on and
/// have their ring.
fn tracking() -> bool {
    on() && ring().is_some()
}

impl Host {
    fn make_rt_ring(&self) -> windows::core::Result<Ring> {
        // SAFETY: plain object creation; the mapping holds `PAIRS` pairs.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            self.device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: 2 * PAIRS as u32,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let back = self
                .read_back_buffer(16 * PAIRS as u64)
                .ok_or_else(windows::core::Error::empty)?;
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            Ok(Ring {
                heap,
                back,
                data: data as usize,
                ticks_per_ms: self.queue.GetTimestampFrequency()? as f64 / 1000.0,
            })
        }
    }
}

fn shard(key: usize) -> std::sync::MutexGuard<'static, Option<HashMap<usize, Open>>> {
    LISTS[(key >> 6) % SHARDS]
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The list whose address is `key` (`crate::host::rec::Rec::key`).
fn with_open<R>(key: usize, f: impl FnOnce(&mut Open) -> R) -> R {
    f(shard(key)
        .get_or_insert_with(HashMap::new)
        .entry(key)
        .or_default())
}

/// `n` pairs in a row of the ring, zeroed: a pair still zero when it is
/// read was not written.
fn take(ring: &Ring, n: usize) -> usize {
    let first = loop {
        let at = (NEXT.fetch_add(n as u64, Relaxed) as usize) % PAIRS;
        if at + n <= PAIRS {
            break at;
        }
    };
    // SAFETY: inside the mapping; the card wrote these pairs a ring ago
    // ([`PAIRS`]), and they were read or given up since.
    unsafe { std::ptr::write_bytes((ring.data + 16 * first) as *mut u8, 0, 16 * n) };
    first
}

/// The first stamp of a dispatch about to be recorded into `list`; the pair's
/// place, for [`after`].
pub(crate) fn before(list: &ID3D12GraphicsCommandList) -> Option<usize> {
    before_kind(list, || Kind::Other)
}

pub(crate) fn before_kind(list: &ID3D12GraphicsCommandList, kind: impl FnOnce() -> Kind) -> Option<usize> {
    match mode() {
        Mode::Off => None,
        Mode::Rt if kind() == Kind::Other => None,
        _ => start(list),
    }
}

/// Stamps around the host's own structure work recorded into `list` until
/// the scope is dropped (one pair for all of it), under `label`.
pub(crate) fn host_build<'a>(list: &'a ID3D12GraphicsCommandList, label: &'static str) -> Option<Scope<'a>> {
    if !on() {
        return None;
    }
    start(list).map(|pair| Scope(Some((list, pair, label, 1)), None))
}

fn start(list: &ID3D12GraphicsCommandList) -> Option<usize> {
    let ring = ring()?;
    let pair = with_open(list.as_raw() as usize, |o| {
        if o.room == 0 {
            let n = (FIRST << o.chunks.len().min(4)).min(MOST);
            o.chunks.push((take(ring, n), 0));
            o.room = n;
        }
        let chunk = o.chunks.last_mut()?;
        let pair = chunk.0 + chunk.1;
        chunk.1 += 1;
        o.room -= 1;
        Some(pair)
    })?;
    // SAFETY: an open list; the query is inside the heap.
    unsafe { list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * pair as u32) };
    Some(pair)
}

fn end(list: &ID3D12GraphicsCommandList, pair: usize) -> bool {
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return false;
    };
    // SAFETY: an open list; the query is inside the heap.
    unsafe { list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * pair as u32 + 1) };
    true
}

pub(crate) struct Scope<'a>(
    Option<(&'a ID3D12GraphicsCommandList, usize, &'static str, u64)>,
    #[allow(dead_code)] Option<super::tiles::Scope>,
);

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        if let Some((list, pair, label, weight)) = self.0
            && end(list, pair)
        {
            with_open(list.as_raw() as usize, |o| {
                o.evs.push(Ev::Scope {
                    pair,
                    label,
                    weight,
                })
            });
        }
    }
}

pub(crate) fn port<'a>(
    get: impl FnOnce() -> &'a ID3D12GraphicsCommandList,
    label: &'static str,
) -> Option<Scope<'a>> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let timed =
        *ON.get_or_init(|| std::env::var_os("VICTORY_PORT_TIMES").is_some_and(|v| v == "1"));
    if !timed && !super::tiles::open() {
        return None;
    }
    let list = get();
    let tile = super::tiles::scope(list, label);
    let pair = if timed { start(list) } else { None };
    (pair.is_some() || tile.is_some()).then(|| Scope(pair.map(|pair| (list, pair, label, 1)), tile))
}

pub(crate) fn sample<'a>(
    get: impl FnOnce() -> &'a ID3D12GraphicsCommandList,
    label: &'static str,
) -> Option<Scope<'a>> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if !*ON.get_or_init(|| std::env::var_os("VICTORY_PASS_SAMPLE").is_some_and(|v| v == "1")) {
        return None;
    }
    let mut x = SEQ.fetch_add(1, Relaxed);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    if x >> 59 != 0 {
        return None;
    }
    let list = get();
    start(list).map(|pair| Scope(Some((list, pair, label, 32)), None))
}

/// The second stamp of the dispatch just recorded. `groups`: the thread
/// groups it asked for, `None` if the card reads them from a record.
pub(crate) fn after(
    list: &ID3D12GraphicsCommandList,
    pair: Option<usize>,
    kind: Kind,
    pso: usize,
    name: &str,
    groups: Option<u64>,
) {
    let Some(pair) = pair else {
        return;
    };
    if !end(list, pair) {
        return;
    }
    with_open(list.as_raw() as usize, |o| {
        o.evs.push(Ev::Dispatch {
            pair,
            kind,
            pso,
            groups,
            waited: std::mem::take(&mut o.waited),
        });
        o.dispatches += 1;
    });
    let mut sums = sums();
    let names = &mut sums.get_or_insert_with(Default::default).names;
    if !names.contains_key(&pso) {
        names.insert(pso, name.to_owned());
    }
}

/// A title draw recorded into the list `key` (ordinary or mesh, direct or
/// indirect).
pub(crate) fn draw(key: usize) {
    if !tracking() {
        return;
    }
    with_open(key, |o| {
        o.evs.push(Ev::Draw);
        o.waited = false;
        o.draws += 1;
    });
}

/// A title barrier group recorded into the list `key`: the stages the host
/// makes it wait for (0: none), and whether it names indirect arguments
/// final.
pub(crate) fn barrier(key: usize, stages: u8, finals: bool) {
    if !tracking() {
        return;
    }
    with_open(key, |o| {
        o.evs.push(Ev::Barrier { stages, finals });
        o.waited |= stages != 0;
    });
}

/// Before `list` is closed: its pairs are resolved, in one call for each
/// run of the ring it took.
pub(crate) fn close(list: &ID3D12GraphicsCommandList) {
    let key = list.as_raw() as usize;
    let Some(o) = shard(key).as_mut().and_then(|lists| lists.remove(&key)) else {
        return;
    };
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return;
    };
    for &(first, used) in &o.chunks {
        // SAFETY: an open list; queries and destination inside heap and
        // buffer (a read-back buffer is always a copy's destination).
        unsafe {
            list.ResolveQueryData(
                &ring.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                2 * first as u32,
                2 * used as u32,
                &ring.back,
                16 * first as u64,
            )
        };
    }
    let mut sums = sums();
    let sums = sums.get_or_insert_with(Default::default);
    let id = sums.next_id;
    sums.next_id += 1;
    let routed = o.evs.iter().any(|ev| matches!(ev, Ev::Dispatch { .. }));
    if o.dispatches + o.draws > 0 {
        sums.unsent.insert(
            key,
            Unsent {
                dispatches: o.dispatches,
                draws: o.draws,
                closed: routed.then_some(id),
            },
        );
    }
    if !o.evs.is_empty() {
        sums.closed.push(Closed {
            frame: crate::frame::current(),
            id,
            routed,
            evs: o.evs,
        });
        if sums.closed.len() % 64 == 0 {
            read(ring, sums, crate::frame::current());
        }
    }
}

/// A submission to the title queue `queue` of list type `kind`, as the
/// title makes it (its queue is alive then; the lists are sent later).
pub(crate) fn submitted(queue: usize, kind: u32) {
    if !tracking() {
        return;
    }
    sums()
        .get_or_insert_with(Default::default)
        .kinds
        .insert(queue, kind);
}

/// `runs` of the title queue `queue` as they are sent, as one call of host
/// lists, by key: what the lists carry is counted for that queue.
pub(crate) fn queued(queue: usize, runs: u64, lists: impl IntoIterator<Item = usize>) {
    if !tracking() {
        return;
    }
    let mut sums = sums();
    let sums = sums.get_or_insert_with(Default::default);
    let mut sent = Queued {
        runs,
        ..Default::default()
    };
    for key in lists {
        let u = sums.unsent.remove(&key).unwrap_or_default();
        sent.lists += 1;
        sent.dispatches += u.dispatches;
        sent.draws += u.draws;
        if let Some(id) = u.closed {
            sums.sent.insert(id, queue);
        }
    }
    let q = sums.queues.entry(queue).or_default();
    q.runs += sent.runs;
    q.lists += sent.lists;
    q.dispatches += sent.dispatches;
    q.draws += sent.draws;
}

/// Reads the lists of frames that have run.
fn read(ring: &Ring, sums: &mut Sums, now: u64) {
    let ticks_per_us = ring.ticks_per_ms / 1000.0;
    let pair_of = |pair: usize| {
        // SAFETY: inside the mapping; the card writes whole words.
        let (start, end) = unsafe {
            let at = (ring.data as *const u64).add(2 * pair);
            (at.read_volatile(), at.add(1).read_volatile())
        };
        (start != 0 && end != 0).then(|| end.saturating_sub(start))
    };
    let closed = std::mem::take(&mut sums.closed);
    let mut steps = Vec::new();
    for c in closed {
        if c.frame + 3 > now {
            sums.closed.push(c);
            continue;
        }
        let unwritten = c
            .evs
            .iter()
            .filter(|ev| match ev {
                Ev::Dispatch { pair, .. } | Ev::Scope { pair, .. } => pair_of(*pair).is_none(),
                Ev::Draw | Ev::Barrier { .. } => false,
            })
            .count() as u64;
        if unwritten > 0 && c.frame + 30 > now {
            sums.closed.push(c);
            continue;
        }
        let queue = sums.sent.remove(&c.id);
        if c.routed && queue.is_none() && c.frame + 30 > now {
            sums.closed.push(c);
            continue;
        }
        sums.report.lost += unwritten;
        steps.clear();
        for ev in c.evs {
            match ev {
                Ev::Dispatch {
                    pair,
                    kind,
                    pso,
                    groups,
                    waited,
                } => {
                    if let Some(ticks) = pair_of(pair) {
                        sums.report.dispatch(
                            Stamped {
                                pso,
                                kind,
                                ticks,
                                groups,
                                waited,
                                queue,
                            },
                            ticks_per_us,
                        );
                        steps.push(Step::Dispatch(ticks));
                    }
                }
                Ev::Scope {
                    pair,
                    label,
                    weight,
                } => {
                    if let Some(ticks) = pair_of(pair) {
                        sums.report.scope(label, weight, ticks);
                    }
                }
                Ev::Draw => steps.push(Step::Draw),
                Ev::Barrier { stages, finals } => steps.push(Step::Barrier { stages, finals }),
            }
        }
        // A list with a pair lost has a stretch of unknown length.
        if unwritten == 0 {
            sums.stretches.list(&steps);
        }
    }
}

/// For the frame-rate line: the sums since the last one, per frame; every
/// [`SESSION_EVERY`] lines, the session's.
pub(crate) fn line(frames: f64) {
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return;
    };
    let mut guard = sums();
    let Some(sums) = guard.as_mut() else {
        return;
    };
    read(ring, sums, crate::frame::current());
    let report = std::mem::take(&mut sums.report);
    report.merge_into(&mut sums.session);
    sums.session_frames += frames;
    sums.lines += 1;
    let ms = |ticks: u64| ticks as f64 / ring.ticks_per_ms / frames;
    let us = |ticks: u64| ticks as f64 * 1000.0 / ring.ticks_per_ms;

    let mut kinds: Vec<String> = Kind::ALL
        .iter()
        .map(|&k| {
            let per = report.total(Some(k));
            format!(
                "{} {:.1} ms in {:.0}",
                k.name(),
                ms(per.ticks),
                per.dispatches as f64 / frames
            )
        })
        .collect();
    let all = report.total(None);
    kinds.push(format!(
        "{:.0} direct ones of no group, {:.0} behind a waiting barrier taking {:.1} ms, {:.1} pairs not written",
        all.empty as f64 / frames,
        all.waited as f64 / frames,
        ms(all.waited_ticks),
        report.lost as f64 / frames
    ));
    tracing::info!(
        "renderer port RT: the card's time on the title's dispatches per frame, by their own stamps resolved once a list (VICTORY_RT_STAMPS=1): {}",
        kinds.join(", ")
    );
    let hist = |h: &[u64; BUCKETS], per: f64| {
        h.iter()
            .map(|&n| format!("{:.0}", n as f64 / per))
            .collect::<Vec<_>>()
            .join(",")
    };
    let top = report.by_time();
    for (pso, per) in top.iter().take(12) {
        let name = sums.names.get(pso).map_or("?", String::as_str);
        tracing::info!(
            "renderer port RT: dispatches by their own stamps per frame: {:.2} ms in {:.1} ({}), by microseconds <1,<2,<4,<8,<16,<32,<64,more: {} {name}",
            ms(per.ticks),
            per.dispatches as f64 / frames,
            per.kind.name(),
            hist(&per.hist, frames)
        );
    }
    let mut scopes: Vec<(&&str, &(u64, u64))> = report.scopes.iter().collect();
    scopes.sort_unstable_by_key(|(label, (_, ticks))| (std::cmp::Reverse(*ticks), **label));
    if !scopes.is_empty() {
        let scopes: Vec<String> = scopes
            .iter()
            .map(|(label, (n, ticks))| {
                format!("{label} {:.2} ms in {:.1}", ms(*ticks), *n as f64 / frames)
            })
            .collect();
        tracing::info!(
            "renderer port RT: the host's scopes per frame (VICTORY_PORT_TIMES=1, VICTORY_PASS_SAMPLE=1 weighted by 32): {}",
            scopes.join("; ")
        );
    }
    stretches_line(&std::mem::take(&mut sums.stretches), frames, &ms);
    queues_line(
        &std::mem::take(&mut sums.queues),
        &sums.kinds,
        &report.queues,
        frames,
        &ms,
    );

    if sums.lines % SESSION_EVERY != 0 {
        return;
    }
    let frames = sums.session_frames;
    let ms = |ticks: u64| ticks as f64 / ring.ticks_per_ms / frames;
    let rows: Vec<String> = sums
        .session
        .by_time()
        .iter()
        .map(|(pso, per)| {
            let name = sums.names.get(pso).map_or("?", String::as_str);
            let name = name.trim_start_matches("[compute ").trim_end_matches(']');
            let groups = if per.counted > 0 {
                format!("{:.0}", per.groups as f64 / per.counted as f64)
            } else {
                "-".to_owned()
            };
            format!(
                "{name} {:.3}/{:.1}/{:.1}/{:.1}/{groups}/{:.1}/{:.1}/{}",
                ms(per.ticks),
                per.dispatches as f64 / frames,
                us(per.ticks) / per.dispatches as f64,
                us(per.least),
                per.empty as f64 / frames,
                per.waited as f64 / frames,
                hist(&per.hist, frames)
            )
        })
        .collect();
    tracing::info!(
        "renderer port RT: session totals over {frames:.0} frames, every title pipeline by time, {} of them, as ms a frame/dispatches a frame/microseconds each/the shortest one's microseconds/thread groups each where the title gives them directly/direct ones of no group a frame/ones behind a waiting barrier a frame/a frame by microseconds <1,<2,<4,<8,<16,<32,<64,more: {}",
        rows.len(),
        rows.join("; ")
    );
}

fn stretches_line(s: &Stretches, frames: f64, ms: &dyn Fn(u64) -> f64) {
    let total = s.ticks();
    if total == 0 {
        return;
    }
    const NAMES: [&str; LENGTHS] = [
        "1", "2-3", "4-7", "8-15", "16-31", "32-63", "64-127", "128+",
    ];
    let rows: Vec<String> = s
        .lengths
        .iter()
        .zip(NAMES)
        .filter(|(l, _)| l.stretches > 0)
        .map(|(l, name)| {
            let per = |n: u64| n as f64 / frames;
            format!(
                "{name}: {:.1} stretches, {:.0} dispatches, {:.2} ms ({:.0} %), ending {:.1}/{:.1}/{:.1}/{:.1}, {:.1} of them taking {:.2} ms read by the next draw",
                per(l.stretches),
                per(l.dispatches),
                ms(l.ticks),
                100.0 * l.ticks as f64 / total as f64,
                per(l.ends[0]),
                per(l.ends[1]),
                per(l.ends[2]),
                per(l.ends[3]),
                per(l.dependent),
                ms(l.dependent_ticks)
            )
        })
        .collect();
    tracing::info!(
        "renderer port RT: compute-only stretches of the title per frame, by dispatches in a stretch, weighted by their stamped time; ending at a barrier naming arguments final/at another waiting barrier/at none/at the list's end; read by the next draw = a waiting barrier on compute before it (a proxy that counts too much): {}",
        rows.join("; ")
    );
}

fn queues_line(
    queues: &HashMap<usize, Queued>,
    kinds: &HashMap<usize, u32>,
    stamped: &HashMap<Option<usize>, Per>,
    frames: f64,
    ms: &dyn Fn(u64) -> f64,
) {
    if queues.is_empty() && stamped.is_empty() {
        return;
    }
    let kind = |queue: &usize| kinds.get(queue).copied().unwrap_or(u32::MAX);
    let time = |per: Option<&Per>| {
        per.map_or("no stamped dispatch".to_owned(), |p| {
            format!(
                "{:.2} ms stamped in {:.0} dispatches, {:.2} ms of it in {:.0} behind a waiting barrier",
                ms(p.ticks),
                p.dispatches as f64 / frames,
                ms(p.waited_ticks),
                p.waited as f64 / frames
            )
        })
    };
    let mut all: Vec<(&usize, &Queued)> = queues.iter().collect();
    all.sort_unstable_by_key(|(queue, _)| (kind(queue), **queue));
    let mut rows: Vec<String> = all
        .iter()
        .map(|(queue, q)| {
            // D3D12_COMMAND_LIST_TYPE.
            let name = match kind(queue) {
                0 => "direct",
                2 => "compute",
                3 => "copy",
                _ => "other",
            };
            format!(
                "{name} queue {queue:#x}: {:.1} runs, {:.1} lists, {:.0} dispatches, {:.0} draws; {}",
                q.runs as f64 / frames,
                q.lists as f64 / frames,
                q.dispatches as f64 / frames,
                q.draws as f64 / frames,
                time(stamped.get(&Some(**queue)))
            )
        })
        .collect();
    if let Some(lost) = stamped.get(&None) {
        rows.push(format!("lists not seen sent: {}", time(Some(lost))));
    }
    tracing::info!(
        "renderer port RT: the title's queues per frame, host lists as sent, and the stamped time of their dispatches as read (some frames later): {}",
        rows.join("; ")
    );
}
