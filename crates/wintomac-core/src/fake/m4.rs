//! FakeCore's M4 scenarios (contracts C11): `WINTOMAC_FAKE_SCENARIO=m4` and `m4-readonly`.
//!
//! **`m4`** holds every M4 fixture that can coexist with the default world, with just enough data
//! for the UI's shape snapshots (WP-4.8 asks Core for more through contract-changes):
//! - Fallout Shelter's Play emits one `FallbackAdvanced` (DXMT → DXVK, attempt 1), then plays on
//!   the learned order: its chain starts with DXVK at the `Learned` layer afterwards;
//! - a "Needs attention" game whose chain was exhausted ([`AttentionView`]);
//! - three Steam library folders, one disconnected, their free space and the two volumes they
//!   are on;
//! - two pads with real model ids (`054c:0ce6`, `045e:0b13`), one of them a duplicate, with raw
//!   HID knobs, and a scripted `InputEvent` stream in inputtest's slots (`xinput-0`, `dinput-0`);
//! - every session's frame series with the Game Mode edges on → paused → on, its native-feel
//!   settings, and its attempts and measured values in `RunReport`;
//! - Fallout Shelter's stored user layer (`game_overrides_get`), ProtonDB's summary fields on its
//!   hint, and a `pending` live hint for the anti-cheat game;
//! - `doctor`'s shim registration counts;
//! - a game with anti-cheat, a launcher, a stale rating and a `blocks` flag;
//! - the Linux-only title handed to steamac, and a Mac-native title handed to Valve's Steam;
//! - PICS launch variants on Fallout Shelter; `game install-from`'s steps `prefix`, `installer`,
//!   `scan` (every scenario has those);
//! - the "Needs attention" game's learned route to the Steam prefix (`GameDetail.steam_route`,
//!   kickoff §11a decision 3): the page's "The next Play goes through Steam", `game explain`'s
//!   `steam_route=true` and its `runtime.needs_steam_client` at the `Learned` layer.
//!
//! **`m4-readonly`** is the core read-only after a full disk: `Snapshot.notices` carries
//! `coreReadOnly` from the start, and every writing job ends `Interrupted` with `noSpace` without
//! doing anything. It excludes the rest.
//!
//! The default world is unchanged, so the M1–M3 self-tests see what they always saw: every new IPC
//! output field stays unset there (`GameSummary.launcher` included: [`summary`] fills it in `m4`).
//! The one exception is the default library folder's id, which is the product's
//! `LibraryFolder::DEFAULT_ID` (`default`) in every scenario, so `--library default` means the
//! same on both cores. The new commands (`session_frames`, `canary_reports`,
//! `anticheat_hint`, `game_share_result`, `game_open_external`, `controllers_set_raw_hid`,
//! `game_overrides_get`, `open_known_page`) answer in every scenario, and the new CLI-only fields
//! (bench, diagnostics bundle, Steam install and library) are filled in every scenario, because
//! they have no unset value.

use super::data::*;
use super::{FakeState, Scenario};
use crate::api::*;
use crate::jobs::JobManager;
use std::sync::Arc;
use wtm_model::{
    Bitness, Bytes, DriveLetter, DrmKind, GameId, GfxApi, Layer, Millis, Notice, NoticeCode,
    NoticeLevel, Origin, Outcome, OutcomeMetrics, Platform, Rating, RendererId, SessionId,
    SteadyFrames,
};

/// The M4 fields of one game (`GameSummary` D2, `GameDetail` D3), and its scripted Play.
#[derive(Debug, Clone, Default)]
pub(crate) struct M4Game {
    pub(crate) stale: bool,
    pub(crate) anticheat_support: Option<AnticheatSupport>,
    pub(crate) handler: Option<HandlerView>,
    pub(crate) flag_views: Vec<FlagView>,
    pub(crate) staleness: Option<StalenessView>,
    pub(crate) attention: Option<AttentionView>,
    pub(crate) learned: Option<LearnedView>,
    pub(crate) launch_variants: Vec<LaunchVariantView>,
    /// `ScanView.anticheat` (the detected anti-cheat's name).
    pub(crate) anticheat: Option<String>,
    /// The next Play fails on `.0` and switches to `.1` (one `FallbackAdvanced`).
    pub(crate) fallback: Option<(RendererId, RendererId)>,
    /// `game explain`/`plan` values beyond the default world's, under E9's keys.
    pub(crate) explain: Vec<ExplainedValue>,
    /// A learned route to the Steam prefix is recorded (`GameDetail.steam_route`).
    pub(crate) steam_route: bool,
}

/// The reason of the scripted switch (`learned::after_attempt`'s toast).
pub(crate) const FALLBACK_REASON: &str = "DXMT failed to start; switched to DXVK";

/// The exhausted game (`m4`).
pub(crate) const EXHAUSTED: u32 = 3_000_003;
/// The game with anti-cheat, a launcher, a stale rating and a `blocks` flag (`m4`).
pub(crate) const ANTICHEAT: u32 = 3_000_004;
/// The Mac-native title (`m4`).
pub(crate) const MAC_NATIVE: u32 = 3_000_005;

/// The summary with its M4 fields: in the `m4` scenario (`on`), the scan's launcher (D2) for
/// every game, and `m`'s fields.
pub(crate) fn summary(g: &FakeGame, on: bool, m: Option<&M4Game>) -> GameSummary {
    let mut s = g.summary();
    if on {
        s.launcher = g.launcher.clone();
    }
    if let Some(m) = m {
        s.stale = m.stale;
        s.anticheat_support = m.anticheat_support;
        s.handler = m.handler.clone();
    }
    s
}

/// The page's M4 fields.
pub(crate) fn detail(mut d: GameDetail, m: Option<&M4Game>) -> GameDetail {
    if let Some(m) = m {
        d.flag_views = m.flag_views.clone();
        d.staleness = m.staleness.clone();
        d.attention = m.attention.clone();
        d.learned = m.learned.clone();
        d.launch_variants = m.launch_variants.clone();
        d.steam_route = m.steam_route;
        if let Some(scan) = &mut d.scan {
            scan.anticheat = m.anticheat.clone();
        }
    }
    d
}

/// The "Why?" values with the M4 ones (E9): `learned.renderer` and `learned.state` after
/// `graphics.chain` once anything is learned (`trusted` after the scripted win,
/// `needs_attention` for the exhausted chain), as the product orders them, then the game's extra
/// values.
pub(crate) fn explained(mut v: Vec<ExplainedValue>, m: Option<&M4Game>) -> Vec<ExplainedValue> {
    let Some(m) = m else { return v };
    let learned = |key: &str, value: &str| ExplainedValue {
        key: key.into(),
        value: value.into(),
        layer: Layer::Learned,
        origin: Origin::new("learned", "d3d11"),
    };
    let rows = match (&m.learned, &m.attention) {
        (Some(l), _) => vec![
            learned("learned.renderer", l.renderer.as_str()),
            learned("learned.state", "trusted"),
        ],
        (None, Some(_)) => vec![learned("learned.state", "needs_attention")],
        (None, None) => Vec::new(),
    };
    let at = v
        .iter()
        .position(|x| x.key == "graphics.chain")
        .map_or(v.len(), |i| i + 1);
    v.splice(at..at, rows);
    v.extend(m.explain.iter().cloned());
    v
}

/// Plays `scenario`'s M4 part onto the default world (and the job manager, for `m4-readonly`).
pub(crate) fn apply(scenario: Scenario, st: &mut FakeState, jobs: &JobManager) {
    match scenario {
        Scenario::M4 => m4(st),
        Scenario::M4ReadOnly => {
            jobs.set_read_only(Arc::new(|| true));
            jobs.raise(Notice {
                level: NoticeLevel::Error,
                code: NoticeCode::CoreReadOnly,
                message: crate::jobs::read_only_error().message,
            });
        }
        _ => {}
    }
}

fn m4(st: &mut FakeState) {
    st.m4_sessions = true;
    let shelter = GameId::steam(588_430);
    let recipe = Layer::Recipe {
        id: "588430".into(),
        rev: "3".into(),
    };
    let row = |key: &str, value: &str, layer: &Layer, origin: Origin| ExplainedValue {
        key: key.into(),
        value: value.into(),
        layer: layer.clone(),
        origin,
    };
    let in_recipe = |key: &str| Origin::new("recipes/steam/588430.toml", key);
    st.m4.insert(
        shelter,
        M4Game {
            fallback: Some((rid("dxmt-0.80"), rid("dxvk-macos-1.10.3"))),
            explain: vec![
                row(
                    "runtime.needs_steam_client",
                    "true",
                    &recipe,
                    in_recipe("runtime.needs_steam_client"),
                ),
                row(
                    "input.cursor_clipping",
                    "true",
                    &Layer::User,
                    Origin::new("games/steam-588430/overrides.toml", "input.cursor_clipping"),
                ),
                row(
                    "env.DXMT_CONFIG",
                    "d3d11.preferredMaxFrameRate=60",
                    &recipe,
                    in_recipe("env.DXMT_CONFIG"),
                ),
                row(
                    "env.DXVK_HUD",
                    "(unset)",
                    &recipe,
                    in_recipe("env.DXVK_HUD"),
                ),
                row(
                    "dll_overrides.d3dcompiler_47",
                    "n,b",
                    &recipe,
                    in_recipe("dll_overrides.d3dcompiler_47"),
                ),
                row(
                    "launch.first_window_timeout_s",
                    "120",
                    &recipe,
                    in_recipe("launch.first_window_timeout_s"),
                ),
            ],
            launch_variants: vec![
                LaunchVariantView {
                    index: 0,
                    description: "Play Fallout Shelter".into(),
                    exe: "FalloutShelter.exe".into(),
                    args: String::new(),
                },
                LaunchVariantView {
                    index: 1,
                    description: "Play in windowed mode".into(),
                    exe: "FalloutShelter.exe".into(),
                    args: "-screen-fullscreen 0".into(),
                },
            ],
            ..M4Game::default()
        },
    );
    st.m4.insert(
        GameId::steam(3_000_001),
        M4Game {
            handler: Some(HandlerView {
                kind: HandlerKind::Steamac,
                available: true,
            }),
            ..M4Game::default()
        },
    );
    let exhausted = GameId::steam(EXHAUSTED);
    st.games.push(FakeGame {
        id: exhausted.clone(),
        title: "Fake Exhausted Game".into(),
        state: GameState::NeedsAttention,
        rating: Rating::Bronze,
        chain: Vec::new(),
        drm: DrmKind::None,
        api: GfxApi::D3d11,
        bitness: Bitness::X64,
        engine: Some("unity".into()),
        prefix: steam_prefix(),
        platforms: vec![Platform::Windows],
        flags: Vec::new(),
        launcher: None,
        redists: Vec::new(),
        recipe: None,
    });
    let crash = |code: i32| Outcome::Crash {
        code,
        signature: None,
    };
    st.m4.insert(
        exhausted,
        M4Game {
            attention: Some(AttentionView {
                attempts: vec![
                    AttemptView {
                        renderer: rid("dxmt-0.80"),
                        outcome: crash(-1_073_741_819),
                        at: "2026-11-09T10:00:00Z".into(),
                    },
                    AttemptView {
                        renderer: rid("dxvk-macos-1.10.3"),
                        outcome: crash(-1_073_741_819),
                        at: "2026-11-09T10:00:41Z".into(),
                    },
                    AttemptView {
                        renderer: rid("wined3d-vk"),
                        outcome: Outcome::NoWindow,
                        at: "2026-11-09T10:01:52Z".into(),
                    },
                ],
                rejections: vec!["d3dmetal: not imported".into()],
                last_log: Some(PathRef(format!("fake:session-log/{EXHAUSTED}"))),
            }),
            // DRM-free by its scan, yet in the Steam prefix: its first Play ended `SteamNotReady`
            // in its own prefix, and the loop recorded the route and did not relaunch (kickoff
            // §11a decision 3); every renderer then failed there.
            steam_route: true,
            explain: vec![row(
                "runtime.needs_steam_client",
                "true",
                &Layer::Learned,
                Origin::new("learned", "runtime.needs_steam_client"),
            )],
            ..M4Game::default()
        },
    );
    let ac = GameId::steam(ANTICHEAT);
    st.games.push(FakeGame {
        id: ac.clone(),
        title: "Fake Anti-Cheat Game".into(),
        state: GameState::Installed,
        rating: Rating::Silver,
        chain: vec![(rid("dxmt-0.80"), Layer::Global)],
        drm: DrmKind::Steamworks,
        api: GfxApi::D3d11,
        bitness: Bitness::X64,
        engine: Some("unreal4".into()),
        prefix: steam_prefix(),
        platforms: vec![Platform::Windows],
        flags: vec![flag("anticheat-eac")],
        launcher: Some("ubisoft-connect".into()),
        redists: Vec::new(),
        recipe: None,
    });
    st.m4.insert(
        ac,
        M4Game {
            stale: true,
            anticheat_support: Some(AnticheatSupport::NotSupported),
            anticheat: Some("eac".into()),
            staleness: Some(StalenessView {
                badge: "stale".into(),
                label: "Rated on an older macOS".into(),
                tested_on: Some("macOS 15.4".into()),
            }),
            flag_views: vec![FlagView {
                flag: flag("anticheat-eac"),
                severity: FlagSeverity::Blocks,
                label: "Easy Anti-Cheat".into(),
                explanation: "Its anti-cheat refuses to run under Wine.".into(),
                source: "anticheat-202610".into(),
            }],
            ..M4Game::default()
        },
    );
    let mac = GameId::steam(MAC_NATIVE);
    st.games.push(FakeGame {
        id: mac.clone(),
        title: "Fake Mac-native Game".into(),
        state: GameState::NotInstalled,
        rating: Rating::Untested,
        chain: Vec::new(),
        drm: DrmKind::None,
        api: GfxApi::Vulkan,
        bitness: Bitness::X64,
        engine: None,
        prefix: game_prefix("Fake Mac-native Game"),
        platforms: vec![Platform::MacOs, Platform::Windows],
        flags: Vec::new(),
        launcher: None,
        redists: Vec::new(),
        recipe: None,
    });
    st.m4.insert(
        mac,
        M4Game {
            handler: Some(HandlerView {
                kind: HandlerKind::NativeSteam,
                available: true,
            }),
            ..M4Game::default()
        },
    );
    let letter = |c| DriveLetter::new(c).unwrap_or(DriveLetter::S);
    for f in &mut st.library_folders {
        f.free = Some(Bytes::from_gib(80));
    }
    let mut games = library_folder("lf-2", "/Volumes/Games/SteamLibrary", letter('t'), 3);
    games.free = Some(Bytes::from_gib(412));
    st.library_folders.push(games);
    let mut gone = library_folder("lf-3", "/Volumes/Backup/SteamLibrary", letter('u'), 1);
    gone.connected = false;
    st.library_folders.push(gone);
    st.volumes = vec![
        VolumeView {
            mount: PathRef("fake:volume/Macintosh HD".into()),
            free: Bytes::from_gib(80),
            total: Bytes::from_gib(994),
            data_root: true,
            folders: vec![wtm_model::LibraryFolder::DEFAULT_ID.into()],
        },
        VolumeView {
            mount: PathRef("fake:volume/Games".into()),
            free: Bytes::from_gib(412),
            total: Bytes::from_gib(1_863),
            data_root: false,
            folders: vec!["lf-2".into()],
        },
    ];
    st.pads = vec![
        Pad {
            id: "054c:0ce6".into(),
            name: "DualSense Wireless Controller".into(),
            seen_by_macos: true,
            seen_by_wine: true,
            battery_percent: Some(80),
            duplicate: false,
            raw_hid: Some(true),
        },
        Pad {
            id: "045e:0b13".into(),
            name: "Xbox Wireless Controller".into(),
            seen_by_macos: true,
            seen_by_wine: true,
            battery_percent: None,
            duplicate: true,
            raw_hid: None,
        },
    ];
    st.overrides.insert(
        GameId::steam(588_430),
        UserOverridesView {
            max_fps: Some(60),
            hud: Some(true),
            launch_variant: Some(1),
            ..UserOverridesView::default()
        },
    );
    st.shim_registrations = Some((3, 1));
}

/// ProtonDB's summary fields on a hint (`m4`): the side-car's for Fallout Shelter, and a `pending`
/// live answer for the anti-cheat game.
pub(crate) fn protondb_hint(appid: u32) -> Option<ProtonDbHint> {
    let base = |tier, reports, snapshot: &str| ProtonDbHint {
        appid,
        tier,
        reports,
        snapshot: snapshot.into(),
        source: None,
        confidence: None,
        best_tier: None,
        trending_tier: None,
        oob_rate_milli: None,
        fetched_at: None,
        pending: false,
    };
    match appid {
        588_430 => Some(ProtonDbHint {
            source: Some(HintSource::Sidecar),
            confidence: Some("strong".into()),
            best_tier: Some(Rating::Platinum),
            trending_tier: Some(Rating::Gold),
            oob_rate_milli: Some(640),
            ..base(Rating::Gold, 412, "202610")
        }),
        ANTICHEAT => Some(ProtonDbHint {
            source: Some(HintSource::Live),
            fetched_at: Some("2026-11-09T08:00:00Z".into()),
            pending: true,
            ..base(Rating::Untested, 2, "live")
        }),
        _ => None,
    }
}

/// The native-feel settings of an `m4` session.
pub(crate) fn native_feel() -> NativeFeelView {
    NativeFeelView {
        retina: true,
        log_pixels: 192,
        option_is_alt: true,
        command_is_ctrl: false,
        max_fps: None,
        hud: false,
    }
}

/// What an `m4` session that reached Game Mode measured (A1's values; `RunReport.metrics`).
pub(crate) fn metrics() -> OutcomeMetrics {
    OutcomeMetrics {
        first_window_ms: Some(Millis(1_840)),
        fullscreen_ms: Some(Millis(2_010)),
        frontmost_ms: Some(Millis(1_900)),
        game_mode_on_ms: Some(Millis(2_300)),
        activation_ms: Some(Millis(60)),
        hitch_ms: Some(Millis(34)),
        hud_frames: Some(SERIES_FRAMES),
        steady: Some(SteadyFrames {
            frames: SERIES_FRAMES - STEADY_FROM,
            p50_milli: 8_330,
            p99_milli: 16_670,
        }),
        audio_latency_ms: None,
        overlay: None,
    }
}

/// The attempts of an `m4` session: the failed first renderer when the loop advanced, then the
/// one it ended on.
pub(crate) fn attempts(
    fallback: Option<&(RendererId, RendererId)>,
    renderer: Option<&RendererId>,
    outcome: &Outcome,
) -> Vec<AttemptView> {
    let mut out = Vec::new();
    if let Some((from, _)) = fallback {
        out.push(AttemptView {
            renderer: from.clone(),
            outcome: Outcome::NoWindow,
            at: "2026-11-09T10:00:00Z".into(),
        });
    }
    let last = fallback.map(|(_, to)| to).or(renderer);
    if let Some(r) = last {
        out.push(AttemptView {
            renderer: r.clone(),
            outcome: outcome.clone(),
            at: if fallback.is_some() {
                "2026-11-09T10:00:41Z".into()
            } else {
                "2026-11-09T10:00:00Z".into()
            },
        });
    }
    out
}

/// Frames in a scripted session's HUD log (`session_frames`).
pub(crate) const SERIES_FRAMES: u32 = 660;
/// The first steady frame of an `m4` session (Game Mode on + 1 s).
pub(crate) const STEADY_FROM: u32 = 60;

/// The frame series of a scripted session (`session_frames`): 660 frames at 120 Hz with a slow
/// first frame and the Game Mode pause's hitch, downsampled to at most `max_points` buckets of
/// equal length, each the slowest frame of its bucket (so a hitch stays visible). `steady`: the
/// `m4` sessions reached Game Mode on; `ran`: the session showed a window at all.
pub(crate) fn frame_series(
    session: SessionId,
    steady: bool,
    ran: bool,
    max_points: u32,
) -> FrameSeries {
    let frames = if ran { SERIES_FRAMES } else { 0 };
    let all: Vec<FramePoint> = (0..frames)
        .map(|i| FramePoint {
            t_ms: 1_840 + i * 25 / 3,
            frame_milli: match i {
                0 => 33_340,
                // The Game Mode edge's hitch, just before the steady frames.
                55..=59 => 16_670,
                _ => 8_330,
            },
        })
        .collect();
    let per = all
        .len()
        .div_ceil(usize::try_from(max_points.max(1)).unwrap_or(usize::MAX));
    let points = all
        .chunks(per.max(1))
        .map(|c| FramePoint {
            t_ms: c.first().map_or(0, |p| p.t_ms),
            frame_milli: c.iter().map(|p| p.frame_milli).max().unwrap_or(0),
        })
        .collect();
    FrameSeries {
        session,
        frames,
        steady_from: (steady && ran).then_some(STEADY_FROM),
        points,
    }
}

/// The `InputEvent` stream of `controllers test` in `m4`, in `inputtest.exe`'s vocabulary (WP-4.5):
/// an XInput slot (connect, A, the left stick, the right trigger) and a DirectInput slot (connect,
/// a button, the hat at 90° in thousandths of a degree, then centred). `pad` is the Windows API and
/// slot, never a `Pad.id`.
pub(crate) fn input_stream() -> Vec<InputEvent> {
    [
        ("xinput-0", "connected", 1000),
        ("xinput-0", "a", 1000),
        ("xinput-0", "a", 0),
        ("xinput-0", "left_x", -500),
        ("xinput-0", "right_trigger", 750),
        ("dinput-0", "connected", 1000),
        ("dinput-0", "button_1", 1000),
        ("dinput-0", "button_1", 0),
        ("dinput-0", "pov_0", 90_000),
        ("dinput-0", "pov_0", -1),
    ]
    .into_iter()
    .map(|(pad, control, value_milli)| InputEvent {
        pad: pad.into(),
        control: control.into(),
        value_milli,
    })
    .collect()
}
