//! Language tests: `--lang zh|en` explicit priority (any position,
//! including next to `--help`), locale detection precedence, Chinese
//! help/体检报告/errors/INGEST.md, English non-regression, and JSON
//! field names / check ids / severity values staying English.

use ingestvet::i18n::{check_zh, extract_lang, severity_zh, status_zh, translate_zh, Lang};
use std::path::PathBuf;
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ingestvet"))
}

fn run(args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(bin());
    cmd.args(args)
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env_remove("LANG");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run ingestvet");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

#[test]
fn locale_detection_precedence() {
    assert_eq!(
        Lang::detect(Some("zh_CN.UTF-8"), Some("en_US"), Some("en_US")),
        Lang::Zh
    );
    assert_eq!(
        Lang::detect(Some("en_US.UTF-8"), Some("zh_CN"), Some("zh_CN")),
        Lang::En
    );
    assert_eq!(
        Lang::detect(Some(""), Some("zh_TW"), Some("en_US")),
        Lang::Zh
    );
    assert_eq!(Lang::detect(None, None, Some("zh")), Lang::Zh);
    assert_eq!(Lang::detect(None, None, Some("C.UTF-8")), Lang::En);
    assert_eq!(Lang::detect(None, None, None), Lang::En);
}

#[test]
fn extract_lang_any_position() {
    let args: Vec<String> = ["pack", "a.csv", "--out", "b", "--lang", "zh"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (lang, rest) = extract_lang(&args).unwrap();
    assert_eq!(lang, Lang::Zh);
    assert_eq!(rest.len(), 4);

    let args: Vec<String> = ["--lang=en", "--help"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (lang, rest) = extract_lang(&args).unwrap();
    assert_eq!(lang, Lang::En);
    assert_eq!(rest, vec!["--help".to_string()]);

    for bad in [
        vec!["--lang", "fr"],
        vec!["--lang"],
        vec!["--lang", "zh", "--lang", "en"],
    ] {
        let args: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
        assert!(extract_lang(&args).is_err(), "{bad:?}");
    }
}

#[test]
fn vet_terms() {
    assert_eq!(severity_zh("info"), "提示");
    assert_eq!(severity_zh("warn"), "警告");
    assert_eq!(severity_zh("high"), "严重");
    assert_eq!(severity_zh("blocker"), "阻断");
    assert!(status_zh("complete").contains("通过"));
}

#[test]
fn every_check_id_has_chinese() {
    // All check ids the packers can emit (see src/*.rs ctx.check calls).
    for id in [
        "ING-CSV-DELIMITER-MISMATCH",
        "ING-CSV-FORMULA-LIKE",
        "ING-CSV-LONG-NUMBER",
        "ING-CSV-RAGGED",
        "ING-EMPTY",
        "ING-FORMAT-MISMATCH",
        "ING-HEADER-RENAMED",
        "ING-JSON-BIG-NUMBER",
        "ING-JSON-DUPLICATE-KEY",
        "ING-JSONL-BAD-LINE",
        "ING-PACK-FAILED",
        "ING-PDF-ATTACHMENTS",
        "ING-PDF-ENCRYPTED",
        "ING-PDF-NO-TEXT-LAYER",
        "ING-PDF-SCANNED-SUSPECT",
        "ING-RECONCILIATION",
        "ING-ROW-ERRORS",
        "ING-SQLITE-BIG-INTEGER",
        "ING-SQLITE-FREELIST",
        "ING-SQLITE-INTEGRITY",
        "ING-SQLITE-MIXED-STORAGE",
        "ING-SQLITE-NONFINITE",
        "ING-SQLITE-TRIGGERS",
        "ING-SQLITE-WAL-MISSING",
        "ING-SQLITE-WAL-PRESENT",
        "ING-TEXT-BINARY-SUSPECT",
        "ING-TEXT-CONTROL-CHARS",
        "ING-TEXT-DECODE-LOSS",
        "ING-TEXT-ENCODING-UNCERTAIN",
        "ING-TEXT-LONG-LINE",
        "ING-TRUNCATED",
        "ING-XLSX-CELL-ERROR",
        "ING-XLSX-COMMENTS-NOT-PACKED",
        "ING-XLSX-DATE-SERIAL",
        "ING-XLSX-EXTERNAL-LINKS",
        "ING-XLSX-FORMULA-CACHED",
        "ING-XLSX-FORMULA-NO-CACHE",
        "ING-XLSX-HIDDEN-INCLUDED",
        "ING-XLSX-HIDDEN-ROWS-COLS",
        "ING-XLSX-HIDDEN-SHEET",
        "ING-XLSX-LONG-NUMBER",
        "ING-XLSX-MACRO-PRESENT",
        "ING-XLSX-MERGED",
        "ING-XLSX-NUMBER-PRECISION",
        "ING-XLSX-PERCENT-FORMAT",
        "ING-XLSX-UNPACKED-PARTS",
    ] {
        let zh = check_zh(id, "english message");
        assert!(has_cjk(&zh), "{id} -> {zh}");
    }
}

#[test]
fn error_translation_coverage() {
    for (en, zh_part) in [
        ("pack needs --out <dir>", "需要"),
        ("unknown option --bogus (see --help)", "未知选项"),
        ("unknown command 'bogus' (see --help)", "未知命令"),
        ("cannot read /nope.csv: No such file", "无法读取"),
        (
            "output /tmp/x already exists and is not empty (use --force to replace)",
            "已存在",
        ),
        (
            "status 'complete' disagrees with checks (expected 'incomplete')",
            "不一致",
        ),
        ("table 't': reconciliation fails (3 != 1+1+0)", "对账失败"),
        (
            "data/x.jsonl: sha256 mismatch (file was modified)",
            "不匹配",
        ),
        ("3 row(s) excluded by --max-rows", "排除"),
        (
            "hidden sheet '内部' (5 data rows) excluded by default",
            "隐藏工作表",
        ),
    ] {
        let zh = translate_zh(en);
        assert!(has_cjk(&zh), "{en} -> {zh}");
        assert!(zh.contains(zh_part), "{en} -> {zh}");
    }
}

#[test]
fn zh_help_and_en_help() {
    let (code, out, _) = run(&["--lang", "zh", "--help"], &[]);
    assert_eq!(code, 0);
    assert!(out.contains("用法"), "{out}");
    assert!(out.contains("体检"), "{out}");

    let (code, out, _) = run(&["--help"], &[("LANG", "zh_CN.UTF-8")]);
    assert_eq!(code, 0);
    assert!(out.contains("用法"), "{out}");

    // Explicit en beats a Chinese locale.
    let (code, out, _) = run(&["--lang", "en", "--help"], &[("LANG", "zh_CN.UTF-8")]);
    assert_eq!(code, 0);
    assert!(out.contains("USAGE"), "{out}");
    assert!(!has_cjk(&out), "{out}");

    let (code, out, _) = run(&["pack", "--help", "--lang", "zh"], &[]);
    assert_eq!(code, 0);
    assert!(out.contains("用法"), "{out}");
}

#[test]
fn zh_pack_check_verify_and_json_keys() {
    let dir = std::env::temp_dir().join(format!("ingestvet-i18n-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Ragged + duplicate header -> warnings in the 体检报告.
    let csv = dir.join("data.csv");
    std::fs::write(&csv, "a,a,b\n1,2,3\n4,5\n").unwrap();
    let bundle = dir.join("bundle");

    let (code, out, err) = run(
        &[
            "pack",
            csv.to_str().unwrap(),
            "--out",
            bundle.to_str().unwrap(),
            "--lang",
            "zh",
        ],
        &[],
    );
    assert!(code == 0 || code == 1, "code={code} err={err}");
    assert!(out.contains("数据包"), "{out}");
    assert!(out.contains("体检检查项") || out.contains("完整"), "{out}");
    assert!(has_cjk(&out), "{out}");

    // INGEST.md in Chinese.
    let md = std::fs::read_to_string(bundle.join("INGEST.md")).unwrap();
    assert!(md.contains("数据包"), "{md}");
    assert!(md.contains("先读"), "{md}");

    // Receipt JSON keys / ids / severity values stay English.
    let receipt = std::fs::read_to_string(bundle.join("RECEIPT.json")).unwrap();
    assert!(receipt.contains("\"schema_version\""), "{receipt}");
    assert!(receipt.contains("\"lang\": \"zh\""), "{receipt}");
    assert!(
        !receipt.contains("体检"),
        "json must stay english: {receipt}"
    );

    // check human report in Chinese.
    let (code, out, err) = run(&["check", csv.to_str().unwrap(), "--lang", "zh"], &[]);
    assert!(code == 0 || code == 1, "code={code} err={err}");
    assert!(out.contains("检测为"), "{out}");
    assert!(out.contains("预计状态"), "{out}");

    // verify OK in Chinese; tampered bundle fails in Chinese.
    let (code, out, _) = run(&["verify", bundle.to_str().unwrap(), "--lang", "zh"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("校验通过"), "{out}");

    let data_file = std::fs::read_dir(bundle.join("data"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&data_file, b"tampered\n").unwrap();
    let (code, out, _) = run(&["verify", bundle.to_str().unwrap(), "--lang", "zh"], &[]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("校验失败"), "{out}");
    assert!(has_cjk(&out), "{out}");

    // Errors in Chinese; English unchanged.
    let (code, _, err) = run(&["pack", "--lang", "zh"], &[]);
    assert_eq!(code, 2);
    assert!(err.contains("错误"), "{err}");
    let (code, _, err) = run(&["pack"], &[]);
    assert_eq!(code, 2);
    assert!(err.contains("pack needs an input file"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}
