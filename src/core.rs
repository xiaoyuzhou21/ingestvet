//! Shared types: options, checks, error ledger, receipt assembly.

use crate::json::Json;
use crate::sha256::sha256_hex;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sev {
    Info,
    Warn,
    High,
    Blocker,
}
impl Sev {
    pub fn name(self) -> &'static str {
        match self {
            Sev::Info => "info",
            Sev::Warn => "warn",
            Sev::High => "high",
            Sev::Blocker => "blocker",
        }
    }
    pub fn parse(s: &str) -> Option<Sev> {
        match s {
            "info" => Some(Sev::Info),
            "warn" => Some(Sev::Warn),
            "high" => Some(Sev::High),
            "blocker" => Some(Sev::Blocker),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Opts {
    /// Interface/report language (default English; the CLI resolves
    /// `--lang`/locale into this).
    pub lang: crate::i18n::Lang,
    pub include_hidden: bool,
    pub encoding: Option<String>,
    pub delimiter: Option<char>,
    pub null_tokens: Vec<String>,
    pub max_rows: Option<u64>,
    pub max_cell_bytes: u64,
    pub include_original: bool,
    pub force: bool,
    pub fail_on: Sev,
}
impl Default for Opts {
    fn default() -> Self {
        Opts {
            lang: crate::i18n::Lang::En,
            include_hidden: false,
            encoding: None,
            delimiter: None,
            null_tokens: Vec::new(),
            max_rows: None,
            max_cell_bytes: 1024 * 1024,
            include_original: false,
            force: false,
            fail_on: Sev::High,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub id: String,
    pub severity: Sev,
    pub count: u64,
    pub locations: Vec<String>,
    pub message: String,
}
impl Check {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("count", Json::u(self.count)),
            ("id", Json::s(&self.id)),
            (
                "locations",
                Json::Arr(self.locations.iter().map(|l| Json::s(l)).collect()),
            ),
            ("message", Json::s(&self.message)),
            ("severity", Json::s(self.severity.name())),
        ])
    }
}

#[derive(Debug, Clone)]
pub struct OutputRec {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub rows: Option<u64>,
    pub kind: String, // data | sidecar | doc | triage | original
}
impl OutputRec {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("bytes", Json::u(self.bytes)),
            ("kind", Json::s(&self.kind)),
            ("path", Json::s(&self.path)),
            ("rows", self.rows.map(Json::u).unwrap_or(Json::Null)),
            ("sha256", Json::s(&self.sha256)),
        ])
    }
}

#[derive(Debug, Clone, Default)]
pub struct ColTrack {
    pub source_name: String,
    pub output_name: String,
    pub types: BTreeMap<String, u64>,
    pub preserved_as_string: bool,
    pub number_format_hint: Option<String>,
}
impl ColTrack {
    pub fn new(source: &str, output: &str) -> Self {
        ColTrack {
            source_name: source.to_string(),
            output_name: output.to_string(),
            ..Default::default()
        }
    }
    pub fn observe(&mut self, v: &Json) {
        *self.types.entry(v.type_name().to_string()).or_insert(0) += 1;
    }
    pub fn to_json(&self) -> Json {
        let types = Json::Obj(
            self.types
                .iter()
                .map(|(k, v)| (k.clone(), Json::u(*v)))
                .collect(),
        );
        let non_null = self.types.keys().filter(|k| k.as_str() != "null").count();
        let mut pairs = vec![
            ("mixed", Json::Bool(non_null > 1)),
            ("output_name", Json::s(&self.output_name)),
            ("preserved_as_string", Json::Bool(self.preserved_as_string)),
            ("source_name", Json::s(&self.source_name)),
            ("types", types),
        ];
        if let Some(h) = &self.number_format_hint {
            pairs.push(("number_format_hint", Json::s(h)));
        }
        Json::obj(pairs)
    }
}

#[derive(Debug, Clone)]
pub struct TableRec {
    pub source_name: String,
    pub output_file: Option<String>,
    pub kind: String, // sheet | table | view | file
    pub hidden: bool,
    pub included: bool,
    pub exclude_reason: Option<String>,
    pub rows_source: u64,
    pub rows_out: u64,
    pub rows_excluded: u64,
    pub rows_errored: u64,
    pub columns: Vec<ColTrack>,
    pub extra: Vec<(String, Json)>,
}
impl TableRec {
    pub fn new(source_name: &str, kind: &str) -> Self {
        TableRec {
            source_name: source_name.to_string(),
            output_file: None,
            kind: kind.to_string(),
            hidden: false,
            included: true,
            exclude_reason: None,
            rows_source: 0,
            rows_out: 0,
            rows_excluded: 0,
            rows_errored: 0,
            columns: Vec::new(),
            extra: Vec::new(),
        }
    }
    pub fn reconciles(&self) -> bool {
        self.rows_source == self.rows_out + self.rows_excluded + self.rows_errored
    }
    pub fn to_json(&self) -> Json {
        let mut pairs = vec![
            (
                "columns",
                Json::Arr(self.columns.iter().map(|c| c.to_json()).collect()),
            ),
            (
                "exclude_reason",
                self.exclude_reason
                    .as_ref()
                    .map(|r| Json::s(r))
                    .unwrap_or(Json::Null),
            ),
            ("hidden", Json::Bool(self.hidden)),
            ("included", Json::Bool(self.included)),
            ("kind", Json::s(&self.kind)),
            (
                "output_file",
                self.output_file
                    .as_ref()
                    .map(|r| Json::s(r))
                    .unwrap_or(Json::Null),
            ),
            ("rows_errored", Json::u(self.rows_errored)),
            ("rows_excluded", Json::u(self.rows_excluded)),
            ("rows_out", Json::u(self.rows_out)),
            ("rows_source", Json::u(self.rows_source)),
            ("source_name", Json::s(&self.source_name)),
        ];
        for (k, v) in &self.extra {
            pairs.push((k.as_str(), v.clone()));
        }
        // Json::obj takes &str keys; rebuild manually to own extra keys.
        let mut obj: Vec<(String, Json)> =
            pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        obj.sort_by(|a, b| a.0.cmp(&b.0));
        Json::Obj(obj)
    }
}

/// Accumulates everything a format packer registers into the receipt.
/// Locations are coordinates only -- never cell values (receipt must not
/// become a leak surface itself).
#[derive(Default)]
pub struct Ctx {
    pub checks: Vec<Check>,
    pub errors: Vec<Json>,
    pub errors_truncated: u64,
    pub losses: Vec<Json>,
    pub see_also: Vec<Json>,
    pub format_detail: Vec<(String, Json)>,
    pub tables: Vec<TableRec>,
    pub outputs: Vec<OutputRec>,
    /// "triaged_not_extracted" for pdf / binary-suspect text.
    pub status_override: Option<String>,
    pub next_steps: Vec<String>,
}

pub const MAX_ERRORS: usize = 1000;
pub const MAX_LOCATIONS: usize = 5;

impl Ctx {
    pub fn check(
        &mut self,
        id: &str,
        severity: Sev,
        count: u64,
        locations: Vec<String>,
        message: &str,
    ) {
        if count == 0 {
            return;
        }
        if let Some(existing) = self.checks.iter_mut().find(|c| c.id == id) {
            existing.count += count;
            if severity > existing.severity {
                existing.severity = severity;
            }
            for loc in locations {
                if existing.locations.len() < MAX_LOCATIONS && !existing.locations.contains(&loc) {
                    existing.locations.push(loc);
                }
            }
            return;
        }
        self.checks.push(Check {
            id: id.to_string(),
            severity,
            count,
            locations: locations.into_iter().take(MAX_LOCATIONS).collect(),
            message: message.to_string(),
        });
    }
    pub fn error(&mut self, location: &str, kind: &str, detail: &str) {
        if self.errors.len() >= MAX_ERRORS {
            self.errors_truncated += 1;
            return;
        }
        self.errors.push(Json::obj(vec![
            ("detail", Json::s(detail)),
            ("kind", Json::s(kind)),
            ("location", Json::s(location)),
        ]));
    }
    pub fn loss(&mut self, kind: &str, detail: &str, recoverable_by: Option<&str>) {
        self.losses.push(Json::obj(vec![
            ("detail", Json::s(detail)),
            ("kind", Json::s(kind)),
            (
                "recoverable_by",
                recoverable_by.map(Json::s).unwrap_or(Json::Null),
            ),
        ]));
    }
    /// Point at a sibling tool. `status` is "available" for published
    /// siblings and "planned" for ones that do not exist yet, so an
    /// agent never tries to run a tool that isn't there.
    pub fn see_also(&mut self, tool: &str, why: &str, status: &str) {
        if self
            .see_also
            .iter()
            .any(|s| s.get("tool").and_then(|t| t.as_str()) == Some(tool))
        {
            return;
        }
        self.see_also.push(Json::obj(vec![
            ("status", Json::s(status)),
            ("tool", Json::s(tool)),
            ("why", Json::s(why)),
        ]));
    }
    pub fn detail(&mut self, key: &str, value: Json) {
        self.format_detail.retain(|(k, _)| k != key);
        self.format_detail.push((key.to_string(), value));
    }
    /// Write a bundle file and record it in outputs[] with its hash.
    pub fn write_output(
        &mut self,
        bundle_dir: &Path,
        rel_path: &str,
        bytes: &[u8],
        rows: Option<u64>,
        kind: &str,
    ) -> Result<(), String> {
        let full = bundle_dir.join(rel_path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        std::fs::write(&full, bytes)
            .map_err(|e| format!("cannot write {}: {e}", full.display()))?;
        self.outputs.push(OutputRec {
            path: rel_path.to_string(),
            bytes: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            rows,
            kind: kind.to_string(),
        });
        Ok(())
    }
    pub fn max_severity(&self) -> Option<Sev> {
        self.checks.iter().map(|c| c.severity).max()
    }
    pub fn status(&self) -> String {
        if let Some(s) = &self.status_override {
            return s.clone();
        }
        match self.max_severity() {
            Some(Sev::Blocker) => "incomplete".to_string(),
            Some(Sev::Warn) | Some(Sev::High) => "complete_with_warnings".to_string(),
            _ => "complete".to_string(),
        }
    }
}

/// Error with a process exit code attached (2 usage/unsupported,
/// 3 pack failed/incomplete, 4 verify failed).
#[derive(Debug)]
pub struct Fail {
    pub code: i32,
    pub message: String,
    pub partial_dir: Option<PathBuf>,
}
impl Fail {
    pub fn new(code: i32, message: impl Into<String>) -> Fail {
        Fail {
            code,
            message: message.into(),
            partial_dir: None,
        }
    }
}

/// Filesystem-safe table file stem. Unicode alphanumerics (incl. CJK)
/// are kept; everything else becomes '_'.
pub fn sanitize_stem(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    if out.is_empty() {
        out = "table".to_string();
    }
    // Keep filenames comfortably below filesystem limits (bytes).
    while out.len() > 100 {
        out.pop();
    }
    out
}

/// Assign unique output file names: stem, stem-2, stem-3, ...
pub fn unique_stem(name: &str, used: &mut Vec<String>) -> String {
    let base = sanitize_stem(name);
    if !used.contains(&base) {
        used.push(base.clone());
        return base;
    }
    for i in 2.. {
        let cand = format!("{base}-{i}");
        if !used.contains(&cand) {
            used.push(cand.clone());
            return cand;
        }
    }
    unreachable!()
}

/// Register every header dedupe_headers had to rename (duplicate,
/// empty, or colliding with a generated name). Renaming is a
/// transformation of the source schema: it must surface as a check,
/// not only as source_name != output_name buried in columns[].
/// Locations are coordinates supplied by the caller -- never values.
pub fn register_header_renames(
    ctx: &mut Ctx,
    named: &[(String, String)],
    location_of: impl Fn(usize) -> String,
) {
    let renamed: Vec<String> = named
        .iter()
        .enumerate()
        .filter(|(_, (source, output))| source != output)
        .map(|(i, _)| location_of(i))
        .collect();
    ctx.check(
        "ING-HEADER-RENAMED",
        Sev::Warn,
        renamed.len() as u64,
        renamed,
        "duplicate/empty/colliding column headers renamed deterministically (name#2, c001, ...); mapping in tables[].columns source_name -> output_name",
    );
}

/// Deterministic column naming: empty header -> c001..., duplicate
/// header -> name, name#2, name#3... Returns (source, output) pairs.
pub fn dedupe_headers(raw: &[String]) -> Vec<(String, String)> {
    let mut used: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (i, name) in raw.iter().enumerate() {
        let source = name.clone();
        let base = if name.trim().is_empty() {
            format!("c{:03}", i + 1)
        } else {
            name.clone()
        };
        let mut output = base.clone();
        let mut n = 2;
        while used.contains(&output) {
            output = format!("{base}#{n}");
            n += 1;
        }
        used.push(output.clone());
        out.push((source, output));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headers_dedupe() {
        let raw = vec![
            "a".to_string(),
            "".to_string(),
            "a".to_string(),
            "c002".to_string(),
        ];
        let got = dedupe_headers(&raw);
        let outputs: Vec<&str> = got.iter().map(|(_, o)| o.as_str()).collect();
        assert_eq!(outputs, vec!["a", "c002", "a#2", "c002#2"]);
    }
    #[test]
    fn header_renames_registered() {
        let raw = vec!["a".into(), "".into(), "a".into(), "b".into()];
        let named = dedupe_headers(&raw);
        let mut ctx = Ctx::default();
        register_header_renames(&mut ctx, &named, |i| format!("column {}", i + 1));
        assert_eq!(ctx.checks.len(), 1);
        assert_eq!(ctx.checks[0].id, "ING-HEADER-RENAMED");
        assert_eq!(ctx.checks[0].count, 2);
        assert_eq!(ctx.checks[0].locations, vec!["column 2", "column 3"]);
        // Clean headers register nothing.
        let clean = dedupe_headers(&["x".into(), "y".into()]);
        let mut ctx2 = Ctx::default();
        register_header_renames(&mut ctx2, &clean, |i| format!("column {}", i + 1));
        assert!(ctx2.checks.is_empty());
    }
    #[test]
    fn stems() {
        let mut used = Vec::new();
        assert_eq!(unique_stem("内部 成本/x", &mut used), "内部_成本_x");
        assert_eq!(unique_stem("内部 成本/x", &mut used), "内部_成本_x-2");
        assert_eq!(sanitize_stem("..."), "table");
    }
    #[test]
    fn check_merges() {
        let mut ctx = Ctx::default();
        ctx.check("ING-X", Sev::Warn, 2, vec!["a".into()], "m");
        ctx.check("ING-X", Sev::High, 3, vec!["b".into()], "m");
        assert_eq!(ctx.checks.len(), 1);
        assert_eq!(ctx.checks[0].count, 5);
        assert_eq!(ctx.checks[0].severity, Sev::High);
    }
}
