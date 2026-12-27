//! Zip reading (OOXML), tiny XML helpers, base64, Excel dates.
//! The zip approach follows the family pattern (central directory +
//! flate2 inflate, hard caps against zip bombs).

use std::collections::BTreeMap;
use std::io::Read;

pub const MAX_ZIP_ENTRIES: usize = 10_000;
pub const MAX_ZIP_TOTAL_UNCOMPRESSED: u64 = 512 * 1024 * 1024;
pub const MAX_PART_READ: u64 = 256 * 1024 * 1024;

fn u16le(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(o)?, *b.get(o + 1)?]))
}
fn u32le(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(o)?,
        *b.get(o + 1)?,
        *b.get(o + 2)?,
        *b.get(o + 3)?,
    ]))
}

#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    pub method: u16,
    pub comp_size: u64,
    pub uncomp_size: u64,
    pub local_offset: u64,
}

pub fn parse_central(data: &[u8]) -> Result<Vec<ZipEntry>, String> {
    if data.len() < 22 {
        return Err("file too small to be a zip/OOXML package".into());
    }
    let scan = data.len().min(65_557);
    let start = data.len() - scan;
    let mut eocd = None;
    for i in (start..=data.len() - 22).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.ok_or("not a zip package (no end-of-central-directory)")?;
    let total = u16le(data, eocd + 10).ok_or("corrupt zip")? as usize;
    let cd_size = u32le(data, eocd + 12).ok_or("corrupt zip")? as usize;
    let cd_off = u32le(data, eocd + 16).ok_or("corrupt zip")? as usize;
    if total > MAX_ZIP_ENTRIES {
        return Err(format!(
            "too many zip entries ({total} > {MAX_ZIP_ENTRIES}), refusing"
        ));
    }
    if cd_off.checked_add(cd_size).map_or(true, |e| e > data.len()) {
        return Err("corrupt zip (central directory out of bounds)".into());
    }
    let mut entries = Vec::new();
    let mut total_uncomp: u64 = 0;
    let mut o = cd_off;
    for _ in 0..total {
        if data.get(o..o + 4) != Some(b"PK\x01\x02") {
            return Err("corrupt zip (bad central directory entry)".into());
        }
        let method = u16le(data, o + 10).ok_or("corrupt zip")?;
        let comp = u32le(data, o + 20).ok_or("corrupt zip")? as u64;
        let uncomp = u32le(data, o + 24).ok_or("corrupt zip")? as u64;
        let nlen = u16le(data, o + 28).ok_or("corrupt zip")? as usize;
        let elen = u16le(data, o + 30).ok_or("corrupt zip")? as usize;
        let clen = u16le(data, o + 32).ok_or("corrupt zip")? as usize;
        let local = u32le(data, o + 42).ok_or("corrupt zip")? as u64;
        let name_bytes = data
            .get(o + 46..o + 46 + nlen)
            .ok_or("corrupt zip (name out of bounds)")?;
        let name = String::from_utf8_lossy(name_bytes).replace('\\', "/");
        total_uncomp = total_uncomp.saturating_add(uncomp);
        if total_uncomp > MAX_ZIP_TOTAL_UNCOMPRESSED {
            return Err(format!(
                "zip expands beyond {MAX_ZIP_TOTAL_UNCOMPRESSED} bytes (possible zip bomb), refusing"
            ));
        }
        // Compression-ratio guard for large parts.
        if uncomp > 10 * 1024 * 1024 && comp > 0 && uncomp / comp.max(1) > 200 {
            return Err(format!(
                "zip part {name} compression ratio above 200:1 (possible zip bomb), refusing"
            ));
        }
        entries.push(ZipEntry {
            name,
            method,
            comp_size: comp,
            uncomp_size: uncomp,
            local_offset: local,
        });
        o += 46 + nlen + elen + clen;
    }
    Ok(entries)
}

pub fn read_part(data: &[u8], e: &ZipEntry) -> Result<Vec<u8>, String> {
    let o = e.local_offset as usize;
    if data.get(o..o + 4) != Some(b"PK\x03\x04") {
        return Err(format!("corrupt zip (bad local header for {})", e.name));
    }
    let nlen = u16le(data, o + 26).ok_or("corrupt zip")? as usize;
    let elen = u16le(data, o + 28).ok_or("corrupt zip")? as usize;
    let start = o + 30 + nlen + elen;
    let end = start
        .checked_add(e.comp_size as usize)
        .filter(|&e2| e2 <= data.len())
        .ok_or("corrupt zip (part out of bounds)")?;
    let raw = &data[start..end];
    let cap = MAX_PART_READ.min(e.uncomp_size.max(1));
    match e.method {
        0 => Ok(raw.iter().take(cap as usize).copied().collect()),
        8 => {
            let mut dec = flate2::read::DeflateDecoder::new(raw);
            let mut out = Vec::new();
            dec.by_ref()
                .take(cap + 1)
                .read_to_end(&mut out)
                .map_err(|err| format!("cannot inflate {}: {err}", e.name))?;
            if out.len() as u64 > cap {
                return Err(format!("zip part {} larger than declared/cap", e.name));
            }
            Ok(out)
        }
        m => Err(format!("unsupported compression method {m} in {}", e.name)),
    }
}

/// Read all parts into memory (xlsx packages in scope are modest; caps
/// above bound the total). Keys are normalized part names.
pub fn read_all_parts(data: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let entries = parse_central(data)?;
    let mut parts = BTreeMap::new();
    for e in &entries {
        if e.name.ends_with('/') {
            continue;
        }
        let bytes = read_part(data, e)?;
        parts.insert(e.name.clone(), bytes);
    }
    Ok(parts)
}

// ---------- zip writing (demo fixtures; stored entries only) ----------

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Build a deterministic zip (stored, fixed 1980 timestamp) from
/// (name, bytes) pairs. Used by `demo` to synthesize .xlsx samples.
pub fn write_zip_stored(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, bytes) in parts {
        let offset = out.len() as u32;
        let crc = crc32(bytes);
        let size = bytes.len() as u32;
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(bytes);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // int attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
    out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

// ---------- tiny XML helpers (OOXML subset, not a general parser) ----------

pub fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let ent = &tail[1..semi];
        match ent {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                if let Ok(n) = u32::from_str_radix(&ent[2..], 16) {
                    if let Some(c) = char::from_u32(n) {
                        out.push(c);
                    }
                }
            }
            _ if ent.starts_with('#') => {
                if let Ok(n) = ent[1..].parse::<u32>() {
                    if let Some(c) = char::from_u32(n) {
                        out.push(c);
                    }
                }
            }
            _ => {
                out.push('&');
                out.push_str(ent);
                out.push(';');
            }
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Extract an attribute value from a tag's attribute text.
pub fn attr(attrs: &str, name: &str) -> Option<String> {
    // Handles name="v" and name='v', with namespace prefix tolerance:
    // searching for ` name=` or start-of-string.
    let bytes = attrs.as_bytes();
    let mut search_from = 0;
    loop {
        let idx = attrs[search_from..].find(name)? + search_from;
        let before_ok = idx == 0 || matches!(bytes[idx - 1], b' ' | b'\t' | b'\n' | b'\r');
        let after = idx + name.len();
        if before_ok && attrs[after..].starts_with('=') {
            let rest = &attrs[after + 1..];
            let quote = rest.chars().next()?;
            if quote == '"' || quote == '\'' {
                let inner = &rest[1..];
                let end = inner.find(quote)?;
                return Some(xml_unescape(&inner[..end]));
            }
            return None;
        }
        search_from = idx + name.len();
        if search_from >= attrs.len() {
            return None;
        }
    }
}

/// Iterate elements `<tag ...>inner</tag>` and `<tag .../>` at any depth
/// (flat scan; suitable for the OOXML subsets we read). Yields
/// (attrs, inner_xml). Tag match allows a namespace prefix in the
/// document only if `tag` includes it; callers pass local names and we
/// also match `prefix:tag`.
pub fn elements<'a>(xml: &'a str, tag: &str) -> Vec<(String, &'a str)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < xml.len() {
        let Some(lt) = xml[pos..].find('<') else {
            break;
        };
        let lt = pos + lt;
        let rest = &xml[lt + 1..];
        if rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('!') {
            pos = lt + 1;
            continue;
        }
        // tag name
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let full_name = &rest[..name_end];
        let local = full_name.rsplit(':').next().unwrap_or(full_name);
        // find end of opening tag, respecting quotes
        let mut i = lt + 1 + name_end;
        let b = xml.as_bytes();
        let mut quote: Option<u8> = None;
        while i < xml.len() {
            match (quote, b[i]) {
                (Some(q), c) if c == q => quote = None,
                (None, b'"') => quote = Some(b'"'),
                (None, b'\'') => quote = Some(b'\''),
                (None, b'>') => break,
                _ => {}
            }
            i += 1;
        }
        if i >= xml.len() {
            break;
        }
        let attrs = xml[lt + 1 + name_end..i].trim().to_string();
        let self_closing = attrs.ends_with('/');
        let attrs = attrs.trim_end_matches('/').trim().to_string();
        if local != tag {
            pos = i + 1;
            continue;
        }
        if self_closing {
            out.push((attrs, ""));
            pos = i + 1;
            continue;
        }
        // find matching close (same local name; nesting counted)
        let mut depth = 1usize;
        let mut scan = i + 1;
        let mut inner_end = xml.len();
        let mut after = xml.len();
        while scan < xml.len() {
            let Some(nlt) = xml[scan..].find('<') else {
                break;
            };
            let nlt = scan + nlt;
            let nrest = &xml[nlt + 1..];
            let closing = nrest.starts_with('/');
            let nrest2 = if closing { &nrest[1..] } else { nrest };
            let nend = nrest2
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(nrest2.len());
            let nlocal = nrest2[..nend].rsplit(':').next().unwrap_or("");
            if nlocal == tag {
                if closing {
                    depth -= 1;
                    if depth == 0 {
                        inner_end = nlt;
                        after = xml[nlt..]
                            .find('>')
                            .map(|g| nlt + g + 1)
                            .unwrap_or(xml.len());
                        break;
                    }
                } else {
                    // self-closing nested?
                    if let Some(gt) = xml[nlt..].find('>') {
                        if !xml[nlt..nlt + gt].ends_with('/') {
                            depth += 1;
                        }
                    }
                }
            }
            scan = nlt + 1;
        }
        out.push((attrs, &xml[i + 1..inner_end]));
        pos = after;
    }
    out
}

/// Concatenated text of all `<t>` descendants (shared strings / inline
/// strings), XML-unescaped.
pub fn t_text(inner: &str) -> String {
    let mut out = String::new();
    for (_, t) in elements(inner, "t") {
        out.push_str(&xml_unescape(t));
    }
    out
}

// ---------- misc ----------

pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// "A" -> 0, "Z" -> 25, "AA" -> 26.
pub fn col_letters_to_index(letters: &str) -> Option<usize> {
    let mut n: usize = 0;
    for c in letters.chars() {
        if !c.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
    }
    if n == 0 {
        None
    } else {
        Some(n - 1)
    }
}

pub fn index_to_col_letters(mut idx: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    s
}

/// Parse "BC42" -> (col_index, row_number_1based).
pub fn parse_cell_ref(r: &str) -> Option<(usize, u64)> {
    let split = r.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = r.split_at(split);
    let col = col_letters_to_index(letters.trim_matches('$'))?;
    let row: u64 = digits.trim_matches('$').parse().ok()?;
    Some((col, row))
}

/// Excel serial -> ISO date/datetime. Returns None for the fictitious
/// 1900-02-29 (serial 60 in the 1900 system) and out-of-range values.
pub fn excel_serial_to_iso(serial: f64, date1904: bool) -> Option<String> {
    if !serial.is_finite() || serial < 0.0 {
        return None;
    }
    let days = serial.floor() as i64;
    let frac = serial - days as f64;
    // Days since civil 1970-01-01.
    let epoch_days = if date1904 {
        // 1904-01-01 is serial 0.
        days - 24107
    } else {
        if days == 60 {
            return None; // fictitious 1900-02-29
        }
        // Serial 1 = 1900-01-01; the leap bug shifts serials >= 61.
        let adj = if days > 60 { days - 1 } else { days };
        adj - 25568
    };
    let (y, m, d) = civil_from_days(epoch_days);
    if !(1900..=9999).contains(&y) {
        return None;
    }
    if frac < 0.5 / 86400.0 {
        Some(format!("{y:04}-{m:02}-{d:02}"))
    } else {
        let secs = (frac * 86400.0).round() as i64;
        let (hh, mm, ss) = (secs / 3600, (secs % 3600) / 60, secs % 60);
        if hh >= 24 {
            // rounding carried into next day; keep it simple and exact
            let (y, m, d) = civil_from_days(epoch_days + 1);
            return Some(format!("{y:04}-{m:02}-{d:02}"));
        }
        Some(format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}"))
    }
}

/// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zip_roundtrip() {
        let parts = vec![
            ("a.txt".to_string(), b"hello".to_vec()),
            ("dir/b.xml".to_string(), b"<x/>".to_vec()),
        ];
        let zip = write_zip_stored(&parts);
        let got = read_all_parts(&zip).unwrap();
        assert_eq!(got["a.txt"], b"hello");
        assert_eq!(got["dir/b.xml"], b"<x/>");
    }
    #[test]
    fn xml_bits() {
        let xml = r#"<sheet name="A &amp; B" sheetId="1" r:id="rId1" state="hidden"/><sheet name="C" sheetId="2"/>"#;
        let sheets = elements(xml, "sheet");
        assert_eq!(sheets.len(), 2);
        assert_eq!(attr(&sheets[0].0, "name").unwrap(), "A & B");
        assert_eq!(attr(&sheets[0].0, "r:id").unwrap(), "rId1");
        assert_eq!(attr(&sheets[0].0, "state").unwrap(), "hidden");
        let si = "<si><t>he</t><r><t>llo</t></r></si>";
        assert_eq!(t_text(si), "hello");
    }
    #[test]
    fn dates() {
        assert_eq!(excel_serial_to_iso(1.0, false).unwrap(), "1900-01-01");
        assert_eq!(excel_serial_to_iso(59.0, false).unwrap(), "1900-02-28");
        assert!(excel_serial_to_iso(60.0, false).is_none());
        assert_eq!(excel_serial_to_iso(61.0, false).unwrap(), "1900-03-01");
        assert_eq!(excel_serial_to_iso(45658.0, false).unwrap(), "2025-01-01");
        assert_eq!(
            excel_serial_to_iso(45658.5, false).unwrap(),
            "2025-01-01T12:00:00"
        );
        assert_eq!(excel_serial_to_iso(0.0, true).unwrap(), "1904-01-01");
    }
    #[test]
    fn cell_refs() {
        assert_eq!(parse_cell_ref("A1"), Some((0, 1)));
        assert_eq!(parse_cell_ref("BC42"), Some((54, 42)));
        assert_eq!(index_to_col_letters(54), "BC");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    }
}
