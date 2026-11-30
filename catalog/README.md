# catalog/

The data wintomac compiles in (ARCHITECTURE §6). `crates/wtm-catalog`'s `build.rs` parses every
file against the `wtm_model::catalog` types (`deny_unknown_fields`), runs the cross-file checks and
fails the build on any problem; `cargo nextest run -p wtm-catalog` and `cargo xtask check` cover
the rest. The interface is documented in `docs/design/interfaces/wtm-catalog.md`.

| File | Owner after M0 | Contents |
|---|---|---|
| `rev.toml` | whoever edits the catalog | `rev = "YYYY-MM-DD.N"`: bump it with every change here |
| `runtimes.toml` | Runtime | Wine runtimes: archives, layouts, lane quirks, caps, `requires` |
| `renderers.toml`, `selection.toml` | Graphics | renderer archives and renderers; the §10.2 chains |
| `signatures.toml` | Supervisor | failure strings and their classes (§7.6, §10.5) |
| `steam.toml`, `steam-client/<build>/` | Steam | client pin, CEF flags, defaults; Valve's manifest texts, byte for byte |
| `launchers.toml` | Steam | third-party launchers (UX text now, markers in WP-4.6) |
| `redists.toml` | Compat | redistributables (schema only in M0) |
| `winetricks.toml` | Compat | allowlisted winetricks verbs and their pinned `components.toml` payloads (M4, WP-4.3) |
| `components.toml` | Store | SteamSetup, DepotDownloader |
| `testgames.toml`, `macos.toml` | Quality | no-account games; known-good/broken macOS builds (empty in M0) |

Rules: every download is sha256-pinned from its upstream URL (CLAUDE.md hard rule 3); `tofu` only
while authoring, with `first_seen`; D3DMetal is never an artifact (hard rule 2); paths inside an
artifact are relative to its extraction root; every artifact has a `name`, what a person reads for
it in the app's job rows and notifications (plain words: no id, no Wine vocabulary). After changing an archive entry, run
`cargo nextest run -p wtm-catalog --run-ignored only` on a Mac with the archives in
`$DEV/downloads`: it re-hashes them and checks every path the catalog names.
