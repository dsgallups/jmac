//! The Metal HUD parser behind `hud.csv` (ARCHITECTURE §7.7, §11.4 "HUD").
//!
//! With `MTL_HUD_LOG_ENABLED=1` the HUD writes NSLog-style lines to the process's stderr, so they
//! land in `wine.log` [M S02 §0]:
//!
//! ```text
//! 2026-11-01 20:12:20.581 wine[82122:450922] metal-HUD: 51,21.42,457.55,9.06,0.00,9.06,0.00,…
//! ```
//!
//! The fields are `<first frame>,<graphics memory MB>,<process memory MB>` and then an
//! `<interval ms>,<GPU ms>` pair per frame (research 05 §3). The measured HUD writes each pair
//! twice in a row, and it cuts its lines anywhere in that stream:
//!
//! - a line can end on a frame's first pair, and the next line then starts on its twin (the kept
//!   vkQuake runs of 2026-11-14: 97 pairs from frame 52, then 98 from frame 101 whose first is
//!   frame 100's second);
//! - a line's pairs need not be those of the frames its number steps over (a kept Xonotic run:
//!   98 pairs where the counter steps 36, then 72 where it steps 49; two per frame in all).
//!
//! So the pairs of all lines are read as **one stream**: the parser keeps the last pair it wrote
//! whose twin has not come yet and drops the equal pair that follows it, on the same line or at
//! the start of the next. Read line by line instead, a line that started on a second twin kept
//! every pair, and `hud.csv` had its frames twice (m4 follow-up "hud-twin-phase-rereports").
//!
//! **Twins or one pair per frame.** Identical neighbours alone cannot tell a twin from two equal
//! frames (vsync-locked frames repeat `16.67,0.00`), so the parser learns which way the HUD
//! writes from the frame numbers: a line is held until the next one, whose first frame says how
//! far the counter stepped over it.
//!
//! - Fewer frames than the line has pairs: twins, from that line on and for good. A HUD that
//!   writes each frame once cannot write more pairs than frames, however its counter counts.
//! - As many frames as pairs: the lines' own clock decides (below); without a usable clock, one
//!   pair per frame, until a line says twins.
//! - More frames than pairs: nothing. The HUD wrote no pair for some of those frames, and either
//!   way of writing leaves that. A line without a pair and a counter that steps back (another
//!   stream) say nothing either.
//!
//! Until a line has said something, a line that reads as twins throughout is taken as twins (the
//! measured HUD). [`HudParser::finish`] flushes the last line.
//!
//! The counter is not the frame count the pairs are of. In every kept log each pair is followed
//! by its twin and the intervals sum to twice the time between the lines' own NSLog stamps, but
//! the counter steps half the pairs only for some programs (vkQuake, d3d11tri, Xonotic on the
//! built-in panel): on three displays Xonotic's steps 0.68 of them and later 0.77, and Godot's
//! 0.93 to 1. So the nearer of "half" and "all" is no rule (a boundary at three quarters wrote
//! the 0.77 stretch and Godot twice); "fewer than all" is.
//!
//! **The lines' clock** (decision 15 (a), 2026-11-22). Where the counter steps exactly as many
//! frames as a line has pairs, the numbers cannot tell twins from a HUD that writes each frame
//! once: the kept Godot runs on the built-in panel (98 frames for 98 pairs, line after line), and
//! the first lines of any stream until one steps less (one kept Godot run of 2026-11-11: its
//! first three lines). Read as one pair per frame, their `hud.csv` had every frame twice. Each
//! line starts with its NSLog stamp (`YYYY-MM-DD HH:MM:SS.mmm`, whatever process name follows
//! it), and a line's pairs are the frames since the line before it, so the line's interval sum
//! is set against the time from the previous line's stamp to its own (for the first line of a
//! stream, from its stamp to the next one's):
//!
//! - [`CLOCK_TWINS`] (1.5) times that gap or more: twins, from that line on and for good, as a
//!   counter that steps less says. In the kept Godot lines the sum is 816 ms against 408 ms.
//! - [`CLOCK_ONCE`] (1.25) times or less: one pair per frame, until a line says twins.
//! - Anything between says nothing.
//! - No stamp on either line, or a gap of zero or less (lines that share one stamp, a clock that
//!   stepped back): no clock, and the counter alone decides as before (one pair per frame).
//!
//! [I] The clock's twins rest on one line and hold for good (a `debug` trace names the line's
//! pairs and gap). A HUD that writes each frame once could be read as twins if one line is logged
//! late and the next early, which shortens that next line's gap; its count would then halve. No
//! kept log has such a HUD (the 95 kept logs with HUD lines all read as twins or step less), so
//! two lines in a row are not required. Likewise, before anything is learned, a line whose gap
//! is zero (two lines with one ms stamp) is read as one pair per frame, so a twins HUD writes
//! that line's frames twice until the next line's clock says twins.
//!
//! [I] Two processes that write HUD lines into one `wine.log` are read as one stream of lines.
//! Each line's counter jumps away from the other writer's or steps back, so nothing is learned;
//! their frames share `hud.csv` and its numbers; and a frame whose twins straddle two of one
//! writer's lines is not seen as one across the other writer's line. No kept log has two
//! writers.
//!
//! **Frame numbers.** `hud.csv` gets one row per frame, and a number is written once: a line's
//! rows are numbered from its first frame, or from the one after the last row written when that
//! is higher (the line before had more frames than the counter stepped, or the counter
//! restarted). A line whose first frame is further on leaves the gap the HUD left.
//!
//! The p50/p99 of the present interval come from a histogram at 10 µs resolution (bounded by the
//! distinct intervals, not by the frames).
//!
//! **Steady state and the engage hitch (WP-4.2, M4 contracts A1).** [`FrameStats`] counts every
//! frame `hud.csv` gets and keeps a second histogram from the frame the session marks as the start
//! of its steady state (Game Mode `on` + 1 s, T4), and the longest present interval within ±2 s of
//! the Game Mode `on` edge (the engage hitch, T5). The marks are frame positions, not times: the
//! session reads [`HudParser::frames_seen`] at the edge and 1 s later, so a frame's place relative
//! to the edge comes from the HUD's own intervals, never from when the watcher read the log.

use std::collections::{BTreeMap, VecDeque};
use wtm_model::SteadyFrames;

/// One frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudRow {
    pub frame: u64,
    /// Present interval in ms.
    pub interval_ms: f64,
    pub gpu_ms: f64,
    pub gfx_mem_mb: f64,
    pub proc_mem_mb: f64,
}

/// The `hud.csv` header.
pub const CSV_HEADER: &str = "frame,interval_ms,gpu_ms,gfx_mem_mb,proc_mem_mb";

impl HudRow {
    pub fn csv(&self) -> String {
        format!(
            "{},{:.2},{:.2},{:.2},{:.2}",
            self.frame, self.interval_ms, self.gpu_ms, self.gfx_mem_mb, self.proc_mem_mb
        )
    }
}

/// How the HUD writes its pairs, as far as the frame numbers have said ([`HudParser::learn`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairsPerFrame {
    Two,
    One,
}

/// A parsed line, held until the next one tells how many frames it carried.
#[derive(Debug, Clone)]
struct Line {
    first: u64,
    /// The line's NSLog stamp in ms (from 0000-03-01), when it starts with one.
    stamp_ms: Option<i64>,
    gfx: f64,
    mem: f64,
    pairs: Vec<(f64, f64)>,
}

impl Line {
    fn parse(line: &str) -> Option<Line> {
        let i = line.find("metal-HUD:")?;
        let fields: Vec<f64> = line[i + "metal-HUD:".len()..]
            .trim()
            .split(',')
            .map(|f| f.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .ok()?;
        let [first, gfx, mem, rest @ ..] = fields.as_slice() else {
            return None;
        };
        let first = if first.is_finite() && *first >= 0.0 {
            // The first frame number is a small non-negative integer in practice.
            first.trunc() as u64
        } else {
            0
        };
        Some(Line {
            first,
            stamp_ms: stamp_ms(line),
            gfx: *gfx,
            mem: *mem,
            pairs: rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| (c[0], c[1]))
                .collect(),
        })
    }
}

/// The NSLog stamp a line starts with (`2026-11-14 16:28:20.574 <process>[pid:tid] …`), in ms
/// counted from 0000-03-01, so the time between two lines holds across midnight and month ends.
/// `None` for a line that does not start with one.
fn stamp_ms(line: &str) -> Option<i64> {
    let b = line.as_bytes().get(..23)?;
    let digits = |r: std::ops::Range<usize>| -> Option<i64> {
        b[r].iter().try_fold(0i64, |n, c| {
            c.is_ascii_digit().then(|| n * 10 + i64::from(c - b'0'))
        })
    };
    let seps = [
        (4, b'-'),
        (7, b'-'),
        (10, b' '),
        (13, b':'),
        (16, b':'),
        (19, b'.'),
    ];
    if seps.iter().any(|(i, c)| b[*i] != *c) {
        return None;
    }
    let (y, m, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (h, min, sec, ms) = (
        digits(11..13)?,
        digits(14..16)?,
        digits(17..19)?,
        digits(20..23)?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Days from 0000-03-01 (the civil-from-days count, March first so leap days come last).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1;
    Some((((days * 24 + h) * 60 + min) * 60 + sec) * 1000 + ms)
}

/// A line's interval sum at or over this many times the time its stamps give it: twins (module
/// docs, "The lines' clock").
pub const CLOCK_TWINS: f64 = 1.5;
/// At or under this many times: one pair per frame.
pub const CLOCK_ONCE: f64 = 1.25;

/// What the lines' clock says about a line over which the counter stepped once per pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clock {
    Twins,
    Once,
    Between,
    /// No stamps, or a gap of zero or less.
    None,
}

/// `pairs` (their intervals) against `gap_ms` of the lines' clock.
fn clock(pairs: &[Pair], gap_ms: Option<i64>) -> Clock {
    let Some(gap) = gap_ms.filter(|g| *g > 0) else {
        return Clock::None;
    };
    let sum: f64 = pairs.iter().map(|p| p.0).sum();
    let ratio = sum / gap as f64;
    if !ratio.is_finite() {
        Clock::None
    } else if ratio >= CLOCK_TWINS {
        Clock::Twins
    } else if ratio <= CLOCK_ONCE {
        Clock::Once
    } else {
        Clock::Between
    }
}

/// An `<interval ms>,<GPU ms>` pair.
type Pair = (f64, f64);

/// `pairs` read as a twin stream that goes on after `lone` (the last pair before them whose twin
/// had not come).
struct Untwinned {
    /// The pairs that start a frame: every pair but the twin that follows its equal.
    frames: Vec<Pair>,
    /// The last of them when its twin has not come.
    lone: Option<Pair>,
    /// Whether every frame before the last had its twin.
    throughout: bool,
}

fn untwin(mut lone: Option<Pair>, pairs: &[Pair]) -> Untwinned {
    let mut frames = Vec::with_capacity(pairs.len() / 2 + 1);
    let mut throughout = true;
    for p in pairs {
        if lone == Some(*p) {
            lone = None;
            continue;
        }
        // A frame starts while the one before it still waits for its twin.
        throughout &= lone.is_none();
        frames.push(*p);
        lone = Some(*p);
    }
    Untwinned {
        frames,
        lone,
        throughout,
    }
}

/// The histogram's resolution: 10 µs (the HUD prints 2 decimals of a millisecond).
const BUCKET_MS: f64 = 0.01;

/// Present intervals per 10 µs bucket: memory is bounded by the distinct intervals, not by the
/// frames.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Histogram {
    hist: BTreeMap<u64, u64>,
    frames: u64,
}

impl Histogram {
    pub fn new() -> Histogram {
        Histogram::default()
    }

    /// One present interval.
    pub fn count(&mut self, interval_ms: f64) {
        *self.hist.entry(bucket_of(interval_ms)).or_default() += 1;
        self.frames += 1;
    }

    /// Frames counted.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The p50 and p99 present interval in milli-units (`8.33 ms` → `8330`); `None` without a
    /// frame.
    pub fn percentiles_milli(&self) -> Option<(u32, u32)> {
        if self.frames == 0 {
            return None;
        }
        let at = |q: f64| {
            // The nearest-rank index, as over the sorted intervals.
            let rank = ((self.frames - 1) as f64 * q).round() as u64;
            let mut seen = 0u64;
            let mut bucket = 0u64;
            for (b, n) in &self.hist {
                bucket = *b;
                seen += n;
                if seen > rank {
                    break;
                }
            }
            milli_of(bucket as f64 * BUCKET_MS)
        };
        Some((at(0.5), at(0.99)))
    }

    #[cfg(test)]
    fn buckets(&self) -> usize {
        self.hist.len()
    }
}

fn bucket_of(interval_ms: f64) -> u64 {
    if interval_ms.is_finite() && interval_ms > 0.0 {
        (interval_ms / BUCKET_MS).round() as u64
    } else {
        0
    }
}

/// Milliseconds as thousandths of a millisecond (`8.33` → `8330`), clamped to `u32`.
fn milli_of(ms: f64) -> u32 {
    if ms.is_finite() {
        (ms * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// Parses `metal-HUD:` lines.
#[derive(Debug, Clone, Default)]
pub struct HudParser {
    hist: Histogram,
    held: Option<Line>,
    mode: Option<PairsPerFrame>,
    /// The last pair written as a row whose twin has not come yet: an equal pair that follows it
    /// (it may open the next line) is that frame's second, not a frame.
    lone: Option<Pair>,
    /// The last frame number written.
    last_frame: Option<u64>,
    /// The stamp of the line settled before the held one, in the same stream: where the held
    /// line's pairs start on the lines' clock.
    before_ms: Option<i64>,
}

impl HudParser {
    pub fn new() -> HudParser {
        HudParser::default()
    }

    /// The rows that one more log line settles (empty for any other line): those of the line
    /// held before it.
    pub fn push_line(&mut self, line: &str) -> Vec<HudRow> {
        let Some(next) = Line::parse(line) else {
            return Vec::new();
        };
        let rows = match self.held.take() {
            Some(prev) => match next.first.checked_sub(prev.first) {
                Some(step) => {
                    // The time the held line's pairs took: from the line before it, or for the
                    // first line of a stream, the time to the next.
                    let gap = match (self.before_ms, prev.stamp_ms, next.stamp_ms) {
                        (Some(b), Some(p), _) => Some(p - b),
                        (None, Some(p), Some(n)) => Some(n - p),
                        _ => None,
                    };
                    self.learn(&prev, step, gap);
                    self.before_ms = prev.stamp_ms;
                    self.rows_of(prev)
                }
                // The counter stepped back: nothing to learn, and what follows is another
                // stream, whose first pair is no twin of this one's last, on a clock of its own.
                None => {
                    let rows = self.rows_of(prev);
                    self.lone = None;
                    self.before_ms = None;
                    rows
                }
            },
            None => Vec::new(),
        };
        self.held = Some(next);
        rows
    }

    /// The rows of the line still held (at the end of the session).
    pub fn finish(&mut self) -> Vec<HudRow> {
        match self.held.take() {
            Some(l) => self.rows_of(l),
            None => Vec::new(),
        }
    }

    /// The counter stepped `step` frames over `prev`'s pairs, which took `gap_ms` on the lines'
    /// clock: what that says about how the HUD writes them (module docs).
    ///
    /// - Fewer frames than pairs: twins, for good. A HUD that writes each frame once cannot
    ///   write more pairs than frames.
    /// - As many: the clock decides ([`clock`]): twins for good at [`CLOCK_TWINS`] or more, one
    ///   pair per frame (unless a line has said twins) at [`CLOCK_ONCE`] or less, nothing in
    ///   between. Without a usable clock, one pair per frame unless a line has said twins, as
    ///   before the clock was read.
    /// - More: nothing. The HUD wrote no pair for some of those frames, whichever way it writes
    ///   the others.
    fn learn(&mut self, prev: &Line, step: u64, gap_ms: Option<i64>) {
        let pairs = prev.pairs.len() as u64;
        if step < pairs {
            self.mode = Some(PairsPerFrame::Two);
        } else if step == pairs && pairs > 0 {
            match clock(&prev.pairs, gap_ms) {
                Clock::Twins => {
                    if self.mode != Some(PairsPerFrame::Two) {
                        tracing::debug!(
                            pairs,
                            gap_ms = gap_ms.unwrap_or(0),
                            "the HUD lines' clock says twins"
                        );
                    }
                    self.mode = Some(PairsPerFrame::Two);
                }
                Clock::Once | Clock::None if self.mode.is_none() => {
                    self.mode = Some(PairsPerFrame::One);
                }
                Clock::Once | Clock::None | Clock::Between => {}
            }
        }
    }

    /// The pairs of `pairs` that are frames, and the lone pair they leave: the twin stream after
    /// [`HudParser::lone`] when the HUD writes twins, every pair when it writes each once, and
    /// before a line has said which, the twin stream only when it reads as one throughout.
    fn frames_in(&self, pairs: &[Pair]) -> (Vec<Pair>, Option<Pair>) {
        let twins = match self.mode {
            Some(PairsPerFrame::One) => return (pairs.to_vec(), None),
            Some(PairsPerFrame::Two) => true,
            None => false,
        };
        let u = untwin(self.lone, pairs);
        if twins || u.throughout {
            (u.frames, u.lone)
        } else {
            // Kept whole; should the HUD turn out to write twins, the last pair's may follow.
            (pairs.to_vec(), pairs.last().copied())
        }
    }

    fn rows_of(&mut self, l: Line) -> Vec<HudRow> {
        let (frames, lone) = self.frames_in(&l.pairs);
        self.lone = lone;
        // Never a number at or under the last one written.
        let from = match self.last_frame {
            Some(last) => l.first.max(last.saturating_add(1)),
            None => l.first,
        };
        let rows: Vec<HudRow> = frames
            .into_iter()
            .zip(from..)
            .map(|((interval_ms, gpu_ms), frame)| HudRow {
                frame,
                interval_ms,
                gpu_ms,
                gfx_mem_mb: l.gfx,
                proc_mem_mb: l.mem,
            })
            .collect();
        if let Some(r) = rows.last() {
            self.last_frame = Some(r.frame);
        }
        for r in &rows {
            self.hist.count(r.interval_ms);
        }
        rows
    }

    /// Frames settled so far.
    pub fn frames(&self) -> usize {
        usize::try_from(self.hist.frames()).unwrap_or(usize::MAX)
    }

    /// Frames the log has shown so far: the settled ones plus those of the line still held (the
    /// rows it would give now). Where the session stands in the frame sequence right now, for
    /// [`FrameStats::mark_on`] and [`FrameStats::mark_steady`].
    pub fn frames_seen(&self) -> u64 {
        let held = self
            .held
            .as_ref()
            .map_or(0, |l| self.frames_in(&l.pairs).0.len() as u64);
        self.hist.frames() + held
    }

    /// [`HudParser::percentiles_milli`] of a finished session's `hud.csv` (the rows
    /// [`HudRow::csv`] wrote under [`CSV_HEADER`]; any other line is skipped). `None` without a
    /// row: the HUD did not run. What `GameDetail.last_session` reports.
    pub fn percentiles_of_csv(csv: &str) -> Option<(u32, u32)> {
        let mut h = Histogram::new();
        for row in csv_rows(csv) {
            h.count(row.1);
        }
        h.percentiles_milli()
    }

    /// The p50 and p99 present interval in milli-units (`8.33 ms` → `8330`), for
    /// `SessionEvent::Frame`.
    pub fn percentiles_milli(&self) -> Option<(u32, u32)> {
        self.hist.percentiles_milli()
    }
}

/// The `(frame, interval_ms)` of each row of a `hud.csv` ([`HudRow::csv`] under [`CSV_HEADER`]);
/// the header, a cap marker ([`cap_marker`]) and any other line are skipped.
pub fn csv_rows(csv: &str) -> impl Iterator<Item = (u64, f64)> + '_ {
    csv.lines().filter_map(|row| {
        let mut f = row.split(',');
        let frame = f.next()?.trim().parse::<u64>().ok()?;
        let interval = f.next()?.trim().parse::<f64>().ok()?;
        Some((frame, interval))
    })
}

/// `hud.csv`'s cap per session (WP-4.2 task 7): about 400,000 rows, an hour and more at 120 fps.
/// The rows after it are counted ([`FrameStats`]) but not written.
pub const HUD_CSV_CAP: u64 = 16 * 1024 * 1024;

/// The line written once when `hud.csv` reaches its cap, like the log cap's marker
/// (`crate::logcap`). It is not a row: [`csv_rows`] skips it.
pub fn cap_marker(cap: u64, last_frame: u64) -> String {
    format!("{CAP_MARKER_PREFIX} {cap} bytes; the frames after {last_frame} are not written ---")
}

const CAP_MARKER_PREFIX: &str = "--- wintomac: hud.csv capped at";

/// Whether `line` is [`cap_marker`]'s.
pub fn is_cap_marker(line: &str) -> bool {
    line.starts_with(CAP_MARKER_PREFIX)
}

/// How long either side of the Game Mode `on` edge the engage hitch is looked for (A1:
/// `hitch_ms`, ±2 s).
pub const HITCH_WINDOW_MS: f64 = 2_000.0;

/// How many recent intervals [`FrameStats`] keeps for the hitch window before the edge (about
/// 34 s at 240 fps; far more than 2 s at any rate a HUD reports).
const RING: usize = 8_192;

/// The session's frame statistics (see the module docs): every frame, the steady-state frames
/// from [`FrameStats::mark_steady`] on, and the engage hitch around [`FrameStats::mark_on`].
#[derive(Debug, Clone, Default)]
pub struct FrameStats {
    all: Histogram,
    steady: Histogram,
    /// Frames pushed (the position of the next one).
    pushed: u64,
    steady_from: Option<u64>,
    /// The frame position of the Game Mode `on` edge.
    on_at: Option<u64>,
    /// The last [`RING`] intervals; the first is frame `pushed - ring.len()`.
    ring: VecDeque<f64>,
    /// The hitch, once the frames after the edge span the window (or at the end).
    hitch: Option<Option<f64>>,
}

impl FrameStats {
    pub fn new() -> FrameStats {
        FrameStats::default()
    }

    /// The next frame's present interval.
    pub fn push(&mut self, interval_ms: f64) {
        let pos = self.pushed;
        self.pushed += 1;
        self.all.count(interval_ms);
        if self.steady_from.is_some_and(|s| pos >= s) {
            self.steady.count(interval_ms);
        }
        if self.ring.len() == RING {
            self.ring.pop_front();
        }
        self.ring.push_back(interval_ms);
        if self.hitch.is_none()
            && let Some(at) = self.on_at
            && self.after_edge_ms(at) >= HITCH_WINDOW_MS
        {
            self.hitch = Some(self.hitch_around(at));
        }
    }

    /// The Game Mode `on` edge happened when the HUD had shown `position` frames (the first edge
    /// only).
    pub fn mark_on(&mut self, position: u64) {
        if self.on_at.is_none() {
            self.on_at = Some(position);
        }
    }

    /// The steady state starts at frame `position` (the first mark only).
    pub fn mark_steady(&mut self, position: u64) {
        if self.steady_from.is_none() {
            self.steady_from = Some(position);
        }
    }

    /// Frames counted.
    pub fn frames(&self) -> u64 {
        self.all.frames()
    }

    /// The first steady frame's position, once marked.
    pub fn steady_from(&self) -> Option<u64> {
        self.steady_from
    }

    /// What `SessionEvent::Frame` reports now: the p50/p99 of the steady frames once there are
    /// any (`steady = true`), else of every frame (`false`), and every frame counted so far.
    /// `None` before the first frame.
    pub fn event(&self) -> Option<(u32, u32, u64, bool)> {
        if let Some((p50, p99)) = self.steady.percentiles_milli() {
            return Some((p50, p99, self.all.frames(), true));
        }
        let (p50, p99) = self.all.percentiles_milli()?;
        Some((p50, p99, self.all.frames(), false))
    }

    /// A1's `steady`: the frames from the steady mark on, with their p50/p99; `None` without a
    /// mark or a frame after it.
    pub fn steady(&self) -> Option<SteadyFrames> {
        let (p50_milli, p99_milli) = self.steady.percentiles_milli()?;
        Some(SteadyFrames {
            frames: u32::try_from(self.steady.frames()).unwrap_or(u32::MAX),
            p50_milli,
            p99_milli,
        })
    }

    /// A1's `hitch_ms`: the longest present interval within [`HITCH_WINDOW_MS`] either side of
    /// the `on` edge, rounded to a millisecond; `None` without an edge or a frame near it.
    pub fn hitch_ms(&self) -> Option<u64> {
        let at = self.on_at?;
        let ms = match self.hitch {
            Some(h) => h,
            None => self.hitch_around(at),
        }?;
        Some(ms.round().max(0.0) as u64)
    }

    /// The sum of the intervals of the frames from position `at` on that the ring holds.
    fn after_edge_ms(&self, at: u64) -> f64 {
        let first = self.pushed - self.ring.len() as u64;
        let skip = usize::try_from(at.saturating_sub(first)).unwrap_or(usize::MAX);
        self.ring.iter().skip(skip).sum()
    }

    /// The longest interval of the frames within the window either side of frame `at`: back from
    /// `at - 1` and on from `at`, each side taking frames while the time it has covered is still
    /// under the window (so one long frame right at the edge always counts).
    fn hitch_around(&self, at: u64) -> Option<f64> {
        let first = self.pushed - self.ring.len() as u64;
        let split = usize::try_from(at.saturating_sub(first))
            .unwrap_or(usize::MAX)
            .min(self.ring.len());
        let mut best: Option<f64> = None;
        let mut take = |covered: &mut f64, iv: f64| {
            if *covered >= HITCH_WINDOW_MS {
                return false;
            }
            *covered += iv;
            best = Some(best.map_or(iv, |b: f64| b.max(iv)));
            true
        };
        let mut covered = 0.0;
        for iv in self.ring.iter().take(split).rev() {
            if !take(&mut covered, *iv) {
                break;
            }
        }
        let mut covered = 0.0;
        for iv in self.ring.iter().skip(split) {
            if !take(&mut covered, *iv) {
                break;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "2026-11-01 20:12:20.581 wine[82122:450922] metal-HUD:";

    fn all(p: &mut HudParser, lines: &[&str]) -> Vec<HudRow> {
        let mut rows = Vec::new();
        for l in lines {
            rows.extend(p.push_line(&format!("{T} {l}")));
        }
        rows.extend(p.finish());
        rows
    }

    #[test]
    fn twins_are_deduplicated_and_frames_numbered() {
        let mut p = HudParser::new();
        // A line is settled by the next one.
        assert!(
            p.push_line(&format!(
                "{T} 51,21.42,457.55,9.06,0.00,9.06,0.00,8.93,0.01,8.93,0.01"
            ))
            .is_empty()
        );
        // Frame 53 next: the line carried 2 frames in 4 pairs (twins).
        let rows = p.push_line(&format!("{T} 53,21.42,457.55,8.33,0.08,8.33,0.08"));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].frame, 51);
        assert_eq!(rows[1].frame, 52);
        assert_eq!(rows[1].interval_ms, 8.93);
        assert_eq!(rows[1].gpu_ms, 0.01);
        assert_eq!(rows[0].csv(), "51,9.06,0.00,21.42,457.55");
        let rows = p.finish();
        assert_eq!(rows.len(), 1, "the learned twins apply to the last line");
        assert!(p.push_line("PASS d3d11").is_empty());
        assert!(p.push_line("metal-HUD: x,y").is_empty());
        assert_eq!(p.frames(), 3);
        let (p50, p99) = p.percentiles_milli().unwrap();
        // Sorted: 8.33, 8.93, 9.06.
        assert_eq!(p50, 8930);
        assert_eq!(p99, 9060);
        assert!(HudParser::new().percentiles_milli().is_none());
    }

    /// Vsync-locked frames repeat the same pair; a HUD that writes each pair once keeps them all
    /// once the frame numbers show it.
    #[test]
    fn equal_frames_of_a_one_pair_per_frame_hud_are_kept() {
        let mut p = HudParser::new();
        let rows = all(
            &mut p,
            &[
                "120,21.42,457.55,8.33,0.08,8.34,0.08,8.33,0.08",
                "123,21.42,457.55,16.67,0.00,16.67,0.00,16.67,0.00,16.67,0.00",
                "127,21.42,457.55,16.67,0.00,16.67,0.00",
            ],
        );
        let frames: Vec<u64> = rows.iter().map(|r| r.frame).collect();
        assert_eq!(frames, (120..129).collect::<Vec<_>>());
        assert_eq!(p.frames(), 9);
        let (p50, p99) = p.percentiles_milli().unwrap();
        assert_eq!((p50, p99), (16670, 16670));
    }

    /// The measured HUD's twins stay halved when the frames themselves are equal.
    #[test]
    fn twins_of_equal_frames_are_halved() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "10,1,2,16.67,0.00,16.67,0.00,16.67,0.00,16.67,0.00",
                "12,1,2,16.67,0.00,16.67,0.00",
            ],
        );
        let frames: Vec<u64> = rows.iter().map(|r| r.frame).collect();
        assert_eq!(frames, [10, 11, 12]);
    }

    /// `hud.csv` reads back to what the live parser reported for the same frames.
    #[test]
    fn the_csv_has_the_live_percentiles() {
        let mut p = HudParser::new();
        let rows = all(
            &mut p,
            &[
                "1,1,2,8.33,0.00,8.34,0.00,8.33,0.00,25.00,0.00",
                "5,1,2,8.33,0.00",
            ],
        );
        let mut csv = vec![CSV_HEADER.to_owned()];
        csv.extend(rows.iter().map(HudRow::csv));
        assert_eq!(
            HudParser::percentiles_of_csv(&csv.join("\n")),
            p.percentiles_milli()
        );
        assert_eq!(HudParser::percentiles_of_csv(CSV_HEADER), None);
        assert_eq!(HudParser::percentiles_of_csv(""), None);
    }

    /// Memory stays bounded by the distinct intervals, not the frames.
    #[test]
    fn many_frames_keep_a_small_histogram() {
        let mut p = HudParser::new();
        for i in 0..10_000u64 {
            p.push_line(&format!("{T} {i},1,2,16.67,0.00"));
        }
        p.finish();
        assert_eq!(p.frames(), 10_000);
        assert_eq!(p.hist.buckets(), 1);
    }

    /// The held line's frames count as seen before they settle (twins halved).
    #[test]
    fn frames_seen_counts_the_held_line() {
        let mut p = HudParser::new();
        p.push_line(&format!(
            "{T} 1,1,2,8.33,0.00,8.33,0.00,8.33,0.00,8.33,0.00"
        ));
        assert_eq!(p.frames(), 0);
        assert_eq!(p.frames_seen(), 2, "four twin pairs are two frames");
        p.push_line(&format!("{T} 3,1,2,8.33,0.00,8.34,0.00,8.33,0.00"));
        assert_eq!(p.frames(), 2);
        // The held line has three pairs that are no twins: three frames.
        assert_eq!(p.frames_seen(), 5);
    }

    /// The first three HUD lines of a kept vkQuake session (2026-11-14, `wine.log` as written):
    /// 97 pairs from frame 52, then 98 from frame 101 that start on the second twin of frame
    /// 100 (GPU ms differ from frame to frame), then 98 from frame 150.
    const VKQUAKE: &str = include_str!("../tests/fixtures/hud/vkquake-odd-first-line.log");
    /// Three consecutive HUD lines of a kept Xonotic session (2026-11-14): 98 pairs where the
    /// counter steps 36, then 72 where it steps 49, then 98; each starts on the twin of the pair
    /// the line before it ended on.
    const XONOTIC: &str = include_str!("../tests/fixtures/hud/xonotic-uneven-lines.log");

    /// Six consecutive HUD lines of a kept Xonotic session on three displays (2026-11-11): the
    /// counter steps about two thirds of the pairs (64, 67, 65, 62 and 68 frames for 95 or 96).
    const XONOTIC_THREE_DISPLAYS: &str =
        include_str!("../tests/fixtures/hud/xonotic-three-displays.log");
    /// Six from the last two minutes of that session, where it steps about four fifths of them
    /// (75, 76, 77, 78 and 76 frames for 93 to 96 pairs).
    const XONOTIC_THREE_DISPLAYS_LATER: &str =
        include_str!("../tests/fixtures/hud/xonotic-three-displays-later.log");
    /// The first three HUD lines of a kept Godot session of 2026-11-11 (three displays): the
    /// counter steps 91 frames for 98 pairs, twice.
    const GODOT_UNDER_A_FRAME_PER_PAIR: &str =
        include_str!("../tests/fixtures/hud/godot-counter-near-per-pair.log");
    /// The first three HUD lines of a kept Godot session of 2026-11-14 (the built-in panel, a
    /// warm run of the stored baseline): the counter steps 98 frames for 98 pairs, twice.
    const GODOT_A_FRAME_PER_PAIR: &str =
        include_str!("../tests/fixtures/hud/godot-counter-per-pair.log");

    fn numbers(rows: &[HudRow]) -> Vec<u64> {
        rows.iter().map(|r| r.frame).collect()
    }

    fn gpu(rows: &[HudRow]) -> Vec<f64> {
        rows.iter().map(|r| r.gpu_ms).collect()
    }

    /// The lines of `log` through a new parser: how many rows each one settled and how many
    /// `finish` gave, and the rows.
    fn fed(log: &str) -> (Vec<usize>, Vec<HudRow>) {
        let mut p = HudParser::new();
        let mut per_line = Vec::new();
        let mut rows = Vec::new();
        for l in log.lines() {
            let r = p.push_line(l);
            per_line.push(r.len());
            rows.extend(r);
        }
        let last = p.finish();
        per_line.push(last.len());
        rows.extend(last);
        (per_line, rows)
    }

    /// The pairs of the HUD lines of `log`.
    fn pairs_in(log: &str) -> usize {
        log.lines()
            .filter_map(Line::parse)
            .map(|l| l.pairs.len())
            .sum()
    }

    fn rising(rows: &[HudRow]) -> bool {
        rows.windows(2).all(|w| w[0].frame < w[1].frame)
    }

    /// A frame's twin pairs can straddle two lines: the line that starts on the second twin does
    /// not report that frame again, and its rows go on from the frame number the HUD gives.
    #[test]
    fn twins_that_straddle_lines_are_one_frame() {
        let lines: Vec<&str> = VKQUAKE.lines().collect();
        let mut p = HudParser::new();
        assert!(p.push_line(lines[0]).is_empty());
        // 97 pairs: 48 twins and the first pair of frame 100.
        let a = p.push_line(lines[1]);
        assert_eq!(numbers(&a), (52..=100).collect::<Vec<_>>());
        assert_eq!((a[48].interval_ms, a[48].gpu_ms), (8.33, 1.94));
        assert_eq!(p.frames(), 49);
        // The held line: frame 100's second twin, 48 twins, the first pair of frame 149.
        assert_eq!(p.frames_seen(), 98);
        let b = p.push_line(lines[2]);
        assert_eq!(numbers(&b), (101..=149).collect::<Vec<_>>());
        assert_eq!((b[0].interval_ms, b[0].gpu_ms), (8.33, 2.12));
        let c = p.finish();
        assert_eq!(numbers(&c), (150..=198).collect::<Vec<_>>());
        assert_eq!(p.frames(), 147);
    }

    /// The pairs are spread unevenly over the lines, two per frame in all: no frame number is
    /// written twice and none steps back. (The excerpt starts on the second twin of a frame whose
    /// first was on the line before it, so that pair is a frame here and the numbers run one
    /// ahead of the HUD's.)
    #[test]
    fn uneven_lines_number_every_frame_once() {
        let (per_line, rows) = fed(XONOTIC);
        assert_eq!(per_line, [0, 50, 36, 49]);
        assert_eq!(numbers(&rows), (14013..14013 + 135).collect::<Vec<_>>());
    }

    /// A lone pair at a line's end and the equal pair that opens the next are one frame's twins
    /// when the frames around them are equal too (vsync-locked): five frames in ten equal pairs,
    /// cut 3 + 4 + 3.
    #[test]
    fn a_lone_twin_opens_the_next_line_of_equal_frames() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "10,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
                "12,1,2,16.67,0.00,16.67,0.00,16.67,0.00,16.67,0.00",
                "14,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
            ],
        );
        assert_eq!(numbers(&rows), [10, 11, 12, 13, 14]);
    }

    /// Frame numbers only go up: a line whose first frame is at or under the last one written
    /// goes on after it (the line before had more frames than the counter stepped; the counter
    /// restarted), and one ahead of it leaves the gap the HUD left.
    #[test]
    fn frame_numbers_only_go_up() {
        let rows = all(
            &mut HudParser::new(),
            &[
                // Three frames where the counter steps two.
                "10,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20,8.33,0.30,8.33,0.30",
                "12,1,2,8.33,0.40,8.33,0.40,8.33,0.50,8.33,0.50",
                // The counter ran on without pairs, then restarted.
                "30,1,2,8.33,0.60,8.33,0.60",
                "5,1,2,8.33,0.70,8.33,0.70",
            ],
        );
        assert_eq!(numbers(&rows), [10, 11, 12, 13, 14, 30, 31]);
    }

    /// After the counter restarts (another HUD's stream) the first pair is a frame of its own,
    /// not the twin of the lone pair the last line ended on, although it equals it here: the
    /// old stream's `8.33,0.40` has no twin, and the new stream's `8.33,0.40` has none either.
    #[test]
    fn a_restarted_counter_starts_a_new_stream() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "10,1,2,8.33,0.10,8.33,0.10,8.33,0.20",
                "12,1,2,8.33,0.20,8.33,0.30,8.33,0.30,8.33,0.40",
                "1,1,2,8.33,0.40,8.33,0.50,8.33,0.50",
            ],
        );
        assert_eq!(gpu(&rows), [0.10, 0.20, 0.30, 0.40, 0.40, 0.50]);
        assert_eq!(numbers(&rows), [10, 11, 12, 13, 14, 15]);
    }

    /// A counter that steps back says nothing about how the HUD writes: the line before it is
    /// read as the lines so far have said (here one pair per frame: three equal frames a line).
    #[test]
    fn a_counter_that_steps_back_says_nothing() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "1,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
                "4,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
                "2,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
            ],
        );
        assert_eq!(numbers(&rows), (1..=9).collect::<Vec<_>>());
    }

    /// Once a line has said twins, one whose counter steps further than it has pairs (frames
    /// the HUD wrote no pair for) does not make the stream look like one pair per frame.
    #[test]
    fn a_gap_in_the_counter_keeps_the_twins() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "10,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20",
                "12,1,2,8.33,0.30,8.33,0.30",
                "52,1,2,8.33,0.40,8.33,0.40,8.33,0.50,8.33,0.50",
                "54,1,2,8.33,0.60,8.33,0.60",
            ],
        );
        assert_eq!(numbers(&rows), [10, 11, 12, 52, 53, 54]);
    }

    /// A line whose counter steps further than it has pairs says nothing at the start of a
    /// stream either: twin lines stay twins. (Counted as a frame per pair, such lines made a
    /// twin stream one pair per frame, and each frame was written twice until enough later
    /// lines outweighed them.)
    #[test]
    fn a_counter_that_outruns_the_pairs_says_nothing() {
        let rows = all(
            &mut HudParser::new(),
            &[
                // Two frames each, and the counter steps 40 twice.
                "10,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20",
                "50,1,2,8.33,0.30,8.33,0.30,8.33,0.40,8.33,0.40",
                "90,1,2,8.33,0.50,8.33,0.50,8.33,0.60,8.33,0.60",
                "92,1,2,8.33,0.70,8.33,0.70,8.33,0.80,8.33,0.80",
                "94,1,2,8.33,0.90,8.33,0.90",
            ],
        );
        assert_eq!(numbers(&rows), [10, 11, 50, 51, 90, 91, 92, 93, 94]);
    }

    /// A line without a pair says nothing, whatever its counter does (a stalled game's HUD
    /// repeats its frame number): the twin line after it is still read as twins.
    #[test]
    fn a_line_without_pairs_says_nothing() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "10,1,2",
                "10,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20",
                "50,1,2,8.33,0.30,8.33,0.30",
            ],
        );
        assert_eq!(numbers(&rows), [10, 11, 50]);
    }

    /// Two processes that write HUD lines into one log are read as one stream of lines (module
    /// docs, [I]). Each line's counter jumps away from the other writer's or steps back, which
    /// says nothing, so their twin lines stay twins and each frame is written once. (The jumps
    /// were counted as a frame per pair, and every frame of both writers was written twice.)
    /// The numbers only go up, so they are not the writers' own.
    #[test]
    fn two_writers_in_one_log_have_each_frame_once() {
        const A: &str = "2026-11-01 20:12:20.581 game[100:1] metal-HUD:";
        const B: &str = "2026-11-01 20:12:20.581 launcher[200:2] metal-HUD:";
        let mut p = HudParser::new();
        let mut rows = Vec::new();
        for l in [
            format!("{A} 10,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20"),
            format!("{B} 1000,3,4,16.67,1.10,16.67,1.10,16.67,1.20,16.67,1.20"),
            format!("{A} 12,1,2,8.33,0.30,8.33,0.30,8.33,0.40,8.33,0.40"),
            format!("{B} 1002,3,4,16.67,1.30,16.67,1.30,16.67,1.40,16.67,1.40"),
            format!("{A} 14,1,2,8.33,0.50,8.33,0.50"),
            format!("{B} 1004,3,4,16.67,1.50,16.67,1.50"),
        ] {
            rows.extend(p.push_line(&l));
        }
        rows.extend(p.finish());
        assert_eq!(
            gpu(&rows),
            [0.10, 0.20, 1.10, 1.20, 0.30, 0.40, 1.30, 1.40, 0.50, 1.50]
        );
        assert_eq!(
            numbers(&rows),
            [10, 11, 1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007]
        );
    }

    /// A counter that steps fewer frames than a line has pairs says twins, whatever the share:
    /// two thirds, four fifths or nine tenths of the pairs (kept lines; every pair in them is
    /// followed by its twin). Read from their first line on, the last two were on the far side
    /// of "whichever of half and all is nearer" and had every frame twice.
    #[test]
    fn fewer_frames_than_pairs_are_twins_at_any_share() {
        for (log, pairs, per_line) in [
            (
                XONOTIC_THREE_DISPLAYS,
                572,
                &[0, 48, 48, 47, 48, 48, 47][..],
            ),
            (
                XONOTIC_THREE_DISPLAYS_LATER,
                569,
                &[0, 48, 48, 48, 46, 47, 48][..],
            ),
            (GODOT_UNDER_A_FRAME_PER_PAIR, 294, &[0, 49, 49, 49][..]),
        ] {
            assert_eq!(pairs_in(log), pairs);
            let (got, rows) = fed(log);
            assert_eq!(got, per_line);
            assert_eq!(rows.len(), pairs.div_ceil(2));
            assert!(rising(&rows));
        }
    }

    /// One pair per frame holds only until a line has fewer frames than pairs, be it one frame
    /// fewer: from that line on the stream is twins, and a later line with a frame per pair does
    /// not turn it back.
    #[test]
    fn one_line_with_fewer_frames_than_pairs_makes_twins_for_good() {
        let rows = all(
            &mut HudParser::new(),
            &[
                // The counter steps 4 for 4 pairs, then 7 for 8, then 4 for 4 again.
                "1,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20",
                "5,1,2,8.33,0.30,8.33,0.30,8.33,0.40,8.33,0.40,8.33,0.50,8.33,0.50,8.33,0.60,8.33,0.60",
                "12,1,2,8.33,0.70,8.33,0.70,8.33,0.80,8.33,0.80",
                "16,1,2,8.33,0.90,8.33,0.90",
            ],
        );
        assert_eq!(
            gpu(&rows),
            [
                0.10, 0.10, 0.20, 0.20, 0.30, 0.40, 0.50, 0.60, 0.70, 0.80, 0.90
            ]
        );
        assert_eq!(numbers(&rows), [1, 2, 3, 4, 5, 6, 7, 8, 12, 13, 16]);
    }

    /// Where the counter steps a frame for every pair on every line, the lines' clock says twins
    /// (decision 15 (a)): these kept Godot lines (the shim's process name after the stamp, not
    /// `wine`) sum 816 ms of intervals against about 408 ms between their stamps, so their 294
    /// pairs are 147 frames, each written once. Read as one pair per frame before the clock was
    /// read, they gave 294 rows (98 a line), and the stored baseline's Godot runs had every frame
    /// twice.
    ///
    /// This test fails on the old rule (one pair per frame) but would still pass without the
    /// clock's `Twins` arm in `learn` (nothing learned, and an unlearned stream halves its pairs
    /// at the end). `the_clocks_twins_hold_for_good` is the test that holds that arm.
    #[test]
    fn a_frame_per_pair_on_every_line_is_read_by_the_lines_clock() {
        assert_eq!(pairs_in(GODOT_A_FRAME_PER_PAIR), 294);
        let lines: Vec<Line> = GODOT_A_FRAME_PER_PAIR
            .lines()
            .filter_map(Line::parse)
            .collect();
        assert!(
            GODOT_A_FRAME_PER_PAIR
                .lines()
                .all(|l| !l.contains(" wine["))
        );
        let stamps: Vec<i64> = lines.iter().map(|l| l.stamp_ms.unwrap()).collect();
        for w in lines.windows(2) {
            let step = w[1].first - w[0].first;
            assert_eq!(step, w[0].pairs.len() as u64, "a frame per pair");
        }
        for (l, gap) in lines
            .iter()
            .skip(1)
            .zip(stamps.windows(2).map(|w| w[1] - w[0]))
        {
            let sum: f64 = l.pairs.iter().map(|p| p.0).sum();
            assert!((405..=412).contains(&gap), "{gap}");
            assert!(sum / gap as f64 > 1.95, "{sum} in {gap} ms");
        }
        let (per_line, rows) = fed(GODOT_A_FRAME_PER_PAIR);
        assert_eq!(per_line, [0, 49, 49, 49]);
        assert_eq!(rows.len(), 147);
        assert_eq!(rows[0].frame, 104);
        assert!(rising(&rows));
        // Each line's rows from its own first frame (the counter steps 98 over 49 frames).
        assert_eq!(numbers(&rows[..49]), (104..153).collect::<Vec<_>>());
        assert_eq!(numbers(&rows[49..98]), (202..251).collect::<Vec<_>>());
        assert_eq!(numbers(&rows[98..]), (300..349).collect::<Vec<_>>());
    }

    /// The stamp is the line's first 23 characters, whatever process name follows, and the time
    /// between two stamps holds across midnight, month and year ends and leap days.
    #[test]
    fn a_lines_stamp_is_read_from_its_start() {
        let at = |s: &str| {
            stamp_ms(&format!(
                "{s} godot-4-7-2-benchmarks-vulkan[1:2] metal-HUD: 1"
            ))
        };
        let first = GODOT_A_FRAME_PER_PAIR.lines().next().unwrap();
        assert_eq!(stamp_ms(first), at("2026-11-14 16:28:20.574"));
        assert_eq!(
            at("2026-11-14 16:28:21.000").unwrap() - at("2026-11-14 16:28:20.574").unwrap(),
            426
        );
        for (a, b, ms) in [
            ("2026-11-14 23:59:59.950", "2026-11-15 00:00:00.000", 50),
            ("2026-11-30 23:59:59.999", "2026-12-01 00:00:00.000", 1),
            ("2026-12-31 23:59:59.999", "2027-01-01 00:00:00.000", 1),
            (
                "2028-02-28 12:00:00.000",
                "2028-02-29 12:00:00.000",
                86_400_000,
            ),
            (
                "2028-02-29 12:00:00.000",
                "2028-03-01 12:00:00.000",
                86_400_000,
            ),
            (
                "2027-02-28 12:00:00.000",
                "2027-03-01 12:00:00.000",
                86_400_000,
            ),
        ] {
            assert_eq!(at(b).unwrap() - at(a).unwrap(), ms, "{a} → {b}");
        }
        for no in [
            "metal-HUD: 1,1,2,8.33,0.00",
            "2026-11-14 16:28:20 x[1:2] metal-HUD: 1",
            "2026-13-14 16:28:20.574 x[1:2] metal-HUD: 1",
            "2026-11-14T16:28:20.574 x[1:2] metal-HUD: 1",
            " 2026-11-14 16:28:20.574 x[1:2] metal-HUD: 1",
            "2026-11-14 16:28:2",
        ] {
            assert_eq!(stamp_ms(no), None, "{no}");
        }
    }

    /// Stamped lines `ms` apart (from 23:59:59.900, across midnight), each `body`.
    fn stamped(lines: &[(i64, &str)]) -> Vec<String> {
        let base = stamp_ms("2026-11-14 23:59:59.900 x").unwrap();
        lines
            .iter()
            .map(|(off, body)| {
                let t = base + off;
                let day = t.div_euclid(86_400_000);
                let ms = t.rem_euclid(86_400_000);
                // Only the two days around midnight are used.
                let date = if day == base.div_euclid(86_400_000) {
                    "2026-11-14"
                } else {
                    "2026-11-15"
                };
                format!(
                    "{date} {:02}:{:02}:{:02}.{:03} game[1:2] metal-HUD: {body}",
                    ms / 3_600_000,
                    ms / 60_000 % 60,
                    ms / 1000 % 60,
                    ms % 1000
                )
            })
            .collect()
    }

    fn fed_lines(lines: &[String]) -> Vec<HudRow> {
        let mut p = HudParser::new();
        let mut rows = Vec::new();
        for l in lines {
            rows.extend(p.push_line(l));
        }
        rows.extend(p.finish());
        rows
    }

    /// A counter that steps once per pair over lines whose intervals match their stamps (a HUD
    /// that writes each frame once) stays one pair per frame: equal frames are all kept.
    #[test]
    fn a_frame_per_pair_on_a_one_times_clock_stays_one_pair_per_frame() {
        let rows = fed_lines(&stamped(&[
            (0, "1,1,2,16.67,0.00,16.67,0.00,16.67,0.00"),
            (50, "4,1,2,16.67,0.00,16.67,0.00,16.67,0.00"),
            (100, "7,1,2,16.67,0.00,16.67,0.00,16.67,0.00"),
        ]));
        assert_eq!(numbers(&rows), (1..=9).collect::<Vec<_>>());
    }

    /// A clock between one and twins (here 50 ms of intervals in 37 ms, 1.35 times) says nothing:
    /// the lines are read as before any line has said, twins where a line reads so throughout.
    /// (On the one-times clock the same pairs are six frames; on a twins clock, three.)
    #[test]
    fn a_clock_between_once_and_twins_says_nothing() {
        let body = |first: u64| format!("{first},1,2,12.50,0.00,12.50,0.00,12.50,0.00,12.50,0.00");
        let (a, b, c) = (body(1), body(5), body(9));
        let between = fed_lines(&stamped(&[(0, &a), (37, &b), (74, &c)]));
        assert_eq!(numbers(&between), [1, 2, 5, 6, 9, 10]);
        let once = fed_lines(&stamped(&[(0, &a), (50, &b), (100, &c)]));
        assert_eq!(numbers(&once), (1..=12).collect::<Vec<_>>());
        // At the boundaries: 1.25 times is once, 1.5 times twins.
        let at_once = fed_lines(&stamped(&[(0, &a), (40, &b), (80, &c)]));
        assert_eq!(at_once.len(), 12);
        assert_eq!(clock(&[(12.5, 0.0); 4], Some(40)), Clock::Once);
        assert_eq!(clock(&[(15.0, 0.0); 4], Some(40)), Clock::Twins);
        assert_eq!(clock(&[(12.5, 0.0); 4], Some(39)), Clock::Between);
        assert_eq!(clock(&[(12.5, 0.0); 4], Some(0)), Clock::None);
        assert_eq!(clock(&[(12.5, 0.0); 4], Some(-5)), Clock::None);
        assert_eq!(clock(&[(12.5, 0.0); 4], None), Clock::None);
    }

    /// Lines without a stamp, or lines that share one (no time between them), have no clock:
    /// the counter alone decides, as before the clock was read (one pair per frame).
    #[test]
    fn lines_without_a_usable_clock_keep_the_counters_reading() {
        let bodies = [
            "1,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
            "4,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
            "7,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
        ];
        let bare: Vec<String> = bodies.iter().map(|b| format!("metal-HUD: {b}")).collect();
        assert!(bare.iter().all(|l| stamp_ms(l).is_none()));
        assert_eq!(numbers(&fed_lines(&bare)), (1..=9).collect::<Vec<_>>());
        let same = fed_lines(&stamped(&[(0, bodies[0]), (0, bodies[1]), (0, bodies[2])]));
        assert_eq!(numbers(&same), (1..=9).collect::<Vec<_>>());
        // A clock that steps back is no clock either.
        let back = fed_lines(&stamped(&[
            (100, bodies[0]),
            (50, bodies[1]),
            (0, bodies[2]),
        ]));
        assert_eq!(numbers(&back), (1..=9).collect::<Vec<_>>());
    }

    /// A line's pairs are the frames since the line before it, so its clock is the time from
    /// that line's stamp to its own; only the first line of a stream takes the time to the next.
    /// Here the second line's 100 ms of intervals came in 50 ms (twins), and the 100 ms to the
    /// next line (which would say one pair per frame) is not its time. Across midnight.
    #[test]
    fn a_lines_clock_runs_from_the_line_before_it() {
        let rows = fed_lines(&stamped(&[
            // The counter outruns the pairs: nothing learned; read as twins throughout.
            (0, "10,1,2,25.00,0.10,25.00,0.10,25.00,0.20,25.00,0.20"),
            (50, "50,1,2,25.00,0.30,25.00,0.30,25.00,0.40,25.00,0.40"),
            (150, "54,1,2,25.00,0.50,25.00,0.50"),
        ]));
        assert_eq!(gpu(&rows), [0.10, 0.20, 0.30, 0.40, 0.50]);
        assert_eq!(numbers(&rows), [10, 11, 50, 51, 54]);
        // The first line of a stream takes the time to the next: 100 ms of intervals in 50 ms.
        let first = fed_lines(&stamped(&[
            (0, "1,1,2,25.00,0.10,25.00,0.10,25.00,0.20,25.00,0.20"),
            (50, "5,1,2,25.00,0.30,25.00,0.30"),
        ]));
        assert_eq!(gpu(&first), [0.10, 0.20, 0.30]);
    }

    /// The clock's twins hold for good, as a counter that steps less does: a later line on a
    /// one-times clock does not turn them back.
    #[test]
    fn the_clocks_twins_hold_for_good() {
        let rows = fed_lines(&stamped(&[
            (0, "1,1,2,25.00,0.10,25.00,0.10,25.00,0.20,25.00,0.20"),
            (50, "5,1,2,25.00,0.30,25.00,0.30,25.00,0.40,25.00,0.40"),
            // 100 ms of intervals in 100 ms: once, but twins were said.
            (150, "9,1,2,25.00,0.50,25.00,0.50,25.00,0.60,25.00,0.60"),
            (250, "13,1,2,25.00,0.70,25.00,0.70"),
        ]));
        assert_eq!(gpu(&rows), [0.10, 0.20, 0.30, 0.40, 0.50, 0.60, 0.70]);
    }

    /// A HUD that writes each pair once keeps equal frames across a line's end too.
    #[test]
    fn one_pair_per_frame_keeps_equal_frames_across_lines() {
        let rows = all(
            &mut HudParser::new(),
            &[
                "1,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
                "4,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
                "7,1,2,16.67,0.00,16.67,0.00,16.67,0.00",
            ],
        );
        assert_eq!(numbers(&rows), (1..=9).collect::<Vec<_>>());
    }

    /// Before a second line says more, a line that reads as twins throughout is taken as twins,
    /// with an odd count too (its last pair's twin would open the next line); one that does not
    /// keeps every pair.
    #[test]
    fn a_single_line_is_twins_only_when_it_reads_so_throughout() {
        let mut p = HudParser::new();
        p.push_line(&format!(
            "{T} 7,1,2,8.33,0.10,8.33,0.10,8.33,0.20,8.33,0.20,8.33,0.30"
        ));
        assert_eq!(p.frames_seen(), 3);
        assert_eq!(numbers(&p.finish()), [7, 8, 9]);
        let mut q = HudParser::new();
        q.push_line(&format!("{T} 7,1,2,8.33,0.10,8.33,0.20,8.33,0.20"));
        assert_eq!(q.frames_seen(), 3);
        assert_eq!(numbers(&q.finish()), [7, 8, 9]);
    }

    /// Before any line has said how the HUD writes, a line that does not read as twins
    /// throughout is kept whole, and its last pair is still handed on: when the stream turns out
    /// to be twins, the equal pair that opens the next line is that frame's second.
    #[test]
    fn a_line_kept_whole_hands_its_last_pair_on() {
        let rows = all(
            &mut HudParser::new(),
            &[
                // Starts inside a frame (the twin of its first pair is not in the log), and the
                // counter then outruns the pairs, which says nothing.
                "10,1,2,8.33,0.10,8.33,0.20,8.33,0.20,8.33,0.30",
                // Opens on the twin of `8.33,0.30`; the counter then steps 2 for 5 pairs.
                "50,1,2,8.33,0.30,8.33,0.40,8.33,0.40,8.33,0.50,8.33,0.50",
                "52,1,2,8.33,0.60,8.33,0.60",
            ],
        );
        assert_eq!(gpu(&rows), [0.10, 0.20, 0.20, 0.30, 0.40, 0.50, 0.60]);
        assert_eq!(numbers(&rows), [10, 11, 12, 13, 50, 51, 52]);
    }

    fn stats(intervals: &[f64]) -> FrameStats {
        let mut f = FrameStats::new();
        for iv in intervals {
            f.push(*iv);
        }
        f
    }

    /// T4: the steady histogram starts at the marked frame; the event reports it once it has a
    /// frame, with every frame counted.
    #[test]
    fn steady_frames_start_at_the_mark() {
        let mut f = stats(&[33.0; 10]);
        assert_eq!(f.event(), Some((33_000, 33_000, 10, false)));
        assert_eq!(f.steady(), None);
        f.mark_steady(12); // two frames that have not come yet are not steady either
        f.push(50.0);
        f.push(50.0);
        assert_eq!(f.steady(), None);
        for _ in 0..600 {
            f.push(16.67);
        }
        f.push(33.34);
        let s = f.steady().unwrap();
        assert_eq!(s.frames, 601);
        assert_eq!((s.p50_milli, s.p99_milli), (16_670, 16_670));
        assert_eq!(f.event(), Some((16_670, 16_670, 613, true)));
        assert_eq!(f.steady_from(), Some(12));
        // A later mark does not move it.
        f.mark_steady(500);
        assert_eq!(f.steady_from(), Some(12));
    }

    /// T5: the hitch is the longest frame within 2 s either side of the edge, wherever it falls,
    /// and a long frame right after the edge always counts.
    #[test]
    fn the_hitch_is_the_longest_frame_near_the_edge() {
        // 300 frames of 10 ms (3 s), a 40 ms frame 2.5 s before the edge (outside), a 25 ms one
        // 1 s before it.
        let mut iv = vec![10.0; 300];
        iv[50] = 40.0;
        iv[200] = 25.0;
        let mut f = stats(&iv);
        f.mark_on(300);
        assert_eq!(
            f.hitch_ms(),
            Some(25),
            "only the frames before the edge yet"
        );
        // After the edge: 120 ms at once, then 10 ms frames; a 300 ms frame 2.5 s later is out.
        f.push(120.0);
        for _ in 0..250 {
            f.push(10.0);
        }
        f.push(300.0);
        assert_eq!(f.hitch_ms(), Some(120));
        // An edge with no frame anywhere has no hitch; a session without an edge has none.
        let mut none = FrameStats::new();
        none.mark_on(0);
        assert_eq!(none.hitch_ms(), None);
        assert_eq!(stats(&[10.0; 5]).hitch_ms(), None);
    }

    /// The edge can sit ahead of the frames pushed (the held line): the frames before it still
    /// count once they settle, and the hitch freezes when the window after the edge is full.
    #[test]
    fn an_edge_ahead_of_the_settled_frames() {
        let mut f = stats(&[10.0; 100]);
        f.mark_on(105);
        for _ in 0..5 {
            f.push(10.0);
        }
        f.push(80.0); // the first frame at the edge
        for _ in 0..200 {
            f.push(10.0);
        }
        assert_eq!(f.hitch_ms(), Some(80));
        // Long after the window, a worse frame changes nothing.
        f.push(500.0);
        assert_eq!(f.hitch_ms(), Some(80));
        // A later edge does not move the first.
        f.mark_on(250);
        assert_eq!(f.hitch_ms(), Some(80));
    }

    #[test]
    fn csv_rows_skip_the_header_and_the_cap_marker() {
        let csv = format!(
            "{CSV_HEADER}\n1,8.33,0.00,1.00,2.00\n2,16.67,0.00,1.00,2.00\n{}\n",
            cap_marker(HUD_CSV_CAP, 2)
        );
        let rows: Vec<(u64, f64)> = csv_rows(&csv).collect();
        assert_eq!(rows, vec![(1, 8.33), (2, 16.67)]);
        assert!(cap_marker(10, 2).starts_with("--- wintomac: hud.csv capped at 10 bytes"));
        assert_eq!(HudParser::percentiles_of_csv(&csv), Some((16_670, 16_670)));
    }
}
