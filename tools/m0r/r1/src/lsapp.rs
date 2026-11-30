//! LaunchServices identity, read with `/usr/bin/lsappinfo` (what the Dock and Cmd-Tab show).

use crate::proc::capture;
use std::time::Duration;

const LSAPPINFO: &str = "/usr/bin/lsappinfo";
const CALL_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub bundle_path: Option<String>,
    pub exec_path: Option<String>,
    pub pid: Option<u32>,
    pub app_type: Option<String>,
}

fn quoted_after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(key)?;
    let rest = rest.strip_prefix('"')?;
    rest.find('"').map(|end| &rest[..end])
}

/// Parses one `lsappinfo info <ASN>` block:
/// ```text
/// "Finder" ASN:0x0-0x19019:
///     bundleID="com.apple.finder"
///     bundle path="/System/Library/CoreServices/Finder.app"
///     executable path="/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder"
///     pid = 686 type="Foreground" flavor=3 ...
/// ```
/// `bundleID=[ NULL ]` (an unbundled process) parses as `None`.
pub fn parse_info(text: &str) -> Option<AppInfo> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let head = lines.next()?;
    let name = head.trim_start().strip_prefix('"')?;
    let name = &name[..name.find('"')?];
    let mut info = AppInfo {
        name: name.to_string(),
        ..AppInfo::default()
    };
    for line in lines {
        let t = line.trim_start();
        if let Some(v) = quoted_after(t, "bundleID=") {
            info.bundle_id = Some(v.to_string());
        } else if let Some(v) = quoted_after(t, "bundle path=") {
            info.bundle_path = Some(v.to_string());
        } else if let Some(v) = quoted_after(t, "executable path=") {
            info.exec_path = Some(v.to_string());
        } else if let Some(rest) = t.strip_prefix("pid = ") {
            info.pid = rest.split_whitespace().next().and_then(|p| p.parse().ok());
            if let Some(i) = rest.find("type=\"") {
                let r = &rest[i + 6..];
                info.app_type = r.find('"').map(|e| r[..e].to_string());
            }
        }
    }
    Some(info)
}

/// Parses `lsappinfo find …` / `lsappinfo front`: the first `ASN:…` token, usable as an argument
/// to `lsappinfo info`. Empty output means "not running".
pub fn parse_asn(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|t| t.starts_with("ASN:"))
        .map(|t| t.to_string())
}

/// Parses `lsappinfo info -only pid <ASN>` → `"pid"=686`.
pub fn parse_pid_only(text: &str) -> Option<u32> {
    let i = text.find("\"pid\"=")?;
    text[i + 6..]
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|d| d.parse().ok())
}

pub fn find_bundle(bundle_id: &str) -> Option<String> {
    let out = capture(
        LSAPPINFO,
        &["find".into(), format!("bundleid={bundle_id}")],
        CALL_DEADLINE,
    )
    .ok()?;
    parse_asn(&out)
}

pub fn info(asn: &str) -> Option<(String, AppInfo)> {
    let out = capture(LSAPPINFO, &["info".into(), asn.into()], CALL_DEADLINE).ok()?;
    parse_info(&out).map(|i| (out, i))
}

/// The pid of the frontmost application, if LaunchServices reports one.
pub fn front_pid() -> Option<u32> {
    let front = capture(LSAPPINFO, &["front".into()], CALL_DEADLINE).ok()?;
    let asn = parse_asn(&front)?;
    let out = capture(
        LSAPPINFO,
        &["info".into(), "-only".into(), "pid".into(), asn],
        CALL_DEADLINE,
    )
    .ok()?;
    parse_pid_only(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIM: &str = r#"83) "NF-LoaderMain" ASN:0x0-0x3db3db:
    bundleID="io.github.dsgallups.wintomac.spike.loadermain"
    bundle path="/Users/user/Library/Application Support/wintomac-dev/spike-native-feel/apps/NF-LoaderMain.app"
    executable path="/Users/user/Library/Application Support/wintomac-dev/spike-native-feel/apps/NF-LoaderMain.app/Contents/MacOS/wine"
    pid = 72297 type="Foreground" flavor=3 Version="1" fileType="APPL" creator="????" Arch=x86_64
    parentASN="Claude" ASN:0x0-0xe00e:  (inferred)
"#;

    #[test]
    fn parses_bundled_identity() {
        // `lsappinfo list` prefixes an index ("83) "); `lsappinfo info` does not. Both parse.
        let body = SHIM.split_once(") ").unwrap().1;
        let i = parse_info(body).unwrap();
        assert_eq!(i.name, "NF-LoaderMain");
        assert_eq!(
            i.bundle_id.as_deref(),
            Some("io.github.dsgallups.wintomac.spike.loadermain")
        );
        assert!(
            i.exec_path
                .unwrap()
                .ends_with("NF-LoaderMain.app/Contents/MacOS/wine")
        );
        assert!(i.bundle_path.unwrap().ends_with("NF-LoaderMain.app"));
        assert_eq!(i.pid, Some(72297));
        assert_eq!(i.app_type.as_deref(), Some("Foreground"));
    }

    #[test]
    fn unbundled_wine_has_no_bundle_id() {
        let text = "\"wine\" ASN:0x0-0x3d83d8: \n    bundleID=[ NULL ] \n    bundle path=[ NULL ] \n    executable path=\"/r/lib/wine/x86_64-unix/wine\"\n    pid = 72456 type=\"BackgroundOnly\" flavor=3\n";
        let i = parse_info(text).unwrap();
        assert_eq!(i.name, "wine");
        assert_eq!(i.bundle_id, None);
        assert_eq!(i.bundle_path, None);
        assert_eq!(i.pid, Some(72456));
        assert_eq!(i.app_type.as_deref(), Some("BackgroundOnly"));
    }

    #[test]
    fn asn_and_pid_parsing() {
        assert_eq!(
            parse_asn("ASN:0x0-0x19019-\"Finder\":\n").as_deref(),
            Some("ASN:0x0-0x19019-\"Finder\":")
        );
        assert_eq!(parse_asn("\n"), None);
        assert_eq!(parse_pid_only("\"pid\"=686\n"), Some(686));
        assert_eq!(parse_pid_only("nothing"), None);
        assert_eq!(parse_info(""), None);
    }
}
