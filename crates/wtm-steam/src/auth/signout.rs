//! Sign-out (ARCHITECTURE §12.2 step 13): what wintomac holds for the signed-in account goes;
//! game files never do.
//!
//! Removed: both Keychain items (the refresh token and the login name a CM logon sends, §12.1),
//! the account's folder `steam/accounts/<acct8>/` (DepotDownloader's `dd-home` with its
//! `account.config` and `username`, steamroom's per-depot state, the owned-games cache) and
//! `steam/account.json`. Kept: `steam/library/` (the games), `steam/installs/` (their install
//! records), the Steam prefix unless the user asks (the core offers to stop and delete it, with
//! the client host), and everything outside `steam/`. The device stays authorised on Steam's
//! side until the user removes it ([`REVOKE_HINT`]).

use super::{login_name_key, off_thread, token_key};
use std::path::Path;
use std::sync::Arc;
use wtm_model::{CoreError, SecretStore, SteamId};

/// What the user does to revoke this Mac on Steam's side (wintomac cannot).
pub const REVOKE_HINT: &str = "To remove this Mac from your Steam account too, open the Steam \
     Mobile app → Steam Guard → Authorized devices, and remove \"jmac\" (\"wintomac\" for a \
     sign-in from before the rename).";

/// What sign-out removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SignoutReport {
    pub account_dir: bool,
    pub account_file: bool,
}

fn remove(path: &Path, dir: bool) -> Result<bool, CoreError> {
    let r = if dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match r {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(
            CoreError::internal(format!("cannot remove {}", path.display()))
                .with_detail(e.to_string()),
        ),
    }
}

/// The files of sign-out under `steam` (`$DATA/steam`): the account's folder and record.
pub fn remove_account_files(steam: &Path, id: &SteamId) -> Result<SignoutReport, CoreError> {
    let account_dir = steam.join("accounts").join(id.acct8());
    let link = std::fs::symlink_metadata(&account_dir).is_ok_and(|m| m.file_type().is_symlink());
    // A link would make `remove_dir_all` delete only the link; that is what we want, but say it.
    if link {
        tracing::warn!(path = %account_dir.display(), "the account folder is a link; removing the link only");
        remove(&account_dir, false)?;
    }
    Ok(SignoutReport {
        account_dir: link || remove(&account_dir, true)?,
        account_file: remove(&steam.join("account.json"), false)?,
    })
}

/// Sign-out's local half: both Keychain items of `id` under `scope` (§12.1), then the files.
/// A Keychain refusal stops it before any file goes, so a retry finds everything as it was.
pub async fn sign_out(
    secrets: Arc<dyn SecretStore>,
    scope: Option<&str>,
    steam: &Path,
    id: &SteamId,
) -> Result<SignoutReport, CoreError> {
    let token = token_key(id, scope);
    let name = login_name_key(id, scope);
    off_thread(move || {
        secrets.delete(&token)?;
        secrets.delete(&name)
    })
    .await?;
    remove_account_files(steam, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ErrorKind, Secret, SecretKey};
    use wtm_testkit::fakes::FakeSecretStore;

    fn id() -> SteamId {
        SteamId::new("76561197960287930").unwrap()
    }

    #[tokio::test]
    async fn signout_removes_the_account_and_its_secrets_and_never_game_files() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("steam");
        let acct = steam.join("accounts").join(id().acct8());
        for p in [
            "dd-home/.local/share/DepotDownloader/account.config",
            "dd-home/username",
            "steamroom/depots/588431.json",
            "library.json",
        ] {
            let f = acct.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"x").unwrap();
        }
        std::fs::write(steam.join("account.json"), b"{}").unwrap();
        let game = steam.join("library/steamapps/common/Fallout Shelter/FalloutShelter.exe");
        std::fs::create_dir_all(game.parent().unwrap()).unwrap();
        std::fs::write(&game, b"MZ").unwrap();
        let acf = steam.join("library/steamapps/appmanifest_588430.acf");
        std::fs::write(&acf, b"\"AppState\" {}").unwrap();
        let record = steam.join("installs/588430.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, b"{}").unwrap();
        let other_account = steam.join("accounts/ffffffff/library.json");
        std::fs::create_dir_all(other_account.parent().unwrap()).unwrap();
        std::fs::write(&other_account, b"[]").unwrap();

        let secrets = Arc::new(FakeSecretStore::new());
        let scope = Some("0123abcd");
        let keep = SecretKey {
            service: "io.github.dsgallups.wintomac.other".into(),
            account: "x".into(),
        };
        for k in [
            token_key(&id(), scope),
            login_name_key(&id(), scope),
            token_key(&id(), None),
            keep.clone(),
        ] {
            secrets.put(&k, &Secret::new("fake".into())).unwrap();
        }
        let r = sign_out(secrets.clone(), scope, &steam, &id())
            .await
            .unwrap();
        assert_eq!(
            r,
            SignoutReport {
                account_dir: true,
                account_file: true
            }
        );
        assert!(!acct.exists());
        assert!(!steam.join("account.json").exists());
        assert!(
            game.is_file() && acf.is_file() && record.is_file(),
            "game files stay"
        );
        assert!(other_account.is_file());
        // Only this root's two items: the production item and other services stay.
        assert_eq!(secrets.get(&token_key(&id(), scope)).unwrap(), None);
        assert_eq!(secrets.get(&login_name_key(&id(), scope)).unwrap(), None);
        assert!(secrets.get(&token_key(&id(), None)).unwrap().is_some());
        assert!(secrets.get(&keep).unwrap().is_some());

        // Idempotent.
        assert_eq!(
            sign_out(secrets.clone(), scope, &steam, &id())
                .await
                .unwrap(),
            SignoutReport::default()
        );
    }

    #[tokio::test]
    async fn signout_refused_by_the_keychain_leaves_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("steam");
        std::fs::create_dir_all(steam.join("accounts").join(id().acct8())).unwrap();
        std::fs::write(steam.join("account.json"), b"{}").unwrap();
        let secrets = Arc::new(FakeSecretStore::new());
        secrets.deny_access(true);
        let e = sign_out(secrets, None, &steam, &id()).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::NeedsUserAction);
        assert!(steam.join("account.json").is_file());
        assert!(steam.join("accounts").join(id().acct8()).is_dir());
        assert!(REVOKE_HINT.contains("Authorized devices"));
    }

    #[test]
    fn signout_account_folder_link_is_removed_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("steam");
        let target = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), b"!").unwrap();
        std::fs::create_dir_all(steam.join("accounts")).unwrap();
        std::os::unix::fs::symlink(&target, steam.join("accounts").join(id().acct8())).unwrap();
        let r = remove_account_files(&steam, &id()).unwrap();
        assert!(r.account_dir);
        assert!(target.join("keep").is_file());
    }
}
