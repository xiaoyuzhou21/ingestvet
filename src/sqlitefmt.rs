//! SQLite packing. The source database is never opened in place:
//! db (+ -wal sidecar if present) is copied to a temp directory and
//! opened read-only there, so pack cannot checkpoint, vacuum or
//! otherwise modify the user's files. WAL presence/absence and
//! freelist pages are registered; deleted-content recovery is
//! sqlitevet's job, not done here.

use crate::core::{unique_stem, ColTrack, Ctx, Fail, Opts, Sev, TableRec};
use crate::json::Json;
use crate::sha256::sha256_hex;
use crate::util::base64_encode;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

pub struct SqliteInfo {
    pub wal_present: bool,
    pub wal_bytes: u64,
    pub wal_mode_header: bool,
    pub freelist_count: u64,
    pub page_count: u64,
    pub integrity: String,
    pub tables: Vec<(String, String, u64)>, // name, kind, rows
}

fn sidecar(input: &Path, suffix: &str) -> PathBuf {
    let mut p = input.as_os_str().to_os_string();
    p.push(suffix);
    PathBuf::from(p)
}

fn temp_dir(tag: &str) -> Result<PathBuf, Fail> {
    let dir = std::env::temp_dir().join(format!(
        "ingestvet-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| Fail::new(3, format!("temp dir: {e}")))?;
    Ok(dir)
}

/// Copy db (+wal) to temp and open read-only. Returns (conn, tempdir).
/// Caller must remove tempdir when done.
pub fn open_copy(input: &Path, bytes: &[u8]) -> Result<(Connection, PathBuf, bool, u64), Fail> {
    let wal_path = sidecar(input, "-wal");
    let wal_bytes = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    let wal_present = wal_bytes > 0;
    let dir = temp_dir("sqlite")?;
    let db_copy = dir.join("copy.db");
    std::fs::write(&db_copy, bytes).map_err(|e| Fail::new(3, format!("temp copy: {e}")))?;
    if wal_present {
        let wal = std::fs::read(&wal_path)
            .map_err(|e| Fail::new(3, format!("cannot read -wal sidecar: {e}")))?;
        std::fs::write(dir.join("copy.db-wal"), &wal)
            .map_err(|e| Fail::new(3, format!("temp copy wal: {e}")))?;
    }
    let conn = Connection::open_with_flags(
        &db_copy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| Fail::new(3, format!("cannot open sqlite copy read-only: {e}")))?;
    let _ = conn.pragma_update(None, "query_only", "ON");
    Ok((conn, dir, wal_present, wal_bytes))
}

fn pragma_u64(conn: &Connection, name: &str) -> u64 {
    conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, i64>(0))
        .map(|v| v.max(0) as u64)
        .unwrap_or(0)
}
fn pragma_string(conn: &Connection, name: &str) -> String {
    conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, String>(0))
        .unwrap_or_default()
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn inspect(conn: &Connection) -> Result<SqliteInfo, Fail> {
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| Fail::new(3, format!("integrity_check failed to run: {e}")))?;
    let mut stmt = conn
        .prepare(
            "SELECT type, name FROM sqlite_master WHERE type IN ('table','view') ORDER BY rowid",
        )
        .map_err(|e| Fail::new(3, format!("sqlite_master query: {e}")))?;
    let objects: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| Fail::new(3, format!("sqlite_master query: {e}")))?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);
    let mut tables = Vec::new();
    for (kind, name) in objects {
        let count: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {}", quote_ident(&name)),
                [],
                |r| r.get(0),
            )
            .unwrap_or(-1);
        tables.push((name, kind, count.max(0) as u64));
    }
    Ok(SqliteInfo {
        wal_present: false,
        wal_bytes: 0,
        wal_mode_header: false,
        freelist_count: pragma_u64(conn, "freelist_count"),
        page_count: pragma_u64(conn, "page_count"),
        integrity,
        tables,
    })
}

/// Column names as SELECT * exposes them (views may repeat a name).
pub fn column_names(conn: &Connection, name: &str) -> Vec<String> {
    match conn.prepare(&format!("SELECT * FROM {} LIMIT 0", quote_ident(name))) {
        Ok(stmt) => stmt.column_names().iter().map(|s| s.to_string()).collect(),
        Err(_) => Vec::new(),
    }
}

pub fn pack_sqlite(
    ctx: &mut Ctx,
    bytes: &[u8],
    input: &Path,
    bundle_dir: &Path,
    opts: &Opts,
) -> Result<(), Fail> {
    // Header bytes 18/19: file format write/read version; 2 = WAL.
    let wal_mode_header = bytes.get(18) == Some(&2) || bytes.get(19) == Some(&2);
    let (conn, tmp, wal_present, wal_bytes) = open_copy(input, bytes)?;
    let result = pack_sqlite_inner(
        ctx,
        &conn,
        input,
        bundle_dir,
        opts,
        wal_mode_header,
        wal_present,
        wal_bytes,
    );
    drop(conn);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[allow(clippy::too_many_arguments)]
fn pack_sqlite_inner(
    ctx: &mut Ctx,
    conn: &Connection,
    _input: &Path,
    bundle_dir: &Path,
    opts: &Opts,
    wal_mode_header: bool,
    wal_present: bool,
    wal_bytes: u64,
) -> Result<(), Fail> {
    let info = inspect(conn)?;
    ctx.detail("wal_present", Json::Bool(wal_present));
    ctx.detail("wal_bytes", Json::u(wal_bytes));
    ctx.detail("wal_mode", Json::Bool(wal_mode_header));
    ctx.detail("freelist_count", Json::u(info.freelist_count));
    ctx.detail("page_count", Json::u(info.page_count));
    ctx.detail("page_size", Json::u(pragma_u64(conn, "page_size")));
    ctx.detail("auto_vacuum", Json::u(pragma_u64(conn, "auto_vacuum")));
    ctx.detail("encoding", Json::s(&pragma_string(conn, "encoding")));
    ctx.detail("integrity_check", Json::s(&info.integrity));
    ctx.detail(
        "journal_mode_on_copy",
        Json::s(&pragma_string(conn, "journal_mode")),
    );

    // Triggers / indexes: registered, no data packed.
    let mut stmt = conn
        .prepare(
            "SELECT type, name, tbl_name FROM sqlite_master WHERE type IN ('trigger','index') ORDER BY rowid",
        )
        .map_err(|e| Fail::new(3, format!("sqlite_master query: {e}")))?;
    let others: Vec<Json> = stmt
        .query_map([], |r| {
            Ok(Json::obj(vec![
                ("kind", Json::s(&r.get::<_, String>(0)?)),
                ("name", Json::s(&r.get::<_, String>(1)?)),
                ("table", Json::s(&r.get::<_, String>(2)?)),
            ]))
        })
        .map_err(|e| Fail::new(3, format!("sqlite_master query: {e}")))?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);
    let trigger_count = others
        .iter()
        .filter(|o| o.get("kind").and_then(|k| k.as_str()) == Some("trigger"))
        .count() as u64;
    ctx.detail("triggers_and_indexes", Json::Arr(others));
    if trigger_count > 0 {
        ctx.check(
            "ING-SQLITE-TRIGGERS",
            Sev::Info,
            trigger_count,
            vec![],
            "triggers exist (registered in format_detail; only table/view data is packed)",
        );
    }

    if wal_present {
        ctx.check(
            "ING-SQLITE-WAL-PRESENT",
            Sev::Warn,
            1,
            vec![],
            "newest rows live partly in the -wal sidecar; copying only the .db file would lose rows (this pack read both)",
        );
    } else if wal_mode_header {
        ctx.check(
            "ING-SQLITE-WAL-MISSING",
            Sev::High,
            1,
            vec![],
            "database is in WAL mode but no -wal sidecar was found next to it; packed data may miss the newest transactions",
        );
        ctx.loss(
            "possible_missing_wal",
            "WAL-mode database packed without its -wal sidecar",
            Some("re-run next to the original .db + -wal pair"),
        );
    }
    if info.freelist_count > 0 {
        ctx.check(
            "ING-SQLITE-FREELIST",
            Sev::Warn,
            info.freelist_count,
            vec![],
            "freelist pages may retain deleted row content; only the count is registered here",
        );
        ctx.see_also(
            "sqlitevet",
            "deep-check freelist/deleted content before sharing this database (sqlitevet is planned, not yet released)",
            "planned",
        );
    }
    if info.integrity != "ok" {
        ctx.check(
            "ING-SQLITE-INTEGRITY",
            Sev::Blocker,
            1,
            vec![],
            "PRAGMA integrity_check did not return ok; bundle is incomplete",
        );
        // Still pack what we can below; status becomes incomplete and
        // the caller turns blocker into exit 3 with a .partial bundle.
    }
    if info.tables.is_empty() {
        ctx.check(
            "ING-EMPTY",
            Sev::Warn,
            1,
            vec![],
            "database has no tables or views",
        );
    }

    let mut used_stems: Vec<String> = Vec::new();
    for (name, kind, row_count) in &info.tables {
        let mut table = TableRec::new(name, kind);
        table.rows_source = *row_count;
        if name.starts_with("sqlite_") {
            table.extra.push(("internal".to_string(), Json::Bool(true)));
        }
        // Column names + pk order.
        let mut col_names: Vec<String> = Vec::new();
        let mut pk_cols: Vec<(i64, String)> = Vec::new();
        {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({})", quote_ident(name)))
                .map_err(|e| Fail::new(3, format!("table_info {name}: {e}")))?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))
                .map_err(|e| Fail::new(3, format!("table_info {name}: {e}")))?;
            for row in rows.flatten() {
                if row.1 > 0 {
                    pk_cols.push((row.1, row.0.clone()));
                }
                col_names.push(row.0);
            }
        }
        if col_names.is_empty() {
            // View without table_info rows on some versions: probe.
            let stmt = conn
                .prepare(&format!("SELECT * FROM {} LIMIT 0", quote_ident(name)))
                .map_err(|e| Fail::new(3, format!("probe {name}: {e}")))?;
            col_names = stmt.column_names().iter().map(|s| s.to_string()).collect();
        }
        pk_cols.sort();
        // Ordering: rowid if available, else primary key, else none.
        let sql_text: String = conn
            .query_row(
                "SELECT COALESCE(sql,'') FROM sqlite_master WHERE name = ?1",
                [name],
                |r| r.get(0),
            )
            .unwrap_or_default();
        let without_rowid = sql_text.to_ascii_uppercase().contains("WITHOUT ROWID");
        let order_by = if kind == "view" {
            table.extra.push((
                "order".to_string(),
                Json::s("view query order (unspecified)"),
            ));
            String::new()
        } else if without_rowid {
            table
                .extra
                .push(("without_rowid".to_string(), Json::Bool(true)));
            if pk_cols.is_empty() {
                String::new()
            } else {
                let cols: Vec<String> = pk_cols.iter().map(|(_, c)| quote_ident(c)).collect();
                table.extra.push((
                    "order".to_string(),
                    Json::s(&format!("primary key ({})", cols.join(", "))),
                ));
                format!(" ORDER BY {}", cols.join(", "))
            }
        } else {
            table.extra.push(("order".to_string(), Json::s("rowid")));
            " ORDER BY rowid".to_string()
        };

        let named = crate::core::dedupe_headers(&col_names);
        crate::core::register_header_renames(ctx, &named, |i| format!("{name} column {}", i + 1));
        let mut cols: Vec<ColTrack> = named.iter().map(|(s, o)| ColTrack::new(s, o)).collect();
        let stem = unique_stem(name, &mut used_stems);

        let query = format!("SELECT * FROM {}{}", quote_ident(name), order_by);
        let mut stmt = conn
            .prepare(&query)
            .map_err(|e| Fail::new(3, format!("select from {name}: {e}")))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| Fail::new(3, format!("select from {name}: {e}")))?;
        let limit = opts.max_rows.unwrap_or(u64::MAX);
        let mut out = String::new();
        let mut big_ints = 0u64;
        let mut nonfinite = 0u64;
        let mut blob_files = 0u64;
        let mut seen: u64 = 0;
        while let Some(row) = rows
            .next()
            .map_err(|e| Fail::new(3, format!("reading {name}: {e}")))?
        {
            seen += 1;
            if seen > limit {
                table.rows_excluded += 1;
                continue;
            }
            let mut pairs: Vec<(String, Json)> = Vec::new();
            for (j, col) in cols.iter_mut().enumerate() {
                use rusqlite::types::ValueRef;
                let vref = row
                    .get_ref(j)
                    .map_err(|e| Fail::new(3, format!("reading {name}: {e}")))?;
                let value = match vref {
                    ValueRef::Null => Json::Null,
                    ValueRef::Integer(i) => {
                        if i.unsigned_abs() > (1u64 << 53) {
                            big_ints += 1;
                            col.preserved_as_string = true;
                            Json::Str(i.to_string())
                        } else {
                            Json::Num(i.to_string())
                        }
                    }
                    ValueRef::Real(f) => {
                        if f.is_finite() {
                            Json::Num(format_real(f))
                        } else {
                            nonfinite += 1;
                            ctx.error(
                                &format!("table {name} row {}", table.rows_out + 1),
                                "nonfinite_real",
                                "REAL value is Infinity/NaN; written as null",
                            );
                            Json::Null
                        }
                    }
                    ValueRef::Text(t) => {
                        let text = String::from_utf8_lossy(t).into_owned();
                        if text.len() as u64 > opts.max_cell_bytes {
                            ctx.error(
                                &format!("table {name} row {}", table.rows_out + 1),
                                "cell_too_large",
                                "text cell exceeds --max-cell-bytes; written as null",
                            );
                            Json::Null
                        } else {
                            Json::Str(text)
                        }
                    }
                    ValueRef::Blob(b) => {
                        if b.len() <= 64 * 1024 {
                            Json::obj(vec![("$blob_base64", Json::s(&base64_encode(b)))])
                        } else {
                            let hash = sha256_hex(b);
                            let rel = format!("data/{stem}.blobs/{hash}.bin");
                            // Content-addressed: write once.
                            if !ctx.outputs.iter().any(|o| o.path == rel) {
                                ctx.write_output(bundle_dir, &rel, b, None, "sidecar")
                                    .map_err(|e| Fail::new(3, e))?;
                                blob_files += 1;
                            }
                            Json::obj(vec![
                                ("$blob_file", Json::s(&rel)),
                                ("bytes", Json::u(b.len() as u64)),
                                ("sha256", Json::s(&hash)),
                            ])
                        }
                    }
                };
                // Storage-class tracking: use SQLite's own class names.
                let class = match vref {
                    ValueRef::Null => "null",
                    ValueRef::Integer(_) => "integer",
                    ValueRef::Real(_) => "real",
                    ValueRef::Text(_) => "text",
                    ValueRef::Blob(_) => "blob",
                };
                *col.types.entry(class.to_string()).or_insert(0) += 1;
                pairs.push((col.output_name.clone(), value));
            }
            out.push_str(&Json::Obj(pairs).to_compact());
            out.push('\n');
            table.rows_out += 1;
        }
        drop(rows);
        drop(stmt);
        // Reconcile against COUNT(*): if reading saw a different total
        // (concurrent writer on the copy is impossible, but be honest).
        if seen != table.rows_source {
            table.rows_source = seen;
        }
        if big_ints > 0 {
            ctx.check(
                "ING-SQLITE-BIG-INTEGER",
                Sev::Info,
                big_ints,
                vec![name.clone()],
                "integers beyond JS safe range (2^53) written as strings",
            );
        }
        if nonfinite > 0 {
            ctx.check(
                "ING-SQLITE-NONFINITE",
                Sev::High,
                nonfinite,
                vec![name.clone()],
                "non-finite REAL values written as null; see errors",
            );
        }
        if blob_files > 0 {
            table
                .extra
                .push(("blob_files".to_string(), Json::u(blob_files)));
        }
        let mixed_cols = cols
            .iter()
            .filter(|c| c.types.keys().filter(|k| k.as_str() != "null").count() > 1)
            .count() as u64;
        if mixed_cols > 0 {
            ctx.check(
                "ING-SQLITE-MIXED-STORAGE",
                Sev::Warn,
                mixed_cols,
                vec![name.clone()],
                "columns mixing SQLite storage classes; values written per actual storage class",
            );
        }
        if table.rows_excluded > 0 {
            ctx.check(
                "ING-TRUNCATED",
                Sev::High,
                table.rows_excluded,
                vec![name.clone()],
                "rows excluded by --max-rows; this bundle is a prefix",
            );
            ctx.loss(
                "truncated_rows",
                &format!(
                    "table '{name}': {} row(s) excluded by --max-rows",
                    table.rows_excluded
                ),
                Some("re-run with a larger --max-rows"),
            );
        }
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
        ctx.tables.push(table);
    }
    Ok(())
}

fn format_real(f: f64) -> String {
    // Shortest round-trip; ensure it stays a JSON number with a
    // fraction/exponent marker so type stays "number" not "integer".
    let s = format!("{f}");
    if s.contains(['.', 'e', 'E']) {
        s
    } else {
        format!("{s}.0")
    }
}
