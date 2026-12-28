//! Bundle orchestration: pack (build in <out>.partial, rename on
//! success), check (triage without writing a bundle), verify
//! (hashes + row counts + reconciliation), receipt summary.

use crate::core::{Ctx, Fail, Opts, Sev};
use crate::i18n::{check_zh, localize, severity_zh, status_zh, Lang};
use crate::json::{parse, Json};
use crate::sha256::sha256_hex;
use crate::sniff::{detect, extension_of, format_from_extension, Format};
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct PackOutcome {
    pub receipt: Json,
    pub exit_code: i32,
    pub out_dir: PathBuf,
}

fn partial_path(out: &Path) -> PathBuf {
    let mut s = out.as_os_str().to_os_string();
    s.push(".partial");
    PathBuf::from(s)
}

fn dir_nonempty(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some())
}

pub fn pack(input: &Path, out: &Path, opts: &Opts) -> Result<PackOutcome, Fail> {
    let bytes = std::fs::read(input)
        .map_err(|e| Fail::new(2, format!("cannot read {}: {e}", input.display())))?;
    if out.exists() && !opts.force && (out.is_file() || dir_nonempty(out)) {
        return Err(Fail::new(
            2,
            format!(
                "output {} already exists and is not empty (use --force to replace)",
                out.display()
            ),
        ));
    }
    // Source hash before (and WAL sidecar), re-checked after.
    let source_hash_before = sha256_hex(&bytes);
    let wal_path = {
        let mut s = input.as_os_str().to_os_string();
        s.push("-wal");
        PathBuf::from(s)
    };
    let wal_hash_before = std::fs::read(&wal_path).ok().map(|b| sha256_hex(&b));

    let format = detect(&bytes, input)?;
    let partial = partial_path(out);
    if partial.exists() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    std::fs::create_dir_all(partial.join("data"))
        .map_err(|e| Fail::new(3, format!("cannot create {}: {e}", partial.display())))?;

    let mut ctx = Ctx::default();
    let ext = extension_of(input);
    let ext_format = format_from_extension(&ext);
    if let Some(ef) = ext_format {
        if ef != format.name() {
            ctx.check(
                "ING-FORMAT-MISMATCH",
                Sev::Warn,
                1,
                vec![],
                "extension suggests a different format than the content; packed by content",
            );
        }
    }

    // Binary content wearing a text extension (.csv/.json/.txt/...)
    // is triaged, never packed as garbage text: same NUL-density test
    // pack_txt uses, applied to every text-family format.
    let binary_nul = match format {
        Format::Csv | Format::Json | Format::Jsonl | Format::Txt => {
            crate::txtfmt::binary_suspect_nul(&bytes)
        }
        _ => None,
    };
    let pack_result = if let Some(nul) = binary_nul {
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
        Ok(())
    } else {
        match format {
            Format::Xlsx => crate::xlsx::pack_xlsx(&mut ctx, &bytes, &partial, opts),
            Format::Csv => crate::tabular::pack_csv(&mut ctx, &bytes, input, &partial, opts),
            Format::Json => crate::jsonfmt::pack_json(&mut ctx, &bytes, input, &partial, opts),
            Format::Jsonl => crate::jsonfmt::pack_jsonl(&mut ctx, &bytes, input, &partial, opts),
            Format::Txt => crate::txtfmt::pack_txt(&mut ctx, &bytes, input, &partial, opts),
            Format::Sqlite => {
                crate::sqlitefmt::pack_sqlite(&mut ctx, &bytes, input, &partial, opts)
            }
            Format::Pdf => crate::pdffmt::pack_pdf(&mut ctx, &bytes, &partial),
        }
    };

    if opts.include_original && pack_result.is_ok() {
        let name = input
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "original".into());
        let _ = ctx.write_output(
            &partial,
            &format!("original/{name}"),
            &bytes,
            None,
            "original",
        );
    }

    // Error ledger summary check.
    if !ctx.errors.is_empty() || ctx.errors_truncated > 0 {
        let n = ctx.errors.len() as u64 + ctx.errors_truncated;
        ctx.check(
            "ING-ROW-ERRORS",
            Sev::High,
            n,
            vec![],
            "error ledger is non-empty; see errors[] for locations",
        );
    }

    // Reconciliation self-check: unbalanced books = incomplete, exit 3.
    let mut reconciliation_ok = true;
    for t in &ctx.tables {
        if !t.reconciles() {
            reconciliation_ok = false;
        }
    }
    if !reconciliation_ok {
        ctx.check(
            "ING-RECONCILIATION",
            Sev::Blocker,
            1,
            vec![],
            "internal row reconciliation failed; bundle is incomplete",
        );
    }

    let failed = match &pack_result {
        Ok(()) => ctx.max_severity() == Some(Sev::Blocker),
        Err(f) => f.code == 3,
    };
    if let Err(f) = &pack_result {
        if f.code == 2 {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(Fail::new(2, f.message.clone()));
        }
        ctx.check(
            "ING-PACK-FAILED",
            Sev::Blocker,
            1,
            vec![],
            "packing failed partway; this .partial bundle is incomplete",
        );
        ctx.detail("failure", Json::s(&f.message));
    }

    let status = if failed {
        "incomplete".to_string()
    } else {
        ctx.status()
    };

    // INGEST.md (deterministic, derived from receipt content only).
    let ingest_md = render_ingest_md(input, format, &status, &ctx, opts.lang);
    ctx.write_output(&partial, "INGEST.md", ingest_md.as_bytes(), None, "doc")
        .map_err(|e| Fail::new(3, e))?;

    // Sort outputs by path for determinism; digest over path+hash list.
    ctx.outputs.sort_by(|a, b| a.path.cmp(&b.path));
    let digest_input: String = ctx
        .outputs
        .iter()
        .map(|o| format!("{} {}\n", o.path, o.sha256))
        .collect();
    let bundle_digest = sha256_hex(digest_input.as_bytes());

    let receipt = build_receipt(
        input,
        &bytes,
        &source_hash_before,
        format,
        ext_format,
        opts,
        &ctx,
        &status,
        &bundle_digest,
    );
    std::fs::write(partial.join("RECEIPT.json"), receipt.to_pretty())
        .map_err(|e| Fail::new(3, format!("cannot write RECEIPT.json: {e}")))?;

    // Source untouched?
    let after = std::fs::read(input)
        .map(|b| sha256_hex(&b))
        .unwrap_or_default();
    let wal_after = std::fs::read(&wal_path).ok().map(|b| sha256_hex(&b));
    if after != source_hash_before || wal_after != wal_hash_before {
        return Err(Fail {
            code: 3,
            message:
                "source file changed during pack (should be impossible); bundle left in .partial"
                    .into(),
            partial_dir: Some(partial),
        });
    }

    if failed {
        let msg = match &pack_result {
            Err(f) => f.message.clone(),
            Ok(()) => "bundle incomplete (blocker check); see RECEIPT.json in .partial".into(),
        };
        return Err(Fail {
            code: 3,
            message: msg,
            partial_dir: Some(partial),
        });
    }

    // Atomic-ish publish: replace target only now that build succeeded.
    if out.exists() {
        if out.is_dir() {
            std::fs::remove_dir_all(out)
                .map_err(|e| Fail::new(3, format!("cannot replace {}: {e}", out.display())))?;
        } else {
            std::fs::remove_file(out)
                .map_err(|e| Fail::new(3, format!("cannot replace {}: {e}", out.display())))?;
        }
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    std::fs::rename(&partial, out).map_err(|e| {
        Fail::new(
            3,
            format!(
                "cannot move {} to {}: {e}",
                partial.display(),
                out.display()
            ),
        )
    })?;

    let exit_code = exit_code_for(&ctx, &status, opts);
    Ok(PackOutcome {
        receipt,
        exit_code,
        out_dir: out.to_path_buf(),
    })
}

pub fn exit_code_for(ctx: &Ctx, status: &str, opts: &Opts) -> i32 {
    if status == "incomplete" {
        return 3;
    }
    if status == "triaged_not_extracted" {
        return 1;
    }
    match ctx.max_severity() {
        Some(sev) if sev >= opts.fail_on => 1,
        _ => 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_receipt(
    input: &Path,
    bytes: &[u8],
    source_hash: &str,
    format: Format,
    ext_format: Option<&str>,
    opts: &Opts,
    ctx: &Ctx,
    status: &str,
    bundle_digest: &str,
) -> Json {
    let file_name = input
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut checks: Vec<Json> = ctx.checks.iter().map(|c| c.to_json()).collect();
    // Deterministic order: severity desc, then id.
    let sev_rank = |j: &Json| match j.get("severity").and_then(|s| s.as_str()) {
        Some("blocker") => 0,
        Some("high") => 1,
        Some("warn") => 2,
        _ => 3,
    };
    checks.sort_by(|a, b| {
        sev_rank(a).cmp(&sev_rank(b)).then_with(|| {
            a.get("id")
                .and_then(|s| s.as_str())
                .cmp(&b.get("id").and_then(|s| s.as_str()))
        })
    });
    let mut detail_pairs = ctx.format_detail.clone();
    detail_pairs.sort_by(|a, b| a.0.cmp(&b.0));
    Json::obj(vec![
        ("bundle_digest", Json::s(bundle_digest)),
        ("checks", Json::Arr(checks)),
        ("errors", Json::Arr(ctx.errors.clone())),
        ("errors_truncated", Json::u(ctx.errors_truncated)),
        ("format_detail", Json::Obj(detail_pairs)),
        (
            "input",
            Json::obj(vec![
                ("bytes", Json::u(bytes.len() as u64)),
                ("file_name", Json::s(&file_name)),
                ("format_detected", Json::s(format.name())),
                (
                    "format_from_extension",
                    ext_format.map(Json::s).unwrap_or(Json::Null),
                ),
                ("sha256", Json::s(source_hash)),
            ]),
        ),
        ("losses", Json::Arr(ctx.losses.clone())),
        (
            "next_steps",
            Json::Arr(ctx.next_steps.iter().map(|s| Json::s(s)).collect()),
        ),
        (
            "options",
            Json::obj(vec![
                (
                    "delimiter",
                    opts.delimiter
                        .map(|c| {
                            Json::s(if c == '\t' {
                                "tab"
                            } else {
                                // leak-free small string via match on common cases
                                match c {
                                    ',' => ",",
                                    ';' => ";",
                                    '|' => "|",
                                    _ => "custom",
                                }
                            })
                        })
                        .unwrap_or(Json::s("auto")),
                ),
                (
                    "encoding",
                    opts.encoding
                        .as_ref()
                        .map(|e| Json::s(e))
                        .unwrap_or(Json::s("auto")),
                ),
                ("fail_on", Json::s(opts.fail_on.name())),
                ("lang", Json::s(opts.lang.name())),
                ("include_hidden", Json::Bool(opts.include_hidden)),
                ("include_original", Json::Bool(opts.include_original)),
                ("max_cell_bytes", Json::u(opts.max_cell_bytes)),
                ("max_rows", opts.max_rows.map(Json::u).unwrap_or(Json::Null)),
                (
                    "null_tokens",
                    Json::Arr(opts.null_tokens.iter().map(|t| Json::s(t)).collect()),
                ),
            ]),
        ),
        (
            "outputs",
            Json::Arr(ctx.outputs.iter().map(|o| o.to_json()).collect()),
        ),
        ("schema_version", Json::s("ingestvet.receipt/1")),
        ("see_also", Json::Arr(ctx.see_also.clone())),
        ("status", Json::s(status)),
        (
            "tables",
            Json::Arr(ctx.tables.iter().map(|t| t.to_json()).collect()),
        ),
        (
            "tool",
            Json::obj(vec![
                ("name", Json::s("ingestvet")),
                ("version", Json::s(VERSION)),
            ]),
        ),
    ])
}

fn render_ingest_md(input: &Path, format: Format, status: &str, ctx: &Ctx, lang: Lang) -> String {
    let zh = lang.is_zh();
    let file_name = input
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut s = String::new();
    if zh {
        s.push_str("# ingestvet 数据包\n\n");
        s.push_str(&format!(
            "- 来源：`{file_name}`（检测格式：{}）\n",
            format.name()
        ));
        s.push_str(&format!("- 状态：**{}**（{status}）\n", status_zh(status)));
        s.push_str("- 先读 `RECEIPT.json`。它列明包含、排除、丢失与变形了什么。\n");
    } else {
        s.push_str("# ingestvet bundle\n\n");
        s.push_str(&format!(
            "- Source: `{file_name}` (detected format: {})\n",
            format.name()
        ));
        s.push_str(&format!("- Status: **{status}**\n"));
        s.push_str(
            "- Read `RECEIPT.json` first. It lists what is included, excluded, lost or transformed.\n",
        );
    }
    match (status, zh) {
        ("triaged_not_extracted", false) => {
            s.push_str("- **Content was NOT extracted** (triage only). Do not claim to have read the source content.\n");
        }
        ("incomplete", false) => {
            s.push_str("- **This bundle is incomplete.** Do not treat it as the full data.\n");
        }
        ("complete_with_warnings", false) => {
            s.push_str("- Data is packed, but checks/losses in the receipt must be read before drawing conclusions.\n");
        }
        (_, false) => {
            s.push_str("- Data is packed completely per the receipt.\n");
        }
        ("triaged_not_extracted", true) => {
            s.push_str("- **内容未提取**（仅分诊）。不要声称读过源内容。\n");
        }
        ("incomplete", true) => {
            s.push_str("- **这个包不完整。**不要把它当完整数据。\n");
        }
        ("complete_with_warnings", true) => {
            s.push_str("- 数据已打包，但下结论前必须先读回执里的检查项/损失。\n");
        }
        (_, true) => {
            s.push_str("- 数据已按回执完整打包（体检通过）。\n");
        }
    }
    if !ctx.tables.is_empty() {
        s.push_str(if zh {
            "\n## 表\n\n"
        } else {
            "\n## Tables\n\n"
        });
        for t in &ctx.tables {
            if t.included {
                if zh {
                    s.push_str(&format!(
                        "- `{}`（{}）-> `{}`：{}/{} 行{}\n",
                        t.source_name,
                        t.kind,
                        t.output_file.as_deref().unwrap_or("-"),
                        t.rows_out,
                        t.rows_source,
                        if t.hidden { "［源中隐藏］" } else { "" }
                    ));
                } else {
                    s.push_str(&format!(
                        "- `{}` ({}) -> `{}`: {} of {} rows{}\n",
                        t.source_name,
                        t.kind,
                        t.output_file.as_deref().unwrap_or("-"),
                        t.rows_out,
                        t.rows_source,
                        if t.hidden { " [hidden in source]" } else { "" }
                    ));
                }
            } else if zh {
                s.push_str(&format!(
                    "- `{}`（{}）已排除（{}）：{} 行未打包\n",
                    t.source_name,
                    t.kind,
                    t.exclude_reason.as_deref().unwrap_or("excluded"),
                    t.rows_excluded
                ));
            } else {
                s.push_str(&format!(
                    "- `{}` ({}) EXCLUDED ({}): {} rows not packed\n",
                    t.source_name,
                    t.kind,
                    t.exclude_reason.as_deref().unwrap_or("excluded"),
                    t.rows_excluded
                ));
            }
        }
    }
    if !ctx.checks.is_empty() {
        s.push_str(if zh {
            "\n## 体检检查项\n\n"
        } else {
            "\n## Checks\n\n"
        });
        let mut checks: Vec<_> = ctx.checks.iter().collect();
        checks.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.id.cmp(&b.id)));
        for c in checks {
            if zh {
                s.push_str(&format!(
                    "- [{}] {} x{}：{}\n",
                    severity_zh(c.severity.name()),
                    c.id,
                    c.count,
                    check_zh(&c.id, &c.message)
                ));
            } else {
                s.push_str(&format!(
                    "- [{}] {} x{}: {}\n",
                    c.severity.name(),
                    c.id,
                    c.count,
                    c.message
                ));
            }
        }
    }
    if !ctx.losses.is_empty() {
        s.push_str(if zh {
            "\n## 损失 / 排除\n\n"
        } else {
            "\n## Losses / exclusions\n\n"
        });
        for l in &ctx.losses {
            let detail = l.get("detail").and_then(|d| d.as_str()).unwrap_or("");
            let rec = l.get("recoverable_by").and_then(|d| d.as_str());
            if zh {
                let rec = rec
                    .map(|r| format!("（{}）", localize(lang, r)))
                    .unwrap_or_default();
                s.push_str(&format!("- {}{rec}\n", localize(lang, detail)));
            } else {
                let rec = rec
                    .map(|r| format!(" (recoverable: {r})"))
                    .unwrap_or_default();
                s.push_str(&format!("- {detail}{rec}\n"));
            }
        }
    }
    if !ctx.next_steps.is_empty() {
        s.push_str(if zh {
            "\n## 下一步（修复建议）\n\n"
        } else {
            "\n## Next steps\n\n"
        });
        for n in &ctx.next_steps {
            s.push_str(&format!("- {}\n", localize(lang, n)));
        }
    }
    if zh {
        s.push_str("\n随时用 `ingestvet verify <包目录>` 复核这个包。\n");
    } else {
        s.push_str("\nVerify this bundle any time with `ingestvet verify <bundle-dir>`.\n");
    }
    s
}

// ---------------- verify ----------------

pub struct VerifyOutcome {
    pub ok: bool,
    pub failures: Vec<String>,
    pub receipt: Option<Json>,
}

pub fn verify(bundle: &Path) -> VerifyOutcome {
    let mut failures: Vec<String> = Vec::new();
    let receipt_path = bundle.join("RECEIPT.json");
    let receipt_text = match std::fs::read_to_string(&receipt_path) {
        Ok(t) => t,
        Err(e) => {
            return VerifyOutcome {
                ok: false,
                failures: vec![format!("cannot read RECEIPT.json: {e}")],
                receipt: None,
            }
        }
    };
    let receipt = match parse(&receipt_text) {
        Ok((v, _)) => v,
        Err(e) => {
            return VerifyOutcome {
                ok: false,
                failures: vec![format!("RECEIPT.json is not valid JSON: {e}")],
                receipt: None,
            }
        }
    };
    if receipt.get("schema_version").and_then(|v| v.as_str()) != Some("ingestvet.receipt/1") {
        failures.push("schema_version is not ingestvet.receipt/1".to_string());
    }
    // Required fields must be present and non-empty; a receipt with
    // blank identity fields is not a receipt worth trusting.
    let is_hex64 = |v: Option<&str>| {
        v.is_some_and(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
    };
    if !is_hex64(receipt.get("bundle_digest").and_then(|v| v.as_str())) {
        failures.push("bundle_digest missing or not a SHA-256 hex string".to_string());
    }
    let status = receipt
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if !matches!(
        status.as_str(),
        "complete" | "complete_with_warnings" | "incomplete" | "triaged_not_extracted"
    ) {
        failures.push(format!("status '{status}' is not a known receipt status"));
    }
    for (obj, field) in [("tool", "name"), ("tool", "version")] {
        if receipt
            .get(obj)
            .and_then(|o| o.get(field))
            .and_then(|v| v.as_str())
            .map_or(true, |v| v.is_empty())
        {
            failures.push(format!("{obj}.{field} missing or empty"));
        }
    }
    let input = receipt.get("input");
    for field in ["file_name", "format_detected"] {
        if input
            .and_then(|o| o.get(field))
            .and_then(|v| v.as_str())
            .map_or(true, |v| v.is_empty())
        {
            failures.push(format!("input.{field} missing or empty"));
        }
    }
    if !is_hex64(input.and_then(|o| o.get("sha256")).and_then(|v| v.as_str())) {
        failures.push("input.sha256 missing or not a SHA-256 hex string".to_string());
    }
    if input
        .and_then(|o| o.get("bytes"))
        .and_then(|v| v.as_u64())
        .is_none()
    {
        failures.push("input.bytes missing".to_string());
    }
    for field in [
        "checks",
        "errors",
        "losses",
        "next_steps",
        "outputs",
        "see_also",
        "tables",
    ] {
        if receipt.get(field).and_then(|v| v.as_arr()).is_none() {
            failures.push(format!("{field} missing or not an array"));
        }
    }
    if receipt.get("options").is_none() || receipt.get("format_detail").is_none() {
        failures.push("options/format_detail missing".to_string());
    }
    // checks[] entries must be well-formed, and status must agree
    // with them: complete means no warn/high/blocker check, no error
    // ledger, no losses and no excluded table; a blocker means
    // incomplete; pdf/binary triage means triaged_not_extracted.
    let checks = receipt
        .get("checks")
        .and_then(|o| o.as_arr().cloned())
        .unwrap_or_default();
    let mut max_sev: Option<Sev> = None;
    for c in &checks {
        let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if id.is_empty()
            || c.get("message")
                .and_then(|v| v.as_str())
                .map_or(true, |m| m.is_empty())
            || c.get("count")
                .and_then(|v| v.as_u64())
                .map_or(true, |n| n == 0)
        {
            failures.push(format!("check '{id}' has empty id/message or zero count"));
        }
        match c
            .get("severity")
            .and_then(|v| v.as_str())
            .and_then(Sev::parse)
        {
            Some(sev) => max_sev = Some(max_sev.map_or(sev, |m: Sev| m.max(sev))),
            None => failures.push(format!("check '{id}' has unknown severity")),
        }
    }
    let tables_pre = receipt
        .get("tables")
        .and_then(|o| o.as_arr().cloned())
        .unwrap_or_default();
    let any_excluded = tables_pre
        .iter()
        .any(|t| t.get("included").and_then(|v| v.as_bool()) == Some(false));
    let errors_nonempty = receipt
        .get("errors")
        .and_then(|v| v.as_arr())
        .is_some_and(|a| !a.is_empty())
        || receipt
            .get("errors_truncated")
            .and_then(|v| v.as_u64())
            .is_some_and(|n| n > 0);
    let losses_nonempty = receipt
        .get("losses")
        .and_then(|v| v.as_arr())
        .is_some_and(|a| !a.is_empty());
    let format_detected = input
        .and_then(|o| o.get("format_detected"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let binary_suspect = receipt
        .get("format_detail")
        .and_then(|d| d.get("binary_suspect"))
        .and_then(|v| v.as_bool())
        == Some(true);
    if status == "triaged_not_extracted" {
        if format_detected != "pdf" && !binary_suspect {
            failures.push(
                "status is triaged_not_extracted but input is neither pdf nor binary-suspect"
                    .to_string(),
            );
        }
    } else {
        if format_detected == "pdf" || binary_suspect {
            failures.push(
                "pdf/binary-suspect input must have status triaged_not_extracted".to_string(),
            );
        }
        let derived = match max_sev {
            Some(Sev::Blocker) => "incomplete",
            Some(Sev::Warn) | Some(Sev::High) => "complete_with_warnings",
            _ => "complete",
        };
        if status != derived {
            failures.push(format!(
                "status '{status}' disagrees with checks (expected '{derived}')"
            ));
        }
        if status == "complete" && (any_excluded || errors_nonempty || losses_nonempty) {
            failures.push(
                "status is complete but tables are excluded or errors/losses are registered"
                    .to_string(),
            );
        }
    }
    // Outputs: existence, hash, size, jsonl line counts + validity.
    let outputs = receipt
        .get("outputs")
        .and_then(|o| o.as_arr().cloned())
        .unwrap_or_default();
    let mut digest_lines: Vec<(String, String)> = Vec::new();
    let mut data_rows_sum: u64 = 0;
    if outputs.is_empty() {
        failures.push("outputs is empty; a bundle always contains at least INGEST.md".to_string());
    }
    let mut seen_paths: Vec<String> = Vec::new();
    for o in &outputs {
        let path = o.get("path").and_then(|p| p.as_str()).unwrap_or("");
        let expected_hash = o.get("sha256").and_then(|p| p.as_str()).unwrap_or("");
        let expected_bytes = o.get("bytes").and_then(|p| p.as_u64());
        let kind = o.get("kind").and_then(|p| p.as_str()).unwrap_or("");
        if path.is_empty() || kind.is_empty() || !is_hex64(Some(expected_hash)) {
            failures.push(format!("output '{path}' has empty path/kind or bad sha256"));
            continue;
        }
        if path.starts_with('/') || path.split('/').any(|seg| seg == ".." || seg.is_empty()) {
            failures.push(format!(
                "output '{path}' is not a safe bundle-relative path"
            ));
            continue;
        }
        if seen_paths.iter().any(|p| p == path) {
            failures.push(format!("output '{path}' is registered twice"));
        }
        seen_paths.push(path.to_string());
        if status == "triaged_not_extracted" && kind == "data" {
            failures.push(format!(
                "triaged bundle must not contain data output '{path}'"
            ));
        }
        let full = bundle.join(path);
        match std::fs::read(&full) {
            Ok(bytes) => {
                let hash = sha256_hex(&bytes);
                if hash != expected_hash {
                    failures.push(format!("{path}: sha256 mismatch (file was modified)"));
                }
                if expected_bytes != Some(bytes.len() as u64) {
                    failures.push(format!("{path}: byte size mismatch"));
                }
                digest_lines.push((path.to_string(), expected_hash.to_string()));
                if kind == "data" {
                    if let Some(rows) = o.get("rows").and_then(|r| r.as_u64()) {
                        data_rows_sum += rows;
                        if path.ends_with(".jsonl") {
                            let text = String::from_utf8_lossy(&bytes);
                            let mut count = 0u64;
                            for (i, line) in text.lines().enumerate() {
                                if line.is_empty() {
                                    continue;
                                }
                                count += 1;
                                if parse(line).is_err() {
                                    failures
                                        .push(format!("{path}: line {} is not valid JSON", i + 1));
                                    break;
                                }
                            }
                            if count != rows {
                                failures.push(format!(
                                    "{path}: line count {count} != receipt rows {rows}"
                                ));
                            }
                        }
                    }
                }
            }
            Err(_) => failures.push(format!("{path}: missing from bundle")),
        }
    }
    // bundle_digest recomputation (over receipt's declared list).
    digest_lines.sort();
    let digest_input: String = digest_lines
        .iter()
        .map(|(p, h)| format!("{p} {h}\n"))
        .collect();
    let recomputed = sha256_hex(digest_input.as_bytes());
    if receipt.get("bundle_digest").and_then(|d| d.as_str()) != Some(recomputed.as_str()) {
        failures.push("bundle_digest does not recompute from outputs list".to_string());
    }
    // Reconciliation per table + global.
    let tables = receipt
        .get("tables")
        .and_then(|o| o.as_arr().cloned())
        .unwrap_or_default();
    let mut tables_rows_out: u64 = 0;
    for t in &tables {
        let name = t.get("source_name").and_then(|n| n.as_str()).unwrap_or("?");
        let src = t.get("rows_source").and_then(|n| n.as_u64()).unwrap_or(0);
        let out = t.get("rows_out").and_then(|n| n.as_u64()).unwrap_or(0);
        let exc = t.get("rows_excluded").and_then(|n| n.as_u64()).unwrap_or(0);
        let err = t.get("rows_errored").and_then(|n| n.as_u64()).unwrap_or(0);
        if src != out + exc + err {
            failures.push(format!(
                "table '{name}': reconciliation fails ({src} != {out}+{exc}+{err})"
            ));
        }
        tables_rows_out += out;
    }
    if !tables.is_empty() && data_rows_sum != tables_rows_out {
        failures.push(format!(
            "global reconciliation fails: data outputs rows {data_rows_sum} != tables rows_out {tables_rows_out}"
        ));
    }
    // tables <-> outputs cross-check: an included table's output_file
    // must be a registered data output; an excluded table must carry
    // a reason and no output; every data output must belong to a table.
    let data_paths: Vec<&str> = outputs
        .iter()
        .filter(|o| o.get("kind").and_then(|k| k.as_str()) == Some("data"))
        .filter_map(|o| o.get("path").and_then(|p| p.as_str()))
        .collect();
    let mut table_output_files: Vec<&str> = Vec::new();
    for t in &tables {
        let name = t.get("source_name").and_then(|n| n.as_str()).unwrap_or("?");
        if name.is_empty()
            || t.get("kind")
                .and_then(|n| n.as_str())
                .map_or(true, |k| k.is_empty())
        {
            failures.push(format!("table '{name}' has empty source_name/kind"));
        }
        let included = t.get("included").and_then(|v| v.as_bool());
        let output_file = t.get("output_file").and_then(|v| v.as_str());
        match included {
            Some(true) => match output_file {
                Some(f) if data_paths.contains(&f) => table_output_files.push(f),
                Some(f) => failures.push(format!(
                    "table '{name}': output_file '{f}' is not a registered data output"
                )),
                None => failures.push(format!(
                    "table '{name}': included but output_file is missing"
                )),
            },
            Some(false) => {
                if t.get("exclude_reason")
                    .and_then(|v| v.as_str())
                    .map_or(true, |r| r.is_empty())
                {
                    failures.push(format!("table '{name}': excluded without a reason"));
                }
                if output_file.is_some() {
                    failures.push(format!("table '{name}': excluded but output_file is set"));
                }
                if t.get("rows_out")
                    .and_then(|v| v.as_u64())
                    .is_some_and(|n| n > 0)
                {
                    failures.push(format!("table '{name}': excluded but rows_out > 0"));
                }
            }
            None => failures.push(format!("table '{name}': included flag missing")),
        }
    }
    for f in &data_paths {
        if !table_output_files.contains(f) {
            failures.push(format!("data output '{f}' belongs to no table"));
        }
    }
    // Bidirectional: every file actually in the bundle must be
    // registered in outputs[] (RECEIPT.json itself excepted). An
    // unregistered file is exactly how smuggled data would hide.
    fn walk(dir: &Path, base: &Path, acc: &mut Vec<String>, failures: &mut Vec<String>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) => {
                failures.push(format!("cannot list {}: {e}", dir.display()));
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(ft) if ft.is_symlink() => failures.push(format!(
                    "{}: symlink in bundle is not allowed",
                    path.display()
                )),
                Ok(ft) if ft.is_dir() => walk(&path, base, acc, failures),
                Ok(_) => {
                    if let Ok(rel) = path.strip_prefix(base) {
                        acc.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                }
                Err(e) => failures.push(format!("cannot stat {}: {e}", path.display())),
            }
        }
    }
    let mut on_disk: Vec<String> = Vec::new();
    walk(bundle, bundle, &mut on_disk, &mut failures);
    for f in &on_disk {
        if f != "RECEIPT.json" && !seen_paths.iter().any(|p| p == f) {
            failures.push(format!(
                "{f}: present in bundle but not registered in outputs"
            ));
        }
    }
    VerifyOutcome {
        ok: failures.is_empty(),
        failures,
        receipt: Some(receipt),
    }
}

// ---------------- check (triage, no bundle written) ----------------

pub fn check(input: &Path, opts: &Opts) -> Result<(Json, i32), Fail> {
    let bytes = std::fs::read(input)
        .map_err(|e| Fail::new(2, format!("cannot read {}: {e}", input.display())))?;
    let format = detect(&bytes, input)?;
    let ext = extension_of(input);
    let ext_format = format_from_extension(&ext);
    let mut ctx = Ctx::default();
    if let Some(ef) = ext_format {
        if ef != format.name() {
            ctx.check(
                "ING-FORMAT-MISMATCH",
                Sev::Warn,
                1,
                vec![],
                "extension suggests a different format than the content",
            );
        }
    }
    let mut tables_json: Vec<Json> = Vec::new();
    // Binary content wearing a text extension: triage only, using
    // the same NUL-density test as pack. Never report complete.
    let binary_nul = match format {
        Format::Csv | Format::Json | Format::Jsonl | Format::Txt => {
            crate::txtfmt::binary_suspect_nul(&bytes)
        }
        _ => None,
    };
    if let Some(nul) = binary_nul {
        ctx.status_override = Some("triaged_not_extracted".to_string());
        ctx.check(
            "ING-TEXT-BINARY-SUSPECT",
            Sev::High,
            nul,
            vec![],
            "NUL bytes suggest binary content, not text; content would NOT be packed",
        );
        ctx.detail("nul_bytes", Json::u(nul));
        ctx.detail("binary_suspect", Json::Bool(true));
    } else {
        match format {
            Format::Xlsx => {
                let wb = crate::xlsx::parse_workbook(&bytes)?;
                ctx.detail("date1904", Json::Bool(wb.date1904));
                ctx.detail("external_links", Json::u(wb.external_links));
                crate::xlsx::register_unpacked(&mut ctx, &wb);
                let mut hidden = 0u64;
                let mut hidden_names = Vec::new();
                for meta in &wb.sheets {
                    let sheet = crate::xlsx::parse_sheet(&wb, meta)?;
                    let is_hidden = meta.state != "visible";
                    if is_hidden {
                        hidden += 1;
                        hidden_names.push(meta.name.clone());
                    }
                    if !is_hidden || opts.include_hidden {
                        let named = crate::core::dedupe_headers(&crate::xlsx::sheet_raw_headers(
                            &wb, &sheet,
                        ));
                        let header_row = sheet.header_row.unwrap_or(1);
                        crate::core::register_header_renames(&mut ctx, &named, |i| {
                            format!(
                                "{}!{}{}",
                                meta.name,
                                crate::util::index_to_col_letters(i),
                                header_row
                            )
                        });
                    }
                    tables_json.push(Json::obj(vec![
                        ("hidden", Json::Bool(is_hidden)),
                        ("kind", Json::s("sheet")),
                        ("name", Json::s(&meta.name)),
                        ("rows_estimate", Json::u(sheet.data_rows())),
                        ("sheet_state", Json::s(&meta.state)),
                    ]));
                }
                if hidden > 0 && opts.include_hidden {
                    ctx.check(
                        "ING-XLSX-HIDDEN-INCLUDED",
                        Sev::Warn,
                        hidden,
                        hidden_names.clone(),
                        "hidden/veryHidden sheets would be packed because --include-hidden was passed",
                    );
                }
                if hidden > 0 && !opts.include_hidden {
                    ctx.check(
                        "ING-XLSX-HIDDEN-SHEET",
                        Sev::High,
                        hidden,
                        hidden_names,
                        "hidden/veryHidden sheets would be excluded by default; use --include-hidden to pack them",
                    );
                }
            }
            Format::Csv => {
                let decoded = crate::textenc::decode(&bytes, opts.encoding.as_deref())
                    .map_err(|e| Fail::new(2, e))?;
                crate::textenc::register(&mut ctx, &decoded);
                let delim = opts
                    .delimiter
                    .or_else(|| crate::tabular::sniff_delimiter(&decoded.text))
                    .unwrap_or(',');
                ctx.detail(
                    "delimiter",
                    Json::s(match delim {
                        '\t' => "tab",
                        ';' => ";",
                        '|' => "|",
                        _ => ",",
                    }),
                );
                let rows = crate::tabular::parse_csv(&decoded.text, delim);
                if let Some(header) = rows.first() {
                    let named = crate::core::dedupe_headers(header);
                    crate::core::register_header_renames(&mut ctx, &named, |i| {
                        format!("column {}", i + 1)
                    });
                }
                let width = rows.first().map(|r| r.len()).unwrap_or(0);
                let ragged = rows.iter().skip(1).filter(|r| r.len() != width).count() as u64;
                if ragged > 0 {
                    ctx.check(
                        "ING-CSV-RAGGED",
                        Sev::High,
                        ragged,
                        vec![],
                        "rows whose field count differs from the header",
                    );
                }
                tables_json.push(Json::obj(vec![
                    ("columns", Json::u(width as u64)),
                    ("kind", Json::s("file")),
                    (
                        "name",
                        Json::s(
                            &input
                                .file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                        ),
                    ),
                    (
                        "rows_estimate",
                        Json::u(rows.len().saturating_sub(1) as u64),
                    ),
                ]));
            }
            Format::Json => {
                let decoded = crate::textenc::decode(&bytes, opts.encoding.as_deref())
                    .map_err(|e| Fail::new(2, e))?;
                crate::textenc::register(&mut ctx, &decoded);
                match parse(decoded.text.trim()) {
                    Ok((v, report)) => {
                        if report.duplicate_count > 0 {
                            ctx.check(
                                "ING-JSON-DUPLICATE-KEY",
                                Sev::High,
                                report.duplicate_count,
                                report.duplicate_keys.clone(),
                                "duplicate object keys; last value would be kept",
                            );
                        }
                        ctx.detail(
                            "top_level",
                            Json::s(match v {
                                Json::Arr(_) => "array",
                                Json::Obj(_) => "object",
                                _ => "scalar",
                            }),
                        );
                    }
                    Err(e) => {
                        return Err(Fail::new(3, format!("invalid JSON: {e}")));
                    }
                }
            }
            Format::Jsonl => {
                let decoded = crate::textenc::decode(&bytes, opts.encoding.as_deref())
                    .map_err(|e| Fail::new(2, e))?;
                crate::textenc::register(&mut ctx, &decoded);
                let mut bad = 0u64;
                let mut total = 0u64;
                for line in decoded.text.lines() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    total += 1;
                    if parse(line.trim()).is_err() {
                        bad += 1;
                    }
                }
                if bad > 0 {
                    ctx.check(
                        "ING-JSONL-BAD-LINE",
                        Sev::High,
                        bad,
                        vec![],
                        "lines that are not valid JSON",
                    );
                }
                ctx.detail("lines", Json::u(total));
            }
            Format::Txt => {
                let decoded = crate::textenc::decode(&bytes, opts.encoding.as_deref())
                    .map_err(|e| Fail::new(2, e))?;
                crate::textenc::register(&mut ctx, &decoded);
                ctx.detail("lines", Json::u(decoded.text.lines().count() as u64));
            }
            Format::Sqlite => {
                let wal_mode = bytes.get(18) == Some(&2) || bytes.get(19) == Some(&2);
                let (conn, tmp, wal_present, wal_bytes) =
                    crate::sqlitefmt::open_copy(input, &bytes)?;
                let info = crate::sqlitefmt::inspect(&conn);
                if let Ok(info_ref) = &info {
                    for (name, _kind, _rows) in &info_ref.tables {
                        let named = crate::core::dedupe_headers(&crate::sqlitefmt::column_names(
                            &conn, name,
                        ));
                        crate::core::register_header_renames(&mut ctx, &named, |i| {
                            format!("{name} column {}", i + 1)
                        });
                    }
                }
                drop(conn);
                let _ = std::fs::remove_dir_all(&tmp);
                let info = info?;
                ctx.detail("wal_present", Json::Bool(wal_present));
                ctx.detail("wal_bytes", Json::u(wal_bytes));
                ctx.detail("wal_mode", Json::Bool(wal_mode));
                ctx.detail("freelist_count", Json::u(info.freelist_count));
                ctx.detail("integrity_check", Json::s(&info.integrity));
                if wal_present {
                    ctx.check(
                        "ING-SQLITE-WAL-PRESENT",
                        Sev::Warn,
                        1,
                        vec![],
                        "newest rows live partly in the -wal sidecar",
                    );
                } else if wal_mode {
                    ctx.check(
                        "ING-SQLITE-WAL-MISSING",
                        Sev::High,
                        1,
                        vec![],
                        "WAL-mode database without -wal sidecar; data may miss newest transactions",
                    );
                }
                if info.freelist_count > 0 {
                    ctx.check(
                        "ING-SQLITE-FREELIST",
                        Sev::Warn,
                        info.freelist_count,
                        vec![],
                        "freelist pages may retain deleted row content",
                    );
                }
                for (name, kind, rows) in &info.tables {
                    tables_json.push(Json::obj(vec![
                        ("kind", Json::s(kind)),
                        ("name", Json::s(name)),
                        ("rows_estimate", Json::u(*rows)),
                    ]));
                }
            }
            Format::Pdf => {
                let t = crate::pdffmt::triage(&bytes);
                ctx.detail("pdf", crate::pdffmt::triage_json(&t));
                ctx.status_override = Some("triaged_not_extracted".to_string());
                if t.scanned_suspect {
                    ctx.check(
                        "ING-PDF-SCANNED-SUSPECT",
                        Sev::High,
                        1,
                        vec![],
                        "no text layer but page images present: likely a scan; OCR required",
                    );
                }
                if t.encrypted {
                    ctx.check(
                        "ING-PDF-ENCRYPTED",
                        Sev::High,
                        1,
                        vec![],
                        "PDF is encrypted",
                    );
                }
            }
        }
    }
    let mut detail_pairs = ctx.format_detail.clone();
    detail_pairs.sort_by(|a, b| a.0.cmp(&b.0));
    // PDF / binary triage extracted nothing, so check always exits 1
    // for it -- even a clean text-layer PDF with no other checks.
    let exit = if ctx.status_override.as_deref() == Some("triaged_not_extracted") {
        1
    } else {
        match ctx.max_severity() {
            Some(sev) if sev >= opts.fail_on => 1,
            _ => 0,
        }
    };
    let obj = Json::obj(vec![
        (
            "checks_preview",
            Json::Arr(ctx.checks.iter().map(|c| c.to_json()).collect()),
        ),
        ("format_detail", Json::Obj(detail_pairs)),
        (
            "input",
            Json::obj(vec![
                ("bytes", Json::u(bytes.len() as u64)),
                (
                    "file_name",
                    Json::s(
                        &input
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    ),
                ),
                ("format_detected", Json::s(format.name())),
                (
                    "format_from_extension",
                    ext_format.map(Json::s).unwrap_or(Json::Null),
                ),
                ("sha256", Json::s(&sha256_hex(&bytes))),
            ]),
        ),
        ("tables", Json::Arr(tables_json)),
        (
            "would_status",
            Json::s(
                ctx.status_override
                    .as_deref()
                    .unwrap_or(match ctx.max_severity() {
                        Some(Sev::Warn) | Some(Sev::High) => "complete_with_warnings",
                        Some(Sev::Blocker) => "incomplete",
                        _ => "complete",
                    }),
            ),
        ),
    ]);
    Ok((obj, exit))
}

pub fn read_receipt(bundle: &Path) -> Result<Json, Fail> {
    let text = std::fs::read_to_string(bundle.join("RECEIPT.json")).map_err(|e| {
        Fail::new(
            2,
            format!("cannot read {}/RECEIPT.json: {e}", bundle.display()),
        )
    })?;
    let (v, _) = parse(&text).map_err(|e| Fail::new(4, format!("RECEIPT.json invalid: {e}")))?;
    Ok(v)
}

/// Human summary of a receipt (also used by MCP ingest_pack).
pub fn receipt_summary(receipt: &Json) -> String {
    receipt_summary_lang(receipt, Lang::En)
}

pub fn receipt_summary_lang(receipt: &Json, lang: Lang) -> String {
    let zh = lang.is_zh();
    let mut s = String::new();
    let status = receipt
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    let input = receipt.get("input");
    let name = input
        .and_then(|i| i.get("file_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    let fmt = input
        .and_then(|i| i.get("format_detected"))
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    if zh {
        s.push_str(&format!(
            "{name}（{fmt}）-> {}（{status}）\n",
            status_zh(status)
        ));
    } else {
        s.push_str(&format!("{name} ({fmt}) -> {status}\n"));
    }
    if let Some(tables) = receipt.get("tables").and_then(|t| t.as_arr()) {
        for t in tables {
            let n = t.get("source_name").and_then(|v| v.as_str()).unwrap_or("?");
            let included = t.get("included").and_then(|v| v.as_bool()).unwrap_or(true);
            let out = t.get("rows_out").and_then(|v| v.as_u64()).unwrap_or(0);
            let src = t.get("rows_source").and_then(|v| v.as_u64()).unwrap_or(0);
            if included {
                if zh {
                    s.push_str(&format!("  表 {n}：{out}/{src} 行\n"));
                } else {
                    s.push_str(&format!("  table {n}: {out}/{src} rows\n"));
                }
            } else {
                let reason = t
                    .get("exclude_reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("excluded");
                if zh {
                    s.push_str(&format!("  表 {n}：已排除（{reason}），{src} 行\n"));
                } else {
                    s.push_str(&format!("  table {n}: EXCLUDED ({reason}), {src} rows\n"));
                }
            }
        }
    }
    if let Some(checks) = receipt.get("checks").and_then(|t| t.as_arr()) {
        if zh && !checks.is_empty() {
            s.push_str("  体检检查项：\n");
        }
        for c in checks {
            let sev = c.get("severity").and_then(|v| v.as_str()).unwrap_or("?");
            let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("?");
            let count = c.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
            let message = c.get("message").and_then(|v| v.as_str()).unwrap_or("");
            if zh {
                s.push_str(&format!(
                    "  [{}] {} x{}：{}\n",
                    severity_zh(sev),
                    id,
                    count,
                    check_zh(id, message)
                ));
            } else {
                s.push_str(&format!("  [{sev}] {id} x{count}: {message}\n"));
            }
        }
    }
    if let Some(d) = receipt.get("bundle_digest").and_then(|v| v.as_str()) {
        s.push_str(&format!("  bundle_digest: {d}\n"));
    }
    s
}
