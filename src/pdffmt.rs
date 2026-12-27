//! PDF triage only. ingestvet never claims to extract PDF text:
//! status is always triaged_not_extracted, and triage.json reports
//! page count estimate, encryption, text-layer presence, scanned
//! suspicion, attachments and metadata field names (never values).

use crate::core::{Ctx, Fail, Sev};
use crate::json::Json;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct PdfTriage {
    pub pages: u64,
    pub pages_method: String,
    pub encrypted: bool,
    pub has_text_layer: bool,
    pub image_objects: u64,
    pub attachments: u64,
    pub metadata_fields: Vec<String>,
    pub has_xmp: bool,
    pub scanned_suspect: bool,
    pub version: String,
}

fn count_occurrences(haystack: &[u8], needle: &[u8]) -> u64 {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count() as u64
}

/// Decompress FlateDecode streams (best effort, capped) and return the
/// concatenated inflated bytes for operator/dictionary sniffing.
/// Object streams hide page dictionaries; this recovers them.
fn inflated_streams(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = find(&bytes[pos..], b"stream") {
        let start = pos + rel + 6;
        // Skip EOL after 'stream'.
        let mut s = start;
        if bytes.get(s) == Some(&b'\r') {
            s += 1;
        }
        if bytes.get(s) == Some(&b'\n') {
            s += 1;
        }
        let Some(end_rel) = find(&bytes[s..], b"endstream") else {
            break;
        };
        let raw = &bytes[s..s + end_rel];
        let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        // Try zlib (FlateDecode) then raw deflate.
        let mut inflated = Vec::new();
        let mut dec = flate2::read::ZlibDecoder::new(raw);
        if dec
            .by_ref()
            .take(32 * 1024 * 1024)
            .read_to_end(&mut inflated)
            .is_err()
            || inflated.is_empty()
        {
            inflated.clear();
            let mut dec2 = flate2::read::DeflateDecoder::new(raw);
            let _ = dec2
                .by_ref()
                .take(32 * 1024 * 1024)
                .read_to_end(&mut inflated);
        }
        out.extend_from_slice(&inflated);
        out.push(b'\n');
        if out.len() > 64 * 1024 * 1024 {
            break;
        }
        pos = s + end_rel + 9;
        if pos >= bytes.len() {
            break;
        }
    }
    out
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn triage(bytes: &[u8]) -> PdfTriage {
    let version = String::from_utf8_lossy(&bytes[..bytes.len().min(16)])
        .trim_start_matches("%PDF-")
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    let inflated = inflated_streams(bytes);
    let mut all = Vec::with_capacity(bytes.len() + inflated.len());
    all.extend_from_slice(bytes);
    all.push(b'\n');
    all.extend_from_slice(&inflated);

    // Page count: max /Count in page-tree nodes vs /Type /Page dicts.
    let mut max_count: u64 = 0;
    {
        let text = String::from_utf8_lossy(&all);
        let mut search = text.as_ref();
        while let Some(i) = search.find("/Count") {
            let rest = &search[i + 6..];
            let rest = rest.trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>() {
                // Only trust counts near /Type /Pages or /Kids.
                let window_start = i.saturating_sub(200);
                let window = &search[window_start..(i + 40).min(search.len())];
                if window.contains("/Pages") || window.contains("/Kids") {
                    max_count = max_count.max(n);
                }
            }
            search = &search[i + 6..];
        }
    }
    let page_dicts = count_occurrences(&all, b"/Type/Page")
        + count_occurrences(&all, b"/Type /Page")
        - count_occurrences(&all, b"/Type/Pages")
        - count_occurrences(&all, b"/Type /Pages");
    let (pages, pages_method) = if max_count > 0 {
        (max_count, "page tree /Count (max)".to_string())
    } else if page_dicts > 0 {
        (page_dicts, "/Type /Page dictionaries".to_string())
    } else {
        (0, "unknown (no page tree found)".to_string())
    };

    let encrypted = find(&all, b"/Encrypt").is_some();
    // Text-showing operators in content streams.
    let has_text_layer = [b" Tj".as_slice(), b" TJ", b" '", b" \""]
        .iter()
        .any(|op| find(&inflated, op).is_some() || find(bytes, op).is_some())
        || find(&all, b"/Font").is_some() && find(&inflated, b"BT").is_some();
    let image_objects =
        count_occurrences(&all, b"/Subtype/Image") + count_occurrences(&all, b"/Subtype /Image");
    let attachments = count_occurrences(&all, b"/EmbeddedFile");
    let mut metadata_fields = Vec::new();
    for field in [
        "/Title",
        "/Author",
        "/Creator",
        "/Producer",
        "/CreationDate",
        "/ModDate",
        "/Subject",
        "/Keywords",
    ] {
        if find(&all, field.as_bytes()).is_some() {
            metadata_fields.push(field.trim_start_matches('/').to_string());
        }
    }
    let has_xmp = find(&all, b"/Metadata").is_some();
    let scanned_suspect = !has_text_layer && image_objects > 0;
    PdfTriage {
        pages,
        pages_method,
        encrypted,
        has_text_layer,
        image_objects,
        attachments,
        metadata_fields,
        has_xmp,
        scanned_suspect,
        version,
    }
}

pub fn triage_json(t: &PdfTriage) -> Json {
    Json::obj(vec![
        ("attachments", Json::u(t.attachments)),
        ("encrypted", Json::Bool(t.encrypted)),
        ("has_text_layer", Json::Bool(t.has_text_layer)),
        ("has_xmp_metadata", Json::Bool(t.has_xmp)),
        ("image_objects", Json::u(t.image_objects)),
        (
            "metadata_fields_present",
            Json::Arr(t.metadata_fields.iter().map(|f| Json::s(f)).collect()),
        ),
        (
            "next_steps",
            Json::Arr(vec![Json::s(if t.scanned_suspect {
                "run OCR, then pack the OCR output; this PDF has no extractable text layer"
            } else if t.encrypted {
                "decrypt with the owner's password first, then use a PDF text extractor"
            } else {
                "use a dedicated PDF text extractor, then pack its output with ingestvet"
            })]),
        ),
        ("pages", Json::u(t.pages)),
        ("pages_method", Json::s(&t.pages_method)),
        ("pdf_version", Json::s(&t.version)),
        ("scanned_suspect", Json::Bool(t.scanned_suspect)),
        ("status", Json::s("triaged_not_extracted")),
    ])
}

pub fn pack_pdf(ctx: &mut Ctx, bytes: &[u8], bundle_dir: &Path) -> Result<(), Fail> {
    let t = triage(bytes);
    ctx.status_override = Some("triaged_not_extracted".to_string());
    ctx.detail("pdf", triage_json(&t));
    ctx.detail("pages", Json::u(t.pages));
    if t.encrypted {
        ctx.check(
            "ING-PDF-ENCRYPTED",
            Sev::High,
            1,
            vec![],
            "PDF is encrypted; no content was extracted",
        );
    }
    if t.scanned_suspect {
        ctx.check(
            "ING-PDF-SCANNED-SUSPECT",
            Sev::High,
            1,
            vec![],
            "no text layer but page images present: likely a scan; OCR required, nothing was extracted",
        );
    } else if !t.has_text_layer {
        ctx.check(
            "ING-PDF-NO-TEXT-LAYER",
            Sev::Warn,
            1,
            vec![],
            "no text-showing operators found; content was not extracted",
        );
    }
    if t.attachments > 0 {
        ctx.check(
            "ING-PDF-ATTACHMENTS",
            Sev::Warn,
            t.attachments,
            vec![],
            "embedded file attachments present (not extracted)",
        );
    }
    ctx.next_steps.push(
        "PDF content was NOT extracted. Use OCR (scanned) or a dedicated PDF extractor, then pack that output."
            .to_string(),
    );
    ctx.loss(
        "not_extracted",
        "PDF triaged only; no text/data file written",
        None,
    );
    let body = triage_json(&t).to_pretty();
    ctx.write_output(bundle_dir, "triage.json", body.as_bytes(), None, "triage")
        .map_err(|e| Fail::new(3, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn triage_minimal() {
        let pdf = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF";
        let t = triage(pdf);
        assert_eq!(t.pages, 1);
        assert!(!t.encrypted);
    }
}
