//! Format detection by content, extension only as a hint.

use crate::core::Fail;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xlsx,
    Csv,
    Json,
    Jsonl,
    Txt,
    Sqlite,
    Pdf,
}
impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Xlsx => "xlsx",
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Jsonl => "jsonl",
            Format::Txt => "txt",
            Format::Sqlite => "sqlite",
            Format::Pdf => "pdf",
        }
    }
}

pub fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// What the extension alone suggests (None = unknown extension).
pub fn format_from_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "xlsx" | "xlsm" | "xltm" | "xltx" => Some("xlsx"),
        "csv" | "tsv" | "psv" => Some("csv"),
        "json" => Some("json"),
        "jsonl" | "ndjson" => Some("jsonl"),
        "txt" | "md" | "log" => Some("txt"),
        "db" | "sqlite" | "sqlite3" => Some("sqlite"),
        "pdf" => Some("pdf"),
        _ => None,
    }
}

pub fn is_sqlite(bytes: &[u8]) -> bool {
    bytes.starts_with(b"SQLite format 3\0")
}
pub fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}
pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}
pub fn is_ole(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
}

/// Detect the real format. Err(Fail 2) for unsupported content.
pub fn detect(bytes: &[u8], path: &Path) -> Result<Format, Fail> {
    let ext = extension_of(path);
    if is_pdf(bytes) {
        return Ok(Format::Pdf);
    }
    if is_sqlite(bytes) {
        return Ok(Format::Sqlite);
    }
    if is_ole(bytes) {
        return Err(Fail::new(
            2,
            "legacy OLE Office file (.xls/.doc/.ppt) is not supported; convert to .xlsx first",
        ));
    }
    if is_zip(bytes) {
        // Peek at part names without inflating everything.
        let entries = crate::util::parse_central(bytes)
            .map_err(|e| Fail::new(3, format!("corrupt zip package: {e}")))?;
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        if names.contains(&"xl/workbook.xml") {
            return Ok(Format::Xlsx);
        }
        if names.iter().any(|n| n.starts_with("word/")) {
            return Err(Fail::new(
                2,
                "docx is not packed by ingestvet (see sendvet for outbound leak checks; use a document converter for extraction)",
            ));
        }
        if names.iter().any(|n| n.starts_with("ppt/")) {
            return Err(Fail::new(
                2,
                "pptx is not packed by ingestvet (see sendvet for outbound leak checks)",
            ));
        }
        return Err(Fail::new(
            2,
            "zip package without xl/workbook.xml: not an xlsx workbook",
        ));
    }
    if matches!(ext.as_str(), "db" | "sqlite" | "sqlite3") && !bytes.is_empty() {
        return Err(Fail::new(
            2,
            "file has a SQLite extension but no SQLite header (encrypted/SQLCipher databases are not supported)",
        ));
    }
    if matches!(ext.as_str(), "xlsx" | "xlsm" | "xltm" | "xltx") && !bytes.is_empty() {
        return Err(Fail::new(
            2,
            "file has a spreadsheet extension (.xlsx/.xlsm/.xltm/.xltx) but is not a zip/OOXML package",
        ));
    }
    if ext == "pdf" && !bytes.is_empty() {
        return Err(Fail::new(2, "file has .pdf extension but no %PDF- header"));
    }
    // Text family: decide by extension first, then by content shape.
    match ext.as_str() {
        "json" => return Ok(Format::Json),
        "jsonl" | "ndjson" => return Ok(Format::Jsonl),
        "csv" | "tsv" | "psv" => return Ok(Format::Csv),
        "txt" | "md" | "log" => return Ok(Format::Txt),
        _ => {}
    }
    // Unknown extension: sniff content. Decode leniently for shape only.
    let decoded = crate::textenc::decode(bytes, None).map_err(|e| Fail::new(2, e))?;
    let text = decoded.text.trim_start();
    if text.starts_with('{') || text.starts_with('[') {
        // Multiple top-level JSON lines -> jsonl; single document -> json.
        let lines: Vec<&str> = decoded
            .text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect();
        if lines.len() > 1 && lines.iter().all(|l| crate::json::parse(l.trim()).is_ok()) {
            return Ok(Format::Jsonl);
        }
        return Ok(Format::Json);
    }
    if crate::tabular::sniff_delimiter(&decoded.text).is_some() {
        return Ok(Format::Csv);
    }
    Ok(Format::Txt)
}
