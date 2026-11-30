# Archived stub readers

One directory per shipped `wintomac-stub` version (ARCHITECTURE §15.5 "Version skew", §22 R28). A standalone export keeps its stub forever, and a linked export's stub reads whatever the newest `$DATA/bin/wintomac-cli export-prepare` emits, so every stub that ever shipped must keep working against the current CLI. `tests/launchspec_compat.rs` compiles each archived reader and runs it against the current writer.

Each directory holds:

| File | What it is |
|---|---|
| `reader.rs` | A byte-for-byte copy of `src/reader.rs` as that stub shipped. It is self-contained (std only), so it compiles as a module of the harness. Never edit it. |
| `launch-linked.toml`, `launch-frozen.toml` | The `launch.toml` files that version's exporter wrote (copies of `tests/fixtures/current/` at the time). The current reader must keep reading them. |

## Archiving

`cargo xtask release` refuses to package a stub whose `src/reader.rs` matches no archived `reader.rs`. Archive with `cargo xtask release --archive-stub` (copies the reader and the current golden `launch.toml` files into `<workspace version>/`), then register the directory in `tests/launchspec_compat.rs`: one `#[path]` module and one `ARCHIVED` row. The harness fails while a directory is not registered.

## `0.1.0`

The seed, archived by WP-3.8 before any stub shipped (the stub itself is WP-5.2's). Until the first release ships, re-archiving over it is allowed (`--archive-stub --force`); after that, a reader change ships under a new version directory.
