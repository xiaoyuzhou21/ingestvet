# Changelog

## 0.1.3

- 中文界面补齐：`--lang zh|en`（任意位置，含 `--help` 旁）显式优先，
  未指定跟随 locale（`LC_ALL` > `LC_MESSAGES` > `LANG`，含 `zh` 用中文）；
  help/check 体检报告/pack 回执摘要/verify/demo/错误信息与包内
  `INGEST.md` 全中文（严重度：提示/警告/严重/阻断），全部
  `ING-*` 检查项中文消息；JSON 字段名、检查项 id、severity/status
  值与回执 `message` 保持英文（回执 options 新增 `lang`）。
  MCP 四工具新增可选 `lang` 参数。新增离线演示页（中文默认 +
  English 切换）并随 Release 发布；README 中文首屏（英文版移至
  `README.en.md`）；Release 说明双语中文在前。
  / Chinese interface: `--lang zh|en` (any position) wins over locale
  (`LC_ALL` > `LC_MESSAGES` > `LANG`); help/reports/errors/INGEST.md
  localized, JSON keys and receipt messages unchanged; MCP `lang`
  argument; new offline demo page; Chinese-first README and notes.

## 0.1.2

- Duplicate/empty/colliding column headers (csv, xlsx sheets, sqlite
  tables/views) are now registered as `ING-HEADER-RENAMED` (warn,
  coordinate locations) in pack receipts and `check` previews --
  previously the deterministic rename (`name#2`, `c001`, ...) was
  only visible as `source_name != output_name` inside
  `tables[].columns`, so a receipt reader could miss that the
  schema had been transformed.
- A real header literally named `_extra` no longer collides with the
  ragged-row overflow key: overflow fields move to the first free
  name (`_extra#2`, ...), recorded in `format_detail.ragged_extra_key`.
  Before, the output row carried a duplicate JSON key and standard
  parsers silently dropped one of the two columns.

## 0.1.1

- xlsx-family unpacked content is now registered instead of silent:
  VBA macro/ActiveX parts (`ING-XLSX-MACRO-PRESENT`, high -- macros
  are never packed or executed), cell/threaded comments
  (`ING-XLSX-COMMENTS-NOT-PACKED`), charts/pivot caches/drawings/
  media/embeddings/connections (`ING-XLSX-UNPACKED-PARTS`) and
  external links (`ING-XLSX-EXTERNAL-LINKS`), in both `pack`
  receipts and `check` previews. Part names land in
  `format_detail.unpacked_parts` (plus `vba_macro_present` /
  `comment_parts`); part contents never enter the receipt.
- `.xlsm` / `.xltm` / `.xltx` are recognized spreadsheet extensions
  (packed by content as xlsx, no format-mismatch warning).

## 0.1.0

First release.

- `pack` / `check` / `verify` / `receipt` / `demo` / `mcp` commands,
  `--json` output, documented exit codes (0/1/2/3/4).
- Formats detected by content: xlsx, csv/tsv/psv, sqlite, json,
  jsonl/ndjson, txt/md/log. PDF is triage-only
  (`triaged_not_extracted`), never extracted.
- Deterministic bundles: `data/*.jsonl` + `RECEIPT.json` (schema
  `ingestvet.receipt/1`, no wall-clock fields) + `INGEST.md`;
  row reconciliation `rows_source = rows_out + rows_excluded +
  rows_errored` per table; `bundle_digest` over output hashes.
  `verify` re-checks hashes/row counts, enumerates bundle files
  against `outputs[]` both ways (unregistered files fail), and
  cross-validates status against checks/excluded tables and
  required receipt fields.
- xlsx: hidden/veryHidden sheets excluded-but-registered by default;
  `--include-hidden` packs them and registers
  `ING-XLSX-HIDDEN-INCLUDED`, formula cached values + formulas
  sidecar, error/no-cache cells become null + ledger (never 0),
  percent columns stay fractions with a format hint, date serials to
  ISO 8601, long numeric cells preserved as strings.
- csv/tsv: encoding sniffing (UTF-8/UTF-16 BOM, GB18030 vs Big5
  scored), delimiter sniffing, long-digit/leading-zero preservation,
  ragged rows kept (pad/`_extra`) and registered, formula-like cells
  warned and kept verbatim.
- json/jsonl: duplicate keys registered (last wins), big integers
  kept verbatim, bad JSONL lines located and counted.
- sqlite: source copied then opened read-only (never checkpointed or
  modified), WAL present/missing registered, freelist count,
  integrity_check, tables/views packed, triggers/indexes registered,
  blobs inline base64 or content-addressed files.
- MCP stdio server with `ingest_check` / `ingest_pack` /
  `ingest_verify` / `ingest_receipt`; absolute paths required, no
  force-overwrite through MCP.
- `demo` generates and packs 16 samples covering the failure modes
  above.
- `check` on PDF or binary-suspect content (any text extension)
  always exits 1 with `triaged_not_extracted` -- nothing was
  extracted, so it never reports complete. Receipt `see_also`
  entries carry a `status` (`available` / `planned`; sqlitevet is
  planned, not yet released).
