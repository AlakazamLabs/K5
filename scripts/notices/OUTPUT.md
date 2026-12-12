# The third-party notices: what a build gets, and how a partner build makes its own

For the distributor of partner builds. `third-party-notices.sh`'s header has the whole flow;
this page is the part a build outside `release.sh` needs.

## The file

- **Name:** `THIRD-PARTY-NOTICES.txt`. It is plain UTF-8 text with LF line ends.
  - Its first line is `THIRD-PARTY NOTICES`.
  - Its last line is `END OF THIRD-PARTY NOTICES`.
- **What it holds, in order:**
  1. The third-party crates of the programs it was made for, each with its licence and source link.
  2. The licence texts.
  3. The licence, copyright and NOTICE files the crates ship.
  4. The upstream licence files of crates that ship none.
  5. The crates let in by a recorded exception. Each MPL-2.0 crate has its crates.io Source Code Form, its repository and commit, and an "unmodified" line.
  6. The JavaScript the programs carry. For `k2-daemon` this is the Zen widget library.
  7. `NOTICE.md`.
  8. The hand-kept supplement (`scripts/notices/supplement.md`).

  Sections 7 and 8 carry only the parts the programs ship (`scripts/notices/sections.toml`). Each licence text is printed once; a later copy names the first.
- **Where it is written:** `--out <file>`.
  - The programs embed `resources/third-party-notices.txt` (compressed) and print it with `--third-party-notices`.
  - So a build writes the list there before it builds them, and ships the same bytes as `THIRD-PARTY-NOTICES.txt` in its output root. List it in `manifest.txt` and `SHA256SUMS`.
  - Git holds a placeholder at `resources/third-party-notices.txt`. Put it back after the build:

    ```
    python3 scripts/notices/notices.py placeholder > resources/third-party-notices.txt
    ```

## Making it for a partner build (`k2-daemon` and `k2-node`)

From the tree the build is made from:

```
bash scripts/notices/third-party-notices.sh install <tools>          # the pinned cargo-about, sha256-checked
K2_BRAND_DIR=brand/<id> bash scripts/notices/third-party-notices.sh generate <tools>/cargo-about \
    -p k2-daemon -p k2-node \
    --source-contact "<who gives a copy of the source on request: the partner's own contact>" \
    --out resources/third-party-notices.txt \
    --report <output root>/THIRD-PARTY-NOTICES.report.json
cp resources/third-party-notices.txt <output root>/THIRD-PARTY-NOTICES.txt
```

- **What it needs:** the network (`cargo fetch --locked`, crates.io) and cargo, for `cargo metadata`.
- **What it does not need:** no renderer build. Leave out `--npm-modules`, because the app isn't in a partner build.
- **`-p` (repeatable):**
  - Each name must be in `SHIPPED` (`scripts/ci/cargo-deny.sh`).
  - `-p k2-daemon` brings in the helpers the daemon embeds: `k2-ptyd`, `k2-export`, `k2-deskd` and the agent pane (`k5-agent`), as `scripts/linux-ptyd-embed.sh`'s `K2_HELPERS_LINUX` names them.
  - With `-p`, `--out` is required.
- **`--source-contact`** is required for a partner's brand, and refused for the project's own brands (`k2`, and `k5` after the rename; `notices.py`'s `OWN_BRANDS`). A partner's contact that names one of the own brands' hosts (their `[zones]`, `[control]`, `[package]` and `[feeds]` hosts, but GitHub) or links the `Alakazam-211` organisation, in any case, is refused. The list gives it as the place to ask for a copy of the Public Suffix List as shipped.
- **A partner's list never names K2:**
  - The generator scans the whole list, upstream texts included, for "K2" as a word (in any case; not inside a name or path such as `k2-mpc-base`) and for any link to the `Alakazam-211` organisation, on any host. Only the lines in `scripts/notices/partner-allow.toml` go through: upstream texts that must ship as they are, each with its reason.
  - K2's own texts have partner wording: the LiteLLM notice names the partner's product, and K2's own Zen widget libraries' licence files are the MIT text under Alakazam Labs's copyright line.
  - An allowed line may link the organisation, but it never names K2. The allowed lines: the multiplayer kits' NOTICE line naming k2-mpc-base, postal-sdk's upstream row, Stalwart's source rows (AGPL-3.0) and the Sew native-voice paragraph's link to Sew's mirror.
  - A multiplayer kit's upstream row reads "Alakazam Labs (Cores)" and the kit's version, with no repository; a K2 command our own text names (`k2 study …`) is the partner's command (its brand's `[cli] name`).
  - None of K2's internal names or paths is in it: the programs are named by what they are (`notices.py`'s `PROGRAM_ROLES`), `crates/k2-…` and `~/.k2/…` are made neutral, and the checks' comments (`BEGIN FILE`, `IN THE GENERATED LIST`) are left out. Real package names stay (`PARTNER_NAMES`: the vendored `k2-mpc-*` kits, the yrs fork's tag, the `k2-*` widget libraries).
  - A partner build of the desktop app is not supported yet: its list is refused (the shiki grammars' MPL source lines point to K2's tag, and some app-only texts name K2).
  - It has no K2-only sections (the libgit2 offer for K2's earlier releases, K2's licensing history and trademarks).
  - NOTICE.md's opening lines become the copyright line of the code the programs are built from: "Copyright 2025-2026 Alakazam Labs", MIT.
  - The list carries the full MIT licence of that code, the copyright line and the permission notice (the opening line alone doesn't meet MIT). It takes `LICENSE.md` as it is, which names Alakazam Labs and no brand. If `LICENSE.md` ever names a brand, the list uses the MIT text under "Copyright (c) <years> Alakazam Labs" with nothing brand-specific.
  - The Public Suffix List's Source Code Form is `https://github.com/publicsuffix/list/blob/<commit>/public_suffix_list.dat`. `<commit>` is the commit the embedded list names in its header.
  - Upstream licence texts stay as they are.

After the build, check what it embeds:

```
bash scripts/notices/third-party-notices.sh release-check resources/third-party-notices.txt \
    --asset <output root>/THIRD-PARTY-NOTICES.txt --embedded <k2-daemon> --embedded <k2-node>
bash scripts/notices/third-party-notices.sh print-check resources/third-party-notices.txt <k2-daemon> <k2-node>
```

## The release tag

The list links K2's source at a release tag only in K2's own lists: the Public Suffix List, and the MPL-2.0 shiki grammars' files. `release.sh` Step 1 writes the tag into `NOTICE.md` and the supplement in the release commit (`scripts/check-third-party-notices.sh --set-tag <version>`).

A partner's list has no such link, so there is nothing to fill. A list built from a tree whose links name another version than its `package.json` is refused.

## What the generator refuses (nothing is written)

- **Licences:**
  - a crate or package with no licence, no licence text, or a licence off `deny.toml`'s allowlist that isn't its recorded exception;
  - one that ships no licence file and has no checked-in upstream one;
  - bundled C code with no signed-off `bundled.toml` row, or an excerpt whose text changed upstream (its sha256 doesn't match).
- **Sections:** a section of `NOTICE.md` or the supplement that `sections.toml` doesn't place, or a row that names no section.
- **MPL-2.0 sources**, for what this list's programs ship:
  - every crate `deny.toml` lets in under MPL-2.0, at its version, needs its `https://crates.io/crates/<name>/<version>` line;
  - every strict `MPL-2.0` row of `scripts/brand/mpl-files.tsv` needs its exact-version line: crates.io for `cargo:`, npmjs.com for `npm:`, and K2's source at the release tag for a file (for a partner, the Public Suffix List's upstream commit);
  - rows under "MPL-2.0 OR" another licence are taken under the other one (DOMPurify: Apache-2.0) and need none.
  - The report's `mpl_rows_not_in_this_graph` lists the rows this build doesn't ship.
- **The text:**
  - the release-tag placeholder `v<version>`, or a link to K2's source at another version than `package.json`'s;
  - the MPL-2.0 text alone printed twice;
  - a combined licence file printed twice;
  - the "not generated" placeholder marker;
  - in a partner's list, "K2" as a word or a link to the `Alakazam-211` organisation anywhere in the file, but the allow-list's lines;
  - in a partner's list, one of K2's internal names or paths, or a check's comment, anywhere in the file (no allow-list line lets one through);
  - in a partner's list, a file the supplement says the list carries above, whose text it doesn't;
  - in a partner's list, no full MIT licence of the code: the copyright line "Copyright (c) <years> Alakazam Labs" with the MIT permission notice.

## What the release check refuses

`release-check` refuses the following:

- a list that is the placeholder, which carries the line `THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated`;
- an asset that differs from the list by a byte;
- a binary with no compressed copy of the list: a `THIRD-PARTY-NOTICES-Z1:` header, the 8-byte little-endian length, then a zlib stream;
- a binary with a copy that decompresses to other bytes or to the placeholder.

## For the distributor's own refusals

- **The file is missing:** `THIRD-PARTY-NOTICES.txt` is not in the output root.
- **The placeholder:**
  - It still holds the line `THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated`.
  - Or it holds the text `v<version>`.
- **An MPL row lacks its source line:** a row of `scripts/brand/mpl-files.tsv` this build ships has no exact-version line.
  - The rows this build ships are the strict `MPL-2.0` rows minus the report's `mpl_rows_not_in_this_graph`.
  - Each row's line is the one named under rule 5 above.
