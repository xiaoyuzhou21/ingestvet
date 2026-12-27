//! JSON / JSONL packing: duplicate keys registered, big integers kept
//! verbatim, bad JSONL lines located and counted -- never skipped
//! silently.

use crate::core::{unique_stem, ColTrack, Ctx, Fail, Opts, Sev, TableRec};
use crate::json::{parse, Json, ParseReport};
use std::collections::BTreeMap;
use std::path::Path;

fn register_report(ctx: &mut Ctx, report: &ParseReport, line_prefix: Option<u64>) {
    if report.duplicate_count > 0 {
        let locations: Vec<String> = report
            .duplicate_keys
            .iter()
            .map(|p| match line_prefix {
                Some(n) => format!("line {n} {p}"),
                None => {
                    if p.is_empty() {
                        "(root)".to_string()
                    } else {
                        p.clone()
                    }
                }
            })
            .collect();
        ctx.check(
            "ING-JSON-DUPLICATE-KEY",
            Sev::High,
            report.duplicate_count,
            locations,
            "duplicate object keys; last value kept, earlier values lost",
        );
        ctx.loss(
            "duplicate_keys",
            &format!(
                "{} duplicate key occurrence(s) overwritten by later values",
                report.duplicate_count
            ),
            None,
        );
    }
    if report.big_number_count > 0 {
        ctx.check(
            "ING-JSON-BIG-NUMBER",
            Sev::Info,
            report.big_number_count,
            vec![],
            "integers beyond exact f64 range preserved as original literals",
        );
    }
}

fn observe_columns(cols: &mut BTreeMap<String, ColTrack>, value: &Json) {
    if let Json::Obj(pairs) = value {
        for (k, v) in pairs {
            let col = cols.entry(k.clone()).or_insert_with(|| ColTrack::new(k, k));
            col.observe(v);
        }
    }
}

fn stem_of(input: &Path) -> String {
    input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".into())
}

pub fn pack_json(
    ctx: &mut Ctx,
    bytes: &[u8],
    input: &Path,
    bundle_dir: &Path,
    opts: &Opts,
) -> Result<(), Fail> {
    let decoded =
        crate::textenc::decode(bytes, opts.encoding.as_deref()).map_err(|e| Fail::new(2, e))?;
    crate::textenc::register(ctx, &decoded);
    let (value, report) =
        parse(decoded.text.trim()).map_err(|e| Fail::new(3, format!("invalid JSON: {e}")))?;
    register_report(ctx, &report, None);
    let stem = stem_of(input);
    let mut used = Vec::new();
    let file_stem = unique_stem(&stem, &mut used);
    let mut table = TableRec::new(&stem, "file");

    match &value {
        Json::Arr(items) => {
            table.rows_source = items.len() as u64;
            let limit = opts.max_rows.unwrap_or(u64::MAX);
            let mut cols: BTreeMap<String, ColTrack> = BTreeMap::new();
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                if (i as u64) >= limit {
                    table.rows_excluded += 1;
                    continue;
                }
                observe_columns(&mut cols, item);
                out.push_str(&item.to_compact());
                out.push('\n');
                table.rows_out += 1;
            }
            if items.is_empty() {
                ctx.check(
                    "ING-EMPTY",
                    Sev::Warn,
                    1,
                    vec![],
                    "top-level array is empty",
                );
            }
            ctx.detail("top_level", Json::s("array"));
            ctx.loss(
                "format_transform",
                "top-level JSON array written as JSONL (one element per line)",
                None,
            );
            if table.rows_excluded > 0 {
                ctx.check(
                    "ING-TRUNCATED",
                    Sev::High,
                    table.rows_excluded,
                    vec![],
                    "elements excluded by --max-rows; this bundle is a prefix",
                );
                ctx.loss(
                    "truncated_rows",
                    &format!("{} element(s) excluded by --max-rows", table.rows_excluded),
                    Some("re-run with a larger --max-rows"),
                );
            }
            table.columns = cols.into_values().collect();
            table.output_file = Some(format!("data/{file_stem}.jsonl"));
            ctx.write_output(
                bundle_dir,
                &format!("data/{file_stem}.jsonl"),
                out.as_bytes(),
                Some(table.rows_out),
                "data",
            )
            .map_err(|e| Fail::new(3, e))?;
        }
        _ => {
            table.rows_source = 1;
            table.rows_out = 1;
            let mut cols: BTreeMap<String, ColTrack> = BTreeMap::new();
            observe_columns(&mut cols, &value);
            table.columns = cols.into_values().collect();
            ctx.detail(
                "top_level",
                Json::s(match &value {
                    Json::Obj(_) => "object",
                    _ => "scalar",
                }),
            );
            table.output_file = Some(format!("data/{file_stem}.json"));
            let pretty = value.to_pretty();
            ctx.write_output(
                bundle_dir,
                &format!("data/{file_stem}.json"),
                pretty.as_bytes(),
                Some(1),
                "data",
            )
            .map_err(|e| Fail::new(3, e))?;
        }
    }
    ctx.tables.push(table);
    Ok(())
}

pub fn pack_jsonl(
    ctx: &mut Ctx,
    bytes: &[u8],
    input: &Path,
    bundle_dir: &Path,
    opts: &Opts,
) -> Result<(), Fail> {
    let decoded =
        crate::textenc::decode(bytes, opts.encoding.as_deref()).map_err(|e| Fail::new(2, e))?;
    crate::textenc::register(ctx, &decoded);
    let stem = stem_of(input);
    let mut used = Vec::new();
    let file_stem = unique_stem(&stem, &mut used);
    let mut table = TableRec::new(&stem, "file");

    let text = decoded.text.replace("\r\n", "\n");
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop(); // trailing newline is not a row
    }
    table.rows_source = lines.len() as u64;
    if lines.is_empty() {
        ctx.check("ING-EMPTY", Sev::Warn, 1, vec![], "file has no lines");
    }
    let limit = opts.max_rows.unwrap_or(u64::MAX);
    let mut cols: BTreeMap<String, ColTrack> = BTreeMap::new();
    let mut out = String::new();
    let mut bad = 0u64;
    let mut bad_locations = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let line_no = (i + 1) as u64;
        if (i as u64) >= limit {
            table.rows_excluded += 1;
            continue;
        }
        if line.len() > 16 * 1024 * 1024 {
            bad += 1;
            table.rows_errored += 1;
            ctx.error(
                &format!("line {line_no}"),
                "line_too_long",
                "line exceeds 16 MiB cap; not packed",
            );
            continue;
        }
        if line.trim().is_empty() {
            bad += 1;
            table.rows_errored += 1;
            if bad_locations.len() < 5 {
                bad_locations.push(format!("line {line_no}"));
            }
            ctx.error(&format!("line {line_no}"), "blank_line", "blank line");
            continue;
        }
        match parse(line.trim()) {
            Ok((value, report)) => {
                register_report(ctx, &report, Some(line_no));
                observe_columns(&mut cols, &value);
                out.push_str(&value.to_compact());
                out.push('\n');
                table.rows_out += 1;
            }
            Err(e) => {
                bad += 1;
                table.rows_errored += 1;
                if bad_locations.len() < 5 {
                    bad_locations.push(format!("line {line_no}"));
                }
                // Error category only -- do not echo the line's content.
                let kind = if e.contains("deeper") {
                    "nesting_too_deep"
                } else {
                    "invalid_json"
                };
                ctx.error(&format!("line {line_no}"), kind, &e);
            }
        }
    }
    if bad > 0 {
        ctx.check(
            "ING-JSONL-BAD-LINE",
            Sev::High,
            bad,
            bad_locations,
            "lines that are not valid JSON (counted in rows_errored, not in data)",
        );
        ctx.loss(
            "bad_lines",
            &format!("{bad} line(s) not packed; see errors for line numbers"),
            None,
        );
    }
    if table.rows_excluded > 0 {
        ctx.check(
            "ING-TRUNCATED",
            Sev::High,
            table.rows_excluded,
            vec![],
            "lines excluded by --max-rows; this bundle is a prefix",
        );
        ctx.loss(
            "truncated_rows",
            &format!("{} line(s) excluded by --max-rows", table.rows_excluded),
            Some("re-run with a larger --max-rows"),
        );
    }
    table.columns = cols.into_values().collect();
    table.output_file = Some(format!("data/{file_stem}.jsonl"));
    ctx.write_output(
        bundle_dir,
        &format!("data/{file_stem}.jsonl"),
        out.as_bytes(),
        Some(table.rows_out),
        "data",
    )
    .map_err(|e| Fail::new(3, e))?;
    ctx.tables.push(table);
    Ok(())
}
