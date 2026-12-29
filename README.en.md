# ingestvet

> 🧭 **One entry point**: this tool is now collected under
> [guardvet 守验](https://github.com/xiaoyuzhou21/guardvet) (`guardvet ingest pack|verify|...`; one binary + one MCP server +
> one routing Skill, with the full tool index and install guide).
> This repo stays and remains usable; maintenance is now a slower weekly pass —
> bug fixes and real-world reports still welcome. Main line:
> [pipefit](https://github.com/xiaoyuzhou21/pipefit) · Featured:
> [unpackvet](https://github.com/xiaoyuzhou21/unpackvet).

**Before you feed that file to an agent, pack it deterministically and get a receipt.**

**🌐 语言 / Language：[简体中文](README.md) · English**

**Install:** download a prebuilt archive from
[Releases](https://github.com/xiaoyuzhou21/ingestvet/releases) (verify
against `SHA256SUMS.txt`), or build from source:
`git clone https://github.com/xiaoyuzhou21/ingestvet && cd ingestvet && cargo build --release`

Agents rarely fail by reading nothing. They fail by reading the wrong
thing — only the visible sheets, a stale formula cache, GBK decoded as
UTF-8 garbage, an 18-digit order number rounded to `...000`, a SQLite
copy missing its `-wal` — and then reporting success. ingestvet packs
the file into JSONL plus a machine-readable `RECEIPT.json` that states
what is included, what was excluded, what was lost and what was
transformed, with row counts that must reconcile. The agent reads the
receipt first; if the receipt says incomplete, the agent may not claim
it read everything.

Real output from the built-in demo, excerpted (16 samples: hidden
sheets, GBK, WAL, scanned PDF, ...):

```console
$ ingestvet demo --out ingestvet-demo
demo samples + bundles in ingestvet-demo
  hidden.xlsx      complete_with_warnings   exit=1 checks=ING-XLSX-HIDDEN-SHEET
  gbk.csv          complete                 exit=0 checks=-
  text.pdf         triaged_not_extracted    exit=1 checks=-
  scanned.pdf      triaged_not_extracted    exit=1 checks=ING-PDF-SCANNED-SUSPECT
  wal-missing.db   complete_with_warnings   exit=1 checks=ING-SQLITE-WAL-MISSING,ING-EMPTY
  ... (16 samples total)
$ ingestvet pack ingestvet-demo/samples/hidden.xlsx --out bundle/
hidden.xlsx (xlsx) -> complete_with_warnings
  table 销售: 3/3 rows
  table 内部成本: EXCLUDED (hidden_sheet_default), 2 rows
  table 底价: EXCLUDED (hidden_sheet_default), 1 rows
  [high] ING-XLSX-HIDDEN-SHEET x2: hidden/veryHidden sheets excluded by default and registered here; re-run with --include-hidden to pack them
$ ingestvet verify bundle/
verify OK: bundle/
```

Exit code `1` is not a crash: it means "packed, but read the receipt
before using the data".


**No command line?** Grab the [desktop app](https://github.com/xiaoyuzhou21/ingestvet/releases/tag/app-v0.1.3): drop a file in to check and pack it (macOS .dmg for both archs / Windows setup.exe / Linux .deb + AppImage, unsigned — see release notes for first-open steps). The tar.gz/zip below is the CLI build for terminals and AI agents.

## Formats

Detected by content, not extension (mismatch is registered):

| Format | Output |
|---|---|
| xlsx / xlsm / xltm / xltx | one `data/<sheet>.jsonl` per included sheet + `<sheet>.formulas.jsonl` sidecar; VBA macros registered (`ING-XLSX-MACRO-PRESENT`, high), never executed |
| csv / tsv / psv | one `.jsonl` (encoding + delimiter sniffed) |
| sqlite (`.db`/`.sqlite`/`.sqlite3`) | one `.jsonl` per table/view |
| json | top-level array → `.jsonl`; otherwise normalized `.json` |
| jsonl / ndjson | normalized `.jsonl`, bad lines located and counted |
| txt / md / log | normalized UTF-8/LF `.txt` |
| pdf | **triage only** — `triage.json`, status always `triaged_not_extracted`; text is never extracted |

## What the receipt guarantees

- **Reconciliation**: every table satisfies
  `rows_source = rows_out + rows_excluded + rows_errored`, or the
  bundle is `incomplete` and only a `<out>.partial/` directory remains.
- **No silent drops**: hidden sheets, truncated rows (`--max-rows`),
  bad JSONL lines, oversized cells — everything not in the data files
  is counted in the receipt with a reason and, where possible, the
  flag that recovers it.
- **Errors never become 0**: formula errors (`#DIV/0!`), formulas with
  no cached value, and undecodable bytes become `null` plus an error
  ledger entry. Output never contains bare `NaN`/`Infinity`.
- **Deterministic**: same input + same options + same version →
  byte-identical bundle, receipt included (no wall-clock fields,
  sorted JSON keys, LF). `bundle_digest` hashes the output list;
  `verify` catches any tampering (exit 4).
- **Source untouched**: pack never modifies the input. SQLite is
  copied (with its `-wal`) to a temp dir and opened read-only there —
  no checkpointing your database.
- **Receipt leaks nothing**: locations are coordinates
  (`Sheet1!C42`, `line 128`), never cell values.

Highlights per format: xlsx hidden/veryHidden sheets are
excluded-but-registered by default (`--include-hidden` packs them,
flagged); percent columns stay fractions (`0.125`, with a
`number_format_hint: percent` warning — never rescaled); date serials
become ISO 8601. CSV encoding is sniffed (UTF-8/UTF-16 BOM, then
GB18030 vs Big5 scored) with confidence in the receipt; long-digit and
leading-zero values stay strings; ragged rows are kept (padded /
`_extra`) and registered; duplicate/empty headers are renamed
deterministically (`name#2`, `c001`) and registered
(`ING-HEADER-RENAMED`), and a real `_extra` header pushes the
overflow key to `_extra#2` instead of colliding; formula-shaped cells are warned about and
kept verbatim. JSON duplicate keys are registered (last wins) and
big integers keep their original literal. SQLite WAL
presence/absence, freelist count and `integrity_check` are
registered; a WAL-mode database packed without its `-wal` sidecar is
a high-severity check, never a silent success.

## Commands

```
ingestvet pack <input> --out <dir> [options]   pack + RECEIPT.json
ingestvet check <input> [--json]               triage only, writes no bundle
ingestvet verify <bundle-dir> [--json]         hashes / row counts / reconciliation
ingestvet receipt <bundle-dir> [--json]        print receipt summary
ingestvet demo [--out <dir>] [--force]         generate samples and pack each
ingestvet mcp                                  MCP stdio server
```

Pack options: `--force`, `--include-hidden`, `--encoding <name>`,
`--delimiter <c|tab>`, `--null-tokens <a,b,c>`, `--max-rows <n>`,
`--max-cell-bytes <n>`, `--include-original`,
`--fail-on <warn|high|blocker>`, `--json`, `--lang <zh|en>` (interface/report language, any position; default follows locale `LC_ALL` > `LC_MESSAGES` > `LANG`, containing `zh` means Chinese). See `ingestvet --help`.

Exit codes: `0` ok · `1` packed/triaged with checks at/above
`--fail-on` (PDF/binary triage always exits 1, because nothing was
extracted) · `2` usage/unsupported/output conflict · `3` pack failed
or incomplete (`.partial` only) · `4` verify failed.

MCP tools: `ingest_check`, `ingest_pack`, `ingest_verify`,
`ingest_receipt`. Paths must be absolute; there is deliberately no
force-overwrite through MCP. A ready-made agent skill lives in
[`skills/ingestvet/SKILL.md`](skills/ingestvet/SKILL.md).

## Non-goals

- No OCR, no PDF text extraction, no docx/pptx.
- No Parquet/Arrow, no Excel write-back. Output is JSONL/JSON/TXT +
  receipt only.
- No data cleaning: no dedupe, no filling, no guessing that
  `"NULL"`/`"NA"` mean null (unless you pass `--null-tokens`), no
  semantic type inference, no date guessing in CSV.
- No LLM, no network, no upload. Local and deterministic.
- Never repairs or rewrites the source file.

## Family division of labor

| Tool | Direction | Job |
|---|---|---|
| **ingestvet** | inbound (before the agent) | deterministic pack + receipt + verify |
| [sendvet](https://github.com/xiaoyuzhou21/sendvet) | outbound (before sending) | deep leak check of Office files: hidden sheets/revisions/comments/macros/metadata |
| [mojivet](https://github.com/xiaoyuzhou21/mojivet) | CSV repair | fix GBK mojibake, protect long numbers on write-back, audit/fix formula injection |
| sqlitevet (planned) | outbound (before sharing a DB) | freelist/deleted-row deep check |

ingestvet only *registers* these problems and points at the sibling
tool in the receipt's `see_also`; it does not copy their checks.

## Known limitations (MVP, stated plainly)

- Files and tables are processed in memory (with hard caps: zip
  expansion ≤ 512 MiB, JSON depth ≤ 512, JSONL line ≤ 16 MiB, cell
  ≤ 1 MiB by default). Very large files need enough RAM; there is no
  streaming mode yet.
- xlsx/xlsm: the first content row is treated as the header. VBA
  macros, comments, charts, pivot caches, drawings/media/embeddings
  and external-link data are not packed, but each present part is
  registered by name (`ING-XLSX-MACRO-PRESENT` /
  `ING-XLSX-COMMENTS-NOT-PACKED` / `ING-XLSX-UNPACKED-PARTS` /
  `ING-XLSX-EXTERNAL-LINKS`; part names in
  `format_detail.unpacked_parts`, never their contents). Shared formulas are
  recorded in the sidecar with their master cell reference rather
  than translated per cell. Merged cells are not filled down.
- csv: empty cells become `null`; `1.0` becomes the number `1.0`;
  dates stay strings. Interior blank lines count as ragged rows.
- sqlite: the temp copy is a snapshot — if another process is
  actively writing the database during pack, copy the files yourself
  first. Encrypted (SQLCipher) databases are rejected, not guessed.
  `secure_delete` state is not reported (it is not stored in the
  file). Deleted-content recovery is not attempted.
- pdf triage is heuristic: page count comes from the page tree
  `/Count` or page dictionaries (object streams are inflated), and
  text-layer detection looks for text-showing operators. It is a
  triage signal, not a parse.
- Human-readable output is bilingual (`--lang zh|en`, locale by
  default): help, check/receipt reports, errors and `INGEST.md`;
  JSON field names, check ids and severity/status values stay English.

## Install

Download a release archive for your platform (current version
**v0.1.3**) and verify it against `SHA256SUMS.txt`:

| Platform | Asset |
| --- | --- |
| Linux (x86_64) | `ingestvet-v0.1.3-linux-x86_64.tar.gz` |
| Linux (arm64) | `ingestvet-v0.1.3-linux-arm64.tar.gz` |
| macOS (Apple Silicon, arm64) | `ingestvet-v0.1.3-macos-arm64.tar.gz` |
| macOS (Intel, x86_64) | `ingestvet-v0.1.3-macos-x86_64.tar.gz` |
| Windows (x86_64) | `ingestvet-v0.1.3-windows-x86_64.zip` |
| Offline demo page | `ingestvet-demo.html` |
| Checksums | `SHA256SUMS.txt` |

Or build from source:

```console
$ cargo build --release
```

With a Rust toolchain, install from [crates.io](https://crates.io/crates/ingestvet): `cargo install ingestvet`.

Dependencies are deliberately few: `encoding_rs` (GB18030/Big5
tables), `flate2` (OOXML/PDF inflation) and `rusqlite` with bundled
SQLite (the only reliable way to read WAL sidecars, views and
`integrity_check` without touching the source). The bundled engine
makes the binary larger than its sibling tools: measured
**1.91 MiB (1,999,440 bytes)** for the stripped Linux x86_64 release build.
Everything else — JSON with duplicate-key/big-number awareness,
SHA-256, zip/OOXML parsing, CSV, PDF triage, MCP, CLI — is
hand-written on `std`, `#![forbid(unsafe_code)]`.

MIT © Alejandro
