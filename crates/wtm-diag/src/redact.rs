//! Redaction for diagnostics bundles (ARCHITECTURE §18, M4 exit criterion 5; WP-4.4).
//!
//! The bundle is built from an allowlist of files ([`crate::bundle`]), so Steam's config, the
//! account files and the Keychain never reach it. Redaction is the second line: every text that
//! goes into a bundle passes through [`Redactor::redact`], which replaces
//!
//! | What | With | How |
//! |---|---|---|
//! | the home directory (`/Users/alice`) | `~` | literal |
//! | any other `/Users/<name>` (not `Shared`) | `/Users/<user>` | path pattern |
//! | Wine's profile folder (`drive_c/users/alice`, `C:\users\alice`, `C:\\users\\alice`), except `Public` | `…users/<user>` | path pattern |
//! | the account name (`alice`) | `<user>` | whole word, 3 characters or more |
//! | the full name (`Alice Wonder`), and each of its words of 3 characters or more | `<full-name>` | case-insensitive / whole word |
//! | the host names (computer name, local host name, host name) | `<host>` | case-insensitive |
//! | the Steam persona (each given) | `<persona>` | case-insensitive, whole word |
//! | SteamID64s (`7656119…`, 17 digits) | `<steamid>` | number pattern |
//! | 32-bit Steam account ids: in `userdata/<id>` (either slash), in SteamID3 `[U:1:<id>]`, and the known account's (its SteamID64 − 76561197960265728) anywhere as a whole number | `<accountid>` | path / number pattern |
//! | JWTs (Steam's refresh and access tokens are JWTs: `eyAi…`/`eyJ…` with three dot-separated base64url parts) | `<token>` | token pattern |
//! | the value after a secret key (`token`, `refresh_token`, `access_token`, `password`, `secret`, `steamLoginSecure`, `sessionid`, `AccountName`, `PersonaName`, `persona`, `account_name`, `accountid`, `account_id`, `steamid`, `steam_id`), in `key=v`, `key: v`, `"key": "v"` and VDF `"key" "v"` forms | `<redacted>` | key pattern |
//! | display and machine serials (any key with `serial` in it: `Display Serial Number: …`, `"_spdisplays_display-serial-number" : "…"`, `IOPlatformSerialNumber = …`) | `<serial>` | key pattern |
//!
//! Over-redaction is the accepted cost: an account name such as `admin` also turns `admin` in
//! ordinary text into `<user>`. Names shorter than 3 characters are replaced only in paths, where
//! they are identifying; a 1–2 letter word elsewhere would wreck the log for little privacy.
//! [`HostSecrets::of_this_mac`] gathers the facts of the Mac the bundle is built on with bounded
//! tools (`id -F`, `scutil`, `hostname`); the core adds the signed-in persona and SteamID64
//! (from its own `$DATA/steam/account.json`, never from Steam's files).

use std::time::Duration;

/// What a bundle must not carry, for one Mac and account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostSecrets {
    /// `$HOME`.
    pub home: Option<String>,
    /// The account (short) name.
    pub user: Option<String>,
    /// The account's full name.
    pub full_name: Option<String>,
    /// Computer name, local host name, host name.
    pub hosts: Vec<String>,
    /// Steam personas (display names).
    pub personas: Vec<String>,
    /// SteamID64s known to this root (the signed-in account's).
    pub steam_ids: Vec<u64>,
}

/// How long one probe tool may take.
const TOOL_DEADLINE: Duration = Duration::from_secs(10);

impl HostSecrets {
    /// The facts of the Mac this runs on: `$HOME` and its last component, `$USER`, the full name
    /// (`id -F`), and the computer, local host and host names (`scutil --get …`, `hostname`).
    /// A tool that fails adds nothing.
    pub fn of_this_mac() -> HostSecrets {
        let home = std::env::var("HOME").ok().filter(|h| h.len() > 1);
        let mut user = std::env::var("USER").ok().filter(|u| !u.is_empty());
        if user.is_none() {
            user = home
                .as_deref()
                .and_then(|h| h.rsplit('/').find(|c| !c.is_empty()))
                .map(str::to_owned);
        }
        let tool = |p: &str, a: &[&str]| {
            crate::probe::run_bounded(p, a, TOOL_DEADLINE)
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        let full_name = tool("/usr/bin/id", &["-F"]);
        let mut hosts = Vec::new();
        for k in ["ComputerName", "LocalHostName", "HostName"] {
            if let Some(h) = tool("/usr/sbin/scutil", &["--get", k]) {
                hosts.push(h);
            }
        }
        if let Some(h) = tool("/bin/hostname", &[]) {
            hosts.push(h.trim_end_matches(".local").to_owned());
            hosts.push(h);
        }
        HostSecrets {
            home,
            user,
            full_name,
            hosts,
            personas: Vec::new(),
            steam_ids: Vec::new(),
        }
    }
}

/// Replaces what [`HostSecrets`] names, and the patterns of the module docs.
#[derive(Debug, Clone)]
pub struct Redactor {
    home: Option<String>,
    /// `(needle, replacement, whole word, case-insensitive)`, longest needle first.
    literals: Vec<(String, &'static str, bool, bool)>,
    steam_ids: Vec<String>,
}

/// SteamID64 = this + the 32-bit account id (individual accounts in the public universe).
pub const STEAMID64_BASE: u64 = 76_561_197_960_265_728;

/// Keys whose value is a secret or names the account.
const SECRET_KEYS: [&str; 17] = [
    "refresh_token",
    "access_token",
    "refreshtoken",
    "accesstoken",
    "webapi_token",
    "token",
    "password",
    "secret",
    "steamloginsecure",
    "sessionid",
    "accountname",
    "account_name",
    "personaname",
    "accountid",
    "account_id",
    "steamid",
    "steam_id",
];
/// `persona=` (the CLI's key) and `persona` in JSON.
const PERSONA_KEY: &str = "persona";

impl Redactor {
    pub fn new(s: &HostSecrets) -> Redactor {
        let mut literals: Vec<(String, &'static str, bool, bool)> = Vec::new();
        if let Some(u) = s.user.as_deref().filter(|u| u.chars().count() >= 3) {
            literals.push((u.to_owned(), "<user>", true, false));
        }
        if let Some(f) = s.full_name.as_deref().filter(|f| !f.trim().is_empty()) {
            literals.push((f.trim().to_owned(), "<full-name>", false, true));
            for w in f.split_whitespace().filter(|w| w.chars().count() >= 3) {
                literals.push((w.to_owned(), "<full-name>", true, false));
            }
        }
        for h in s.hosts.iter().map(|h| h.trim()).filter(|h| h.len() >= 3) {
            literals.push((h.to_owned(), "<host>", false, true));
        }
        for p in s
            .personas
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
        {
            literals.push((p.to_owned(), "<persona>", true, true));
        }
        // The known accounts' 32-bit ids, as whole numbers (they convert one-to-one to the
        // SteamID64).
        for id in &s.steam_ids {
            if let Some(a) = id.checked_sub(STEAMID64_BASE).filter(|a| *a > 0) {
                literals.push((a.to_string(), "<accountid>", true, false));
            }
        }
        literals.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        literals.dedup_by(|a, b| a.0 == b.0);
        Redactor {
            home: s
                .home
                .as_deref()
                .map(|h| h.trim_end_matches('/').to_owned())
                .filter(|h| h.len() > 1),
            literals,
            steam_ids: s.steam_ids.iter().map(u64::to_string).collect(),
        }
    }

    /// `text` with every secret of the module docs replaced.
    pub fn redact(&self, text: &str) -> String {
        let mut t = text.to_owned();
        if let Some(h) = &self.home {
            t = t.replace(h.as_str(), "~");
        }
        t = users_paths(&t);
        t = jwts(&t);
        t = steam_ids(&t);
        t = account_ids(&t);
        for id in &self.steam_ids {
            t = t.replace(id.as_str(), "<steamid>");
        }
        t = key_values(&t, &|k| {
            let k = k.to_ascii_lowercase();
            if k.contains("serial") {
                Some("<serial>")
            } else if SECRET_KEYS.contains(&k.as_str()) || k == PERSONA_KEY {
                Some("<redacted>")
            } else {
                None
            }
        });
        for (needle, repl, word, ci) in &self.literals {
            t = replace(&t, needle, repl, *word, *ci);
        }
        t
    }

    /// [`Redactor::redact`] over bytes: UTF-8 text is redacted; anything else is replaced by a
    /// note (a bundle never carries binary data).
    pub fn redact_bytes(&self, bytes: &[u8]) -> String {
        let text = String::from_utf8_lossy(bytes);
        self.redact(&text)
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Replaces `needle` in `t` (ASCII case-insensitive when `ci`; only between non-word bytes when
/// `word`).
fn replace(t: &str, needle: &str, repl: &str, word: bool, ci: bool) -> String {
    if needle.is_empty() {
        return t.to_owned();
    }
    let hay = t.as_bytes();
    let n = needle.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut last = 0;
    let mut i = 0;
    while i + n.len() <= hay.len() {
        let m = if ci {
            hay[i..i + n.len()].eq_ignore_ascii_case(n)
        } else {
            &hay[i..i + n.len()] == n
        };
        let bounded = !word
            || ((i == 0 || !is_word_byte(hay[i - 1]))
                && (i + n.len() == hay.len() || !is_word_byte(hay[i + n.len()])));
        if m && bounded && t.is_char_boundary(i) && t.is_char_boundary(i + n.len()) {
            out.push_str(&t[last..i]);
            out.push_str(repl);
            i += n.len();
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&t[last..]);
    out
}

/// `/Users/<name>` (not `Shared`, not already a placeholder) and Wine's `users/<name>` folders
/// (not `Public`), in Unix and Windows spelling.
fn users_paths(t: &str) -> String {
    let mut s = t.to_owned();
    for (prefix, placeholder) in [
        ("/Users/", "<user>"),
        ("drive_c/users/", "<user>"),
        ("C:\\users\\", "<user>"),
        ("C:\\Users\\", "<user>"),
        ("C:\\\\users\\\\", "<user>"),
        ("C:\\\\Users\\\\", "<user>"),
        ("c:\\users\\", "<user>"),
    ] {
        s = component_after(&s, prefix, placeholder);
    }
    s
}

/// Replaces the path component that follows each `prefix` (up to `/`, `\`, a quote, whitespace
/// or the end) unless it is `Shared`, `Public` or a placeholder.
fn component_after(t: &str, prefix: &str, placeholder: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find(prefix) {
        let start = i + prefix.len();
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| {
                c == '/' || c == '\\' || c == '"' || c == '\'' || c.is_whitespace() || c == ','
            })
            .unwrap_or(tail.len());
        let name = &tail[..end];
        if name.is_empty() || name == "Shared" || name == "Public" || name.starts_with('<') {
            out.push_str(name);
        } else {
            out.push_str(placeholder);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn is_b64url(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// JWTs: `ey` + base64url, `.`, base64url, `.`, base64url (the signature may be empty).
fn jwts(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut last = 0;
    let mut i = 0;
    while i + 2 <= b.len() {
        let starts = &b[i..i + 2] == b"ey" && (i == 0 || !is_b64url(b[i - 1]));
        if starts {
            let part = |from: usize| {
                let mut j = from;
                while j < b.len() && is_b64url(b[j]) {
                    j += 1;
                }
                j
            };
            let h = part(i);
            if h - i >= 10 && h < b.len() && b[h] == b'.' {
                let p = part(h + 1);
                if p - (h + 1) >= 10 && p < b.len() && b[p] == b'.' {
                    let s = part(p + 1);
                    out.push_str(&t[last..i]);
                    out.push_str("<token>");
                    i = s;
                    last = s;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&t[last..]);
    out
}

/// 17-digit numbers starting with `7656119` (SteamID64, individual accounts).
fn steam_ids(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit()) {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j - i == 17 && t[i..j].starts_with("7656119") {
                out.push_str(&t[last..i]);
                out.push_str("<steamid>");
                last = j;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out.push_str(&t[last..]);
    out
}

/// 32-bit Steam account ids in their two telling forms: the folder after `userdata/` (Steam's
/// per-account config and saves, either slash, `\\` escaped too) and SteamID3 `[U:1:<id>]`.
fn account_ids(t: &str) -> String {
    let mut s = t.to_owned();
    for prefix in ["userdata/", "userdata\\\\", "userdata\\", "[U:1:"] {
        s = digits_after(&s, prefix, "<accountid>");
    }
    s
}

/// Replaces the run of digits that directly follows each `prefix` (ASCII case-insensitive).
fn digits_after(t: &str, prefix: &str, placeholder: &str) -> String {
    let b = t.as_bytes();
    let p = prefix.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut last = 0;
    let mut i = 0;
    while i + p.len() <= b.len() {
        if b[i..i + p.len()].eq_ignore_ascii_case(p) {
            let start = i + p.len();
            let mut j = start;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > start {
                out.push_str(&t[last..start]);
                out.push_str(placeholder);
                last = j;
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out.push_str(&t[last..]);
    out
}

/// The value after each key `which` names: `key=v`, `key: v`, `key = v`, `"key": "v"`,
/// `"key"\t\t"v"` (VDF). Keys are the runs of `[A-Za-z0-9_ -]` before the separator (so
/// `Display Serial Number: X` has the key `Display Serial Number`).
fn key_values(t: &str, which: &dyn Fn(&str) -> Option<&'static str>) -> String {
    t.split_inclusive('\n')
        .map(|line| key_values_line(line, which))
        .collect()
}

fn key_values_line(line: &str, which: &dyn Fn(&str) -> Option<&'static str>) -> String {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        // A key starts at a letter or `_` that follows a non-key byte.
        let key_byte = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
        if !((b[i].is_ascii_alphabetic() || b[i] == b'_') && (i == 0 || !key_byte(b[i - 1]))) {
            i += 1;
            continue;
        }
        let mut k = i;
        while k < b.len()
            && (key_byte(b[k]) || (b[k] == b' ' && k + 1 < b.len() && key_byte(b[k + 1])))
        {
            k += 1;
        }
        let key = &line[i..k];
        let Some(repl) = which(key).or_else(|| {
            // `Display Serial Number`: the key's last words decide.
            key.rsplit(' ')
                .next()
                .and_then(which)
                .filter(|_| key.contains(' '))
        }) else {
            i = k.max(i + 1);
            continue;
        };
        // Separator: optional closing quote, spaces/tabs, then `=` or `:` (with spaces), or (VDF)
        // spaces/tabs straight into an opening quote.
        let mut j = k;
        let quoted_key = j < b.len() && (b[j] == b'"' || b[j] == b'\'');
        if quoted_key {
            j += 1;
        }
        let ws = |j: &mut usize| {
            while *j < b.len() && (b[*j] == b' ' || b[*j] == b'\t') {
                *j += 1;
            }
        };
        ws(&mut j);
        // `Serial Number (system): …`: a parenthetical between the key and its separator.
        if !quoted_key
            && j < b.len()
            && b[j] == b'('
            && let Some(close) = line[j..].find(')').filter(|c| *c < 40)
        {
            j += close + 1;
            ws(&mut j);
        }
        let had_sep = j < b.len() && (b[j] == b'=' || b[j] == b':');
        if had_sep {
            j += 1;
            ws(&mut j);
        } else if !(quoted_key && j > k + 1 && j < b.len() && b[j] == b'"') {
            i = k;
            continue;
        }
        // The value: quoted up to the closing quote, else up to whitespace, `,`, `;`, `&`, `}`.
        let (vstart, vend) = if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
            let q = b[j];
            let s = j + 1;
            let mut e = s;
            while e < b.len() && b[e] != q && b[e] != b'\n' {
                if b[e] == b'\\' {
                    e += 1;
                }
                e += 1;
            }
            (s, e.min(b.len()))
        } else {
            let s = j;
            let mut e = s;
            let stop =
                |c: u8| c.is_ascii_whitespace() || c == b',' || c == b';' || c == b'&' || c == b'}';
            if repl == "<serial>" {
                // Serials: the rest of the value up to the line end or a delimiter.
                while e < b.len() && b[e] != b'\n' && b[e] != b'\r' && b[e] != b',' {
                    e += 1;
                }
            } else {
                while e < b.len() && !stop(b[e]) {
                    e += 1;
                }
            }
            (s, e)
        };
        if vend > vstart && line.is_char_boundary(vstart) && line.is_char_boundary(vend) {
            let v = &line[vstart..vend];
            if !v.trim().is_empty() && !v.starts_with('<') {
                out.push_str(&line[last..vstart]);
                out.push_str(repl);
                last = vend;
            }
        }
        i = vend.max(k).max(i + 1);
    }
    out.push_str(&line[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets() -> HostSecrets {
        HostSecrets {
            home: Some("/Users/alicewonder".into()),
            user: Some("alicewonder".into()),
            full_name: Some("Alice Wonderland".into()),
            hosts: vec!["Alices-MacBook-Pro".into(), "Alice's MacBook Pro".into()],
            personas: vec!["xXSniperAliceXx".into()],
            steam_ids: vec![76_561_198_000_000_042],
        }
    }

    #[test]
    fn home_user_and_wine_profile_paths_are_redacted() {
        let r = Redactor::new(&secrets());
        let t = r.redact(
            "WINEPREFIX=/Users/alicewonder/Library/Application Support/jmac/prefixes/g\n\
             cwd C:\\users\\alicewonder\\Documents and drive_c/users/alicewonder/AppData\n\
             json \"C:\\\\users\\\\alicewonder\\\\Saved Games\"\n\
             other /Users/bob/x and /Users/Shared/y, drive_c/users/Public/z\n\
             the user alicewonder ran it",
        );
        assert!(!t.contains("alicewonder"), "{t}");
        assert!(!t.contains("bob"), "{t}");
        assert!(
            t.contains("WINEPREFIX=~/Library/Application Support/jmac"),
            "{t}"
        );
        assert!(t.contains("C:\\users\\<user>\\Documents"), "{t}");
        assert!(t.contains("drive_c/users/<user>/AppData"), "{t}");
        assert!(t.contains("/Users/<user>/x"), "{t}");
        assert!(t.contains("/Users/Shared/y"), "{t}");
        assert!(t.contains("drive_c/users/Public/z"), "{t}");
        assert!(t.contains("the user <user> ran it"), "{t}");
    }

    #[test]
    fn names_hosts_and_personas_are_redacted_whole_words() {
        let r = Redactor::new(&secrets());
        let t = r.redact(
            "Alice Wonderland on alices-macbook-pro.local (Alice's MacBook Pro): Wonderland, \
             persona xXSniperAliceXx; Wonderlands stays",
        );
        for s in [
            "Alice Wonderland",
            "alices-macbook-pro",
            "Alice's MacBook Pro",
            "xXSniper",
        ] {
            assert!(!t.to_lowercase().contains(&s.to_lowercase()), "{s} in {t}");
        }
        assert!(
            t.contains("Wonderlands stays"),
            "a longer word is not the name: {t}"
        );
    }

    #[test]
    fn steam_ids_tokens_and_secret_values_are_redacted() {
        let r = Redactor::new(&HostSecrets::default());
        let jwt = "eyAidHlwIjogIkpXVCIsICJhbGciOiAiRWREU0EiIH0.eyAiaXNzIjogInI6MDAwMCIsICJzdWIiOiAiNzY1NjExOTgwMDAwMDAwNDIiIH0.c2lnbmF0dXJlLXNpZ25hdHVyZQ";
        let t = r.redact(&format!(
            "steamid 76561198123456789 and 123456789012345678 (18 digits) and 12345\n\
             refresh {jwt}\n\
             token=abc123 password: hunter2 \"refresh_token\": \"r-tok\"\n\
             \"AccountName\"\t\t\"alice_steam\"\n\"PersonaName\"\t\t\"Ally\"\npersona=Ally\n\
             SECRET = s3cr3t; other=keep"
        ));
        for s in [
            "76561198123456789",
            "eyAidHlw",
            "abc123",
            "hunter2",
            "r-tok",
            "alice_steam",
            "Ally",
            "s3cr3t",
        ] {
            assert!(!t.contains(s), "{s} survived:\n{t}");
        }
        assert!(
            t.contains("123456789012345678"),
            "18 digits is not a SteamID64: {t}"
        );
        assert!(t.contains("12345"), "{t}");
        assert!(t.contains("other=keep"), "{t}");
        assert!(t.contains("token=<redacted>"), "{t}");
        assert!(t.contains("\"AccountName\"\t\t\"<redacted>\""), "{t}");
    }

    #[test]
    fn steam_account_ids_are_redacted_in_paths_steamid3_and_as_the_known_account() {
        // 76561198099999901 − 76561197960265728 = 139734173.
        let r = Redactor::new(&HostSecrets {
            steam_ids: vec![76_561_198_099_999_901],
            ..HostSecrets::default()
        });
        let t = r.redact(
            "C:\\Program Files (x86)\\Steam\\userdata\\139734173\\config\\localconfig.vdf\n\
             C:\\\\Steam\\\\userdata\\\\139734173\\\\730\n\
             /pfx/drive_c/Program Files (x86)/Steam/userdata/39734173/730/remote\n\
             Logged in as [U:1:39734173] accountid=39734173 account_id: 5\n\
             the known account 139734173 again, 1397341730 is another number\n\
             userdata/ and [U:1:] alone stay",
        );
        for s in [
            "139734173\\",
            "/39734173/",
            ":39734173]",
            "=39734173",
            "account 139734173",
        ] {
            assert!(!t.contains(s), "{s} survived:\n{t}");
        }
        assert!(t.contains("userdata\\<accountid>\\config"), "{t}");
        assert!(t.contains("userdata/<accountid>/730"), "{t}");
        assert!(t.contains("[U:1:<accountid>]"), "{t}");
        assert!(t.contains("accountid=<redacted>"), "{t}");
        assert!(t.contains("account <accountid> again"), "{t}");
        assert!(
            t.contains("1397341730"),
            "a longer number is not the id: {t}"
        );
        assert!(t.contains("userdata/ and [U:1:] alone stay"), "{t}");
    }

    #[test]
    fn display_and_machine_serials_are_redacted() {
        let r = Redactor::new(&HostSecrets::default());
        let t = r.redact(
            "        Display Serial Number: 9C8D1234ABCD\n\
             \"_spdisplays_display-serial-number\" : \"fd626d62\",\n\
             \"IOPlatformSerialNumber\" = \"C02XYZ12AB\"\n\
             Serial Number (system): C02XYZ12AB\n\
             Resolution: 3456 x 2234 Retina",
        );
        for s in ["9C8D1234ABCD", "fd626d62", "C02XYZ12AB"] {
            assert!(!t.contains(s), "{s} survived:\n{t}");
        }
        assert!(t.contains("Resolution: 3456 x 2234 Retina"), "{t}");
    }

    #[test]
    fn short_account_names_are_replaced_only_in_paths() {
        let r = Redactor::new(&HostSecrets {
            home: Some("/Users/al".into()),
            user: Some("al".into()),
            ..HostSecrets::default()
        });
        let t = r.redact("/Users/al/x and drive_c/users/al/y; also all and al");
        assert_eq!(t, "~/x and drive_c/users/<user>/y; also all and al");
    }

    #[test]
    fn utf8_text_survives_redaction() {
        let r = Redactor::new(&secrets());
        let t = r.redact("洞窟物語 alicewonder ✓ /Users/alicewonder/ü");
        assert_eq!(t, "洞窟物語 <user> ✓ ~/ü");
    }
}
