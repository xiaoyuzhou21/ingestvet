//! `ingestvet demo`: synthesize the spec's sample files (hidden
//! sheets, formula errors, percent, GBK, long numbers, ragged CSV,
//! duplicate JSON keys, SQLite freelist/WAL, PDF text vs scanned)
//! and pack each one, printing the checks each triggers. The same
//! samples back the integration tests.

use crate::bundle;
use crate::core::{Fail, Opts};
use crate::json::Json;
use crate::util::{index_to_col_letters, write_zip_stored, xml_escape};
use std::path::{Path, PathBuf};

#[derive(Clone)]
enum CellSpec {
    S(String),
    N(String),
    Percent(String),
    Date(String),
    Formula(String, Option<(String, &'static str)>), // formula, (cached, t)
}

struct SheetSpec {
    name: String,
    state: &'static str,
    rows: Vec<Vec<CellSpec>>,
}

fn s(v: &str) -> CellSpec {
    CellSpec::S(v.to_string())
}
fn n(v: &str) -> CellSpec {
    CellSpec::N(v.to_string())
}

fn build_xlsx(sheets: &[SheetSpec]) -> Vec<u8> {
    // Collect shared strings in first-seen order.
    let mut shared: Vec<String> = Vec::new();
    for sheet in sheets {
        for row in &sheet.rows {
            for cell in row {
                if let CellSpec::S(text) = cell {
                    if !shared.contains(text) {
                        shared.push(text.clone());
                    }
                }
            }
        }
    }
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut content_types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
    );
    for i in 0..sheets.len() {
        content_types.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
            i + 1
        ));
    }
    content_types.push_str("<Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/></Types>");
    parts.push(("[Content_Types].xml".into(), content_types.into_bytes()));
    parts.push((
        "_rels/.rels".into(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
            .as_bytes()
            .to_vec(),
    ));
    let mut workbook = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    let mut rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for (i, sheet) in sheets.iter().enumerate() {
        let state = if sheet.state == "visible" {
            String::new()
        } else {
            format!(" state=\"{}\"", sheet.state)
        };
        workbook.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"{} />",
            xml_escape(&sheet.name),
            i + 1,
            i + 1,
            state
        ));
        rels.push_str(&format!(
            "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{}.xml\"/>",
            i + 1,
            i + 1
        ));
    }
    workbook.push_str("</sheets></workbook>");
    rels.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/><Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>",
        sheets.len() + 1,
        sheets.len() + 2
    ));
    parts.push(("xl/workbook.xml".into(), workbook.into_bytes()));
    parts.push(("xl/_rels/workbook.xml.rels".into(), rels.into_bytes()));

    let mut ss = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"{}\" uniqueCount=\"{}\">",
        shared.len(),
        shared.len()
    );
    for text in &shared {
        ss.push_str(&format!("<si><t>{}</t></si>", xml_escape(text)));
    }
    ss.push_str("</sst>");
    parts.push(("xl/sharedStrings.xml".into(), ss.into_bytes()));
    parts.push((
        "xl/styles.xml".into(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills><borders count=\"1\"><border/></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"3\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/><xf numFmtId=\"10\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/><xf numFmtId=\"14\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/></cellXfs></styleSheet>"
            .as_bytes()
            .to_vec(),
    ));

    for (i, sheet) in sheets.iter().enumerate() {
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
        );
        for (r, row) in sheet.rows.iter().enumerate() {
            xml.push_str(&format!("<row r=\"{}\">", r + 1));
            for (c, cell) in row.iter().enumerate() {
                let coord = format!("{}{}", index_to_col_letters(c), r + 1);
                match cell {
                    CellSpec::S(text) => {
                        let idx = shared.iter().position(|x| x == text).unwrap();
                        xml.push_str(&format!("<c r=\"{coord}\" t=\"s\"><v>{idx}</v></c>"));
                    }
                    CellSpec::N(lit) => {
                        xml.push_str(&format!("<c r=\"{coord}\"><v>{lit}</v></c>"));
                    }
                    CellSpec::Percent(lit) => {
                        xml.push_str(&format!("<c r=\"{coord}\" s=\"1\"><v>{lit}</v></c>"));
                    }
                    CellSpec::Date(lit) => {
                        xml.push_str(&format!("<c r=\"{coord}\" s=\"2\"><v>{lit}</v></c>"));
                    }
                    CellSpec::Formula(formula, cached) => match cached {
                        Some((value, t)) => {
                            let tattr = if *t == "n" {
                                String::new()
                            } else {
                                format!(" t=\"{t}\"")
                            };
                            xml.push_str(&format!(
                                "<c r=\"{coord}\"{tattr}><f>{}</f><v>{}</v></c>",
                                xml_escape(formula),
                                xml_escape(value)
                            ));
                        }
                        None => {
                            xml.push_str(&format!(
                                "<c r=\"{coord}\"><f>{}</f></c>",
                                xml_escape(formula)
                            ));
                        }
                    },
                }
            }
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData></worksheet>");
        parts.push((
            format!("xl/worksheets/sheet{}.xml", i + 1),
            xml.into_bytes(),
        ));
    }
    write_zip_stored(&parts)
}

fn build_pdf(objects: &[String]) -> Vec<u8> {
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{}\nendobj\n", i + 1, body));
    }
    let xref = out.len();
    out.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
    out.push_str("0000000000 65535 f \n");
    for off in &offsets {
        out.push_str(&format!("{off:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

fn text_pdf() -> Vec<u8> {
    let content = "BT /F1 24 Tf 72 720 Td (Hello ingestvet) Tj ET";
    build_pdf(&[
        "<</Type/Catalog/Pages 2 0 R>>".into(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>".into(),
        format!("<</Length {}>>\nstream\n{content}\nendstream", content.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
        "<</Title (demo)>>".into(),
    ])
}

fn scanned_pdf() -> Vec<u8> {
    let content = "q 612 0 0 792 0 0 cm /Im1 Do Q";
    let img = "x".repeat(64);
    build_pdf(&[
        "<</Type/Catalog/Pages 2 0 R>>".into(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</XObject<</Im1 5 0 R>>>>>>".into(),
        format!("<</Length {}>>\nstream\n{content}\nendstream", content.len()),
        format!(
            "<</Type/XObject/Subtype/Image/Width 8/Height 8/ColorSpace/DeviceGray/BitsPerComponent 8/Length {}>>\nstream\n{img}\nendstream",
            img.len()
        ),
    ])
}

pub struct DemoEntry {
    pub sample: String,
    pub status: String,
    pub exit_code: i32,
    pub check_ids: Vec<String>,
    pub bundle: PathBuf,
}

pub fn run_demo(out: &Path, force: bool) -> Result<Vec<DemoEntry>, Fail> {
    run_demo_lang(out, force, crate::i18n::Lang::En)
}

pub fn run_demo_lang(
    out: &Path,
    force: bool,
    lang: crate::i18n::Lang,
) -> Result<Vec<DemoEntry>, Fail> {
    if out.exists() && !force {
        let nonempty = std::fs::read_dir(out).is_ok_and(|mut d| d.next().is_some());
        if nonempty {
            return Err(Fail::new(
                2,
                format!(
                    "demo output {} exists and is not empty (use --force)",
                    out.display()
                ),
            ));
        }
    }
    let samples = out.join("samples");
    let bundles = out.join("bundles");
    std::fs::create_dir_all(&samples)
        .map_err(|e| Fail::new(3, format!("cannot create {}: {e}", samples.display())))?;
    std::fs::create_dir_all(&bundles)
        .map_err(|e| Fail::new(3, format!("cannot create {}: {e}", bundles.display())))?;

    let mut files: Vec<PathBuf> = Vec::new();
    let mut write = |name: &str, bytes: &[u8]| -> Result<PathBuf, Fail> {
        let p = samples.join(name);
        std::fs::write(&p, bytes)
            .map_err(|e| Fail::new(3, format!("cannot write {}: {e}", p.display())))?;
        files.push(p.clone());
        Ok(p)
    };

    // 1. Hidden sheets
    write(
        "hidden.xlsx",
        &build_xlsx(&[
            SheetSpec {
                name: "销售".into(),
                state: "visible",
                rows: vec![
                    vec![s("订单号"), s("金额")],
                    vec![s("A001"), n("120.5")],
                    vec![s("A002"), n("88")],
                    vec![s("A003"), n("9.9")],
                ],
            },
            SheetSpec {
                name: "内部成本".into(),
                state: "hidden",
                rows: vec![
                    vec![s("项目"), s("成本")],
                    vec![s("原料"), n("40")],
                    vec![s("人工"), n("25")],
                ],
            },
            SheetSpec {
                name: "底价".into(),
                state: "veryHidden",
                rows: vec![vec![s("底价")], vec![n("55")]],
            },
        ]),
    )?;
    // 2. Formula errors / no cache
    write(
        "formula.xlsx",
        &build_xlsx(&[SheetSpec {
            name: "计算".into(),
            state: "visible",
            rows: vec![
                vec![s("名称"), s("值")],
                vec![
                    s("除零"),
                    CellSpec::Formula("1/0".into(), Some(("#DIV/0!".into(), "e"))),
                ],
                vec![
                    s("缺失"),
                    CellSpec::Formula("NA()".into(), Some(("#N/A".into(), "e"))),
                ],
                vec![s("无缓存"), CellSpec::Formula("SUM(B2:B3)".into(), None)],
                vec![
                    s("正常"),
                    CellSpec::Formula("1+2".into(), Some(("3".into(), "n"))),
                ],
            ],
        }]),
    )?;
    // 3. Percent + date
    write(
        "percent.xlsx",
        &build_xlsx(&[SheetSpec {
            name: "转化".into(),
            state: "visible",
            rows: vec![
                vec![s("渠道"), s("转化率"), s("日期")],
                vec![
                    s("搜索"),
                    CellSpec::Percent("0.125".into()),
                    CellSpec::Date("45658".into()),
                ],
                vec![
                    s("推荐"),
                    CellSpec::Percent("0.005".into()),
                    CellSpec::Date("45659".into()),
                ],
            ],
        }]),
    )?;
    // 4. GBK CSV
    let (gbk_bytes, _, _) =
        encoding_rs::GBK.encode("订单号,城市,金额\nA001,北京,120\nA002,上海,88\nA003,广州,66\n");
    write("gbk.csv", &gbk_bytes)?;
    // 5. Long numbers (csv + xlsx numeric)
    write(
        "longnum.csv",
        "order_id,id_card,code,amount\n123456789012345678,110101199001011234,00123,42.5\n123456789012345679,110101199001011235,00456,7\n"
            .as_bytes(),
    )?;
    write(
        "card.xlsx",
        &build_xlsx(&[SheetSpec {
            name: "卡".into(),
            state: "visible",
            rows: vec![
                vec![s("银行卡号(数值格)"), s("身份证(文本)")],
                vec![n("6222021234567890"), s("110101199001011234")],
            ],
        }]),
    )?;
    // 8. Ragged + formula-like
    write(
        "ragged.csv",
        "a,b,c\n1,2,3\n4,5\n6,7,8,9\n=2+5,x,y\n,,\n".as_bytes(),
    )?;
    // 9. JSON duplicate keys + big integer
    write(
        "dup.json",
        b"{\"name\":\"demo\",\"name\":\"demo2\",\"big\":1234567890123456789,\"items\":[1,2,3]}\n",
    )?;
    write("bad.jsonl", b"{\"a\":1}\n{\"a\":2}\nnot json\n{\"a\":4}\n")?;
    write("clean.csv", b"id,name,score\n1,alice,9.5\n2,bob,7\n")?;
    write("notes.txt", "第一行\nsecond line\n第三行\n".as_bytes())?;
    // 10. PDFs
    write("text.pdf", &text_pdf())?;
    write("scanned.pdf", &scanned_pdf())?;

    // 6. SQLite freelist
    let freelist_path = samples.join("freelist.db");
    {
        let conn = rusqlite::Connection::open(&freelist_path)
            .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
        conn.execute_batch(
            "PRAGMA page_size=4096; PRAGMA secure_delete=OFF;
             CREATE TABLE items(id INTEGER PRIMARY KEY, payload TEXT);",
        )
        .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
        {
            let mut stmt = tx
                .prepare("INSERT INTO items(payload) VALUES (?1)")
                .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
            for i in 0..1000 {
                stmt.execute([format!("payload-{i}-{}", "x".repeat(80))])
                    .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
            }
        }
        tx.commit()
            .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
        conn.execute("DELETE FROM items WHERE id > 100", [])
            .map_err(|e| Fail::new(3, format!("demo sqlite: {e}")))?;
    }
    files.push(freelist_path);

    // 7. SQLite WAL (rows only in -wal) + a db-only copy (wal missing)
    let wal_path = samples.join("wal.db");
    {
        let conn = rusqlite::Connection::open(&wal_path)
            .map_err(|e| Fail::new(3, format!("demo sqlite wal: {e}")))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
             CREATE TABLE events(id INTEGER PRIMARY KEY, note TEXT);",
        )
        .map_err(|e| Fail::new(3, format!("demo sqlite wal: {e}")))?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| Fail::new(3, format!("demo sqlite wal: {e}")))?;
        {
            let mut stmt = tx
                .prepare("INSERT INTO events(note) VALUES (?1)")
                .map_err(|e| Fail::new(3, format!("demo sqlite wal: {e}")))?;
            for i in 0..50 {
                stmt.execute([format!("event-{i}")])
                    .map_err(|e| Fail::new(3, format!("demo sqlite wal: {e}")))?;
            }
        }
        tx.commit()
            .map_err(|e| Fail::new(3, format!("demo sqlite wal: {e}")))?;
        // Copy only the .db (the classic mistake) BEFORE closing.
        let db_only = samples.join("wal-missing.db");
        std::fs::copy(&wal_path, &db_only)
            .map_err(|e| Fail::new(3, format!("demo wal copy: {e}")))?;
        files.push(db_only);
        // Leak the connection so closing does not checkpoint the WAL
        // away; the -wal sidecar must survive for the demo pack.
        std::mem::forget(conn);
    }
    files.push(wal_path);

    // Pack every sample.
    let mut entries = Vec::new();
    for file in &files {
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bundle_dir = bundles.join(&stem);
        let opts = Opts {
            force: true,
            lang,
            ..Opts::default()
        };
        match bundle::pack(file, &bundle_dir, &opts) {
            Ok(outcome) => {
                let check_ids = outcome
                    .receipt
                    .get("checks")
                    .and_then(|c| c.as_arr())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| {
                                c.get("id").and_then(|i| i.as_str()).map(|s| s.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                entries.push(DemoEntry {
                    sample: file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    status: outcome
                        .receipt
                        .get("status")
                        .and_then(|s| s.as_str())
                        .unwrap_or("?")
                        .to_string(),
                    exit_code: outcome.exit_code,
                    check_ids,
                    bundle: bundle_dir,
                });
            }
            Err(f) => {
                entries.push(DemoEntry {
                    sample: file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    status: format!("FAILED: {}", f.message),
                    exit_code: f.code,
                    check_ids: vec![],
                    bundle: f.partial_dir.unwrap_or(bundle_dir),
                });
            }
        }
    }
    Ok(entries)
}

pub fn entries_json(entries: &[DemoEntry]) -> Json {
    Json::Arr(
        entries
            .iter()
            .map(|e| {
                Json::obj(vec![
                    ("bundle", Json::s(&e.bundle.to_string_lossy())),
                    (
                        "checks",
                        Json::Arr(e.check_ids.iter().map(|c| Json::s(c)).collect()),
                    ),
                    ("exit_code", Json::n(e.exit_code as i64)),
                    ("sample", Json::s(&e.sample)),
                    ("status", Json::s(&e.status)),
                ])
            })
            .collect(),
    )
}
