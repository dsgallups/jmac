//! `wintomac steam qr-probe | signin | signout | status | library | install | uninstall | verify |
//! adopt | open | scan | client …`. Never automates a login (hard rule 1); prints no token or
//! account name.
//!
//! Owner: WP-3.1 (Team Steam) in M3, after WP-1.8a and WP-1.8b (`steam client …`); WP-4.6 in M4
//! (`install --library`, the library's `class`/`launcher`, `open`; contracts E4–E6). Keys:
//! `docs/design/interfaces/cli.md` "steam".
//!
//! `steam signin` draws the QR code in the terminal (stderr) from the core's
//! `SteamEvent::QrChallenge` SVG, redrawing it when Steam rotates it; stdout keeps the frozen
//! keys only.

use super::{CmdResult, Done, abs_path, count, job_result, ms, print_scan};
use crate::cli::{SteamClientArgs, SteamCmd};
use crate::output::Report;
use std::io::Write as _;
use std::sync::Arc;
use wintomac_core::CoreApi;
use wintomac_core::api::{
    AppInstallState, ClientRestart, ComparedApp, InstallOptions, STEAM_CLIENT_RESTART_HINT,
    SteamClientOptions, SteamLibraryQuery, SteamListComparison, SteamStatus,
};
use wintomac_core::model::{CoreEvent, GameId, SteamEvent};

/// The dark modules of a sign-in QR SVG. The shape is `wtm_steam::auth::qr`'s (a `viewBox` of
/// N×N modules, quiet zone included, and one `M{x} {y}h1v1h-1z` per dark module); this parser
/// changes with it.
fn qr_modules(svg: &str) -> Option<Vec<Vec<bool>>> {
    let vb = svg.split("viewBox=\"0 0 ").nth(1)?;
    let n: usize = vb.split(' ').next()?.parse().ok()?;
    if n == 0 || n > 400 {
        return None;
    }
    let d = svg.split(" d=\"").nth(1)?.split('"').next()?;
    let mut grid = vec![vec![false; n]; n];
    for cell in d.split('M').filter(|c| !c.is_empty()) {
        let (x, y) = cell.strip_suffix("h1v1h-1z")?.split_once(' ')?;
        let (x, y): (usize, usize) = (x.parse().ok()?, y.parse().ok()?);
        *grid.get_mut(y)?.get_mut(x)? = true;
    }
    Some(grid)
}

/// The QR code as terminal text: two module rows per line with half blocks, black on white
/// (ANSI colours, so it scans on a dark terminal too).
fn qr_text(svg: &str) -> Option<String> {
    let g = qr_modules(svg)?;
    let mut out = String::new();
    for pair in g.chunks(2) {
        out.push_str("\x1b[30;47m");
        for x in 0..pair[0].len() {
            let top = pair[0][x];
            let bottom = pair.get(1).is_some_and(|r| r[x]);
            out.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push_str("\x1b[0m\n");
    }
    Some(out)
}

/// Draws each QR code the core announces during `steam signin`.
fn print_qr(e: CoreEvent) {
    let text = match e {
        CoreEvent::Steam(SteamEvent::QrChallenge { svg, .. }) => match qr_text(&svg) {
            Some(q) => format!(
                "Scan this QR code with the Steam Mobile app (Steam Guard → scan a QR code):\n{q}"
            ),
            None => return,
        },
        CoreEvent::Steam(SteamEvent::QrRotated) => "The QR code changed:".to_owned(),
        _ => return,
    };
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn status(r: &mut Report, s: &SteamStatus) {
    r.kv("signed_in", s.signed_in)
        .opt("persona", s.persona.clone())
        .kv("keychain_service", s.keychain_service.as_str())
        .kv("client_state", s.client_state.key())
        .kv("downloader", s.downloader.key())
        .kv("library_folders", s.library_folders);
    for a in &s.apps {
        r.kv(format!("app_{}", a.appid), a.state.key());
        // Decision 28: the folder that holds its only copy while its disk is not connected, and
        // the folders holding a copy that does not play (one line, comma-separated: a key is
        // printed once).
        r.opt(format!("away_{}", a.appid), a.away.as_deref());
        if !a.extra.is_empty() {
            r.kv(format!("extra_{}", a.appid), a.extra.join(","));
        }
    }
}

/// `only_<list>[i].appid`, `.title` and, when the client knows it, `.type`.
fn compared(r: &mut Report, list: &str, apps: &[ComparedApp]) {
    r.kv(format!("only_{list}"), count(apps.len()));
    for (i, a) in apps.iter().enumerate() {
        r.kv(format!("only_{list}[{i}].appid"), a.appid)
            .kv(format!("only_{list}[{i}].title"), a.title.as_str())
            .opt(format!("only_{list}[{i}].type"), a.kind.clone());
    }
}

/// The keys of `steam library --compare-client`.
fn comparison(r: &mut Report, c: &SteamListComparison) {
    r.kv("ours_count", c.ours)
        .opt("wide_count", c.wide)
        .opt("client_count", c.client);
    compared(r, "wide", &c.only_wide);
    compared(r, "client", &c.only_client);
    compared(r, "ours", &c.only_ours);
    for (kind, n) in &c.client_kinds {
        let kind = if kind.is_empty() { "unknown" } else { kind };
        r.kv(format!("client_other.{kind}"), *n);
    }
}

async fn client(a: SteamClientArgs, core: &dyn CoreApi) -> CmdResult {
    let action = a.action.into();
    let v = core
        .steam_client(
            action,
            SteamClientOptions {
                timeout_s: a.timeout,
                pin: a.pin,
                scratch: a.scratch,
                show: a.show,
            },
        )
        .await?;
    let mut r = Report::new();
    r.kv("action", action.key())
        .kv("client_state", v.client_state.key())
        .opt("prefix", v.prefix.as_ref().map(|p| p.to_string()))
        .opt("build", v.build)
        .kv("scratch", v.scratch)
        .opt("elapsed_ms", v.elapsed.map(ms));
    Ok(Done::ok(r))
}

pub(crate) async fn run(c: SteamCmd, core: &dyn CoreApi) -> CmdResult {
    let mut r = Report::new();
    match c {
        SteamCmd::QrProbe => {
            let p = core.steam_qr_probe().await?;
            r.kv("challenge_url_host", p.challenge_url_host.as_str())
                .kv("expires_in_s", p.expires_in_s);
        }
        SteamCmd::Signin { timeout } => {
            // The CLI is the core's only client here; its "UI" for the QR code is stderr.
            let _ = core.listen(Arc::new(print_qr)).await;
            let s = core.steam_signin_wait(timeout).await?;
            status(&mut r, &s);
        }
        SteamCmd::Signout {
            delete_client_prefix,
        } => {
            core.steam_signout(delete_client_prefix).await?;
            r.kv("signed_in", false)
                .kv("client_prefix_deleted", delete_client_prefix);
            // How to remove this Mac on Steam's side too (§12.2 step 13).
            return Ok(Done::with_code(r, 0, wintomac_core::api::STEAM_REVOKE_HINT));
        }
        SteamCmd::Status => {
            let s = core.steam_status().await?;
            status(&mut r, &s);
        }
        SteamCmd::Library {
            refresh,
            count: only_count,
            filter,
            compare_client,
        } => {
            if refresh {
                job_result!(core, core.steam_library_refresh(), SteamLibrary);
                r.kv("refreshed", true);
            }
            let lib = core
                .steam_library(SteamLibraryQuery {
                    filter: filter.map(Into::into),
                    compare_client,
                })
                .await?;
            if let Some(f) = filter {
                r.kv("filter", wintomac_core::api::SteamFilter::from(f).key());
            }
            r.kv("count", count(lib.apps.len()));
            if let Some(c) = &lib.compare {
                comparison(&mut r, c);
            }
            if !only_count {
                for (i, a) in lib.apps.iter().enumerate() {
                    r.kv(format!("app[{i}].appid"), a.appid)
                        .kv(format!("app[{i}].title"), a.title.as_str())
                        .kv(format!("app[{i}].state"), a.state.key())
                        .kv(
                            format!("app[{i}].platforms"),
                            a.platforms
                                .iter()
                                .map(|p| p.as_str())
                                .collect::<Vec<_>>()
                                .join(","),
                        )
                        .opt(format!("app[{i}].class"), a.class.map(|c| c.as_str()))
                        .opt(format!("app[{i}].launcher"), a.launcher.clone());
                }
            }
        }
        SteamCmd::Install {
            appid,
            downloader,
            dlc,
            language,
            branch,
            library,
        } => {
            let o = InstallOptions {
                downloader: downloader.map(Into::into),
                dlc: dlc.map(|d| d.0),
                language,
                branch,
                library,
            };
            let x = job_result!(core, core.steam_install(appid, o), SteamInstall);
            r.kv("appid", x.appid)
                .kv(format!("app_{}", x.appid), x.state.key())
                .kv("downloader", x.downloader.key())
                .kv("downloaded_bytes", x.downloaded.0)
                .kv("elapsed_ms", ms(x.elapsed))
                .kv("client_restart", x.client_restart.key())
                .kv("library", x.library.as_str());
            if x.client_restart == ClientRestart::Needed {
                return Ok(Done::with_code(r, 0, STEAM_CLIENT_RESTART_HINT));
            }
        }
        SteamCmd::Uninstall {
            appid,
            delete_files,
            library,
        } => {
            let x = match &library {
                Some(folder) => job_result!(
                    core,
                    core.steam_uninstall_copy(appid, folder.clone(), delete_files),
                    SteamUninstall
                ),
                None => job_result!(
                    core,
                    core.steam_uninstall(appid, delete_files),
                    SteamUninstall
                ),
            };
            // Another copy plays now (decision 28): the title stays installed, from `library=`.
            let state = match x.library {
                Some(_) => AppInstallState::Installed,
                None => AppInstallState::Absent,
            };
            r.kv("appid", x.appid)
                .kv(format!("app_{}", x.appid), state.key())
                .kv("deleted_files", x.deleted_files)
                .opt("removed_from", library.as_deref())
                .opt("library", x.library.as_deref());
        }
        SteamCmd::Verify { appid } => {
            let x = job_result!(core, core.steam_verify(appid), SteamVerify);
            r.kv("appid", x.appid)
                .kv("bad_chunks", x.bad_chunks)
                .kv("refetched_bytes", x.refetched.0);
        }
        SteamCmd::Adopt { dir } => {
            let x = job_result!(core, core.steam_adopt(abs_path(&dir)?), SteamAdopt);
            r.kv("library_folder", x.library_folder.as_str())
                .kv("adopted", count(x.apps.len()));
            for (i, a) in x.apps.iter().enumerate() {
                r.kv(format!("app[{i}]"), *a);
            }
        }
        SteamCmd::Open { appid } => {
            let h = core.game_open_external(GameId::steam(appid)).await?;
            r.kv("appid", appid)
                .kv("handler", h.handler.key())
                .kv("action", h.action.key())
                .kv("launched", h.launched);
            return Ok(Done::ok_if(r, h.launched));
        }
        SteamCmd::Scan {
            appid,
            manifest_only,
        } => {
            let s = core.steam_scan(appid, manifest_only).await?;
            r.kv("appid", appid);
            print_scan(&mut r, &s);
        }
        SteamCmd::Client(a) => return client(a, core).await,
    }
    Ok(Done::ok(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_qr_text_draws_the_svg_modules() {
        // 3×3 modules: a diagonal.
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 3 3\" shape-rendering=\"crispEdges\" data-wintomac-qr=\"1\"><rect width=\"3\" height=\"3\" fill=\"#fff\"/><path fill=\"#000\" d=\"M0 0h1v1h-1zM1 1h1v1h-1zM2 2h1v1h-1z\"/></svg>";
        let g = qr_modules(svg).unwrap();
        assert_eq!(
            g,
            vec![
                vec![true, false, false],
                vec![false, true, false],
                vec![false, false, true]
            ]
        );
        let t = qr_text(svg).unwrap();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "\x1b[30;47m▀▄ \x1b[0m");
        assert_eq!(lines[1], "\x1b[30;47m  ▀\x1b[0m");
        assert!(qr_text("<svg/>").is_none());
        assert!(
            qr_text(&svg.replace("M2 2", "M9 9")).is_none(),
            "out of range"
        );
    }
}
