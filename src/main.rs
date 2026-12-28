#![forbid(unsafe_code)]

use ingestvet::bundle;
use ingestvet::core::{Fail, Opts, Sev};
use ingestvet::i18n::{check_zh, extract_lang, localize, severity_zh, status_zh, Lang};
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
  --lang <zh|en>         interface/report language, any position (default:
                         locale LC_ALL > LC_MESSAGES > LANG; zh = Chinese)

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

const HELP_ZH: &str = "\
ingestvet -- 文件喂给 agent 之前：确定性打包 + 回执（体检）

用法:
  ingestvet pack <输入> --out <目录> [选项]     打包 + RECEIPT.json 回执
  ingestvet check <输入> [--json]               只分诊体检，不写包
  ingestvet verify <包目录> [--json]            校验哈希 / 行数 / 对账
  ingestvet receipt <包目录> [--json]           打印回执摘要
  ingestvet demo [--out <目录>] [--force]       生成样例并逐个打包
  ingestvet mcp                                  MCP stdio 服务器
  ingestvet --help | --version

格式（按内容检测，扩展名只是提示）:
  xlsx/xlsm/xltm/xltx（宏只登记、从不执行）、csv/tsv/psv、sqlite（db/sqlite/sqlite3）、json、jsonl/ndjson、txt/md/log
  pdf：仅分诊（页数/文本层/扫描嫌疑）——从不提取文本

pack 选项:
  --out <目录>           包目录（必填；须为新建/空目录，除非 --force）
  --force                替换已有包（先在 <out>.partial 里构建）
  --include-hidden       连隐藏/深度隐藏的 xlsx 工作表一起打包
                         （默认：排除但在回执里登记）
  --encoding <名称>      强制文本编码（utf-8、gbk、gb18030、big5、utf-16le…）
  --delimiter <字符|tab> 强制 CSV 分隔符
  --null-tokens <a,b,c>  把这些标记字面转成 null（回执里计数）
  --max-rows <n>         显式单表行数上限（截断登记，退出码 1）
  --max-cell-bytes <n>   单单元格字节上限（默认 1048576；超限 -> null + 账本）
  --include-original     把源文件复制进包内 original/ 下
  --fail-on <级别>       warn|high|blocker：达到该级别退出码 1（默认 high）
  --json                 stdout 只输出 JSON（回执 / 分诊 / 校验结果）
  --lang <zh|en>         界面/报告语言，任意位置（默认跟随 locale：
                         LC_ALL > LC_MESSAGES > LANG；含 zh 用中文）

退出码:
  0  通过，没有达到 --fail-on 的检查项
  1  已打包/已分诊，但有检查项达到 --fail-on（先读 RECEIPT.json）；
     pdf/二进制分诊恒为 1，因为什么都没提取
  2  用法错误 / 不支持的格式 / 输出冲突（无包）
  3  打包失败或不完整（只剩 <out>.partial）
  4  校验失败（这个包不可信）

回执永不含单元格值——位置只有坐标。
源文件永不修改（sqlite 先复制，再只读打开）。
";

fn help_text(lang: Lang) -> &'static str {
    match lang {
        Lang::Zh => HELP_ZH,
        Lang::En => HELP,
    }
}

struct Args {
    positional: Vec<String>,
    opts: Opts,
    out: Option<PathBuf>,
    json: bool,
}

fn parse_args(rest: &[String], lang: Lang) -> Result<Args, Fail> {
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
                print!("{}", help_text(lang));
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

fn print_fail(f: &Fail, json: bool, lang: Lang) {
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
    } else if lang.is_zh() {
        eprintln!("ingestvet: 错误：{}", localize(lang, &f.message));
        if let Some(p) = &f.partial_dir {
            eprintln!("  不完整的包留在 {}", p.display());
        }
    } else {
        eprintln!("ingestvet: {}", f.message);
        if let Some(p) = &f.partial_dir {
            eprintln!("  incomplete bundle left at {}", p.display());
        }
    }
}

fn run() -> i32 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let (lang, argv) = match extract_lang(&raw) {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("ingestvet: {msg}");
            return 2;
        }
    };
    let Some(cmd) = argv.first().cloned() else {
        print!("{}", help_text(lang));
        return 2;
    };
    match cmd.as_str() {
        "--help" | "-h" | "help" => {
            print!("{}", help_text(lang));
            0
        }
        "--version" | "-V" | "version" => {
            println!("ingestvet {}", bundle::VERSION);
            0
        }
        "mcp" => ingestvet::mcp::run_stdio(),
        "pack" | "check" | "verify" | "receipt" | "demo" => {
            let json_flag = argv.iter().any(|a| a == "--json");
            let mut args = match parse_args(&argv[1..], lang) {
                Ok(a) => a,
                Err(f) => {
                    print_fail(&f, json_flag, lang);
                    return f.code;
                }
            };
            args.opts.lang = lang;
            match cmd.as_str() {
                "pack" => {
                    let Some(input) = args.positional.first() else {
                        print_fail(&Fail::new(2, "pack needs an input file"), args.json, lang);
                        return 2;
                    };
                    let Some(out) = &args.out else {
                        print_fail(&Fail::new(2, "pack needs --out <dir>"), args.json, lang);
                        return 2;
                    };
                    match bundle::pack(&PathBuf::from(input), out, &args.opts) {
                        Ok(outcome) => {
                            if args.json {
                                println!("{}", outcome.receipt.to_pretty());
                            } else {
                                print!("{}", bundle::receipt_summary_lang(&outcome.receipt, lang));
                                if lang.is_zh() {
                                    println!("  数据包：{}", outcome.out_dir.display());
                                    println!(
                                        "  回执：{}",
                                        outcome.out_dir.join("RECEIPT.json").display()
                                    );
                                } else {
                                    println!("  bundle: {}", outcome.out_dir.display());
                                    println!(
                                        "  receipt: {}",
                                        outcome.out_dir.join("RECEIPT.json").display()
                                    );
                                }
                            }
                            outcome.exit_code
                        }
                        Err(f) => {
                            print_fail(&f, args.json, lang);
                            f.code
                        }
                    }
                }
                "check" => {
                    let Some(input) = args.positional.first() else {
                        print_fail(&Fail::new(2, "check needs an input file"), args.json, lang);
                        return 2;
                    };
                    match bundle::check(&PathBuf::from(input), &args.opts) {
                        Ok((obj, exit)) => {
                            if args.json {
                                println!("{}", obj.to_pretty());
                            } else {
                                print_check_human(&obj, lang);
                            }
                            exit
                        }
                        Err(f) => {
                            print_fail(&f, args.json, lang);
                            f.code
                        }
                    }
                }
                "verify" => {
                    let Some(dir) = args.positional.first() else {
                        print_fail(&Fail::new(2, "verify needs a bundle dir"), args.json, lang);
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
                        if lang.is_zh() {
                            println!("校验通过：{dir}");
                        } else {
                            println!("verify OK: {dir}");
                        }
                    } else {
                        if lang.is_zh() {
                            println!("校验失败：{dir}");
                        } else {
                            println!("verify FAILED: {dir}");
                        }
                        for f in &outcome.failures {
                            println!("  - {}", localize(lang, f));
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
                        print_fail(&Fail::new(2, "receipt needs a bundle dir"), args.json, lang);
                        return 2;
                    };
                    match bundle::read_receipt(&PathBuf::from(dir)) {
                        Ok(receipt) => {
                            if args.json {
                                println!("{}", receipt.to_pretty());
                            } else {
                                print!("{}", bundle::receipt_summary_lang(&receipt, lang));
                            }
                            0
                        }
                        Err(f) => {
                            print_fail(&f, args.json, lang);
                            f.code
                        }
                    }
                }
                "demo" => {
                    let out = args
                        .out
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("ingestvet-demo"));
                    match ingestvet::demo::run_demo_lang(&out, args.opts.force, lang) {
                        Ok(entries) => {
                            if args.json {
                                println!("{}", ingestvet::demo::entries_json(&entries).to_pretty());
                            } else {
                                if lang.is_zh() {
                                    println!("演示样例 + 数据包在 {}", out.display());
                                } else {
                                    println!("demo samples + bundles in {}", out.display());
                                }
                                for e in &entries {
                                    let status = if lang.is_zh() {
                                        status_zh(&e.status).to_string()
                                    } else {
                                        e.status.clone()
                                    };
                                    println!(
                                        "  {:16} {:24} exit={} checks={}",
                                        e.sample,
                                        status,
                                        e.exit_code,
                                        if e.check_ids.is_empty() {
                                            "-".to_string()
                                        } else {
                                            e.check_ids.join(",")
                                        }
                                    );
                                }
                                if lang.is_zh() {
                                    println!(
                                        "读一份回执：ingestvet receipt {}/bundles/hidden",
                                        out.display()
                                    );
                                } else {
                                    println!(
                                        "read a receipt: ingestvet receipt {}/bundles/hidden",
                                        out.display()
                                    );
                                }
                            }
                            0
                        }
                        Err(f) => {
                            print_fail(&f, args.json, lang);
                            f.code
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        other => {
            if lang.is_zh() {
                eprintln!("ingestvet: 错误：未知命令 '{other}'（见 --help）");
            } else {
                eprintln!("ingestvet: unknown command '{other}' (see --help)");
            }
            2
        }
    }
}

fn print_check_human(obj: &Json, lang: Lang) {
    let zh = lang.is_zh();
    let input = obj.get("input");
    if zh {
        println!(
            "{}：检测为 {}（扩展名：{}），{} 字节",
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
    } else {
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
    }
    if let Some(tables) = obj.get("tables").and_then(|t| t.as_arr()) {
        for t in tables {
            let kind = t.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
            let name = t.get("name").and_then(|v| v.as_str()).unwrap_or("?");
            let rows = t.get("rows_estimate").and_then(|v| v.as_u64()).unwrap_or(0);
            let hidden = t.get("hidden").and_then(|v| v.as_bool()) == Some(true);
            if zh {
                println!(
                    "  {kind} {name} 约{rows}行{}",
                    if hidden { " [隐藏]" } else { "" }
                );
            } else {
                println!(
                    "  {kind} {name} rows~{rows}{}",
                    if hidden { " [hidden]" } else { "" }
                );
            }
        }
    }
    if let Some(checks) = obj.get("checks_preview").and_then(|t| t.as_arr()) {
        if zh && !checks.is_empty() {
            println!("  体检检查项预览：");
        }
        for c in checks {
            let sev = c.get("severity").and_then(|v| v.as_str()).unwrap_or("?");
            let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("?");
            let count = c.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
            let message = c.get("message").and_then(|v| v.as_str()).unwrap_or("");
            if zh {
                println!(
                    "  [{}] {} x{}：{}",
                    severity_zh(sev),
                    id,
                    count,
                    check_zh(id, message)
                );
            } else {
                println!("  [{sev}] {id} x{count}: {message}");
            }
        }
    }
    let would = obj
        .get("would_status")
        .and_then(|v| v.as_str())
        .unwrap_or("?");
    if zh {
        println!("  预计状态：{}（{would}）", status_zh(would));
    } else {
        println!("  would_status: {would}");
    }
}

fn main() -> ExitCode {
    ExitCode::from(run() as u8)
}
