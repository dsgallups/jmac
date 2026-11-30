# Licences of third-party data

- **Owner:** Compat (WP-4.3; MILESTONES "M4 Wave 0", the G3 table). **Status:** checked 2026-11-03 on the parked `wp/4.3-compat-breadth`; re-checked 2026-11-09 for the port onto `int/m4` (kickoff 4.3-R): every pinned input's sha256 is unchanged, and the AreWeAntiCheatYet `LICENSE` kept beside `games.json` under `$DEV/downloads/areweanticheatyet/` still hashes to the value below (no network was used for the re-check).
- **Why:** ARCHITECTURE §14 and MILESTONES WP-4.3 task 5: before wintomac derives or ships anything from a third-party dataset, its licence is checked and recorded here. Code dependencies are `cargo deny`'s (`deny.toml`); runtimes, renderers and components carry their licence in `catalog/` (`provenance`, ARCHITECTURE §8.6).

## Verdicts

The first line of each entry is machine-checked (MILESTONES WP-4.3 accept, line 3: `grep -Eq '^areweanticheatyet: (redistributable|lookup-only|not-allowed)' docs/design/licences.md`).

areweanticheatyet: redistributable

- **Dataset:** `games.json` of [AreWeAntiCheatYet/AreWeAntiCheatYet](https://github.com/AreWeAntiCheatYet/AreWeAntiCheatYet), pinned at commit `6c26305efc3dccdbf84ebf55a2d6118c2778848f` (2026-10-24) as `component/areweanticheatyet-20261024` in `catalog/components.toml` (sha256 `0efecbb1…bdf70f`, 469,570 bytes, 1,167 entries, 682 with a Steam appid).
- **Licence:** the repository's only licence is the MIT License (`LICENSE` at that commit, sha256 `35bff7fe0777b46968619a7f421d0dbca87c2b2337b92f6f37ecc814e013e5d6`, re-checked 2026-11-09; GitHub's licence detection: `MIT`). The README names no separate licence or terms for the list; it says the list "is maintained in games.json" and credits the community for information and updates, SteamGridDB for banners and logos. `games.json` is a file of the MIT-licensed repository, so the MIT grant covers it: use, copy, modify, merge, publish, distribute, on the condition that the copyright and permission notice are included in all copies or substantial portions.
- **What wintomac takes:** per Steam appid, the `status` (Supported, Running, Planned, Broken, Denied) and the anti-cheat names. Not the notes, references, update texts, logos or banners (third-party URLs and SteamGridDB art, which the MIT grant of the repository does not clearly cover).
- **How it ships:** `cargo xtask protondb` builds `compat/anticheat-<yyyymm>.json` (`wtm_compat::anticheat`), a separate file whose `notice` field carries the full MIT notice (`anticheat::NOTICE`; the side-car's parser refuses a file without it). Labels: "kernel anti-cheat: not supported" (Broken, Denied), "anti-cheat with Wine/Proton support" (Supported, Running), "unknown" (Planned, not listed). A hint only; recipe flags stay the switch that blocks.
- **Caveat:** an MIT grant on a community-maintained fact list is the maintainers' licence over the compilation; if they ever add data terms, this entry changes to `lookup-only` (a rate-limited live lookup with attribution) or `not-allowed` (hand-set recipe flags only), and the side-car stops shipping.

protondb: redistributable-odbl

- **Dataset:** the monthly ProtonDB reports export of [bdefore/protondb-data](https://github.com/bdefore/protondb-data), pinned as `component/protondb-reports-20261101` (`reports/reports_nov1_2026.tar.gz` at commit `beb76600`, sha256 `1b32ce9a…3f4101`, 400,906 reports).
- **Licence:** the README: ProtonDB reports data "is made available under Open Database License" (ODbL 1.0), individual contents under the Database Contents License (DbCL 1.0); announced in ProtonDB's own news post (research 05 §1.2).
- **How it ships:** `compat/protondb-<yyyymm>.json` is a Derivative Database, so it stays ODbL, is a separate file (never mixed into the CC0 recipes), and carries `licence = "ODbL-1.0"` and the attribution (`protondb::ATTRIBUTION`; the parser refuses a side-car without them). It holds per appid a computed tier, report counts, the out-of-the-box and anti-cheat shares and at most five launch-option tokens; no report text, no system info. The UI labels every value "Linux/Proton hint".
- **The live endpoint** (`/api/v1/reports/summaries/<appid>.json`) has no published terms; it is called only from the Rust core, at most once per second, with a descriptive User-Agent and a 7-day ETag cache (research 05 §1.1). wintomac's agents never fetch protondb.com themselves: its `robots.txt` disallows AI crawlers.

umu-protonfixes: redistributable-bsd-2-clause

- **Source:** [Open-Wine-Components/umu-protonfixes](https://github.com/Open-Wine-Components/umu-protonfixes) at commit `28a02c25e4b895131c9ebdeda411ec3646b38151` (2026-11-03), pinned as `component/umu-protonfixes-28a02c25` (the GitHub archive, sha256 `2f9098ad…b0d12a`).
- **Licence:** BSD-2-Clause (text below). `cargo xtask recipes import-protonfixes` parses the `gamefixes-steam/*.py` files (never runs them) and writes declarative recipes. The recipe files keep `license = "CC0-1.0"` like every recipe (the facts they hold, verb names, variables and DLL overrides, are not the Python source), and each keeps the BSD-2 notice and its source file at the commit in `[sources]` (`notice`, `protonfixes`), as ARCHITECTURE §14 says.
- **Not taken:** `umu-database.csv` (GPL-3.0; fetched at runtime if ever needed, research 05 §2), the `verbs/` and `winetricks` submodule.

winetricks: lgpl-2.1-or-later

- **Source:** `src/winetricks` of [Winetricks/winetricks](https://github.com/Winetricks/winetricks) release `20260125`, pinned as `component/winetricks-20260125` (sha256 `431f82fc…12a7b`). LGPL-2.1-or-later: redistributable unmodified with its notice; wintomac runs it as a tool and never modifies it.
- **Payloads** of the allowlisted verbs (`catalog/winetricks.toml`: Microsoft's Visual C++ 2005–2013 redistributables and `d3dcompiler_47` as winetricks takes it from mozilla/fxc2, NVIDIA's PhysX System Software, Creative's OpenAL installer) are `catalog/components.toml` artifacts `component/wt-*`, each with its vendor licence as a `LicenseRef-…`, `redistributable = false` and `source.status = "missing"`. They are fetched on the user's Mac through `wtm-fetch` (verified like any artifact) into winetricks' cache, never by wintomac's build, never bundled, never exported. Their sha256 are the ones the pinned script records (`crates/wtm-compat/tests/pinned_data.rs` checks them against it); none was downloaded while pinning (decision U1 does not cover them).

## Notices

### AreWeAntiCheatYet (MIT)

```
MIT License

Copyright © 2021 Starz0r, Curve

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### umu-protonfixes (BSD-2-Clause)

```
BSD 2-Clause License

Copyright (c) 2018, Chris Simons

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE AUTHOR AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE AUTHOR OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### ProtonDB reports (ODbL 1.0)

The side-car's `attribution` field: "Contains information from the ProtonDB reports export (https://www.protondb.com, https://github.com/bdefore/protondb-data), which is made available under the Open Database License v1.0 (https://opendatacommons.org/licenses/odbl/1-0/); individual contents under the Database Contents License v1.0." The ODbL's share-alike applies to the side-car itself: anyone may use and redistribute it under ODbL 1.0.
