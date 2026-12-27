//! Plain text packing: encoding sniff, UTF-8/LF normalization, binary
//! suspicion triage. No chunking, no summarizing.

use crate::core::{unique_stem, Ctx, Fail, Opts, Sev, TableRec};
use crate::json::Json;
use std::path::Path;

/// Binary suspicion shared by pack and check: dense NUL bytes with no
/// UTF-16 BOM (UTF-16 text is full of NULs legitimately). Returns the
/// NUL count when the content looks binary rather than text.
pub fn binary_suspect_nul(bytes: &[u8]) -> Option<u64> {
    let nul = bytes.iter().filter(|&&b| b == 0).count() as u64;
    let nul_ratio = if bytes.is_empty() {
        0.0
    } else {
        nul as f64 / bytes.len() as f64
    };
    let utf16_bom = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
    if !utf16_bom && nul > 0 && nul_ratio > 0.01 {
        Some(nul)
    } else {
        None
    }
}

pub fn pack_txt(
    ctx: &mut Ctx,
    bytes: &[u8],
    input: &Path,
    bundle_dir: &Path,
    opts: &Opts,
) -> Result<(), Fail> {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".into());

    // Binary suspicion before decoding (same test as check).
    let nul = bytes.iter().filter(|&&b| b == 0).count() as u64;
    if let Some(nul) = binary_suspect_nul(bytes) {
        ctx.status_override = Some("triaged_not_extracted".to_string());
        ctx.check(
            "ING-TEXT-BINARY-SUSPECT",
            Sev::High,
            nul,
            vec![],
            "NUL bytes suggest binary content, not text; content was NOT packed",
        );
        ctx.detail("nul_bytes", Json::u(nul));
        ctx.detail("binary_suspect", Json::Bool(true));
        ctx.next_steps.push(
            "identify the real format and re-run; ingestvet does not pack binary blobs as text"
                .to_string(),
        );
        ctx.loss(
            "not_extracted",
            "binary-suspect content triaged only, no data file written",
            None,
        );
        return Ok(());
    }

    let decoded =
        crate::textenc::decode(bytes, opts.encoding.as_deref()).map_err(|e| Fail::new(2, e))?;
    crate::textenc::register(ctx, &decoded);
    let normalized = decoded.text.replace("\r\n", "\n").replace('\r', "\n");
    let line_count = if normalized.is_empty() {
        0
    } else {
        normalized.matches('\n').count() as u64 + u64::from(!normalized.ends_with('\n'))
    };
    let longest = normalized.lines().map(|l| l.len()).max().unwrap_or(0) as u64;
    let overlong = normalized.lines().filter(|l| l.len() > 1024 * 1024).count() as u64;
    ctx.detail("lines", Json::u(line_count));
    ctx.detail("longest_line_bytes", Json::u(longest));
    if overlong > 0 {
        ctx.check(
            "ING-TEXT-LONG-LINE",
            Sev::Warn,
            overlong,
            vec![],
            "lines longer than 1 MiB (kept verbatim)",
        );
    }
    if nul > 0 {
        ctx.check(
            "ING-TEXT-CONTROL-CHARS",
            Sev::Warn,
            nul,
            vec![],
            "NUL bytes present in text; kept verbatim",
        );
    }
    if normalized.is_empty() {
        ctx.check("ING-EMPTY", Sev::Warn, 1, vec![], "file is empty");
    }
    let mut used = Vec::new();
    let file_stem = unique_stem(&stem, &mut used);
    let mut table = TableRec::new(&stem, "file");
    table.rows_source = line_count;
    table.rows_out = line_count;
    table.output_file = Some(format!("data/{file_stem}.txt"));
    let mut body = normalized;
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    ctx.write_output(
        bundle_dir,
        &format!("data/{file_stem}.txt"),
        body.as_bytes(),
        Some(line_count),
        "data",
    )
    .map_err(|e| Fail::new(3, e))?;
    ctx.tables.push(table);
    Ok(())
}
