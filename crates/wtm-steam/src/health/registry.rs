//! Reading Steam's registry state without starting Wine: Wine's text hives (`user.reg`), and the
//! output of `reg query` when the server is up (ARCHITECTURE §12.2 step 12, §7.4 step 4).
//!
//! `user.reg` is what the wineserver last saved; it lags the live registry while the server runs
//! (Wine saves periodically and at exit). So readiness (`ActiveUser != 0`) is read with
//! `reg query` while the client runs, and from `user.reg` only for a stopped prefix.

/// `HKCU\Software\Valve\Steam\ActiveProcess`, relative to `user.reg`'s root.
pub const ACTIVE_PROCESS_KEY: &str = "Software\\Valve\\Steam\\ActiveProcess";

/// What `ActiveProcess` holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActiveProcess {
    /// The signed-in account id; 0 while nobody is logged on.
    pub active_user: Option<u32>,
    /// Steam's Windows pid (0 after a clean exit).
    pub pid: Option<u32>,
}

impl ActiveProcess {
    /// Steam's readiness gate (§7.4 step 4).
    pub fn logged_on(&self) -> bool {
        self.active_user.is_some_and(|u| u != 0)
    }
}

/// A key name as Wine writes it in a hive section header (`\\` doubled) → plain, lowercased.
fn header_key(raw: &str) -> String {
    raw.replace("\\\\", "\\").to_ascii_lowercase()
}

/// The `dword` values of `key` in a Wine text hive.
pub fn hive_dwords(text: &str, key: &str) -> Vec<(String, u32)> {
    let want = key.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let l = line.trim_end_matches('\r');
        if let Some(rest) = l.strip_prefix('[') {
            let name = rest.rsplit_once(']').map(|(k, _)| k).unwrap_or(rest);
            inside = header_key(name) == want;
            continue;
        }
        if !inside || !l.starts_with('"') {
            continue;
        }
        let Some((name, value)) = l[1..].split_once("\"=") else {
            continue;
        };
        if let Some(hex) = value.strip_prefix("dword:")
            && let Ok(v) = u32::from_str_radix(hex.trim(), 16)
        {
            out.push((name.to_owned(), v));
        }
    }
    out
}

/// `ActiveProcess` from `user.reg`'s text.
pub fn active_process_from_hive(user_reg: &str) -> ActiveProcess {
    let mut a = ActiveProcess::default();
    for (name, v) in hive_dwords(user_reg, ACTIVE_PROCESS_KEY) {
        match name.to_ascii_lowercase().as_str() {
            "activeuser" => a.active_user = Some(v),
            "pid" => a.pid = Some(v),
            _ => {}
        }
    }
    a
}

/// One value from `reg query <key> /v <name>` output (`    ActiveUser    REG_DWORD    0x1234`).
pub fn reg_query_dword(output: &str, name: &str) -> Option<u32> {
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let (Some(n), Some(ty), Some(v)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if !n.eq_ignore_ascii_case(name) || !ty.eq_ignore_ascii_case("REG_DWORD") {
            continue;
        }
        let v = v.trim();
        return match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => v.parse().ok(),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As WP-0R.4's provisioned prefix saved it (nobody logged in).
    const USER_REG: &str = "WINE REGISTRY Version 2\n;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000\n\n#arch=win64\n\n\
        [Software\\\\Valve\\\\Steam] 1793590622\n\"ActiveUser\"=dword:00000099\n\n\
        [Software\\\\Valve\\\\Steam\\\\ActiveProcess] 1793590622\n#time=1dd6a7b6ca5c068\n\
        \"ActiveUser\"=dword:00000000\n\"pid\"=dword:000001e4\n\
        \"SteamClientDll\"=\"C:\\\\Program Files (x86)\\\\Steam\\\\steamclient.dll\"\n\n\
        [Software\\\\Valve\\\\Steamsteamglobal] 1793590623\n\"ActiveUser\"=dword:00000001\n";

    #[test]
    fn client_health_reads_active_process_from_user_reg() {
        let a = active_process_from_hive(USER_REG);
        assert_eq!(a.active_user, Some(0));
        assert_eq!(a.pid, Some(0x1e4));
        assert!(!a.logged_on());
        let on = USER_REG.replace(
            "\"ActiveUser\"=dword:00000000",
            "\"ActiveUser\"=dword:0a1b2c3d",
        );
        let a = active_process_from_hive(&on);
        assert_eq!(a.active_user, Some(0x0a1b_2c3d));
        assert!(a.logged_on());
        assert_eq!(active_process_from_hive("").active_user, None);
        // Section names are case-insensitive, as in Wine.
        let lower = USER_REG.replace("ActiveProcess]", "activeprocess]");
        assert_eq!(active_process_from_hive(&lower).pid, Some(0x1e4));
    }

    #[test]
    fn client_health_parses_reg_query_output() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\\ActiveProcess\r\n    ActiveUser    REG_DWORD    0x2c3d\r\n\r\n";
        assert_eq!(reg_query_dword(out, "ActiveUser"), Some(0x2c3d));
        assert_eq!(reg_query_dword(out, "activeuser"), Some(0x2c3d));
        assert_eq!(reg_query_dword(out, "pid"), None);
        assert_eq!(
            reg_query_dword("    ActiveUser    REG_SZ    0x1", "ActiveUser"),
            None
        );
        assert_eq!(
            reg_query_dword("    ActiveUser    REG_DWORD    17", "ActiveUser"),
            Some(17)
        );
    }
}
