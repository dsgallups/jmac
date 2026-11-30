//! Steam Cloud (ARCHITECTURE §12.3): Cloud syncs only through a running client, so each title
//! gets a [`CloudPolicy`]:
//!
//! - **`ViaApi`**: a Steamworks title spawned directly in the Steam prefix syncs through the
//!   running client when it calls `ISteamRemoteStorage`. This is `catalog/steam.toml`
//!   `[cloud] default`, the M2 verdict on a direct spawn (WP-2.3 records it; until then the
//!   catalog's `via-api` stands, [I]).
//! - **`ViaApplaunch`**: a title whose recipe asks for `steam.launch = "applaunch"` (a
//!   launcher-heavy title, §12.2 step 10): the client starts it and syncs before and after; Game
//!   Mode identity is lost in that mode. An Auto-Cloud title (PICS `ufs` save-file rules) does
//!   **not** get it by itself: the M2 sitting measured AutoCloud uploading after a direct spawn
//!   while the client ran (ATTENDED_QUEUE row 40, D1), so it keeps the direct spawn and its Dock
//!   identity (M4 WP-4.6 task 9; ARCHITECTURE §12.3).
//! - **`NotSynced`**: a DRM-free title in its own prefix. If PICS shows Cloud support, the game
//!   page says "Saves are not synced with Steam Cloud", and the first launch asks before local
//!   saves can diverge from Cloud saves.
//!
//! The planner states the policy of a plan (`wtm_plan::cloud_policy`, from the launch mode); this
//! module is the rule the facts feed (the install record keeps [`CloudFacts`] from PICS) and the
//! words the UI shows.

use crate::pics::AppInfo;
use serde::{Deserialize, Serialize};
use wtm_model::{CloudPolicy, SteamLaunch};

/// What PICS says about a title's Cloud use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudFacts {
    /// `ufs` has a quota, a file count or save-file rules.
    pub enabled: bool,
    /// `ufs` has save-file rules (Auto-Cloud).
    pub auto_cloud: bool,
}

impl CloudFacts {
    pub fn from_info(info: &AppInfo) -> CloudFacts {
        CloudFacts {
            enabled: info.cloud || info.auto_cloud,
            auto_cloud: info.auto_cloud,
        }
    }
}

/// Where a title runs, as far as Cloud is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// The Steam prefix, with the client (Steamworks, SteamStub).
    SteamPrefix,
    /// Its own prefix (DRM-free).
    OwnPrefix,
}

/// The launch mode of a title in the Steam prefix: `-applaunch` only when its recipe asks for it
/// (`steam.launch = "applaunch"`); a direct spawn otherwise, Auto-Cloud titles included, since
/// AutoCloud syncs at the end of a direct spawn while the client runs (row 40, D1). `facts` does
/// not change the answer; it stays in the signature so a later measurement that needs it (an
/// Auto-Cloud title that does not sync) changes only this function.
pub fn launch_mode(_facts: CloudFacts, recipe_applaunch: bool) -> SteamLaunch {
    if recipe_applaunch {
        SteamLaunch::Applaunch
    } else {
        SteamLaunch::Direct
    }
}

/// The policy of a title (§12.3). `direct` is the catalog's verdict on a direct spawn
/// (`steam.toml` `[cloud] default`); `launch` the mode the title starts in.
pub fn policy(placement: Placement, launch: SteamLaunch, direct: CloudPolicy) -> CloudPolicy {
    match (placement, launch) {
        (Placement::OwnPrefix, _) => CloudPolicy::NotSynced,
        (Placement::SteamPrefix, SteamLaunch::Applaunch) => CloudPolicy::ViaApplaunch,
        // M2 may find that a direct spawn does not sync: the catalog then says so.
        (Placement::SteamPrefix, SteamLaunch::Direct) => direct,
    }
}

/// The game page's note for `policy`, if any.
pub fn note(policy: CloudPolicy, facts: CloudFacts) -> Option<&'static str> {
    match policy {
        CloudPolicy::NotSynced if facts.enabled => Some(NOT_SYNCED_NOTE),
        CloudPolicy::NotSynced => None,
        CloudPolicy::ViaApi => None,
        CloudPolicy::ViaApplaunch => Some(APPLAUNCH_NOTE),
    }
}

/// "Saves are not synced with Steam Cloud" (§12.3).
pub const NOT_SYNCED_NOTE: &str = "Saves are not synced with Steam Cloud.";
/// A title whose recipe starts it through the client (`-applaunch`, recipe-only since M4).
pub const APPLAUNCH_NOTE: &str = "This game's recipe has Steam start it (-applaunch), so it \
     runs without its own Dock name and icon, and macOS Game Mode may not see it.";

/// Whether the first launch asks before local saves can diverge from Cloud saves: a title that
/// uses Cloud but is not synced, before its first session.
pub fn ask_before_first_launch(policy: CloudPolicy, facts: CloudFacts, had_session: bool) -> bool {
    policy == CloudPolicy::NotSynced && facts.enabled && !had_session
}

/// The first-launch question (§12.3).
pub const FIRST_LAUNCH_QUESTION: &str = "This game keeps its saves in Steam Cloud, but jmac \
     runs it without Steam, so saves made here stay on this Mac and are not synced. Play anyway?";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdf::parse_text;

    fn facts(ufs: &str) -> CloudFacts {
        let text = format!("\"appinfo\" {{ \"appid\" \"10\" {ufs} }}");
        CloudFacts::from_info(&AppInfo::from_vdf(10, &parse_text(&text).unwrap()).unwrap())
    }

    #[test]
    fn cloud_facts_come_from_pics_ufs() {
        assert_eq!(facts(""), CloudFacts::default());
        assert_eq!(
            facts("\"ufs\" { \"quota\" \"0\" \"maxnumfiles\" \"0\" }"),
            CloudFacts::default()
        );
        let api = facts("\"ufs\" { \"quota\" \"1000000\" \"maxnumfiles\" \"100\" }");
        assert_eq!(
            api,
            CloudFacts {
                enabled: true,
                auto_cloud: false
            }
        );
        let auto = facts(
            "\"ufs\" { \"savefiles\" { \"0\" { \"root\" \"WinMyDocuments\" \"path\" \"x\" } } }",
        );
        assert_eq!(
            auto,
            CloudFacts {
                enabled: true,
                auto_cloud: true
            }
        );
    }

    #[test]
    fn cloud_policy_follows_placement_launch_and_the_catalog_verdict() {
        let api = CloudFacts {
            enabled: true,
            auto_cloud: false,
        };
        let auto = CloudFacts {
            enabled: true,
            auto_cloud: true,
        };
        // Auto-Cloud keeps the direct spawn (row 40, D1); `-applaunch` is the recipe's alone.
        assert_eq!(launch_mode(api, false), SteamLaunch::Direct);
        assert_eq!(launch_mode(auto, false), SteamLaunch::Direct);
        assert_eq!(
            launch_mode(CloudFacts::default(), false),
            SteamLaunch::Direct
        );
        assert_eq!(launch_mode(api, true), SteamLaunch::Applaunch);
        assert_eq!(launch_mode(auto, true), SteamLaunch::Applaunch);
        for direct in [CloudPolicy::ViaApi, CloudPolicy::ViaApplaunch] {
            assert_eq!(
                policy(Placement::SteamPrefix, SteamLaunch::Direct, direct),
                direct
            );
        }
        assert_eq!(
            policy(
                Placement::SteamPrefix,
                SteamLaunch::Applaunch,
                CloudPolicy::ViaApi
            ),
            CloudPolicy::ViaApplaunch
        );
        for launch in [SteamLaunch::Direct, SteamLaunch::Applaunch] {
            assert_eq!(
                policy(Placement::OwnPrefix, launch, CloudPolicy::ViaApi),
                CloudPolicy::NotSynced
            );
        }
    }

    #[test]
    fn cloud_warning_and_first_launch_question_only_for_unsynced_cloud_titles() {
        let none = CloudFacts::default();
        let api = CloudFacts {
            enabled: true,
            auto_cloud: false,
        };
        let auto = CloudFacts {
            enabled: true,
            auto_cloud: true,
        };
        assert_eq!(note(CloudPolicy::NotSynced, api), Some(NOT_SYNCED_NOTE));
        assert_eq!(note(CloudPolicy::NotSynced, none), None);
        assert_eq!(note(CloudPolicy::ViaApi, api), None);
        // A direct spawn syncs Auto-Cloud saves too: no warning.
        assert_eq!(note(CloudPolicy::ViaApi, auto), None);
        assert_eq!(note(CloudPolicy::ViaApplaunch, auto), Some(APPLAUNCH_NOTE));
        assert_eq!(note(CloudPolicy::ViaApplaunch, none), Some(APPLAUNCH_NOTE));
        assert!(APPLAUNCH_NOTE.contains("recipe") && APPLAUNCH_NOTE.contains("-applaunch"));
        assert!(ask_before_first_launch(CloudPolicy::NotSynced, api, false));
        assert!(!ask_before_first_launch(CloudPolicy::NotSynced, api, true));
        assert!(!ask_before_first_launch(
            CloudPolicy::NotSynced,
            none,
            false
        ));
        assert!(!ask_before_first_launch(CloudPolicy::ViaApi, api, false));
        assert!(!ask_before_first_launch(
            CloudPolicy::ViaApplaunch,
            auto,
            false
        ));
    }
}
