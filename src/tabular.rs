//! CSV/TSV/PSV packing: encoding + delimiter sniffing, long-number and
//! leading-zero preservation, ragged-row ledger, formula-like warning.
//! Registers problems; never rewrites the data (fixing CSVs is
//! mojivet's job).

use crate::core::{
    dedupe_headers, register_header_renames, unique_stem, ColTrack, Ctx, Fail, Opts, Sev, TableRec,
};
use crate::json::Json;
use std::path::Path;

/// Score delimiters by column-count consistency over the first 100
/// non-empty lines (delimiters inside quotes don't count).
pub fn sniff_delimiter(text: &str) -> Option<char> {
    let candidates = [',', '\t', ';', '|'];
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).take(100).collect();
    if lines.is_empty() {
        return None;
    }
    let mut best: Option<(i64, char)> = None;
    for cand in candidates {
        let counts: Vec<usize> = lines
            .iter()
            .map(|l| count_outside_quotes(l, cand) + 1)
            .collect();
        let max_cols = *counts.iter().max().unwrap_or(&1);
        if max_cols < 2 {
            continue;
        }
        // Reward many columns, consistent counts; penalize variance.
        let mode = {
            let mut freq = std::collections::BTreeMap::new();
            for c in &counts {
                *freq.entry(*c).or_insert(0usize) += 1;
            }
            freq.into_iter()
                .max_by_key(|(_, n)| *n)
                .map(|(c, _)| c)
                .unwrap_or(1)
        };
        let consistent = counts.iter().filter(|&&c| c == mode).count() as i64;
        let score = consistent * 10 + mode as i64;
        if best.map_or(true, |(s, _)| score > s) {
            best = Some((score, cand));
        }
    }
    best.map(|(_, c)| c)
}

fn count_outside_quotes(line: &str, delim: char) -> usize {
    let mut in_q = false;
    let mut n = 0;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_q && chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_q = !in_q;
                }
            }
            c if c == delim && !in_q => n += 1,
            _ => {}
        }
    }
    n
}

/// RFC 4180 parse. Returns rows of raw string fields. A trailing final
/// newline does not create a phantom row; interior blank lines become
/// a one-field row (and will be registered as ragged if width differs).
pub fn parse_csv(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut row_started = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if !field_started => {
                in_quotes = true;
                field_started = true;
                row_started = true;
            }
            c if c == delim => {
                row.push(std::mem::take(&mut field));
                field_started = false;
                row_started = true;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                field_started = false;
                row_started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                field_started = false;
                row_started = false;
            }
            c => {
                field.push(c);
                field_started = true;
                row_started = true;
            }
        }
    }
    if row_started || field_started || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

pub enum CellKind {
    Null,
    Bool(bool),
    /// JSON number literal (original text, validated).
    Number(String),
    /// Preserved as string to protect precision / leading zeros.
    PreservedString,
    Str,
}

/// Conservative typing: only null/bool/integer/number/string.
/// Long digit strings (>15 digits), leading-zero codes and integers
/// beyond i64 stay strings -- this is the main defense against order
/// numbers turning into ...000.
pub fn classify(raw: &str, null_tokens: &[String]) -> CellKind {
    if raw.is_empty() || null_tokens.iter().any(|t| t == raw) {
        return CellKind::Null;
    }
    match raw {
        "true" | "TRUE" => return CellKind::Bool(true),
        "false" | "FALSE" => return CellKind::Bool(false),
        _ => {}
    }
    let body = raw.strip_prefix('-').unwrap_or(raw);
    let digits_only = !body.is_empty() && body.chars().all(|c| c.is_ascii_digit());
    if digits_only {
        if body.len() > 15 {
            return CellKind::PreservedString;
        }
        if body.len() > 1 && body.starts_with('0') {
            return CellKind::PreservedString;
        }
        if raw.parse::<i64>().is_ok() {
            return CellKind::Number(raw.to_string());
        }
        return CellKind::PreservedString;
    }
    // Decimal / exponent forms, validated strictly.
    if is_decimal_literal(raw) {
        let int_part = body.split(['.', 'e', 'E']).next().unwrap_or("");
        let sig_digits = body.chars().filter(|c| c.is_ascii_digit()).count();
        if sig_digits > 15 {
            return CellKind::PreservedString;
        }
        if int_part.len() > 1 && int_part.starts_with('0') {
            return CellKind::PreservedString;
        }
        if let Ok(v) = raw.parse::<f64>() {
            if v.is_finite() {
                return CellKind::Number(raw.to_string());
            }
        }
        return CellKind::Str;
    }
    CellKind::Str
}

fn is_decimal_literal(s: &str) -> bool {
    // -?digits(.digits)?([eE][+-]?digits)?  with at least one of . or e
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == int_start {
        return false;
    }
    let mut saw_dot_or_exp = false;
    if i < b.len() && b[i] == b'.' {
        saw_dot_or_exp = true;
        i += 1;
        let frac_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        saw_dot_or_exp = true;
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    saw_dot_or_exp && i == b.len()
}

pub fn is_formula_like(raw: &str) -> bool {
    let t = raw.trim_start_matches(['\t', '\r']);
    let mut chars = t.chars();
    match chars.next() {
        Some('=') | Some('+') | Some('@') => {
            matches!(chars.next(), Some(c) if c.is_alphanumeric() || c == '(' || c == '"' || c == '-')
        }
        Some('-') => matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '('),
        _ => false,
    }
}

pub fn pack_csv(
    ctx: &mut Ctx,
    bytes: &[u8],
    input: &Path,
    bundle_dir: &Path,
    opts: &Opts,
) -> Result<(), Fail> {
    let decoded =
        crate::textenc::decode(bytes, opts.encoding.as_deref()).map_err(|e| Fail::new(2, e))?;
    crate::textenc::register(ctx, &decoded);
    let ext = crate::sniff::extension_of(input);
    let delim = match opts.delimiter {
        Some(d) => d,
        None => sniff_delimiter(&decoded.text).unwrap_or(match ext.as_str() {
            "tsv" => '\t',
            "psv" => '|',
            _ => ',',
        }),
    };
    let delim_name = match delim {
        '\t' => "tab".to_string(),
        c => c.to_string(),
    };
    ctx.detail("delimiter", Json::s(&delim_name));
    ctx.detail(
        "delimiter_source",
        Json::s(if opts.delimiter.is_some() {
            "forced"
        } else {
            "sniffed"
        }),
    );
    let expected = match ext.as_str() {
        "csv" => Some(','),
        "tsv" => Some('\t'),
        "psv" => Some('|'),
        _ => None,
    };
    if let Some(exp) = expected {
        if exp != delim && opts.delimiter.is_none() {
            ctx.check(
                "ING-CSV-DELIMITER-MISMATCH",
                Sev::Warn,
                1,
                vec![],
                "delimiter sniffed from content differs from the file extension",
            );
        }
    }
    // Control characters (NUL kept, escaped in JSON output).
    let nul_count = decoded.text.matches('\0').count() as u64;
    if nul_count > 0 {
        ctx.check(
            "ING-TEXT-CONTROL-CHARS",
            Sev::Warn,
            nul_count,
            vec![],
            "NUL/control characters present; preserved escaped in JSON output",
        );
    }

    let rows = parse_csv(&decoded.text, delim);
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".into());
    let mut used = Vec::new();
    let file_stem = unique_stem(&stem, &mut used);
    let mut table = TableRec::new(&stem, "file");

    if rows.is_empty() {
        ctx.check(
            "ING-EMPTY",
            Sev::Warn,
            1,
            vec![],
            "file is empty: no header, no rows",
        );
        table.output_file = Some(format!("data/{file_stem}.jsonl"));
        ctx.write_output(
            bundle_dir,
            &format!("data/{file_stem}.jsonl"),
            b"",
            Some(0),
            "data",
        )
        .map_err(|e| Fail::new(3, e))?;
        ctx.tables.push(table);
        return Ok(());
    }

    let header = &rows[0];
    let width = header.len();
    let named = dedupe_headers(header);
    register_header_renames(ctx, &named, |i| format!("column {}", i + 1));
    // Ragged overflow fields go under _extra -- unless a real header
    // already owns that name, in which case a duplicate JSON key
    // would silently drop one of the two. Pick the first free name.
    let extra_key = {
        let mut key = "_extra".to_string();
        let mut n = 2;
        while named.iter().any(|(_, o)| o == &key) {
            key = format!("_extra#{n}");
            n += 1;
        }
        key
    };
    let mut cols: Vec<ColTrack> = named.iter().map(|(s, o)| ColTrack::new(s, o)).collect();
    let data_rows = &rows[1..];
    table.rows_source = data_rows.len() as u64;
    if data_rows.is_empty() {
        ctx.check(
            "ING-EMPTY",
            Sev::Warn,
            1,
            vec![],
            "file has a header but zero data rows",
        );
    }

    let mut out = String::new();
    let mut ragged = 0u64;
    let mut overflow_used = false;
    let mut ragged_locations = Vec::new();
    let mut formula_like = 0u64;
    let mut formula_locations = Vec::new();
    let mut preserved = 0u64;
    let mut null_token_conversions = 0u64;
    let limit = opts.max_rows.unwrap_or(u64::MAX);

    for (i, row) in data_rows.iter().enumerate() {
        let line_no = i + 2; // 1-based, header is line 1
        if (i as u64) >= limit {
            table.rows_excluded += 1;
            continue;
        }
        if row.len() != width {
            ragged += 1;
            if ragged_locations.len() < 5 {
                ragged_locations.push(format!("line {line_no}"));
            }
            ctx.error(
                &format!("line {line_no}"),
                "ragged_row",
                &format!(
                    "row has {} field(s), header has {width}; short rows padded with null, extra fields kept in {extra_key}",
                    row.len()
                ),
            );
        }
        let mut pairs: Vec<(String, Json)> = Vec::new();
        for (j, col) in cols.iter_mut().enumerate() {
            let raw = row.get(j).map(|s| s.as_str()).unwrap_or("");
            if raw.len() as u64 > opts.max_cell_bytes {
                ctx.error(
                    &format!("line {line_no}"),
                    "cell_too_large",
                    &format!(
                        "cell exceeds --max-cell-bytes ({} bytes); written as null",
                        raw.len()
                    ),
                );
                col.observe(&Json::Null);
                pairs.push((col.output_name.clone(), Json::Null));
                continue;
            }
            if !opts.null_tokens.is_empty()
                && !raw.is_empty()
                && opts.null_tokens.iter().any(|t| t == raw)
            {
                null_token_conversions += 1;
            }
            if is_formula_like(raw) {
                formula_like += 1;
                if formula_locations.len() < 5 {
                    formula_locations.push(format!("line {line_no}"));
                }
            }
            let value = match classify(raw, &opts.null_tokens) {
                CellKind::Null => Json::Null,
                CellKind::Bool(b) => Json::Bool(b),
                CellKind::Number(lit) => Json::Num(lit),
                CellKind::PreservedString => {
                    preserved += 1;
                    col.preserved_as_string = true;
                    Json::Str(raw.to_string())
                }
                CellKind::Str => Json::Str(raw.to_string()),
            };
            col.observe(&value);
            pairs.push((col.output_name.clone(), value));
        }
        if row.len() > width {
            let extra: Vec<Json> = row[width..].iter().map(|s| Json::Str(s.clone())).collect();
            overflow_used = true;
            pairs.push((extra_key.clone(), Json::Arr(extra)));
        }
        out.push_str(&Json::Obj(pairs).to_compact());
        out.push('\n');
        table.rows_out += 1;
    }

    if ragged > 0 {
        ctx.check(
            "ING-CSV-RAGGED",
            Sev::High,
            ragged,
            ragged_locations,
            &format!(
                "rows whose field count differs from the header (kept, padded/{extra_key}; see errors)"
            ),
        );
    }
    if extra_key != "_extra" && overflow_used {
        ctx.detail("ragged_extra_key", Json::s(&extra_key));
    }
    if formula_like > 0 {
        ctx.check(
            "ING-CSV-FORMULA-LIKE",
            Sev::Warn,
            formula_like,
            formula_locations,
            "cells that look like spreadsheet formulas; kept verbatim as strings (fixing is mojivet's job)",
        );
        ctx.see_also(
            "mojivet",
            "audit/fix formula-injection-shaped cells before opening in a spreadsheet",
            "available",
        );
    }
    if preserved > 0 {
        ctx.check(
            "ING-CSV-LONG-NUMBER",
            Sev::Info,
            preserved,
            vec![],
            "long-digit / leading-zero values preserved as strings to protect precision",
        );
    }
    if null_token_conversions > 0 {
        ctx.loss(
            "null_tokens",
            &format!("{null_token_conversions} cell(s) converted to null via --null-tokens"),
            Some("re-run without --null-tokens"),
        );
    }
    if table.rows_excluded > 0 {
        ctx.check(
            "ING-TRUNCATED",
            Sev::High,
            table.rows_excluded,
            vec![],
            "rows excluded by --max-rows; this bundle is a prefix, not the whole file",
        );
        ctx.loss(
            "truncated_rows",
            &format!("{} row(s) excluded by --max-rows", table.rows_excluded),
            Some("re-run with a larger --max-rows"),
        );
    }

    table.columns = cols;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classify_rules() {
        let none: Vec<String> = vec![];
        assert!(matches!(
            classify("123456789012345678", &none),
            CellKind::PreservedString
        ));
        assert!(matches!(
            classify("00123", &none),
            CellKind::PreservedString
        ));
        assert!(matches!(classify("42", &none), CellKind::Number(_)));
        assert!(matches!(classify("-3.5", &none), CellKind::Number(_)));
        assert!(matches!(classify("", &none), CellKind::Null));
        assert!(matches!(classify("NULL", &none), CellKind::Str));
        assert!(matches!(
            classify("NULL", &["NULL".to_string()]),
            CellKind::Null
        ));
    }
    #[test]
    fn csv_quotes_and_ragged() {
        let rows = parse_csv("a,b\n\"x\ny\",\"q\"\"z\"\n1\n", ',');
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1], vec!["x\ny".to_string(), "q\"z".to_string()]);
        assert_eq!(rows[2], vec!["1".to_string()]);
    }
    #[test]
    fn delimiter_sniff() {
        assert_eq!(sniff_delimiter("a\tb\tc\n1\t2\t3\n"), Some('\t'));
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3\n"), Some(';'));
        assert_eq!(sniff_delimiter("just text\nmore text\n"), None);
    }
    #[test]
    fn formula_like() {
        assert!(is_formula_like("=2+5"));
        assert!(is_formula_like("\t=SUM(A1)"));
        assert!(is_formula_like("@SUM(A1)"));
        assert!(!is_formula_like("-5"));
        assert!(!is_formula_like("hello"));
    }
}
