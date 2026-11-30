//! A tolerant reader for Valve's KeyValues text (`installscript.vdf`): only the `process N`
//! values are needed, so it tokenises and pairs keys with values instead of building a tree. A
//! malformed file yields what could be read, never an error.

/// One token.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Str(String),
    Open,
    Close,
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' => out.push(Tok::Open),
            '}' => out.push(Tok::Close),
            '"' => {
                let mut s = String::new();
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => match it.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => break,
                        },
                        _ => s.push(c),
                    }
                }
                out.push(Tok::Str(s));
            }
            '/' if it.peek() == Some(&'/') => {
                for c in it.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            // Platform conditionals (`[$WIN32]`) carry no key or value.
            '[' => {
                for c in it.by_ref() {
                    if c == ']' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {}
            c => {
                let mut s = String::from(c);
                while let Some(&n) = it.peek() {
                    if n.is_whitespace() || matches!(n, '{' | '}' | '"') {
                        break;
                    }
                    s.push(n);
                    it.next();
                }
                out.push(Tok::Str(s));
            }
        }
    }
    out
}

/// Every `"process N" "<path>"` value, with `%INSTALLDIR%` stripped and `/` separators
/// (`_CommonRedist/vcredist/2022/VC_redist.x64.exe`).
pub fn process_paths(text: &str) -> Vec<String> {
    let toks = tokens(text);
    let mut out = Vec::new();
    for w in toks.windows(2) {
        if let [Tok::Str(k), Tok::Str(v)] = w
            && k.trim().to_ascii_lowercase().starts_with("process")
        {
            let mut p = v.trim().replace('\\', "/");
            for prefix in ["%INSTALLDIR%", "%installdir%"] {
                if let Some(rest) = p.strip_prefix(prefix) {
                    p = rest.to_owned();
                }
            }
            let p = p.trim_start_matches('/').to_owned();
            if !p.is_empty() {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_process_values() {
        let text = r#"
        // comment "process 9" "nope"
        "InstallScript"
        {
            "Registry" { "HKEY_LOCAL_MACHINE\\Software\\X" { "string" { "a" "b" } } }
            "Run Process"
            {
                "VCRedist" [$WIN64]
                {
                    "HasRunKey" "HKEY_LOCAL_MACHINE\\Software\\Valve"
                    "process 1" "%INSTALLDIR%\\_CommonRedist\\vcredist\\2022\\VC_redist.x64.exe"
                    "command 1" "/q /norestart"
                    "Process 2" unquoted\path.exe
                }
            }
        }"#;
        assert_eq!(
            process_paths(text),
            [
                "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
                "unquoted/path.exe"
            ]
        );
    }

    #[test]
    fn malformed_input_is_not_an_error() {
        assert!(process_paths("").is_empty());
        assert!(process_paths("\"process 1\"").is_empty());
        assert_eq!(process_paths("{{ \"process\" \"x.exe"), ["x.exe"]);
    }
}
