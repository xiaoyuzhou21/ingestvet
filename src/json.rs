//! Minimal JSON value, parser and serializer.
//!
//! Hand-written because ingestvet needs three things mainstream parsers
//! hide: duplicate object keys (registered, last value wins), number
//! literals preserved verbatim (19-digit integers must not round), and
//! deterministic output (object keys sorted, LF, no BOM).

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// Raw literal, always valid JSON number syntax.
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn s(v: &str) -> Json {
        Json::Str(v.to_string())
    }
    pub fn n(v: i64) -> Json {
        Json::Num(v.to_string())
    }
    pub fn u(v: u64) -> Json {
        Json::Num(v.to_string())
    }
    pub fn obj(pairs: Vec<(&str, Json)>) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(s) => s.parse().ok(),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_arr(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
    pub fn type_name(&self) -> &'static str {
        match self {
            Json::Null => "null",
            Json::Bool(_) => "bool",
            Json::Num(s) => {
                if s.contains(['.', 'e', 'E']) {
                    "number"
                } else {
                    "integer"
                }
            }
            Json::Str(_) => "string",
            Json::Arr(_) => "array",
            Json::Obj(_) => "object",
        }
    }

    /// Compact, keys sorted. This is the only serializer used for data
    /// files, so pack output is byte-deterministic.
    pub fn to_compact(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, 0);
        out
    }
    /// Pretty (2-space), keys sorted. Used for RECEIPT.json / triage.json.
    pub fn to_pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(2), 0);
        out.push('\n');
        out
    }
    fn write(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(s) => out.push_str(s),
            Json::Str(s) => write_string(out, s),
            Json::Arr(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(n) = indent {
                        out.push('\n');
                        out.push_str(&" ".repeat(n * (depth + 1)));
                    }
                    it.write(out, indent, depth + 1);
                }
                if let Some(n) = indent {
                    out.push('\n');
                    out.push_str(&" ".repeat(n * depth));
                }
                out.push(']');
            }
            Json::Obj(pairs) => {
                // Sort by key; on duplicate keys the last occurrence wins
                // (parser already registered the loss).
                let mut map: BTreeMap<&str, &Json> = BTreeMap::new();
                for (k, v) in pairs {
                    map.insert(k.as_str(), v);
                }
                if map.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(n) = indent {
                        out.push('\n');
                        out.push_str(&" ".repeat(n * (depth + 1)));
                    }
                    write_string(out, k);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    v.write(out, indent, depth + 1);
                }
                if let Some(n) = indent {
                    out.push('\n');
                    out.push_str(&" ".repeat(n * depth));
                }
                out.push('}');
            }
        }
    }
}

pub fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Debug, Default)]
pub struct ParseReport {
    /// JSON Pointers (or "" for root) where a duplicate key was seen,
    /// with the key name. Capped by caller.
    pub duplicate_keys: Vec<String>,
    pub duplicate_count: u64,
    /// Integer literals with >15 digits (beyond exact f64 integers).
    pub big_number_count: u64,
}

pub struct Parser<'a> {
    b: &'a [u8],
    pos: usize,
    pub report: ParseReport,
}

pub const MAX_DEPTH: usize = 512;

impl<'a> Parser<'a> {
    pub fn new(text: &'a str) -> Self {
        Parser {
            b: text.as_bytes(),
            pos: 0,
            report: ParseReport::default(),
        }
    }
    pub fn parse_all(&mut self) -> Result<Json, String> {
        let v = self.value(0, "")?;
        self.ws();
        if self.pos != self.b.len() {
            return Err(format!("trailing characters at byte {}", self.pos));
        }
        Ok(v)
    }
    fn ws(&mut self) {
        while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Result<u8, String> {
        self.ws();
        self.b
            .get(self.pos)
            .copied()
            .ok_or_else(|| "unexpected end of input".to_string())
    }
    fn value(&mut self, depth: usize, pointer: &str) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err(format!("nesting deeper than {MAX_DEPTH}"));
        }
        match self.peek()? {
            b'{' => self.object(depth, pointer),
            b'[' => self.array(depth, pointer),
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.lit("true", Json::Bool(true)),
            b'f' => self.lit("false", Json::Bool(false)),
            b'n' => self.lit("null", Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            c => Err(format!(
                "unexpected character {:?} at byte {}",
                c as char, self.pos
            )),
        }
    }
    fn lit(&mut self, word: &str, v: Json) -> Result<Json, String> {
        if self.b[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(v)
        } else {
            Err(format!("invalid literal at byte {}", self.pos))
        }
    }
    fn object(&mut self, depth: usize, pointer: &str) -> Result<Json, String> {
        self.pos += 1; // {
        let mut pairs: Vec<(String, Json)> = Vec::new();
        if self.peek()? == b'}' {
            self.pos += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            if self.peek()? != b'"' {
                return Err(format!("expected object key at byte {}", self.pos));
            }
            let key = self.string()?;
            if pairs.iter().any(|(k, _)| *k == key) {
                self.report.duplicate_count += 1;
                if self.report.duplicate_keys.len() < 20 {
                    let esc = key.replace('~', "~0").replace('/', "~1");
                    self.report.duplicate_keys.push(format!("{pointer}/{esc}"));
                }
            }
            if self.peek()? != b':' {
                return Err(format!("expected ':' at byte {}", self.pos));
            }
            self.pos += 1;
            let esc = key.replace('~', "~0").replace('/', "~1");
            let child = format!("{pointer}/{esc}");
            let val = self.value(depth + 1, &child)?;
            pairs.push((key, val));
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Ok(Json::Obj(pairs));
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }
    fn array(&mut self, depth: usize, pointer: &str) -> Result<Json, String> {
        self.pos += 1; // [
        let mut items = Vec::new();
        if self.peek()? == b']' {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            let child = format!("{pointer}/{}", items.len());
            items.push(self.value(depth + 1, &child)?);
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }
    fn string(&mut self) -> Result<String, String> {
        // assumes current byte is '"'
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = *self.b.get(self.pos).ok_or("unterminated string")?;
            match c {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let e = *self.b.get(self.pos).ok_or("unterminated escape")?;
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let cp = self.hex4()?;
                            if (0xD800..0xDC00).contains(&cp) {
                                // high surrogate: expect \uDC00-\uDFFF
                                if self.b.get(self.pos) == Some(&b'\\')
                                    && self.b.get(self.pos + 1) == Some(&b'u')
                                {
                                    self.pos += 2;
                                    let lo = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&lo) {
                                        let c = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                        out.push(
                                            char::from_u32(c).ok_or("invalid surrogate pair")?,
                                        );
                                    } else {
                                        return Err("invalid low surrogate".into());
                                    }
                                } else {
                                    return Err("unpaired high surrogate".into());
                                }
                            } else if (0xDC00..0xE000).contains(&cp) {
                                return Err("unpaired low surrogate".into());
                            } else {
                                out.push(char::from_u32(cp).ok_or("invalid \\u escape")?);
                            }
                        }
                        _ => return Err(format!("invalid escape at byte {}", self.pos)),
                    }
                }
                0x00..=0x1f => {
                    return Err(format!("control character in string at byte {}", self.pos))
                }
                _ => {
                    // copy one UTF-8 char verbatim
                    let rest = std::str::from_utf8(&self.b[self.pos..])
                        .map_err(|_| "invalid UTF-8 in string".to_string())?;
                    let ch = rest.chars().next().ok_or("unterminated string")?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let s = self
            .b
            .get(self.pos..self.pos + 4)
            .ok_or("truncated \\u escape")?;
        let s = std::str::from_utf8(s).map_err(|_| "bad \\u escape")?;
        let v = u32::from_str_radix(s, 16).map_err(|_| "bad \\u escape")?;
        self.pos += 4;
        Ok(v)
    }
    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.b.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.b.get(self.pos) {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at byte {start}")),
        }
        let int_digits = self.pos - start - usize::from(self.b[start] == b'-');
        let mut is_float = false;
        if self.b.get(self.pos) == Some(&b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                return Err(format!("invalid fraction at byte {start}"));
            }
            while matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.b.get(self.pos), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.b.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                return Err(format!("invalid exponent at byte {start}"));
            }
            while matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if !is_float && int_digits > 15 {
            self.report.big_number_count += 1;
        }
        let lit = std::str::from_utf8(&self.b[start..self.pos])
            .unwrap()
            .to_string();
        Ok(Json::Num(lit))
    }
}

pub fn parse(text: &str) -> Result<(Json, ParseReport), String> {
    let mut p = Parser::new(text);
    let v = p.parse_all()?;
    Ok((v, p.report))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dup_keys_and_big_numbers() {
        let (v, r) = parse(r#"{"a":1,"a":2,"b":1234567890123456789}"#).unwrap();
        assert_eq!(r.duplicate_count, 1);
        assert_eq!(r.duplicate_keys, vec!["/a".to_string()]);
        assert_eq!(r.big_number_count, 1);
        // last wins, big literal preserved verbatim
        assert_eq!(v.to_compact(), r#"{"a":2,"b":1234567890123456789}"#);
    }
    #[test]
    fn sorted_keys_and_escapes() {
        let (v, _) = parse(r#"{"z":"\u0000\n","a":[true,null]}"#).unwrap();
        assert_eq!(v.to_compact(), "{\"a\":[true,null],\"z\":\"\\u0000\\n\"}");
    }
    #[test]
    fn rejects_bad() {
        assert!(parse("{").is_err());
        assert!(parse("[1,]").is_err());
        assert!(parse("01").is_err());
        assert!(parse("NaN").is_err());
    }
}
