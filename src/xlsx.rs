//! xlsx (OOXML) packing with hand-written sheet XML parsing.
//! Red lines: hidden sheets are never silently dropped or silently
//! mixed in; formula cells carry their cached value plus a formulas
//! sidecar; errors/no-cache become null + ledger, never 0; percent
//! values stay fractions (0.125), never rescaled.

use crate::core::{
    dedupe_headers, register_header_renames, unique_stem, ColTrack, Ctx, Fail, Opts, Sev, TableRec,
};
use crate::json::Json;
use crate::util::{
    attr, elements, excel_serial_to_iso, index_to_col_letters, parse_cell_ref, read_all_parts,
    t_text, xml_unescape,
};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FmtKind {
    Percent,
    Date,
    Other,
}

#[derive(Debug)]
pub struct SheetMeta {
    pub name: String,
    pub state: String, // visible | hidden | veryHidden
    pub part: String,
}

#[derive(Debug)]
pub struct Workbook {
    pub sheets: Vec<SheetMeta>,
    pub shared: Vec<String>,
    pub styles: Vec<FmtKind>,
    pub date1904: bool,
    pub external_links: u64,
    pub defined_names: u64,
    /// Content-bearing parts ingestvet does not pack (VBA macros,
    /// comments, charts, pivot caches, embeddings, ...), classified
    /// so the receipt can register them instead of staying silent.
    pub macro_parts: Vec<String>,
    pub comment_parts: Vec<String>,
    pub unpacked_parts: Vec<String>,
    pub parts: BTreeMap<String, Vec<u8>>,
}

fn part_text(parts: &BTreeMap<String, Vec<u8>>, name: &str) -> Option<String> {
    parts
        .get(name)
        .map(|b| String::from_utf8_lossy(b).into_owned())
}

fn classify_format_code(code: &str) -> FmtKind {
    // Strip quoted literals and [section] annotations.
    let mut cleaned = String::new();
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for c2 in chars.by_ref() {
                    if c2 == '"' {
                        break;
                    }
                }
            }
            '[' => {
                for c2 in chars.by_ref() {
                    if c2 == ']' {
                        break;
                    }
                }
            }
            '\\' => {
                chars.next();
            }
            c => cleaned.push(c),
        }
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains('%') {
        return FmtKind::Percent;
    }
    let dateish = lower.contains("yy")
        || lower.contains("dd")
        || (lower.contains('m') && lower.contains('d'))
        || lower.contains("h:")
        || lower.contains(":mm")
        || lower.contains("yyyy");
    if dateish {
        FmtKind::Date
    } else {
        FmtKind::Other
    }
}

fn builtin_fmt(id: u32) -> FmtKind {
    match id {
        9 | 10 => FmtKind::Percent,
        14..=22 | 27..=36 | 45..=47 | 50 | 57 => FmtKind::Date,
        _ => FmtKind::Other,
    }
}

pub fn parse_workbook(bytes: &[u8]) -> Result<Workbook, Fail> {
    let parts = read_all_parts(bytes).map_err(|e| {
        if e.contains("zip bomb") || e.contains("too many") {
            Fail::new(3, e)
        } else {
            Fail::new(3, format!("corrupt xlsx package: {e}"))
        }
    })?;
    let wb_xml = part_text(&parts, "xl/workbook.xml")
        .ok_or_else(|| Fail::new(3, "xlsx package has no xl/workbook.xml"))?;
    let date1904 = elements(&wb_xml, "workbookPr")
        .first()
        .and_then(|(attrs, _)| attr(attrs, "date1904"))
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let defined_names = elements(&wb_xml, "definedName").len() as u64;

    // Relationships: rId -> target part.
    let mut rels: BTreeMap<String, String> = BTreeMap::new();
    if let Some(rels_xml) = part_text(&parts, "xl/_rels/workbook.xml.rels") {
        for (attrs, _) in elements(&rels_xml, "Relationship") {
            if let (Some(id), Some(target)) = (attr(&attrs, "Id"), attr(&attrs, "Target")) {
                rels.insert(id, target);
            }
        }
    }
    let mut sheets = Vec::new();
    for (attrs, _) in elements(&wb_xml, "sheet") {
        let name = attr(&attrs, "name").unwrap_or_else(|| "Sheet".into());
        let state = attr(&attrs, "state").unwrap_or_else(|| "visible".into());
        let rid = attr(&attrs, "r:id").or_else(|| attr(&attrs, "id"));
        let sheet_id = attr(&attrs, "sheetId").unwrap_or_default();
        let part = rid
            .as_ref()
            .and_then(|id| rels.get(id))
            .map(|t| normalize_part(t))
            .unwrap_or_else(|| format!("xl/worksheets/sheet{sheet_id}.xml"));
        sheets.push(SheetMeta { name, state, part });
    }
    if sheets.is_empty() {
        return Err(Fail::new(3, "workbook declares no sheets"));
    }

    let mut shared = Vec::new();
    if let Some(ss) = part_text(&parts, "xl/sharedStrings.xml") {
        for (_, inner) in elements(&ss, "si") {
            shared.push(t_text(inner));
        }
    }

    // Styles: custom numFmts + cellXfs -> FmtKind per style index.
    let mut styles: Vec<FmtKind> = Vec::new();
    if let Some(styles_xml) = part_text(&parts, "xl/styles.xml") {
        let mut custom: BTreeMap<u32, FmtKind> = BTreeMap::new();
        for (attrs, _) in elements(&styles_xml, "numFmt") {
            if let (Some(id), Some(code)) = (attr(&attrs, "numFmtId"), attr(&attrs, "formatCode")) {
                if let Ok(id) = id.parse::<u32>() {
                    custom.insert(id, classify_format_code(&code));
                }
            }
        }
        // cellXfs is the second xf list; cellStyleXfs comes first.
        // Take xfs inside <cellXfs>...</cellXfs> specifically.
        if let Some((_, cell_xfs)) = elements(&styles_xml, "cellXfs").into_iter().next() {
            for (attrs, _) in elements(cell_xfs, "xf") {
                let id: u32 = attr(&attrs, "numFmtId")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                styles.push(custom.get(&id).copied().unwrap_or_else(|| builtin_fmt(id)));
            }
        }
    }

    let external_links = parts
        .keys()
        .filter(|k| k.starts_with("xl/externalLinks/") && k.ends_with(".xml"))
        .count() as u64;

    // Classify content-bearing parts that are NOT packed. A macro
    // workbook (.xlsm) or a workbook with comments/charts/pivot
    // caches must not pack as if the sheets were the whole file:
    // macros can change values, comments and pivot caches carry
    // content the agent would otherwise never know existed.
    // Part names only -- never their contents (receipt leaks nothing).
    let mut macro_parts: Vec<String> = Vec::new();
    let mut comment_parts: Vec<String> = Vec::new();
    let mut unpacked_parts: Vec<String> = Vec::new();
    for name in parts.keys() {
        let n = name.as_str();
        if n.contains("/_rels/") || n.ends_with(".rels") {
            continue;
        }
        if n == "xl/vbaProject.bin"
            || n == "xl/vbaProjectSignature.bin"
            || n.starts_with("xl/macrosheets/")
            || n.starts_with("xl/dialogsheets/")
            || n.starts_with("xl/activeX/")
        {
            macro_parts.push(name.clone());
        } else if (n.starts_with("xl/comments") && n.ends_with(".xml"))
            || n.starts_with("xl/threadedComments/")
            || n.starts_with("xl/persons/")
        {
            comment_parts.push(name.clone());
        } else if n.starts_with("xl/charts/")
            || n.starts_with("xl/pivotTables/")
            || n.starts_with("xl/pivotCache/")
            || n.starts_with("xl/drawings/")
            || n.starts_with("xl/media/")
            || n.starts_with("xl/embeddings/")
            || n.starts_with("xl/queryTables/")
            || n.starts_with("xl/slicers/")
            || n.starts_with("xl/timelines/")
            || n == "xl/connections.xml"
            || n.starts_with("customXml/")
        {
            unpacked_parts.push(name.clone());
        }
    }

    Ok(Workbook {
        sheets,
        shared,
        styles,
        date1904,
        external_links,
        defined_names,
        macro_parts,
        comment_parts,
        unpacked_parts,
        parts,
    })
}

fn normalize_part(target: &str) -> String {
    let t = target.trim_start_matches('/');
    if t.starts_with("xl/") {
        return t.to_string();
    }
    // Resolve ../ against xl/
    let mut stack: Vec<&str> = vec!["xl"];
    for seg in t.split('/') {
        match seg {
            ".." => {
                stack.pop();
            }
            "." | "" => {}
            s => stack.push(s),
        }
    }
    stack.join("/")
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub t: String, // s | str | b | e | inlineStr | n | ""
    pub style: Option<usize>,
    pub formula: Option<String>,
    pub formula_shared_master: Option<String>,
    pub value: Option<String>, // raw <v> text
    pub inline: Option<String>,
}
impl Cell {
    fn has_content(&self) -> bool {
        self.value.is_some() || self.formula.is_some() || self.inline.is_some()
    }
}

#[derive(Debug, Default)]
pub struct SheetData {
    pub cells: BTreeMap<(u64, usize), Cell>,
    pub header_row: Option<u64>,
    pub max_row: u64,
    pub width: usize,
    pub merged: Vec<String>,
    pub hidden_rows: u64,
    pub hidden_cols: u64,
}
impl SheetData {
    pub fn data_rows(&self) -> u64 {
        match self.header_row {
            Some(h) if self.max_row > h => self.max_row - h,
            _ => 0,
        }
    }
}

pub fn parse_sheet(wb: &Workbook, meta: &SheetMeta) -> Result<SheetData, Fail> {
    let xml = part_text(&wb.parts, &meta.part)
        .ok_or_else(|| Fail::new(3, format!("sheet part {} missing from package", meta.part)))?;
    let mut data = SheetData::default();
    for (attrs, _) in elements(&xml, "col") {
        if attr(&attrs, "hidden").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
            let min: u64 = attr(&attrs, "min")
                .and_then(|v| v.parse().ok())
                .unwrap_or(1);
            let max: u64 = attr(&attrs, "max")
                .and_then(|v| v.parse().ok())
                .unwrap_or(min);
            data.hidden_cols += max.saturating_sub(min) + 1;
        }
    }
    for (attrs, _) in elements(&xml, "mergeCell") {
        if let Some(r) = attr(&attrs, "ref") {
            data.merged.push(r);
        }
    }
    // Shared formula masters: si -> (master cell ref, formula text)
    let mut shared_masters: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (row_attrs, row_inner) in elements(&xml, "row") {
        let row_num: u64 = attr(&row_attrs, "r")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if attr(&row_attrs, "hidden").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
            data.hidden_rows += 1;
        }
        let mut next_col = 0usize;
        for (c_attrs, c_inner) in elements(row_inner, "c") {
            let (col, cell_row) = match attr(&c_attrs, "r").and_then(|r| parse_cell_ref(&r)) {
                Some((c, r)) => (c, r),
                None => (next_col, row_num),
            };
            next_col = col + 1;
            let mut cell = Cell {
                t: attr(&c_attrs, "t").unwrap_or_default(),
                style: attr(&c_attrs, "s").and_then(|v| v.parse().ok()),
                ..Default::default()
            };
            for (f_attrs, f_inner) in elements(c_inner, "f") {
                let text = xml_unescape(f_inner.trim());
                let ftype = attr(&f_attrs, "t").unwrap_or_default();
                if ftype == "shared" {
                    if let Some(si) = attr(&f_attrs, "si") {
                        if !text.is_empty() {
                            let master_ref = format!("{}{}", index_to_col_letters(col), cell_row);
                            shared_masters.insert(si, (master_ref, text.clone()));
                            cell.formula = Some(text);
                        } else if let Some((master_ref, master_text)) =
                            shared_masters.get(&si).cloned()
                        {
                            cell.formula_shared_master =
                                Some(format!("{master_ref}: {master_text}"));
                            cell.formula = Some(String::new());
                        } else {
                            cell.formula = Some(String::new());
                        }
                    }
                } else {
                    cell.formula = Some(text);
                }
            }
            for (_, v_inner) in elements(c_inner, "v") {
                cell.value = Some(xml_unescape(v_inner.trim()));
            }
            for (_, is_inner) in elements(c_inner, "is") {
                cell.inline = Some(t_text(is_inner));
            }
            if cell.has_content() {
                if data.header_row.map_or(true, |h| cell_row < h) {
                    data.header_row = Some(cell_row);
                }
                data.max_row = data.max_row.max(cell_row);
                data.width = data.width.max(col + 1);
            }
            data.cells.insert((cell_row, col), cell);
        }
    }
    Ok(data)
}

struct Converted {
    value: Json,
    cached_type: &'static str,
}

#[allow(clippy::too_many_arguments)]
fn convert_cell(
    ctx: &mut Ctx,
    wb: &Workbook,
    sheet_name: &str,
    coord: &str,
    cell: &Cell,
    col: &mut ColTrack,
    counts: &mut SheetCounts,
) -> Converted {
    let fmt = cell
        .style
        .and_then(|s| wb.styles.get(s).copied())
        .unwrap_or(FmtKind::Other);
    if fmt == FmtKind::Percent && col.number_format_hint.is_none() {
        col.number_format_hint = Some("percent".to_string());
        counts.percent_cols.insert(col.output_name.clone());
    }
    let is_formula = cell.formula.is_some();
    if is_formula {
        if cell.value.is_none() && cell.inline.is_none() {
            counts.formula_no_cache += 1;
            if counts.no_cache_locations.len() < 5 {
                counts
                    .no_cache_locations
                    .push(format!("{sheet_name}!{coord}"));
            }
            ctx.error(
                &format!("{sheet_name}!{coord}"),
                "formula_no_cache",
                "formula cell has no cached value; written as null (never 0)",
            );
            return Converted {
                value: Json::Null,
                cached_type: "null",
            };
        }
        counts.formula_cached += 1;
    }
    match cell.t.as_str() {
        "s" => {
            let idx: usize = cell
                .value
                .as_deref()
                .and_then(|v| v.parse().ok())
                .unwrap_or(usize::MAX);
            match wb.shared.get(idx) {
                Some(text) => {
                    note_long_text(text, col, counts);
                    Converted {
                        value: Json::Str(text.clone()),
                        cached_type: "string",
                    }
                }
                None => {
                    ctx.error(
                        &format!("{sheet_name}!{coord}"),
                        "bad_shared_string_index",
                        "shared string index out of range; written as null",
                    );
                    counts.cell_errors += 1;
                    Converted {
                        value: Json::Null,
                        cached_type: "null",
                    }
                }
            }
        }
        "inlineStr" => {
            let text = cell.inline.clone().unwrap_or_default();
            note_long_text(&text, col, counts);
            Converted {
                value: Json::Str(text),
                cached_type: "string",
            }
        }
        "str" => {
            let text = cell.value.clone().unwrap_or_default();
            note_long_text(&text, col, counts);
            Converted {
                value: Json::Str(text),
                cached_type: "string",
            }
        }
        "b" => {
            let b = matches!(
                cell.value.as_deref(),
                Some("1") | Some("true") | Some("TRUE")
            );
            Converted {
                value: Json::Bool(b),
                cached_type: "bool",
            }
        }
        "e" => {
            counts.cell_errors += 1;
            if counts.error_locations.len() < 5 {
                counts.error_locations.push(format!("{sheet_name}!{coord}"));
            }
            ctx.error(
                &format!("{sheet_name}!{coord}"),
                "cell_error",
                &format!(
                    "error value {} written as null",
                    cell.value.as_deref().unwrap_or("#ERR")
                ),
            );
            Converted {
                value: Json::Null,
                cached_type: "error",
            }
        }
        _ => {
            // numeric (t="n" or absent)
            let Some(lit) = cell.value.clone() else {
                return Converted {
                    value: Json::Null,
                    cached_type: "null",
                };
            };
            let parsed: Option<f64> = lit.parse().ok();
            match parsed {
                Some(v) if v.is_finite() => {
                    if fmt == FmtKind::Date {
                        counts.date_cells += 1;
                        if col.number_format_hint.is_none() {
                            col.number_format_hint = Some("date".to_string());
                        }
                        return match excel_serial_to_iso(v, wb.date1904) {
                            Some(iso) => Converted {
                                value: Json::Str(iso),
                                cached_type: "date",
                            },
                            None => {
                                counts.cell_errors += 1;
                                ctx.error(
                                    &format!("{sheet_name}!{coord}"),
                                    "invalid_date_serial",
                                    "date serial has no real calendar date (e.g. fictitious 1900-02-29); written as null",
                                );
                                Converted {
                                    value: Json::Null,
                                    cached_type: "null",
                                }
                            }
                        };
                    }
                    let body = lit.strip_prefix('-').unwrap_or(&lit);
                    let int_digits = body
                        .split(['.', 'e', 'E'])
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| c.is_ascii_digit())
                        .count();
                    let sig_digits = body.chars().filter(|c| c.is_ascii_digit()).count();
                    if int_digits > 15 && !body.contains(['.', 'e', 'E']) {
                        counts.precision_risk += 1;
                        if counts.precision_locations.len() < 5 {
                            counts
                                .precision_locations
                                .push(format!("{sheet_name}!{coord}"));
                        }
                        col.preserved_as_string = true;
                        return Converted {
                            value: Json::Str(lit),
                            cached_type: "number",
                        };
                    }
                    if sig_digits > 15 {
                        counts.precision_risk += 1;
                        if counts.precision_locations.len() < 5 {
                            counts
                                .precision_locations
                                .push(format!("{sheet_name}!{coord}"));
                        }
                    }
                    Converted {
                        value: Json::Num(normalize_number_literal(&lit)),
                        cached_type: "number",
                    }
                }
                _ => {
                    counts.cell_errors += 1;
                    ctx.error(
                        &format!("{sheet_name}!{coord}"),
                        "invalid_number",
                        "numeric cell does not parse as a finite number; written as null",
                    );
                    Converted {
                        value: Json::Null,
                        cached_type: "null",
                    }
                }
            }
        }
    }
}

fn note_long_text(text: &str, col: &mut ColTrack, counts: &mut SheetCounts) {
    let body = text.strip_prefix('-').unwrap_or(text);
    let digits = !body.is_empty() && body.chars().all(|c| c.is_ascii_digit());
    if digits && (body.len() > 15 || (body.len() > 1 && body.starts_with('0'))) {
        col.preserved_as_string = true;
        counts.long_text += 1;
    }
}

/// Keep the stored literal, but make sure it is valid JSON number
/// syntax (Excel sometimes writes e.g. "1E+20" which is fine, or a
/// leading '+' which is not).
fn normalize_number_literal(lit: &str) -> String {
    let lit = lit.trim();
    let lit = lit.strip_prefix('+').unwrap_or(lit);
    if crate::json::parse(lit).is_ok() {
        lit.to_string()
    } else if let Ok(v) = lit.parse::<f64>() {
        // Shortest round-trip via Rust's Display.
        let s = format!("{v}");
        if s.contains(['.', 'e', 'E']) || s.contains("inf") || s.contains("NaN") {
            s
        } else {
            format!("{s}.0")
        }
    } else {
        "0".to_string()
    }
}

#[derive(Default)]
struct SheetCounts {
    formula_cached: u64,
    formula_no_cache: u64,
    no_cache_locations: Vec<String>,
    cell_errors: u64,
    error_locations: Vec<String>,
    percent_cols: std::collections::BTreeSet<String>,
    date_cells: u64,
    precision_risk: u64,
    precision_locations: Vec<String>,
    long_text: u64,
}

/// Register unpacked workbook content (macros, comments, charts,
/// pivot caches, embeddings, external links) as checks + losses.
/// Shared by pack and check so the preview never understates pack.
pub fn register_unpacked(ctx: &mut Ctx, wb: &Workbook) {
    ctx.detail("vba_macro_present", Json::Bool(!wb.macro_parts.is_empty()));
    ctx.detail("comment_parts", Json::u(wb.comment_parts.len() as u64));
    let mut all_unpacked: Vec<String> = Vec::new();
    all_unpacked.extend(wb.macro_parts.iter().cloned());
    all_unpacked.extend(wb.comment_parts.iter().cloned());
    all_unpacked.extend(wb.unpacked_parts.iter().cloned());
    ctx.detail(
        "unpacked_parts",
        Json::Arr(all_unpacked.iter().map(|p| Json::s(p)).collect()),
    );
    if !wb.macro_parts.is_empty() {
        ctx.check(
            "ING-XLSX-MACRO-PRESENT",
            Sev::High,
            wb.macro_parts.len() as u64,
            wb.macro_parts.clone(),
            "VBA macro/ActiveX parts present; macros were NOT packed or executed, and cached cell values may depend on them",
        );
        ctx.loss(
            "not_packed",
            "VBA macro parts are not in this bundle (never executed)",
            None,
        );
    }
    if !wb.comment_parts.is_empty() {
        ctx.check(
            "ING-XLSX-COMMENTS-NOT-PACKED",
            Sev::Warn,
            wb.comment_parts.len() as u64,
            wb.comment_parts.clone(),
            "cell comments / threaded comments present; comment text was NOT packed",
        );
        ctx.loss("not_packed", "comment parts are not in this bundle", None);
    }
    if !wb.unpacked_parts.is_empty() {
        ctx.check(
            "ING-XLSX-UNPACKED-PARTS",
            Sev::Warn,
            wb.unpacked_parts.len() as u64,
            wb.unpacked_parts.clone(),
            "charts/pivot caches/drawings/media/embeddings/connections present; those parts were NOT packed (pivot caches can hold records beyond the sheets)",
        );
        ctx.loss(
            "not_packed",
            "chart/pivot/drawing/media/embedding/connection parts are not in this bundle",
            None,
        );
    }
    if wb.external_links > 0 {
        ctx.check(
            "ING-XLSX-EXTERNAL-LINKS",
            Sev::Warn,
            wb.external_links,
            vec![],
            "external workbook links present; linked data was NOT packed and formula caches may be stale",
        );
    }
}

pub fn pack_xlsx(ctx: &mut Ctx, bytes: &[u8], bundle_dir: &Path, opts: &Opts) -> Result<(), Fail> {
    let wb = parse_workbook(bytes)?;
    ctx.detail("date1904", Json::Bool(wb.date1904));
    ctx.detail("external_links", Json::u(wb.external_links));
    ctx.detail("defined_names", Json::u(wb.defined_names));
    ctx.detail("sheets_total", Json::u(wb.sheets.len() as u64));
    register_unpacked(ctx, &wb);
    ctx.see_also(
        "sendvet",
        "deep-check hidden content/leaks in this xlsx before sending it to anyone",
        "available",
    );

    let mut used_stems: Vec<String> = Vec::new();
    let mut hidden_excluded = 0u64;
    let mut hidden_locations = Vec::new();
    let mut hidden_included = 0u64;
    let mut hidden_included_locations = Vec::new();

    for meta in &wb.sheets {
        let sheet = parse_sheet(&wb, meta)?;
        let hidden = meta.state != "visible";
        let mut table = TableRec::new(&meta.name, "sheet");
        table.hidden = hidden;
        table
            .extra
            .push(("sheet_state".to_string(), Json::s(&meta.state)));
        table.rows_source = sheet.data_rows();

        if hidden && !opts.include_hidden {
            hidden_excluded += 1;
            if hidden_locations.len() < 5 {
                hidden_locations.push(meta.name.clone());
            }
            table.included = false;
            table.exclude_reason = Some("hidden_sheet_default".to_string());
            table.rows_excluded = table.rows_source;
            ctx.loss(
                "excluded_table",
                &format!(
                    "{} sheet '{}' ({} data rows) excluded by default",
                    meta.state, meta.name, table.rows_source
                ),
                Some("--include-hidden"),
            );
            ctx.tables.push(table);
            continue;
        }
        if hidden {
            // --include-hidden packed a hidden/veryHidden sheet: that
            // must be registered as a check, not only a table flag, so
            // receipt readers notice non-visible data is in the bundle.
            hidden_included += 1;
            if hidden_included_locations.len() < 5 {
                hidden_included_locations.push(meta.name.clone());
            }
        }

        // Header names from the header row.
        let header_row = sheet.header_row.unwrap_or(1);
        let raw_headers = sheet_raw_headers(&wb, &sheet);
        let named = dedupe_headers(&raw_headers);
        register_header_renames(ctx, &named, |i| {
            format!("{}!{}{}", meta.name, index_to_col_letters(i), header_row)
        });
        let mut cols: Vec<ColTrack> = named.iter().map(|(s, o)| ColTrack::new(s, o)).collect();

        let mut counts = SheetCounts::default();
        let mut out = String::new();
        let mut formulas_out = String::new();
        let mut formula_rows = 0u64;
        let limit = opts.max_rows.unwrap_or(u64::MAX);
        let mut row_idx: u64 = 0;
        if sheet.header_row.is_some() {
            for row in (header_row + 1)..=sheet.max_row {
                if row_idx >= limit {
                    table.rows_excluded += 1;
                    row_idx += 1;
                    continue;
                }
                row_idx += 1;
                let mut pairs: Vec<(String, Json)> = Vec::new();
                for (col, col_track) in cols.iter_mut().enumerate() {
                    let coord = format!("{}{}", index_to_col_letters(col), row);
                    let value = match sheet.cells.get(&(row, col)) {
                        Some(cell) if cell.has_content() => {
                            let conv = convert_cell(
                                ctx,
                                &wb,
                                &meta.name,
                                &coord,
                                cell,
                                col_track,
                                &mut counts,
                            );
                            if let Some(formula) = &cell.formula {
                                let formula_text = if let Some(master) = &cell.formula_shared_master
                                {
                                    format!("(shared formula; master {master})")
                                } else {
                                    format!("={formula}")
                                };
                                let sidecar = Json::obj(vec![
                                    ("cached_type", Json::s(conv.cached_type)),
                                    ("cached_value", conv.value.clone()),
                                    ("cell", Json::s(&coord)),
                                    ("formula", Json::s(&formula_text)),
                                ]);
                                formulas_out.push_str(&sidecar.to_compact());
                                formulas_out.push('\n');
                                formula_rows += 1;
                            }
                            conv.value
                        }
                        _ => Json::Null,
                    };
                    // max-cell-bytes guard on string values
                    let value = if let Json::Str(s) = &value {
                        if s.len() as u64 > opts.max_cell_bytes {
                            ctx.error(
                                &format!("{}!{}", meta.name, coord),
                                "cell_too_large",
                                "cell exceeds --max-cell-bytes; written as null",
                            );
                            Json::Null
                        } else {
                            value
                        }
                    } else {
                        value
                    };
                    col_track.observe(&value);
                    pairs.push((col_track.output_name.clone(), value));
                }
                out.push_str(&Json::Obj(pairs).to_compact());
                out.push('\n');
                table.rows_out += 1;
            }
        } else {
            ctx.check(
                "ING-EMPTY",
                Sev::Warn,
                1,
                vec![meta.name.clone()],
                "sheet has no content cells",
            );
        }

        // Per-sheet checks (merged across sheets by id in Ctx).
        let formula_msg = if wb.external_links > 0 {
            "formula cells carry cached values (not recalculated; external links present, cache may be stale); formulas are in the .formulas.jsonl sidecar"
        } else {
            "formula cells carry cached values (not recalculated, may be stale); formulas are in the .formulas.jsonl sidecar"
        };
        ctx.check(
            "ING-XLSX-FORMULA-CACHED",
            Sev::Warn,
            counts.formula_cached,
            vec![meta.name.clone()],
            formula_msg,
        );
        ctx.check(
            "ING-XLSX-FORMULA-NO-CACHE",
            Sev::High,
            counts.formula_no_cache,
            counts.no_cache_locations.clone(),
            "formula cells with no cached value; written as null, never 0",
        );
        ctx.check(
            "ING-XLSX-CELL-ERROR",
            Sev::High,
            counts.cell_errors,
            counts.error_locations.clone(),
            "error/invalid cells written as null; see errors ledger",
        );
        if !counts.percent_cols.is_empty() {
            let locations: Vec<String> = counts
                .percent_cols
                .iter()
                .take(5)
                .map(|c| format!("{}.{}", meta.name, c))
                .collect();
            ctx.check(
                "ING-XLSX-PERCENT-FORMAT",
                Sev::Warn,
                counts.percent_cols.len() as u64,
                locations,
                "percent-formatted columns; values are fractions (0.125 = 12.5%), do not rescale",
            );
        }
        ctx.check(
            "ING-XLSX-DATE-SERIAL",
            Sev::Info,
            counts.date_cells,
            vec![meta.name.clone()],
            "Excel date serials converted to ISO 8601 (no timezone; wall-clock as stored)",
        );
        ctx.check(
            "ING-XLSX-NUMBER-PRECISION",
            Sev::High,
            counts.precision_risk,
            counts.precision_locations.clone(),
            "numeric cells beyond 15 significant digits; source may already have lost precision, long integers kept as strings",
        );
        ctx.check(
            "ING-XLSX-LONG-NUMBER",
            Sev::Info,
            counts.long_text,
            vec![meta.name.clone()],
            "long-digit / leading-zero text values kept as strings",
        );
        if !sheet.merged.is_empty() {
            table.extra.push((
                "merged_ranges".to_string(),
                Json::Arr(sheet.merged.iter().map(|m| Json::s(m)).collect()),
            ));
            ctx.check(
                "ING-XLSX-MERGED",
                Sev::Info,
                sheet.merged.len() as u64,
                vec![meta.name.clone()],
                "merged ranges; only the top-left cell carries a value, others are null (no fill-down)",
            );
        }
        let hidden_rc = sheet.hidden_rows + sheet.hidden_cols;
        if hidden_rc > 0 {
            table
                .extra
                .push(("hidden_rows".to_string(), Json::u(sheet.hidden_rows)));
            table
                .extra
                .push(("hidden_cols".to_string(), Json::u(sheet.hidden_cols)));
            ctx.check(
                "ING-XLSX-HIDDEN-ROWS-COLS",
                Sev::Warn,
                hidden_rc,
                vec![meta.name.clone()],
                "hidden rows/columns exist; their data is packed like visible data",
            );
        }
        if table.rows_excluded > 0 {
            ctx.check(
                "ING-TRUNCATED",
                Sev::High,
                table.rows_excluded,
                vec![meta.name.clone()],
                "rows excluded by --max-rows; this bundle is a prefix",
            );
            ctx.loss(
                "truncated_rows",
                &format!(
                    "sheet '{}': {} row(s) excluded by --max-rows",
                    meta.name, table.rows_excluded
                ),
                Some("re-run with a larger --max-rows"),
            );
        }

        let stem = unique_stem(&meta.name, &mut used_stems);
        table.columns = cols;
        table.output_file = Some(format!("data/{stem}.jsonl"));
        ctx.write_output(
            bundle_dir,
            &format!("data/{stem}.jsonl"),
            out.as_bytes(),
            Some(table.rows_out),
            "data",
        )
        .map_err(|e| Fail::new(3, e))?;
        if formula_rows > 0 {
            ctx.write_output(
                bundle_dir,
                &format!("data/{stem}.formulas.jsonl"),
                formulas_out.as_bytes(),
                None,
                "sidecar",
            )
            .map_err(|e| Fail::new(3, e))?;
            table.extra.push((
                "formulas_file".to_string(),
                Json::s(&format!("data/{stem}.formulas.jsonl")),
            ));
            table
                .extra
                .push(("formula_cells".to_string(), Json::u(formula_rows)));
        }
        ctx.tables.push(table);
    }

    if hidden_included > 0 {
        ctx.check(
            "ING-XLSX-HIDDEN-INCLUDED",
            Sev::Warn,
            hidden_included,
            hidden_included_locations,
            "hidden/veryHidden sheets were packed because --include-hidden was passed; their data is in this bundle",
        );
    }
    if hidden_excluded > 0 {
        ctx.check(
            "ING-XLSX-HIDDEN-SHEET",
            Sev::High,
            hidden_excluded,
            hidden_locations,
            "hidden/veryHidden sheets excluded by default and registered here; re-run with --include-hidden to pack them",
        );
    }
    Ok(())
}

/// Raw header-row names (empty string for missing/blank header cells),
/// shared by pack and check so both register the same renames.
pub fn sheet_raw_headers(wb: &Workbook, sheet: &SheetData) -> Vec<String> {
    let header_row = sheet.header_row.unwrap_or(1);
    (0..sheet.width)
        .map(|col| {
            sheet
                .cells
                .get(&(header_row, col))
                .map(|cell| header_text(wb, cell))
                .unwrap_or_default()
        })
        .collect()
}

fn header_text(wb: &Workbook, cell: &Cell) -> String {
    match cell.t.as_str() {
        "s" => cell
            .value
            .as_deref()
            .and_then(|v| v.parse::<usize>().ok())
            .and_then(|i| wb.shared.get(i).cloned())
            .unwrap_or_default(),
        "inlineStr" => cell.inline.clone().unwrap_or_default(),
        "str" => cell.value.clone().unwrap_or_default(),
        "b" => match cell.value.as_deref() {
            Some("1") => "true".into(),
            _ => "false".into(),
        },
        _ => cell.value.clone().unwrap_or_default(),
    }
}
