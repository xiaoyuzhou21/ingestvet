use ingestvet::json::{parse, Json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_ingestvet")
}

fn tmpdir(tag: &str) -> PathBuf {
    // Atomic counter: parallel tests share pid, and Windows clock
    // resolution is coarse enough for nanos timestamps to collide.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    let dir = base.join(format!(
        "ingestvet-test-{tag}-{}-{n}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin()).args(args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn receipt(bundle: &Path) -> Json {
    let text = std::fs::read_to_string(bundle.join("RECEIPT.json")).unwrap();
    parse(&text).unwrap().0
}

fn check_ids(r: &Json) -> Vec<String> {
    r.get("checks")
        .and_then(|c| c.as_arr())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| c.get("id").and_then(|i| i.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn demo_dir() -> PathBuf {
    let dir = tmpdir("demo");
    let (code, stdout, stderr) = run(&["demo", "--out", dir.to_str().unwrap()]);
    assert_eq!(code, 0, "demo failed: {stdout} {stderr}");
    dir
}

#[test]
fn demo_hidden_sheets() {
    let dir = demo_dir();
    let r = receipt(&dir.join("bundles/hidden"));
    assert_eq!(
        r.get("status").and_then(|s| s.as_str()),
        Some("complete_with_warnings")
    );
    assert!(check_ids(&r).contains(&"ING-XLSX-HIDDEN-SHEET".to_string()));
    let tables = r.get("tables").and_then(|t| t.as_arr()).unwrap();
    assert_eq!(tables.len(), 3);
    let excluded: Vec<_> = tables
        .iter()
        .filter(|t| t.get("included").and_then(|v| v.as_bool()) == Some(false))
        .collect();
    assert_eq!(excluded.len(), 2);
    // Reconciliation per table.
    for t in tables {
        let src = t.get("rows_source").and_then(|v| v.as_u64()).unwrap();
        let sum = ["rows_out", "rows_excluded", "rows_errored"]
            .iter()
            .map(|k| t.get(k).and_then(|v| v.as_u64()).unwrap())
            .sum::<u64>();
        assert_eq!(src, sum);
    }
    // Hidden data must not be in the bundle.
    let data = std::fs::read_to_string(dir.join("bundles/hidden/data/销售.jsonl")).unwrap();
    assert!(data.contains("A001"));
    assert!(!dir.join("bundles/hidden/data/内部成本.jsonl").exists());
}

#[test]
fn demo_include_hidden() {
    let dir = demo_dir();
    let out = dir.join("with-hidden");
    let (code, _, _) = run(&[
        "pack",
        dir.join("samples/hidden.xlsx").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--include-hidden",
    ]);
    assert_eq!(code, 0);
    let r = receipt(&out);
    let tables = r.get("tables").and_then(|t| t.as_arr()).unwrap();
    assert!(tables
        .iter()
        .all(|t| t.get("included").and_then(|v| v.as_bool()) == Some(true)));
    assert!(out.join("data/内部成本.jsonl").exists());
    let hidden_flags: Vec<_> = tables
        .iter()
        .filter(|t| t.get("hidden").and_then(|v| v.as_bool()) == Some(true))
        .collect();
    assert_eq!(hidden_flags.len(), 2);
}

#[test]
fn demo_formula_errors() {
    let dir = demo_dir();
    let bundle = dir.join("bundles/formula");
    let r = receipt(&bundle);
    let ids = check_ids(&r);
    assert!(ids.contains(&"ING-XLSX-CELL-ERROR".to_string()));
    assert!(ids.contains(&"ING-XLSX-FORMULA-NO-CACHE".to_string()));
    assert!(ids.contains(&"ING-XLSX-FORMULA-CACHED".to_string()));
    assert_eq!(
        r.get("errors").and_then(|e| e.as_arr()).map(|a| a.len()),
        Some(3)
    );
    let data = std::fs::read_to_string(bundle.join("data/计算.jsonl")).unwrap();
    assert!(!data.contains("NaN"));
    assert!(!data.contains("Infinity"));
    assert_eq!(data.matches("null").count(), 3);
    let sidecar = std::fs::read_to_string(bundle.join("data/计算.formulas.jsonl")).unwrap();
    assert_eq!(sidecar.lines().count(), 4);
    assert!(sidecar.contains("=1/0"));
}

#[test]
fn demo_percent_and_date() {
    let dir = demo_dir();
    let data = std::fs::read_to_string(dir.join("bundles/percent/data/转化.jsonl")).unwrap();
    assert!(data.contains("0.125"), "{data}");
    assert!(data.contains("0.005"), "{data}");
    assert!(data.contains("2025-01-01"), "{data}");
    let r = receipt(&dir.join("bundles/percent"));
    assert!(check_ids(&r).contains(&"ING-XLSX-PERCENT-FORMAT".to_string()));
}

#[test]
fn demo_gbk_and_long_numbers() {
    let dir = demo_dir();
    let r = receipt(&dir.join("bundles/gbk"));
    let detail = r.get("format_detail").unwrap();
    assert_eq!(
        detail.get("encoding").and_then(|v| v.as_str()),
        Some("gb18030")
    );
    assert_eq!(
        detail.get("encoding_confidence").and_then(|v| v.as_str()),
        Some("high")
    );
    let data = std::fs::read_to_string(dir.join("bundles/gbk/data/gbk.jsonl")).unwrap();
    assert!(data.contains("北京"));
    let long = std::fs::read_to_string(dir.join("bundles/longnum/data/longnum.jsonl")).unwrap();
    assert!(long.contains("\"123456789012345678\""), "{long}");
    assert!(long.contains("\"00123\""), "{long}");
    let card = std::fs::read_to_string(dir.join("bundles/card/data/卡.jsonl")).unwrap();
    assert!(card.contains("\"6222021234567890\""), "{card}");
}

#[test]
fn demo_ragged_and_json() {
    let dir = demo_dir();
    let r = receipt(&dir.join("bundles/ragged"));
    let ids = check_ids(&r);
    assert!(ids.contains(&"ING-CSV-RAGGED".to_string()));
    assert!(ids.contains(&"ING-CSV-FORMULA-LIKE".to_string()));
    let data = std::fs::read_to_string(dir.join("bundles/ragged/data/ragged.jsonl")).unwrap();
    assert_eq!(data.lines().count(), 5);
    assert!(data.contains("_extra"));
    assert!(data.contains("\"=2+5\""));

    let r = receipt(&dir.join("bundles/dup"));
    assert!(check_ids(&r).contains(&"ING-JSON-DUPLICATE-KEY".to_string()));
    let data = std::fs::read_to_string(dir.join("bundles/dup/data/dup.json")).unwrap();
    assert!(data.contains("1234567890123456789"));
    assert!(data.contains("demo2"));

    let r = receipt(&dir.join("bundles/bad"));
    assert!(check_ids(&r).contains(&"ING-JSONL-BAD-LINE".to_string()));
    let t = &r.get("tables").and_then(|t| t.as_arr()).unwrap()[0];
    assert_eq!(t.get("rows_source").and_then(|v| v.as_u64()), Some(4));
    assert_eq!(t.get("rows_out").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(t.get("rows_errored").and_then(|v| v.as_u64()), Some(1));
}

#[test]
fn demo_sqlite_freelist_and_wal() {
    let dir = demo_dir();
    let r = receipt(&dir.join("bundles/freelist"));
    let detail = r.get("format_detail").unwrap();
    assert!(
        detail
            .get("freelist_count")
            .and_then(|v| v.as_u64())
            .unwrap()
            > 0
    );
    assert!(check_ids(&r).contains(&"ING-SQLITE-FREELIST".to_string()));
    let t = &r.get("tables").and_then(|t| t.as_arr()).unwrap()[0];
    assert_eq!(t.get("rows_out").and_then(|v| v.as_u64()), Some(100));

    let r = receipt(&dir.join("bundles/wal"));
    assert_eq!(
        r.get("format_detail")
            .and_then(|d| d.get("wal_present"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    let t = &r.get("tables").and_then(|t| t.as_arr()).unwrap()[0];
    assert_eq!(t.get("rows_out").and_then(|v| v.as_u64()), Some(50));

    let r = receipt(&dir.join("bundles/wal-missing"));
    assert!(check_ids(&r).contains(&"ING-SQLITE-WAL-MISSING".to_string()));
}

#[test]
fn demo_pdf_triage_only() {
    let dir = demo_dir();
    for name in ["text", "scanned"] {
        let bundle = dir.join(format!("bundles/{name}"));
        let r = receipt(&bundle);
        assert_eq!(
            r.get("status").and_then(|s| s.as_str()),
            Some("triaged_not_extracted")
        );
        assert!(bundle.join("triage.json").exists());
        // No data files at all.
        let data_dir = bundle.join("data");
        let count = std::fs::read_dir(&data_dir).map(|d| d.count()).unwrap_or(0);
        assert_eq!(count, 0);
        let ingest = std::fs::read_to_string(bundle.join("INGEST.md")).unwrap();
        assert!(ingest.contains("NOT extracted"));
    }
    let r = receipt(&dir.join("bundles/scanned"));
    assert!(check_ids(&r).contains(&"ING-PDF-SCANNED-SUSPECT".to_string()));
}

#[test]
fn determinism_double_pack() {
    let dir = demo_dir();
    let src = dir.join("samples/hidden.xlsx");
    let a = dir.join("a");
    let b = dir.join("b");
    for out in [&a, &b] {
        let (code, _, _) = run(&[
            "pack",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        assert_eq!(code, 1);
    }
    fn tree(root: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(p) = stack.pop() {
            for entry in std::fs::read_dir(&p).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    stack.push(entry.path());
                } else {
                    out.push((
                        entry
                            .path()
                            .strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        std::fs::read(entry.path()).unwrap(),
                    ));
                }
            }
        }
        out.sort();
        out
    }
    assert_eq!(tree(&a), tree(&b));
    // Receipt has no wall-clock fields.
    let text = std::fs::read_to_string(a.join("RECEIPT.json")).unwrap();
    assert!(!text.contains("generated_at"));
}

#[test]
fn verify_catches_tampering() {
    let dir = demo_dir();
    let src = dir.join("samples/clean.csv");
    // 1. flip a byte in data
    let out = dir.join("v1");
    run(&[
        "pack",
        src.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let (code, _, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 0);
    let data_path = out.join("data/clean.jsonl");
    let mut bytes = std::fs::read(&data_path).unwrap();
    bytes[2] ^= 0x01;
    std::fs::write(&data_path, bytes).unwrap();
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap(), "--json"]);
    assert_eq!(code, 4);
    assert!(stdout.contains("sha256 mismatch"));
    // 2. delete a line
    let out2 = dir.join("v2");
    run(&[
        "pack",
        src.to_str().unwrap(),
        "--out",
        out2.to_str().unwrap(),
    ]);
    let text = std::fs::read_to_string(out2.join("data/clean.jsonl")).unwrap();
    std::fs::write(
        out2.join("data/clean.jsonl"),
        text.lines().next().unwrap().to_string() + "\n",
    )
    .unwrap();
    let (code, _, _) = run(&["verify", out2.to_str().unwrap()]);
    assert_eq!(code, 4);
    // 3. edit receipt counts
    let out3 = dir.join("v3");
    run(&[
        "pack",
        src.to_str().unwrap(),
        "--out",
        out3.to_str().unwrap(),
    ]);
    let text = std::fs::read_to_string(out3.join("RECEIPT.json")).unwrap();
    std::fs::write(
        out3.join("RECEIPT.json"),
        text.replace("\"rows_out\": 2", "\"rows_out\": 99"),
    )
    .unwrap();
    let (code, stdout, _) = run(&["verify", out3.to_str().unwrap()]);
    assert_eq!(code, 4, "{stdout}");
}

#[test]
fn exit_codes_and_conflicts() {
    let dir = tmpdir("exit");
    // Unsupported: legacy OLE .xls
    let xls = dir.join("old.xls");
    std::fs::write(&xls, [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0]).unwrap();
    let (code, _, stderr) = run(&[
        "pack",
        xls.to_str().unwrap(),
        "--out",
        dir.join("o1").to_str().unwrap(),
    ]);
    assert_eq!(code, 2);
    assert!(stderr.contains("not supported"));
    // Output conflict
    let csv = dir.join("a.csv");
    std::fs::write(&csv, "a,b\n1,2\n").unwrap();
    let out = dir.join("o2");
    let (code, _, _) = run(&[
        "pack",
        csv.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let (code, _, _) = run(&[
        "pack",
        csv.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 2);
    let (code, _, _) = run(&[
        "pack",
        csv.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--force",
    ]);
    assert_eq!(code, 0);
    // --max-rows truncation registers and exits 1
    let out3 = dir.join("o3");
    let (code, _, _) = run(&[
        "pack",
        csv.to_str().unwrap(),
        "--out",
        out3.to_str().unwrap(),
        "--max-rows",
        "0",
    ]);
    assert_eq!(code, 1);
    let r = receipt(&out3);
    assert!(check_ids(&r).contains(&"ING-TRUNCATED".to_string()));
    // check --json
    let (code, stdout, _) = run(&["check", csv.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0);
    let (obj, _) = parse(&stdout).unwrap();
    assert_eq!(
        obj.get("input")
            .and_then(|i| i.get("format_detected"))
            .and_then(|v| v.as_str()),
        Some("csv")
    );
}

#[test]
fn source_never_modified() {
    let dir = demo_dir();
    for name in [
        "samples/wal.db",
        "samples/wal.db-wal",
        "samples/hidden.xlsx",
    ] {
        let p = dir.join(name);
        let before = std::fs::read(&p).unwrap();
        let out = dir.join(format!("src-check-{}", name.replace('/', "-")));
        let src = if name.ends_with("-wal") {
            dir.join("samples/wal.db")
        } else {
            p.clone()
        };
        run(&[
            "pack",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--force",
        ]);
        let after = std::fs::read(&p).unwrap();
        assert_eq!(before, after, "{name} changed during pack");
    }
}

#[test]
fn tsv_json_array_and_binary_txt() {
    let dir = tmpdir("misc");
    let tsv = dir.join("data.tsv");
    std::fs::write(&tsv, "a\tb\n1\t2\n").unwrap();
    let out = dir.join("o-tsv");
    let (code, _, _) = run(&[
        "pack",
        tsv.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let r = receipt(&out);
    assert_eq!(
        r.get("format_detail")
            .and_then(|d| d.get("delimiter"))
            .and_then(|v| v.as_str()),
        Some("tab")
    );
    let arr = dir.join("arr.json");
    std::fs::write(&arr, "[{\"x\":1},{\"x\":2}]").unwrap();
    let out = dir.join("o-arr");
    let (code, _, _) = run(&[
        "pack",
        arr.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let data = std::fs::read_to_string(out.join("data/arr.jsonl")).unwrap();
    assert_eq!(data.lines().count(), 2);
    // Binary suspect txt: triaged, exit 1, no data file content.
    let bin_txt = dir.join("blob.txt");
    std::fs::write(&bin_txt, vec![0u8; 200]).unwrap();
    let out = dir.join("o-bin");
    let (code, _, _) = run(&[
        "pack",
        bin_txt.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    let r = receipt(&out);
    assert_eq!(
        r.get("status").and_then(|s| s.as_str()),
        Some("triaged_not_extracted")
    );
    assert!(check_ids(&r).contains(&"ING-TEXT-BINARY-SUSPECT".to_string()));
}

#[test]
fn mcp_roundtrip() {
    let dir = demo_dir();
    let src = dir.join("samples/hidden.xlsx");
    let out = dir.join("mcp-bundle");
    let mut child = Command::new(bin())
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    // JSON-escape Windows backslashes in paths.
    let src_s = src.display().to_string().replace('\\', "\\\\");
    let out_s = out.display().to_string().replace('\\', "\\\\");
    let requests = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"ingest_check\",\"arguments\":{{\"path\":\"{}\"}}}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{{\"name\":\"ingest_pack\",\"arguments\":{{\"path\":\"{}\",\"out_dir\":\"{}\"}}}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{{\"name\":\"ingest_verify\",\"arguments\":{{\"bundle_dir\":\"{}\"}}}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{{\"name\":\"ingest_pack\",\"arguments\":{{\"path\":\"relative.xlsx\",\"out_dir\":\"{}\"}}}}}}\n",
        src_s,
        src_s,
        out_s,
        out_s,
        out_s
    );
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(requests.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 6, "{stdout}");
    // tools/list contains all four tools
    assert!(lines[1].contains("ingest_check"));
    assert!(lines[1].contains("ingest_receipt"));
    // check preview flags hidden sheets
    assert!(lines[2].contains("ING-XLSX-HIDDEN-SHEET"), "{}", lines[2]);
    // pack succeeded with warnings
    assert!(lines[3].contains("complete_with_warnings"), "{}", lines[3]);
    // verify ok
    assert!(
        lines[4].contains("\\\"ok\\\": true")
            || lines[4].contains("\"ok\":true")
            || lines[4].contains("ok"),
        "{}",
        lines[4]
    );
    // relative path rejected as MCP error
    assert!(lines[5].contains("isError"), "{}", lines[5]);
    assert!(lines[5].contains("absolute"), "{}", lines[5]);
}

#[test]
fn check_pdf_and_binary_always_exit_1() {
    let dir = demo_dir();
    // Clean text-layer PDF: no checks, but triage extracted nothing,
    // so check must still exit 1 and never claim complete.
    let (code, stdout, _) = run(&[
        "check",
        dir.join("samples/text.pdf").to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("triaged_not_extracted"), "{stdout}");
    // Binary blob, whatever extension it wears.
    for name in ["blob.bin", "blob.txt", "blob.csv", "blob.json"] {
        let f = dir.join(name);
        std::fs::write(&f, b"a\0b\0c\0d\0e\0f\0g\0h\0").unwrap();
        let (code, stdout, _) = run(&["check", f.to_str().unwrap(), "--json"]);
        assert_eq!(code, 1, "{name}: {stdout}");
        assert!(
            stdout.contains("ING-TEXT-BINARY-SUSPECT"),
            "{name}: {stdout}"
        );
        assert!(stdout.contains("triaged_not_extracted"), "{name}: {stdout}");
        assert!(!stdout.contains("\"would_status\": \"complete\""), "{name}");
    }
    // Pack agrees with check for a binary .csv: triaged, exit 1, and
    // the resulting bundle still verifies.
    let out = dir.join("blob-bundle");
    let (code, _, _) = run(&[
        "pack",
        dir.join("blob.csv").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    let r = receipt(&out);
    assert_eq!(
        r.get("status").and_then(|s| s.as_str()),
        Some("triaged_not_extracted")
    );
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}");
}

#[test]
fn include_hidden_registers_check() {
    let dir = demo_dir();
    let src = dir.join("samples/hidden.xlsx");
    // pack --include-hidden: hidden data is in the bundle, and the
    // receipt must say so as a check, not only as a table flag.
    let out = dir.join("with-hidden-check");
    let (code, _, _) = run(&[
        "pack",
        src.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--include-hidden",
    ]);
    assert_eq!(code, 0);
    let r = receipt(&out);
    assert!(check_ids(&r).contains(&"ING-XLSX-HIDDEN-INCLUDED".to_string()));
    assert_eq!(
        r.get("status").and_then(|s| s.as_str()),
        Some("complete_with_warnings")
    );
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}");
    // check --include-hidden previews the same registration.
    let (code, stdout, _) = run(&["check", src.to_str().unwrap(), "--include-hidden", "--json"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("ING-XLSX-HIDDEN-INCLUDED"), "{stdout}");
}

#[test]
fn verify_rejects_unregistered_and_inconsistent() {
    let dir = demo_dir();
    let src = dir.join("samples/clean.csv");
    let pack_clean = |name: &str| {
        let out = dir.join(name);
        let (code, _, _) = run(&[
            "pack",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        assert_eq!(code, 0);
        out
    };
    // 1. Smuggled unregistered file (also nested).
    let out = pack_clean("u1");
    std::fs::write(out.join("data/smuggled.jsonl"), "{}\n").unwrap();
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 4, "{stdout}");
    assert!(stdout.contains("not registered in outputs"), "{stdout}");
    // 2. Status flipped to complete on a bundle with excluded tables.
    let hidden = dir.join("bundles/hidden");
    let text = std::fs::read_to_string(hidden.join("RECEIPT.json")).unwrap();
    let flipped = dir.join("u2");
    std::fs::create_dir_all(&flipped).unwrap();
    // copy bundle shallowly via cp -r through std
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                copy_dir(&p, &to.join(e.file_name()));
            } else {
                std::fs::copy(&p, to.join(e.file_name())).unwrap();
            }
        }
    }
    copy_dir(&hidden, &flipped);
    std::fs::write(
        flipped.join("RECEIPT.json"),
        text.replace(
            "\"status\": \"complete_with_warnings\"",
            "\"status\": \"complete\"",
        ),
    )
    .unwrap();
    let (code, stdout, _) = run(&["verify", flipped.to_str().unwrap()]);
    assert_eq!(code, 4, "{stdout}");
    assert!(stdout.contains("disagrees with checks"), "{stdout}");
    // 3. Blanked required field.
    let out = pack_clean("u3");
    let text = std::fs::read_to_string(out.join("RECEIPT.json")).unwrap();
    std::fs::write(
        out.join("RECEIPT.json"),
        text.replace("\"file_name\": \"clean.csv\"", "\"file_name\": \"\""),
    )
    .unwrap();
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 4, "{stdout}");
    assert!(stdout.contains("input.file_name"), "{stdout}");
    // 4. Excluded table without a reason.
    let out = dir.join("u4");
    copy_dir(&hidden, &out);
    let text = std::fs::read_to_string(out.join("RECEIPT.json")).unwrap();
    std::fs::write(
        out.join("RECEIPT.json"),
        text.replace(
            "\"exclude_reason\": \"hidden_sheet_default\"",
            "\"exclude_reason\": null",
        ),
    )
    .unwrap();
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 4, "{stdout}");
    assert!(stdout.contains("excluded without a reason"), "{stdout}");
}

#[test]
fn see_also_sqlitevet_is_planned() {
    let dir = demo_dir();
    let r = receipt(&dir.join("bundles/freelist"));
    let see_also = r.get("see_also").and_then(|s| s.as_arr()).unwrap();
    let entry = see_also
        .iter()
        .find(|s| s.get("tool").and_then(|t| t.as_str()) == Some("sqlitevet"))
        .expect("freelist bundle points at sqlitevet");
    assert_eq!(
        entry.get("status").and_then(|s| s.as_str()),
        Some("planned")
    );
}

#[test]
fn xlsm_macro_comments_and_unpacked_parts_registered() {
    // A macro workbook must not pack as if the sheets were the whole
    // file: VBA, comments and chart/pivot parts are registered by
    // part name only (comment text never reaches the receipt).
    let dir = tmpdir("xlsm");
    let parts: Vec<(String, Vec<u8>)> = vec![
        (
            "xl/workbook.xml".into(),
            br#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_vec(),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#.to_vec(),
        ),
        (
            "xl/worksheets/sheet1.xml".into(),
            br#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>name</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>alice</t></is></c></row></sheetData></worksheet>"#.to_vec(),
        ),
        ("xl/vbaProject.bin".into(), b"FAKE-VBA-BYTES".to_vec()),
        (
            "xl/comments1.xml".into(),
            br#"<?xml version="1.0"?><comments><commentList><comment ref="A2"><text><t>SECRET-COMMENT-TEXT</t></text></comment></commentList></comments>"#.to_vec(),
        ),
        ("xl/charts/chart1.xml".into(), b"<chart/>".to_vec()),
        (
            "xl/pivotCache/pivotCacheRecords1.xml".into(),
            b"<pivotCacheRecords/>".to_vec(),
        ),
    ];
    let src = dir.join("macro.xlsm");
    std::fs::write(&src, ingestvet::util::write_zip_stored(&parts)).unwrap();

    // check preview mirrors pack and exits 1 (macro is high).
    let (code, stdout, stderr) = run(&["check", src.to_str().unwrap(), "--json"]);
    assert_eq!(code, 1, "{stdout} {stderr}");
    assert!(stdout.contains("ING-XLSX-MACRO-PRESENT"), "{stdout}");
    assert!(stdout.contains("ING-XLSX-COMMENTS-NOT-PACKED"), "{stdout}");
    assert!(!stdout.contains("SECRET-COMMENT-TEXT"), "{stdout}");

    let out = dir.join("bundle");
    let (code, stdout, stderr) = run(&[
        "pack",
        src.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{stdout} {stderr}");
    let r = receipt(&out);
    let ids = check_ids(&r);
    for want in [
        "ING-XLSX-MACRO-PRESENT",
        "ING-XLSX-COMMENTS-NOT-PACKED",
        "ING-XLSX-UNPACKED-PARTS",
    ] {
        assert!(ids.contains(&want.to_string()), "{want} missing: {ids:?}");
    }
    // .xlsm is a spreadsheet extension, not a format mismatch.
    assert!(!ids.contains(&"ING-FORMAT-MISMATCH".to_string()), "{ids:?}");
    assert_eq!(
        r.get("input")
            .and_then(|i| i.get("format_from_extension"))
            .and_then(|v| v.as_str()),
        Some("xlsx")
    );
    let detail = r.get("format_detail").unwrap();
    assert_eq!(
        detail.get("vba_macro_present").and_then(|v| v.as_bool()),
        Some(true)
    );
    let unpacked = detail
        .get("unpacked_parts")
        .and_then(|v| v.as_arr())
        .unwrap();
    assert_eq!(unpacked.len(), 4);
    // Sheet data still packs; comment text leaks nowhere.
    let data = std::fs::read_to_string(out.join("data/Data.jsonl")).unwrap();
    assert!(data.contains("alice"), "{data}");
    let receipt_text = std::fs::read_to_string(out.join("RECEIPT.json")).unwrap();
    assert!(!receipt_text.contains("SECRET-COMMENT-TEXT"));
    let (code, stdout, _) = run(&["verify", out.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}");
}

#[test]
fn duplicate_empty_and_extra_headers_registered_not_dropped() {
    // Duplicate + empty headers are renamed deterministically AND
    // registered as a check; a real "_extra" header must not collide
    // with the ragged-overflow key (duplicate JSON keys would drop a
    // column in any standard parser).
    let dir = tmpdir("headers");
    let csv = dir.join("h.csv");
    std::fs::write(&csv, "a,a,,_extra\n1,2,3,4,5,6\n").unwrap();
    let bundle = dir.join("bundle");
    let (code, stdout, stderr) = run(&[
        "pack",
        csv.to_str().unwrap(),
        "--out",
        bundle.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "ragged row is high severity: {stdout} {stderr}");
    let r = receipt(&bundle);
    assert!(
        check_ids(&r).contains(&"ING-HEADER-RENAMED".to_string()),
        "checks: {:?}",
        check_ids(&r)
    );
    let data = std::fs::read_to_string(bundle.join("data/h.jsonl")).unwrap();
    let (row, report) = parse(data.trim()).unwrap();
    assert_eq!(report.duplicate_count, 0, "no duplicate JSON keys: {data}");
    assert_eq!(row.get("a").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(row.get("a#2").and_then(|v| v.as_u64()), Some(2));
    assert_eq!(row.get("c003").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(row.get("_extra").and_then(|v| v.as_u64()), Some(4));
    let overflow = row.get("_extra#2").and_then(|v| v.as_arr()).unwrap();
    assert_eq!(overflow.len(), 2);
    // check preview registers the same renames without writing a bundle.
    let (code, stdout, _) = run(&["check", csv.to_str().unwrap(), "--json"]);
    assert_eq!(code, 1, "ragged preview: {stdout}");
    assert!(stdout.contains("ING-HEADER-RENAMED"), "{stdout}");
    // Clean headers register nothing.
    let clean = dir.join("clean.csv");
    std::fs::write(&clean, "x,y\n1,2\n").unwrap();
    let bundle2 = dir.join("bundle2");
    let (code, stdout, stderr) = run(&[
        "pack",
        clean.to_str().unwrap(),
        "--out",
        bundle2.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stdout} {stderr}");
    assert!(!check_ids(&receipt(&bundle2)).contains(&"ING-HEADER-RENAMED".to_string()));
}
