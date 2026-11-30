# WP-4.6 fixture data root (`m4-library-root`)

A signed-in data root with no token (no Keychain item, no `dd-home`): the account record, a cached
owned list, the store cache, three PICS caches and one install record, all synthetic (app ids
3000001–3000006 are not real titles). MILESTONES WP-4.6's accept lines copy it into
`target/scratch` and count:

| appid | store platforms | PICS cache | class | launcher |
|---|---|---|---|---|
| 3000001 | linux | – | linux | – |
| 3000002 | macos, linux | macOS depot `osarch 32` only | linux (the Mac build cannot run) | – |
| 3000003 | windows | default entry `link2ea://…` | windows | ea-app |
| 3000004 | windows | – | windows | – |
| 3000005 | macos, windows | – | macos | – |
| 3000006 | windows | default entry with `-upc_ucs_mode` | windows | – (Ubisoft Connect Services) |

3000006 also has an install record (`steam/installs/3000006.json`, no acf: an install that stopped
after its pre-download scan) whose scan found Ubisoft Connect's files. PICS's `-upc_ucs_mode`
vetoes that launcher, so the needs-launcher count depends on the veto: without it the count would
be 2.

So `--filter linux-only` counts 2 and `--filter needs-launcher` counts 1. Every file is read by
the product's own readers (`crates/wtm-steam/tests/m4_library_fixture.rs` checks that).
