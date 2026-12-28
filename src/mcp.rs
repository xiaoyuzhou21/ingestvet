//! MCP stdio server (JSON-RPC 2.0, newline-delimited).
//! Tools: ingest_check / ingest_pack / ingest_verify / ingest_receipt.
//! Paths must be absolute; ingest_pack has no force flag (an agent
//! must not be able to clobber a non-empty directory through MCP).

use crate::bundle;
use crate::core::{Fail, Opts, Sev};
use crate::i18n::{localize, Lang};
use crate::json::{parse, Json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

fn tool_defs() -> Json {
    let lang_prop = || {
        Json::obj(vec![
            (
                "description",
                Json::s("\"zh\" or \"en\" (default \"en\"): summary/error language / 摘要与错误信息语言"),
            ),
            ("enum", Json::Arr(vec![Json::s("zh"), Json::s("en")])),
            ("type", Json::s("string")),
        ])
    };
    let path_prop = |desc: &str| {
        Json::obj(vec![
            ("description", Json::s(desc)),
            ("type", Json::s("string")),
        ])
    };
    Json::Arr(vec![
        Json::obj(vec![
            (
                "annotations",
                Json::obj(vec![("readOnlyHint", Json::Bool(true))]),
            ),
            (
                "description",
                Json::s("打包前先体检分诊一个数据文件（lang=\"zh\" 时摘要与错误为中文）。Triage a data file before packing: detected format, encoding, tables/sheets (incl. hidden), WAL/freelist for sqlite, PDF triage, and preview checks. Writes nothing. Always run this first."),
            ),
            (
                "inputSchema",
                Json::obj(vec![
                    ("additionalProperties", Json::Bool(false)),
                    (
                        "properties",
                        Json::obj(vec![
                            ("lang", lang_prop()),
                            ("path", path_prop("Absolute path to the input file")),
                        ]),
                    ),
                    ("required", Json::Arr(vec![Json::s("path")])),
                    ("type", Json::s("object")),
                ]),
            ),
            ("name", Json::s("ingest_check")),
        ]),
        Json::obj(vec![
            (
                "description",
                Json::s("把数据文件确定性打包 + 出回执（lang=\"zh\" 时 INGEST.md/摘要/错误为中文）。Pack a data file (xlsx/csv/tsv/sqlite/json/jsonl/txt; pdf triage only) into a deterministic bundle: data/*.jsonl + RECEIPT.json + INGEST.md. After packing you MUST read the receipt: if status is not complete/complete_with_warnings, do not claim to have read the full data. Refuses to overwrite a non-empty out_dir."),
            ),
            (
                "inputSchema",
                Json::obj(vec![
                    ("additionalProperties", Json::Bool(false)),
                    (
                        "properties",
                        Json::obj(vec![
                            (
                                "encoding",
                                path_prop("Force text encoding, e.g. gbk, utf-8, big5"),
                            ),
                            (
                                "fail_on",
                                Json::obj(vec![
                                    (
                                        "enum",
                                        Json::Arr(vec![
                                            Json::s("warn"),
                                            Json::s("high"),
                                            Json::s("blocker"),
                                        ]),
                                    ),
                                    ("type", Json::s("string")),
                                ]),
                            ),
                            ("lang", lang_prop()),
                            (
                                "include_hidden",
                                Json::obj(vec![
                                    (
                                        "description",
                                        Json::s("Also pack hidden/veryHidden xlsx sheets (default: excluded but registered)"),
                                    ),
                                    ("type", Json::s("boolean")),
                                ]),
                            ),
                            (
                                "max_rows",
                                Json::obj(vec![
                                    (
                                        "description",
                                        Json::s("Explicit row cap per table; truncation is registered in the receipt"),
                                    ),
                                    ("type", Json::s("integer")),
                                ]),
                            ),
                            (
                                "out_dir",
                                path_prop("Absolute path of the bundle directory to create"),
                            ),
                            (
                                "path",
                                path_prop("Absolute path to the input file"),
                            ),
                        ]),
                    ),
                    (
                        "required",
                        Json::Arr(vec![Json::s("path"), Json::s("out_dir")]),
                    ),
                    ("type", Json::s("object")),
                ]),
            ),
            ("name", Json::s("ingest_pack")),
        ]),
        Json::obj(vec![
            (
                "annotations",
                Json::obj(vec![("readOnlyHint", Json::Bool(true))]),
            ),
            (
                "description",
                Json::s("校验一个包：输出哈希、行数、对账、bundle_digest。Verify a bundle: output hashes, JSONL row counts, reconciliation equations, bundle_digest."),
            ),
            (
                "inputSchema",
                Json::obj(vec![
                    ("additionalProperties", Json::Bool(false)),
                    (
                        "properties",
                        Json::obj(vec![
                            ("bundle_dir", path_prop("Absolute path to the bundle directory")),
                            ("lang", lang_prop()),
                        ]),
                    ),
                    ("required", Json::Arr(vec![Json::s("bundle_dir")])),
                    ("type", Json::s("object")),
                ]),
            ),
            ("name", Json::s("ingest_verify")),
        ]),
        Json::obj(vec![
            (
                "annotations",
                Json::obj(vec![("readOnlyHint", Json::Bool(true))]),
            ),
            (
                "description",
                Json::s("返回包的完整 RECEIPT.json 回执。Return the full RECEIPT.json of a bundle. Read this before reading packed data."),
            ),
            (
                "inputSchema",
                Json::obj(vec![
                    ("additionalProperties", Json::Bool(false)),
                    (
                        "properties",
                        Json::obj(vec![
                            ("bundle_dir", path_prop("Absolute path to the bundle directory")),
                            ("lang", lang_prop()),
                        ]),
                    ),
                    ("required", Json::Arr(vec![Json::s("bundle_dir")])),
                    ("type", Json::s("object")),
                ]),
            ),
            ("name", Json::s("ingest_receipt")),
        ]),
    ])
}

fn abs_path(args: &Json, key: &str) -> Result<PathBuf, Fail> {
    let raw = args
        .get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| Fail::new(2, format!("missing required string argument '{key}'")))?;
    let p = PathBuf::from(raw);
    if !p.is_absolute() {
        return Err(Fail::new(2, format!("'{key}' must be an absolute path")));
    }
    Ok(p)
}

fn reject_unknown(args: &Json, allowed: &[&str]) -> Result<(), Fail> {
    if let Json::Obj(pairs) = args {
        for (k, _) in pairs {
            if !allowed.contains(&k.as_str()) {
                return Err(Fail::new(2, format!("unknown argument '{k}'")));
            }
        }
    } else {
        return Err(Fail::new(2, "arguments must be an object"));
    }
    Ok(())
}

fn lang_arg(args: &Json) -> Result<Lang, Fail> {
    match args.get("lang") {
        None => Ok(Lang::En),
        Some(v) => v
            .as_str()
            .and_then(Lang::parse)
            .ok_or_else(|| Fail::new(2, "lang must be 'zh' or 'en'")),
    }
}

fn call_tool(name: &str, args: &Json) -> Result<Json, Fail> {
    match name {
        "ingest_check" => {
            reject_unknown(args, &["path", "lang"])?;
            let path = abs_path(args, "path")?;
            let opts = Opts {
                lang: lang_arg(args)?,
                ..Opts::default()
            };
            let (obj, _exit) = bundle::check(&path, &opts)?;
            Ok(obj)
        }
        "ingest_pack" => {
            reject_unknown(
                args,
                &[
                    "path",
                    "out_dir",
                    "include_hidden",
                    "encoding",
                    "max_rows",
                    "fail_on",
                    "lang",
                ],
            )?;
            let path = abs_path(args, "path")?;
            let out = abs_path(args, "out_dir")?;
            if out == Path::new("/") {
                return Err(Fail::new(2, "out_dir must not be /"));
            }
            if let Ok(home) = std::env::var("HOME") {
                if out == Path::new(&home) {
                    return Err(Fail::new(2, "out_dir must not be the home directory"));
                }
            }
            if out == path {
                return Err(Fail::new(2, "out_dir must not be the input file"));
            }
            let mut opts = Opts {
                lang: lang_arg(args)?,
                ..Opts::default()
            }; // force stays false via MCP
            if let Some(v) = args.get("include_hidden") {
                opts.include_hidden = v
                    .as_bool()
                    .ok_or_else(|| Fail::new(2, "include_hidden must be boolean"))?;
            }
            if let Some(v) = args.get("encoding") {
                opts.encoding = Some(
                    v.as_str()
                        .ok_or_else(|| Fail::new(2, "encoding must be string"))?
                        .to_string(),
                );
            }
            if let Some(v) = args.get("max_rows") {
                opts.max_rows = Some(
                    v.as_u64()
                        .ok_or_else(|| Fail::new(2, "max_rows must be a non-negative integer"))?,
                );
            }
            if let Some(v) = args.get("fail_on") {
                let s = v
                    .as_str()
                    .ok_or_else(|| Fail::new(2, "fail_on must be string"))?;
                opts.fail_on = Sev::parse(s)
                    .ok_or_else(|| Fail::new(2, "fail_on must be warn|high|blocker"))?;
            }
            let outcome = bundle::pack(&path, &out, &opts)?;
            Ok(Json::obj(vec![
                (
                    "bundle_digest",
                    outcome
                        .receipt
                        .get("bundle_digest")
                        .cloned()
                        .unwrap_or(Json::Null),
                ),
                (
                    "checks",
                    outcome
                        .receipt
                        .get("checks")
                        .cloned()
                        .unwrap_or(Json::Arr(vec![])),
                ),
                ("exit_code", Json::n(outcome.exit_code as i64)),
                (
                    "losses",
                    outcome
                        .receipt
                        .get("losses")
                        .cloned()
                        .unwrap_or(Json::Arr(vec![])),
                ),
                (
                    "receipt_path",
                    Json::s(&out.join("RECEIPT.json").to_string_lossy()),
                ),
                (
                    "status",
                    outcome.receipt.get("status").cloned().unwrap_or(Json::Null),
                ),
                (
                    "summary",
                    Json::s(&bundle::receipt_summary_lang(&outcome.receipt, opts.lang)),
                ),
            ]))
        }
        "ingest_verify" => {
            reject_unknown(args, &["bundle_dir", "lang"])?;
            let lang = lang_arg(args)?;
            let dir = abs_path(args, "bundle_dir")?;
            let outcome = bundle::verify(&dir);
            Ok(Json::obj(vec![
                (
                    "failures",
                    Json::Arr(
                        outcome
                            .failures
                            .iter()
                            .map(|f| Json::s(&localize(lang, f)))
                            .collect(),
                    ),
                ),
                ("ok", Json::Bool(outcome.ok)),
            ]))
        }
        "ingest_receipt" => {
            reject_unknown(args, &["bundle_dir", "lang"])?;
            let _ = lang_arg(args)?;
            let dir = abs_path(args, "bundle_dir")?;
            bundle::read_receipt(&dir)
        }
        other => Err(Fail::new(2, format!("unknown tool '{other}'"))),
    }
}

fn rpc_result(id: &Json, result: Json) -> Json {
    Json::obj(vec![
        ("id", id.clone()),
        ("jsonrpc", Json::s("2.0")),
        ("result", result),
    ])
}
fn rpc_error(id: &Json, code: i64, message: &str) -> Json {
    Json::obj(vec![
        (
            "error",
            Json::obj(vec![("code", Json::n(code)), ("message", Json::s(message))]),
        ),
        ("id", id.clone()),
        ("jsonrpc", Json::s("2.0")),
    ])
}

pub fn run_stdio() -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok((req, _)) = parse(line) else {
            let resp = rpc_error(&Json::Null, -32700, "parse error");
            let _ = writeln!(stdout, "{}", resp.to_compact());
            let _ = stdout.flush();
            continue;
        };
        let id = req.get("id").cloned().unwrap_or(Json::Null);
        let method = req
            .get("method")
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        let is_notification = req.get("id").is_none();
        let response = match method.as_str() {
            "initialize" => Some(rpc_result(
                &id,
                Json::obj(vec![
                    (
                        "capabilities",
                        Json::obj(vec![("tools", Json::obj(vec![]))]),
                    ),
                    ("protocolVersion", Json::s("2024-11-05")),
                    (
                        "serverInfo",
                        Json::obj(vec![
                            ("name", Json::s("ingestvet")),
                            ("version", Json::s(bundle::VERSION)),
                        ]),
                    ),
                ]),
            )),
            "ping" => Some(rpc_result(&id, Json::obj(vec![]))),
            "tools/list" => Some(rpc_result(&id, Json::obj(vec![("tools", tool_defs())]))),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Json::Null);
                let name = params
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or(Json::Obj(vec![]));
                let err_lang = lang_arg(&args).unwrap_or(Lang::En);
                match call_tool(&name, &args) {
                    Ok(value) => Some(rpc_result(
                        &id,
                        Json::obj(vec![
                            (
                                "content",
                                Json::Arr(vec![Json::obj(vec![
                                    ("text", Json::s(&value.to_pretty())),
                                    ("type", Json::s("text")),
                                ])]),
                            ),
                            ("isError", Json::Bool(false)),
                            ("structuredContent", value),
                        ]),
                    )),
                    Err(f) => {
                        let payload = Json::obj(vec![
                            ("code", Json::n(f.code as i64)),
                            ("error", Json::s(&localize(err_lang, &f.message))),
                            (
                                "partial_dir",
                                f.partial_dir
                                    .as_ref()
                                    .map(|p| Json::s(&p.to_string_lossy()))
                                    .unwrap_or(Json::Null),
                            ),
                        ]);
                        Some(rpc_result(
                            &id,
                            Json::obj(vec![
                                (
                                    "content",
                                    Json::Arr(vec![Json::obj(vec![
                                        ("text", Json::s(&payload.to_pretty())),
                                        ("type", Json::s("text")),
                                    ])]),
                                ),
                                ("isError", Json::Bool(true)),
                                ("structuredContent", payload),
                            ]),
                        ))
                    }
                }
            }
            _ if is_notification => None,
            _ => Some(rpc_error(&id, -32601, "method not found")),
        };
        if let Some(resp) = response {
            let _ = writeln!(stdout, "{}", resp.to_compact());
            let _ = stdout.flush();
        }
    }
    0
}
