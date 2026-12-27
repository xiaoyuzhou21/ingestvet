#![forbid(unsafe_code)]

use ingestvet::bundle;
use ingestvet::core::{Fail, Opts, Sev};
use ingestvet::json::Json;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
ingestvet -- before you feed that file to an agent: deterministic pack + receipt

USAGE:
  ingestvet pack <input> --out <dir> [options]   pack + RECEIPT.json
  ingestvet check <input> [--json]               triage only, writes no bundle
  ingestvet verify <bundle-dir> [--json]         hashes / row counts / reconciliation
  ingestvet receipt <bundle-dir> [--json]        print receipt summary
  ingestvet demo [--out <dir>] [--force]         generate samples and pack each
  ingestvet mcp                                  MCP stdio server
  ingestvet --help | --version

FORMATS (detected by content, extension is only a hint):
  xlsx/xlsm/xltm/xltx (macros registered, never executed), csv/tsv/psv, sqlite (db/sqlite/sqlite3), json, jsonl/ndjson, txt/md/log
  pdf: TRIAGE ONLY (pages/text-layer/scanned suspicion) -- text is never extracted

PACK OPTIONS:
  --out <dir>            bundle directory (required; must be new/empty unless --force)
  --force                replace an existing bundle (built in <out>.partial first)
  --include-hidden       also pack hidden/veryHidden xlsx sheets
                         (default: excluded but registered in the receipt)
  --encoding <name>      force text encoding (utf-8, gbk, gb18030, big5, utf-16le...)
  --delimiter <c|tab>    force CSV delimiter
  --null-tokens <a,b,c>  literally convert these tokens to null (counted in receipt)
  --max-rows <n>         explicit per-table row cap (truncation registered, exit 1)
  --max-cell-bytes <n>   per-cell byte cap (default 1048576; over -> null + ledger)
  --include-original     copy the source file into the bundle under original/
  --fail-on <sev>        warn|high|blocker threshold for exit 1 (default high)
  --json                 stdout is JSON only (receipt / triage / verify result)

EXIT CODES:
  0  ok, no check at/above --fail-on
  1  packed/triaged, but checks at/above --fail-on (read RECEIPT.json first);
     pdf/binary triage always exits 1 because nothing was extracted
  2  usage error / unsupported format / output conflict (no bundle)
  3  pack failed or incomplete (only <out>.partial remains)
  4  verify failed (bundle must not be trusted)

The receipt never contains cell values -- locations are coordinates only.
Source files are never modified (sqlite is copied, then opened read-only).
";

struct Args {
    positional: Vec<String>,
    opts: Opts,
    out: Option<PathBuf>,
    json: bool,
}

fn parse_args(rest: &[String]) -> Result<Args, Fail> {
    let mut args = Args {
        positional: Vec::new(),
        opts: Opts::default(),
        out: None,
        json: false,
    };
    let mut i = 0;
    while i < rest.len() {
        let a = &rest[i];
        let mut take_value = |name: &str| -> Result<String, Fail> {
            i += 1;
            rest.get(i)
                .cloned()
                .ok_or_else(|| Fail::new(2, format!("{name} needs a value")))
        };
        match a.as_str() {
            "--json" => args.json = true,
            "--force" => args.opts.force = true,
            "--include-hidden" => args.opts.include_hidden = true,
            "--include-original" => args.opts.include_original = true,
            "--out" => args.out = Some(PathBuf::from(take_value("--out")?)),
            "--encoding" => args.opts.encoding = Some(take_value("--encoding")?),
            "--delimiter" => {
                let v = take_value("--delimiter")?;
                args.opts.delimiter = Some(match v.as_str() {
                    "tab" | "\\t" => '\t',
                    _ => v
                        .chars()
                        .next()
                        .filter(|_| v.chars().count() == 1)
                        .ok_or_else(|| Fail::new(2, "--delimiter takes one character or 'tab'"))?,
                });
            }
            "--null-tokens" => {
                let v = take_value("--null-tokens")?;
                args.opts.null_tokens = v.split(',').map(|s| s.to_string()).collect();
            }
            "--max-rows" => {
                let v = take_value("--max-rows")?;
                args.opts.max_rows = Some(
                    v.parse()
                        .map_err(|_| Fail::new(2, "--max-rows takes a non-negative integer"))?,
                );
            }
            "--max-cell-bytes" => {
                let v = take_value("--max-cell-bytes")?;
                args.opts.max_cell_bytes = v
                    .parse()
                    .map_err(|_| Fail::new(2, "--max-cell-bytes takes a non-negative integer"))?;
            }
            "--fail-on" => {
                let v = take_value("--fail-on")?;
                args.opts.fail_on = Sev::parse(&v)
                    .filter(|s| *s != Sev::Info)
                    .ok_or_else(|| Fail::new(2, "--fail-on must be warn|high|blocker"))?;
            }
            "--help" | "-h" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            other if other.starts_with("--") => {
                return Err(Fail::new(2, format!("unknown option {other} (see --help)")));
            }
            _ => args.positional.push(a.clone()),
        }
        i += 1;
    }
    Ok(args)
}

fn print_fail(f: &Fail, json: bool) {
    if json {
        let obj = Json::obj(vec![(
            "error",
            Json::obj(vec![
                ("code", Json::n(f.code as i64)),
                ("message", Json::s(&f.message)),
                (
                    "partial_dir",
                    f.partial_dir
                        .as_ref()
                        .map(|p| Json::s(&p.to_string_lossy()))
                        .unwrap_or(Json::Null),
                ),
            ]),
        )]);
        println!("{}", obj.to_compact());
    } else {
        eprintln!("ingestvet: {}", f.message);
        if let Some(p) = &f.partial_dir {
            eprintln!("  incomplete bundle left at {}", p.display());
        }
    }
}

fn run() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = argv.first().cloned() else {
        print!("{HELP}");
        return 2;
    };
    match cmd.as_str() {
        "--help" | "-h" | "help" => {
            print!("{HELP}");
            0
        }
        "--version" | "-V" | "version" => {
            println!("ingestvet {}", bundle::VERSION);
            0
        }
        "mcp" => ingestvet::mcp::run_stdio(),
        "pack" | "check" | "verify" | "receipt" | "demo" => {
            let json_flag = argv.iter().any(|a| a == "--json");
            let args = match parse_args(&argv[1..]) {
                Ok(a) => a,
                Err(f) => {
                    print_fail(&f, json_flag);
                    return f.code;
                }
            };
            match cmd.as_str() {
                "pack" => {
                    let Some(input) = args.positional.first() else {
                        print_fail(&Fail::new(2, "pack needs an input file"), args.json);
                        return 2;
                    };
                    let Some(out) = &args.out else {
                        print_fail(&Fail::new(2, "pack needs --out <dir>"), args.json);
                        return 2;
                    };
                    match bundle::pack(&PathBuf::from(input), out, &args.opts) {
                        Ok(outcome) => {
                            if args.json {
                                println!("{}", outcome.receipt.to_pretty());
                            } else {
                                print!("{}", bundle::receipt_summary(&outcome.receipt));
                                println!("  bundle: {}", outcome.out_dir.display());
                                println!(
                                    "  receipt: {}",
                                    outcome.out_dir.join("RECEIPT.json").display()
                                );
                            }
                            outcome.exit_code
                        }
                        Err(f) => {
                            print_fail(&f, args.json);
                            f.code
                        }
                    }
                }
                "check" => {
                    let Some(input) = args.positional.first() else {
                        print_fail(&Fail::new(2, "check needs an input file"), args.json);
                        return 2;
                    };
                    match bundle::check(&PathBuf::from(input), &args.opts) {
                        Ok((obj, exit)) => {
                            if args.json {
                                println!("{}", obj.to_pretty());
                            } else {
                                print_check_human(&obj);
                            }
                            exit
                        }
                        Err(f) => {
                            print_fail(&f, args.json);
                            f.code
                        }
                    }
                }
                "verify" => {
                    let Some(dir) = args.positional.first() else {
                        print_fail(&Fail::new(2, "verify needs a bundle dir"), args.json);
                        return 2;
                    };
                    let outcome = bundle::verify(&PathBuf::from(dir));
                    if args.json {
                        let obj = Json::obj(vec![
                            (
                                "failures",
                                Json::Arr(outcome.failures.iter().map(|f| Json::s(f)).collect()),
                            ),
                            ("ok", Json::Bool(outcome.ok)),
                        ]);
                        println!("{}", obj.to_pretty());
                    } else if outcome.ok {
                        println!("verify OK: {dir}");
                    } else {
                        println!("verify FAILED: {dir}");
                        for f in &outcome.failures {
                            println!("  - {f}");
                        }
                    }
                    if outcome.ok {
                        0
                    } else {
                        4
                    }
                }
                "receipt" => {
                    let Some(dir) = args.positional.first() else {
                        print_fail(&Fail::new(2, "receipt needs a bundle dir"), args.json);
                        return 2;
                    };
                    match bundle::read_receipt(&PathBuf::from(dir)) {
                        Ok(receipt) => {
                            if args.json {
                                println!("{}", receipt.to_pretty());
                            } else {
                                print!("{}", bundle::receipt_summary(&receipt));
                            }
                            0
                        }
                        Err(f) => {
                            print_fail(&f, args.json);
                            f.code
                        }
                    }
                }
                "demo" => {
                    let out = args
                        .out
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("ingestvet-demo"));
                    match ingestvet::demo::run_demo(&out, args.opts.force) {
                        Ok(entries) => {
                            if args.json {
                                println!("{}", ingestvet::demo::entries_json(&entries).to_pretty());
                            } else {
                                println!("demo samples + bundles in {}", out.display());
                                for e in &entries {
                                    println!(
                                        "  {:16} {:24} exit={} checks={}",
                                        e.sample,
                                        e.status,
                                        e.exit_code,
                                        if e.check_ids.is_empty() {
                                            "-".to_string()
                                        } else {
                                            e.check_ids.join(",")
                                        }
                                    );
                                }
                                println!(
                                    "read a receipt: ingestvet receipt {}/bundles/hidden",
                                    out.display()
                                );
                            }
                            0
                        }
                        Err(f) => {
                            print_fail(&f, args.json);
                            f.code
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        other => {
            eprintln!("ingestvet: unknown command '{other}' (see --help)");
            2
        }
    }
}

fn print_check_human(obj: &Json) {
    let input = obj.get("input");
    println!(
        "{}: detected {} (extension: {}), {} bytes",
        input
            .and_then(|i| i.get("file_name"))
            .and_then(|v| v.as_str())
            .unwrap_or("?"),
        input
            .and_then(|i| i.get("format_detected"))
            .and_then(|v| v.as_str())
            .unwrap_or("?"),
        input
            .and_then(|i| i.get("format_from_extension"))
            .and_then(|v| v.as_str())
            .unwrap_or("-"),
        input
            .and_then(|i| i.get("bytes"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
    );
    if let Some(tables) = obj.get("tables").and_then(|t| t.as_arr()) {
        for t in tables {
            println!(
                "  {} {} rows~{}{}",
                t.get("kind").and_then(|v| v.as_str()).unwrap_or("?"),
                t.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
                t.get("rows_estimate").and_then(|v| v.as_u64()).unwrap_or(0),
                if t.get("hidden").and_then(|v| v.as_bool()) == Some(true) {
                    " [hidden]"
                } else {
                    ""
                }
            );
        }
    }
    if let Some(checks) = obj.get("checks_preview").and_then(|t| t.as_arr()) {
        for c in checks {
            println!(
                "  [{}] {} x{}: {}",
                c.get("severity").and_then(|v| v.as_str()).unwrap_or("?"),
                c.get("id").and_then(|v| v.as_str()).unwrap_or("?"),
                c.get("count").and_then(|v| v.as_u64()).unwrap_or(0),
                c.get("message").and_then(|v| v.as_str()).unwrap_or("")
            );
        }
    }
    println!(
        "  would_status: {}",
        obj.get("would_status")
            .and_then(|v| v.as_str())
            .unwrap_or("?")
    );
}

fn main() -> ExitCode {
    ExitCode::from(run() as u8)
}
