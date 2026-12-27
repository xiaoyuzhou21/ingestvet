# Changelog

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
  rows_errored` per table; `bundle_digest` over output hashes;
  `verify` catches tampering.
- xlsx: hidden/veryHidden sheets excluded-but-registered by default
  (`--include-hidden` to pack), formula cached values + formulas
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
