//! The benchmark run the menu starts: `run.sh` restarts the game with
//! `VICTORY_BENCH=rt` or `nort` over the user's settings, and the game
//! closes itself after `VICTORY_BENCH_MINUTES`. Here: what was asked, and
//! the frame rate figures.
//!
//! `VICTORY_BENCH_ROUTE` adds a fixed route the player is taken along (see
//! [`Route`]; driven by `victory_loader::bench_route`). In a benchmark run
//! with a route, the run's clock starts when the route does; the first
//! [`ROUTE_SKIPPED_SECONDS`] of route frames are left out of its figures.

/// Minutes at the start left out of the figures (loading and menus), in
/// runs of at least twice this.
pub const SKIPPED_SECONDS: f64 = 60.0;

/// Seconds at the start of a route left out of its figures by default:
/// streaming and first-use work, kept out of cross-machine comparisons
/// (overrideable via `VICTORY_BENCH_SKIP_S`).
pub const ROUTE_SKIPPED_SECONDS: f64 = 30.0;

/// Default delay in seconds from the player's first appearance to route setup
/// (overrideable via `VICTORY_BENCH_SETTLE_S`).
pub const ROUTE_SETTLE_SECONDS: u64 = 15;

/// Whether this process is a benchmark run.
pub fn running() -> bool {
    std::env::var("VICTORY_BENCH").is_ok_and(|v| v == "rt" || v == "nort")
}

/// How long the run lasts: `VICTORY_BENCH_MINUTES`, 5 without it.
pub fn minutes() -> u64 {
    std::env::var("VICTORY_BENCH_MINUTES")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|m| (1..=240).contains(m))
        .unwrap_or(5)
}

fn parse_route_hour(raw: &str) -> Option<i32> {
    raw.trim()
        .parse::<i32>()
        .ok()
        .filter(|h| (0..=23).contains(h))
}

/// Route hour of day (`VICTORY_BENCH_HOUR`, `0..=23`; default `12` when unset).
pub fn route_hour() -> i32 {
    std::env::var("VICTORY_BENCH_HOUR")
        .ok()
        .and_then(|v| parse_route_hour(&v))
        .unwrap_or(12)
}

fn parse_route_weather(raw: &str) -> Option<String> {
    let w = raw.trim().to_ascii_lowercase();
    (!w.is_empty()
        && w.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
    .then_some(w)
}

/// Route weather name (`VICTORY_BENCH_WEATHER`; default `"sunny"` when unset).
pub fn route_weather() -> String {
    std::env::var("VICTORY_BENCH_WEATHER")
        .ok()
        .and_then(|v| parse_route_weather(&v))
        .unwrap_or_else(|| "sunny".to_owned())
}

fn parse_route_settle_seconds(raw: &str) -> Option<u64> {
    raw.trim()
        .parse::<u64>()
        .ok()
        .filter(|s| (0..=120).contains(s))
}

/// Route settle delay in seconds (`VICTORY_BENCH_SETTLE_S`, `0..=120`;
/// default [`ROUTE_SETTLE_SECONDS`] = `15` when unset).
pub fn route_settle_seconds() -> u64 {
    static SETTLE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SETTLE.get_or_init(|| {
        std::env::var("VICTORY_BENCH_SETTLE_S")
            .ok()
            .and_then(|value| parse_route_settle_seconds(&value))
            .unwrap_or(ROUTE_SETTLE_SECONDS)
    })
}

fn parse_route_skip_seconds(raw: &str) -> Option<f64> {
    raw.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && (0.0..=120.0).contains(s))
}

/// Route initial skip in seconds (`VICTORY_BENCH_SKIP_S`, `0.0..=120.0`;
/// default [`ROUTE_SKIPPED_SECONDS`] = `30.0` when unset).
pub fn route_skip_seconds() -> f64 {
    std::env::var("VICTORY_BENCH_SKIP_S")
        .ok()
        .and_then(|v| parse_route_skip_seconds(&v))
        .unwrap_or(ROUTE_SKIPPED_SECONDS)
}

/// Maximum wait for route ground streaming, before timing starts.
pub fn route_ground_wait_seconds() -> u64 {
    static WAIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| {
        parse_route_ground_wait(std::env::var("VICTORY_BENCH_GROUND_WAIT").ok().as_deref())
    })
}

fn parse_route_ground_wait(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&v| (60..=300).contains(&v))
        .unwrap_or(60)
}

/// The seconds from the title's first look at the input in which a benchmark
/// run presses Enter, to get past the start screens. The taps also stop as
/// soon as real content renders (see `start_screen`), so the window can be
/// long: slow boots reach the start screen well past a minute.
const ENTER_SECONDS: std::ops::Range<f64> = 5.0..300.0;

/// Draw calls per frame at or above which the title is past its trivial start
/// screen (which draws ~a dozen calls per frame, while the world draws thousands).
const START_SCREEN_DRAWS: u32 = 100;
/// Consecutive high-draw frames that permanently latch the start screen as left,
/// so opening the pause/start menu (which drops back below 100 draws/frame)
/// never resumes auto-Enter / pad-A injection (#917).
const WORLD_FRAMES: u32 = 8;

/// The cumulative draw-call count the gpu side reports every presented frame.
static DRAWN_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Draw calls since the previous report.
static DRAWN_DELTA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Consecutive presented frames with at least [`START_SCREEN_DRAWS`] draws.
static WORLD_STREAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Permanently set once real 3D rendering has run for [`WORLD_FRAMES`] frames.
static LEFT_START_SCREEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Called by the gpu side every presented frame with the cumulative count.
pub fn note_drawn_total(total: u64) {
    let last = DRAWN_TOTAL.swap(total, std::sync::atomic::Ordering::Relaxed);
    let delta = total.saturating_sub(last).min(u32::MAX as u64) as u32;
    DRAWN_DELTA.store(delta, std::sync::atomic::Ordering::Relaxed);
    if !LEFT_START_SCREEN.load(std::sync::atomic::Ordering::Relaxed) {
        if delta >= START_SCREEN_DRAWS {
            if WORLD_STREAK.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 >= WORLD_FRAMES {
                LEFT_START_SCREEN.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        } else {
            WORLD_STREAK.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Whether the title still shows its trivial start screen: that draws about
/// a dozen calls per frame, while menus and the world draw hundreds. Once real
/// rendering has stayed above the threshold for [`WORLD_FRAMES`] consecutive
/// frames, this stays `false` for the rest of the process even if a pause menu
/// or transition drops draw counts back down.
fn start_screen() -> bool {
    !LEFT_START_SCREEN.load(std::sync::atomic::Ordering::Relaxed)
        && DRAWN_DELTA.load(std::sync::atomic::Ordering::Relaxed) < START_SCREEN_DRAWS
}

#[cfg(test)]
fn reset_start_screen() {
    DRAWN_TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAWN_DELTA.store(0, std::sync::atomic::Ordering::Relaxed);
    WORLD_STREAK.store(0, std::sync::atomic::Ordering::Relaxed);
    LEFT_START_SCREEN.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Whether Enter is down at `seconds`: briefly, once a second.
fn enter_down(seconds: f64) -> bool {
    ENTER_SECONDS.contains(&seconds) && seconds.fract() < 0.15
}

static FIRST_RUN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This is a first run that gets into the world by itself.
pub fn set_first_run() {
    FIRST_RUN.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a plain play run taps Enter too: `VICTORY_AUTO_ENTER=1`.
pub fn auto_enter() -> bool {
    std::env::var("VICTORY_AUTO_ENTER").is_ok_and(|v| v == "1")
}

/// Whether a benchmark, a first run, or `VICTORY_AUTO_ENTER=1` holds Enter
/// down now: only while the title is still on its start screen.
pub fn presses_enter() -> bool {
    static SINCE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    (running()
        || auto_enter()
        || FIRST_RUN.load(std::sync::atomic::Ordering::Relaxed))
        && start_screen()
        && enter_down(
            SINCE
                .get_or_init(std::time::Instant::now)
                .elapsed()
                .as_secs_f64(),
        )
}

/// A fixed route for benchmark runs (`VICTORY_BENCH_ROUTE`): the same
/// places, the same way, on every machine (game build 1.0.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `downtown`: a noclip flight around a 2400 m square over the city, at
    /// 30 m/s, 40 m above the ground, the camera sweeping side to side.
    Downtown,
    /// `drive`: experimental. The game's AI drives the player's car to a fixed
    /// road point and back, with traffic, but may choose different roads; its
    /// measured scenes and lap times are not comparable between runs.
    Drive,
}

impl Route {
    /// The route `VICTORY_BENCH_ROUTE` names (case ignored), if any.
    pub fn parse(name: &str) -> Option<Route> {
        match name.trim().to_ascii_lowercase().as_str() {
            "downtown" => Some(Route::Downtown),
            "drive" => Some(Route::Drive),
            _ => None,
        }
    }

    /// Its name, as `VICTORY_BENCH_ROUTE` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Route::Downtown => "downtown",
            Route::Drive => "drive",
        }
    }
}

/// The route asked for with `VICTORY_BENCH_ROUTE`, if a known one.
pub fn route() -> Option<Route> {
    static ROUTE: std::sync::OnceLock<Option<Route>> = std::sync::OnceLock::new();
    *ROUTE.get_or_init(|| {
        std::env::var("VICTORY_BENCH_ROUTE")
            .ok()
            .and_then(|v| Route::parse(&v))
    })
}

static ROUTE_STATE: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(RouteState::Pending as u8);

/// How the route asked for stands in a benchmark run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RouteState {
    /// Asked for, not started yet.
    Pending,
    /// Under way at the end of the run.
    Running,
    /// Could not start: another build, a handler mismatch, or a fault before
    /// the route began. A benchmark run then goes on as a normal one.
    Failed,
    /// Failed after setup had begun to change the world (time, weather,
    /// invincibility, player position). The run is not a normal free-roam
    /// benchmark and its figures are not comparable.
    FailedAfterSetup,
    /// Ran, then stopped early.
    Stopped,
}

/// Sets how the route stands.
pub fn set_route_state(state: RouteState) {
    ROUTE_STATE.store(state as u8, std::sync::atomic::Ordering::Relaxed);
}

/// How the route asked for stands.
pub fn route_state() -> RouteState {
    match ROUTE_STATE.load(std::sync::atomic::Ordering::Relaxed) {
        x if x == RouteState::Running as u8 => RouteState::Running,
        x if x == RouteState::Failed as u8 => RouteState::Failed,
        x if x == RouteState::FailedAfterSetup as u8 => RouteState::FailedAfterSetup,
        x if x == RouteState::Stopped as u8 => RouteState::Stopped,
        _ => RouteState::Pending,
    }
}

/// Starts the route only if it is still pending. A concurrent failure (for
/// example the benchmark's wait timeout) wins; the caller must stop.
pub fn try_start_route() -> bool {
    ROUTE_STATE
        .compare_exchange(
            RouteState::Pending as u8,
            RouteState::Running as u8,
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
        )
        .is_ok()
}

/// The `downtown` flight: the square's corner (x, y), the ground height the
/// flight is measured from where the ground has not streamed in yet, the
/// side in metres, the speed in m/s and the height above the ground.
pub const DOWNTOWN_CORNER: (f32, f32) = (-2600.0, -1000.0);
pub const DOWNTOWN_GROUND: f32 = 5.0;
pub const DOWNTOWN_SIDE: f32 = 2400.0;
pub const DOWNTOWN_SPEED: f32 = 30.0;
pub const DOWNTOWN_UP: f32 = 40.0;

/// The `drive` route's two points (absolute map x, y), driven in order and
/// around again; the car starts at the first, facing the second. The second
/// is a vehicle-node point, but the AI may take different roads to it; the
/// route is experimental and its scenes are not comparable between runs.
pub const DRIVE_WAYPOINTS: [(f32, f32); 2] = [(-2556.0, 6948.0), (-2405.0, 6862.5)];

/// The game's heading (degrees, 0 north, counter-clockwise) of travel from
/// `from` to `to`.
pub fn heading(from: (f32, f32), to: (f32, f32)) -> f32 {
    (-(to.0 - from.0)).atan2(to.1 - from.1).to_degrees()
}

/// Where the `downtown` flight is `seconds` after it started: (x, y), the
/// heading, and the laps completed. Corner, then +x, +y, back -x, -y.
pub fn downtown_at(seconds: f32) -> ((f32, f32), f32, u32) {
    let side = DOWNTOWN_SIDE;
    let corners = [
        (0.0, 0.0),
        (side, 0.0),
        (side, side),
        (0.0, side),
        (0.0, 0.0),
    ];
    let travelled = seconds.max(0.0) * DOWNTOWN_SPEED;
    let d = travelled % (4.0 * side);
    let leg = ((d / side) as usize).min(3);
    let f = (d - leg as f32 * side) / side;
    let (a, b) = (corners[leg], corners[leg + 1]);
    let (x0, y0) = DOWNTOWN_CORNER;
    let at = (x0 + a.0 + (b.0 - a.0) * f, y0 + a.1 + (b.1 - a.1) * f);
    (at, heading(a, b), (travelled / (4.0 * side)) as u32)
}

/// The camera's sweep (radians, relative to the heading) `seconds` into the
/// flight: +-60 degrees over a 6 s period.
pub fn downtown_sweep(seconds: f32) -> f32 {
    (seconds * std::f32::consts::TAU / 6.0).sin() * 60f32.to_radians()
}

/// The flight's height over smoothed ground `ground` (none yet: the
/// reference height).
pub fn downtown_height(ground: Option<f32>) -> f32 {
    let floor = DOWNTOWN_GROUND + DOWNTOWN_UP;
    ground.map_or(floor, |g| floor.max(g + DOWNTOWN_UP))
}

/// The times between presented frames, in seconds.
#[derive(Default)]
pub struct Recorder {
    frames: Vec<f64>,
}

#[derive(Debug, PartialEq)]
pub struct Summary {
    /// The seconds the figures cover, and the frames in them.
    pub seconds: f64,
    pub frames: usize,
    pub average: f64,
    /// The frame rate of the frame 99% are quicker than.
    pub low_1pct: f64,
    /// The frame rate of the frame 99.9% are quicker than.
    pub low_01pct: f64,
    /// Equivalent frame rate of the single longest frame (`1 / longest`).
    pub min_equiv: f64,
    /// The slowest and quickest whole second.
    pub lowest: f64,
    pub highest: f64,
    /// Frame-time percentiles and worst single frame, in milliseconds.
    pub median_ms: f64,
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub longest_ms: f64,
    /// Frames slower than 50 ms and slower than 100 ms.
    pub over_50ms: usize,
    pub over_100ms: usize,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let idx = ((sorted.len() as f64 * p) as usize).min(sorted.len() - 1);
    sorted[idx]
}

/// Samples `count` evenly spaced VRAM checkpoints across `[skip, end]` from
/// `(elapsed_seconds, bytes)` observations taken since timing started.
pub fn vram_growth_points(
    samples: &[(f64, u64)],
    skip: f64,
    end: Option<f64>,
    count: usize,
) -> Vec<u64> {
    if samples.is_empty() || count == 0 {
        return Vec::new();
    }
    let in_window: Vec<(f64, u64)> = samples
        .iter()
        .copied()
        .filter(|&(t, _)| t >= skip && end.is_none_or(|e| t <= e))
        .collect();
    let slice = if in_window.is_empty() {
        samples
    } else {
        &in_window
    };
    if count == 1 {
        return vec![slice[0].1];
    }
    let t0 = slice[0].0;
    let t1 = slice[slice.len() - 1].0;
    (0..count)
        .map(|i| {
            let target = t0 + (t1 - t0) * (i as f64 / (count - 1) as f64);
            slice
                .iter()
                .min_by(|a, b| (a.0 - target).abs().total_cmp(&(b.0 - target).abs()))
                .map_or(0, |&(_, bytes)| bytes)
        })
        .collect()
}

impl Recorder {
    pub fn add(&mut self, seconds: f64) {
        if seconds > 0.0 {
            self.frames.push(seconds);
        }
    }

    /// Seconds left out by [`Self::summary`] for this recording.
    pub fn default_skip(&self) -> f64 {
        let total: f64 = self.frames.iter().sum();
        // (A 2 minute run's frames add up to just under 2 minutes: the last
        // one is not among them.)
        if total >= 2.0 * SKIPPED_SECONDS - 10.0 {
            SKIPPED_SECONDS
        } else {
            0.0
        }
    }

    pub fn summary(&self) -> Option<Summary> {
        self.summary_skipping(self.default_skip())
    }

    /// The figures, leaving out the first `skip` seconds of frames.
    pub fn summary_skipping(&self, skip: f64) -> Option<Summary> {
        self.summary_between(skip, None)
    }

    /// The figures, leaving out the first `skip` seconds and any frame that
    /// starts at or after `end` seconds.
    pub fn summary_between(&self, skip: f64, end: Option<f64>) -> Option<Summary> {
        let mut at = 0.0;
        let frames: Vec<f64> = self
            .frames
            .iter()
            .copied()
            .filter(|dt| {
                let start = at;
                at += dt;
                at > skip && end.is_none_or(|end| start < end)
            })
            .collect();
        Self::summarize(&frames)
    }

    fn summarize(frames: &[f64]) -> Option<Summary> {
        if frames.is_empty() {
            return None;
        }
        let seconds: f64 = frames.iter().sum();
        let average = frames.len() as f64 / seconds;
        let mut sorted = frames.to_vec();
        sorted.sort_by(f64::total_cmp);
        let p50 = percentile(&sorted, 0.50);
        let p90 = percentile(&sorted, 0.90);
        let p95 = percentile(&sorted, 0.95);
        let p99 = percentile(&sorted, 0.99);
        let p999 = percentile(&sorted, 0.999);
        let longest = sorted[sorted.len() - 1];
        let over_50ms = frames.iter().filter(|&&dt| dt > 0.050).count();
        let over_100ms = frames.iter().filter(|&&dt| dt > 0.100).count();
        let (mut lowest, mut highest) = (f64::INFINITY, 0.0f64);
        let (mut span, mut count) = (0.0, 0u32);
        for dt in frames {
            span += dt;
            count += 1;
            if span >= 1.0 {
                let fps = f64::from(count) / span;
                lowest = lowest.min(fps);
                highest = highest.max(fps);
                (span, count) = (0.0, 0);
            }
        }
        if highest == 0.0 {
            (lowest, highest) = (average, average);
        }
        Some(Summary {
            seconds,
            frames: frames.len(),
            average,
            low_1pct: 1.0 / p99,
            low_01pct: 1.0 / p999,
            min_equiv: 1.0 / longest,
            lowest,
            highest,
            median_ms: p50 * 1000.0,
            p90_ms: p90 * 1000.0,
            p95_ms: p95 * 1000.0,
            p99_ms: p99 * 1000.0,
            longest_ms: longest * 1000.0,
            over_50ms,
            over_100ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_ground_wait_is_bounded_and_defaults_to_sixty() {
        for v in [
            None,
            Some(""),
            Some("abc"),
            Some("-1"),
            Some("59"),
            Some("301"),
            Some("18446744073709551616"),
        ] {
            assert_eq!(parse_route_ground_wait(v), 60);
        }
        for (v, expected) in [("60", 60), (" 180 ", 180), ("300", 300)] {
            assert_eq!(parse_route_ground_wait(Some(v)), expected);
        }
    }

    #[test]
    fn start_screen_stops_permanently_once_real_draws_begin() {
        reset_start_screen();
        let mut total = 0u64;
        note_drawn_total(total);
        total += 12;
        note_drawn_total(total);
        assert!(start_screen());

        // A single transient high-draw frame pauses tapping without latching permanently.
        total += 500;
        note_drawn_total(total);
        assert!(!start_screen());
        total += 10;
        note_drawn_total(total);
        assert!(start_screen());

        // Sustained 3D rendering latches start_screen off permanently.
        for _ in 0..WORLD_FRAMES {
            total += 500;
            note_drawn_total(total);
            assert!(!start_screen());
        }

        // Opening the start/pause menu or hitting a 0-draw fade stays disarmed (#917).
        for _ in 0..16 {
            total += 12;
            note_drawn_total(total);
            assert!(!start_screen());
        }
        note_drawn_total(total);
        assert!(!start_screen());

        reset_start_screen();
        assert!(start_screen());
    }

    #[test]
    fn the_first_minute_of_a_long_run_is_left_out() {
        let mut r = Recorder::default();
        (0..60).for_each(|_| r.add(1.0));
        (0..3000).for_each(|_| r.add(0.02));
        (0..300).for_each(|_| r.add(0.1));
        let s = r.summary().unwrap();
        assert_eq!(s.frames, 3300);
        assert!((s.average - 3300.0 / 90.0).abs() < 0.01);
        assert!((s.lowest - 10.0).abs() < 0.5 && (s.highest - 50.0).abs() < 0.5);
        assert!((s.low_1pct - 10.0).abs() < 0.01);
    }

    #[test]
    fn enter_is_tapped_once_a_second_until_the_window_closes() {
        assert!(!enter_down(1.05));
        assert!(enter_down(5.05) && !enter_down(5.5) && enter_down(65.05) && enter_down(299.05));
        assert!(!enter_down(300.05));
    }

    #[test]
    fn a_two_minute_run_leaves_the_first_minute_out_too() {
        let mut r = Recorder::default();
        (0..2399).for_each(|_| r.add(0.05));
        assert!(r.summary().unwrap().seconds < 60.0);
    }

    #[test]
    fn a_short_run_keeps_every_frame() {
        let mut r = Recorder::default();
        (0..100).for_each(|_| r.add(0.05));
        assert_eq!(r.summary().unwrap().frames, 100);
        assert_eq!(Recorder::default().summary(), None);
    }

    #[test]
    fn a_stopped_run_ends_at_the_stop_time() {
        let mut r = Recorder::default();
        (0..100).for_each(|_| r.add(0.1));
        let s = r.summary_between(1.0, Some(5.0)).unwrap();
        assert!((40..=41).contains(&s.frames));
        assert!((s.seconds - 4.0).abs() < 0.11);
        let s = r.summary_between(0.0, Some(5.0)).unwrap();
        assert!((50..=51).contains(&s.frames));
    }

    #[test]
    fn routes_are_named_as_documented() {
        assert_eq!(Route::parse("downtown"), Some(Route::Downtown));
        assert_eq!(Route::parse(" Drive "), Some(Route::Drive));
        assert_eq!(Route::parse("beach"), None);
        assert_eq!(Route::Drive.name(), "drive");
    }

    #[test]
    fn the_flight_goes_around_the_square() {
        let close = |a: f32, b: f32| (a - b).abs() < 0.01;
        let ((x, y), h, laps) = downtown_at(0.0);
        assert!(close(x, -2600.0) && close(y, -1000.0) && laps == 0);
        // East first (heading -90: the game's headings turn left from north).
        assert!(close(h, -90.0));
        let ((x, y), h, _) = downtown_at(40.0);
        assert!(close(x, -2600.0 + 1200.0) && close(y, -1000.0) && close(h, -90.0));
        let ((x, y), h, _) = downtown_at(100.0);
        assert!(close(x, -200.0) && close(y, -1000.0 + 600.0) && close(h, 0.0));
        let ((x, y), _, laps) = downtown_at(320.0 + 10.0);
        assert!(close(x, -2300.0) && close(y, -1000.0) && laps == 1);
        assert!(close(downtown_sweep(1.5), 60f32.to_radians()));
        assert!(close(downtown_height(None), 45.0));
        assert!(close(downtown_height(Some(100.0)), 140.0));
        assert!(close(downtown_height(Some(-20.0)), 45.0));
    }

    #[test]
    fn frame_time_percentiles_and_spikes_are_reported() {
        let mut r = Recorder::default();
        // 980 frames at 20 ms, 15 frames at 60 ms (>50 ms), 4 frames at 120 ms (>100 ms), 1 spike at 250 ms.
        (0..980).for_each(|_| r.add(0.020));
        (0..15).for_each(|_| r.add(0.060));
        (0..4).for_each(|_| r.add(0.120));
        r.add(0.250);
        let s = r.summary_skipping(0.0).unwrap();
        assert_eq!(s.frames, 1000);
        assert!((s.median_ms - 20.0).abs() < 0.01);
        assert!((s.p90_ms - 20.0).abs() < 0.01);
        assert!((s.p95_ms - 20.0).abs() < 0.01);
        assert!((s.p99_ms - 60.0).abs() < 0.01);
        assert!((s.low_1pct - (1000.0 / 60.0)).abs() < 0.01);
        assert!((s.low_01pct - 4.0).abs() < 0.01);
        assert!((s.min_equiv - 4.0).abs() < 0.01);
        assert!((s.longest_ms - 250.0).abs() < 0.01);
        assert_eq!(s.over_50ms, 20);
        assert_eq!(s.over_100ms, 5);
    }

    #[test]
    fn vram_growth_samples_six_checkpoints_in_window() {
        assert!(vram_growth_points(&[], 0.0, None, 6).is_empty());
        let samples: Vec<(f64, u64)> = (0..=100).map(|t| (t as f64, 1000 + t * 10)).collect();
        // Measured window [30, 80] -> 30, 40, 50, 60, 70, 80.
        assert_eq!(
            vram_growth_points(&samples, 30.0, Some(80.0), 6),
            vec![1300, 1400, 1500, 1600, 1700, 1800]
        );
        // Falls back to available samples when none fall inside skip window.
        assert_eq!(vram_growth_points(&[(5.0, 42)], 30.0, None, 6), vec![42; 6]);
    }

    #[test]
    fn the_drive_starts_toward_the_first_leg() {
        assert!(heading(DRIVE_WAYPOINTS[0], DRIVE_WAYPOINTS[1]) < 0.0);
        assert_eq!(DRIVE_WAYPOINTS.len(), 2);
    }

    #[test]
    fn route_controls_parse_defaults_and_bounds() {
        assert_eq!(parse_route_hour("0"), Some(0));
        assert_eq!(parse_route_hour(" 23 "), Some(23));
        assert_eq!(parse_route_hour("-1"), None);
        assert_eq!(parse_route_hour("24"), None);
        assert_eq!(parse_route_hour("noon"), None);

        assert_eq!(parse_route_weather(" CLEAR "), Some("clear".to_owned()));
        assert_eq!(parse_route_weather("Rain"), Some("rain".to_owned()));
        assert_eq!(parse_route_weather("   "), None);
        assert_eq!(parse_route_weather("☀"), None);
        assert_eq!(parse_route_weather("rain\nsunny"), None);

        assert_eq!(parse_route_settle_seconds("0"), Some(0));
        assert_eq!(parse_route_settle_seconds("5"), Some(5));
        assert_eq!(parse_route_settle_seconds("120"), Some(120));
        assert_eq!(parse_route_settle_seconds("121"), None);
        assert_eq!(parse_route_settle_seconds("-1"), None);

        assert_eq!(parse_route_skip_seconds("0"), Some(0.0));
        assert_eq!(parse_route_skip_seconds("10.5"), Some(10.5));
        assert_eq!(parse_route_skip_seconds("120"), Some(120.0));
        assert_eq!(parse_route_skip_seconds("120.1"), None);
        assert_eq!(parse_route_skip_seconds("-1"), None);
        assert_eq!(parse_route_skip_seconds("NaN"), None);
    }
}
