//! Interface language: `--lang zh|en` explicitly (any position,
//! including next to `--help`), otherwise the locale (`LC_ALL` >
//! `LC_MESSAGES` > `LANG`; the first non-empty value containing `zh`
//! means Chinese, anything else English). Help, the human体检报告
//! (check/receipt/verify/demo summaries), errors and `INGEST.md`
//! follow the selected language; JSON field names, check ids,
//! severity/status values and receipt `message` values stay English
//! for stable machine consumption. vet-family terms: 体检 / 提示 /
//! 警告 / 严重 / 阻断 / 通过 / 修复建议.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// Parse an explicit `--lang` value: `zh`, `zh-CN`, `zh_CN.UTF-8`, `en`, …
    pub fn parse(value: &str) -> Option<Lang> {
        let v = value.trim().to_ascii_lowercase();
        if v == "zh" || v.starts_with("zh-") || v.starts_with("zh_") {
            Some(Lang::Zh)
        } else if v == "en" || v.starts_with("en-") || v.starts_with("en_") {
            Some(Lang::En)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
    }

    /// Locale detection from the environment, POSIX precedence:
    /// the first non-empty of LC_ALL, LC_MESSAGES, LANG decides.
    pub fn from_env() -> Lang {
        let get = |k: &str| std::env::var(k).ok();
        Self::detect(
            get("LC_ALL").as_deref(),
            get("LC_MESSAGES").as_deref(),
            get("LANG").as_deref(),
        )
    }

    pub fn detect(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> Lang {
        for v in [lc_all, lc_messages, lang].into_iter().flatten() {
            let v = v.trim();
            if !v.is_empty() {
                return if v.to_ascii_lowercase().contains("zh") {
                    Lang::Zh
                } else {
                    Lang::En
                };
            }
        }
        Lang::En
    }

    pub fn is_zh(self) -> bool {
        self == Lang::Zh
    }
}

/// Extract `--lang zh|en` / `--lang=zh` from anywhere in the argument
/// list. Explicit wins over locale. On error returns the message
/// already rendered in the best-known language (locale).
pub fn extract_lang(args: &[String]) -> Result<(Lang, Vec<String>), String> {
    let locale = Lang::from_env();
    let mut explicit: Option<Lang> = None;
    let mut rest: Vec<String> = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let value = if arg == "--lang" {
            i += 1;
            match args.get(i) {
                Some(v) if !v.starts_with("--") => Some(v.clone()),
                _ => {
                    return Err(match locale {
                        Lang::Zh => "--lang 需要一个值（zh 或 en）".to_string(),
                        Lang::En => "--lang expects a value (zh or en)".to_string(),
                    })
                }
            }
        } else if let Some(v) = arg.strip_prefix("--lang=") {
            if v.is_empty() {
                return Err(match locale {
                    Lang::Zh => "--lang 需要一个值（zh 或 en）".to_string(),
                    Lang::En => "--lang expects a value (zh or en)".to_string(),
                });
            }
            Some(v.to_string())
        } else {
            None
        };
        if let Some(v) = value {
            if explicit.is_some() {
                return Err(match locale {
                    Lang::Zh => "--lang 只能指定一次".to_string(),
                    Lang::En => "--lang given more than once".to_string(),
                });
            }
            explicit = Some(Lang::parse(&v).ok_or_else(|| match locale {
                Lang::Zh => format!("--lang 只接受 zh 或 en，收到 '{v}'"),
                Lang::En => format!("--lang must be zh or en, got '{v}'"),
            })?);
        } else {
            rest.push(arg.clone());
        }
        i += 1;
    }
    Ok((explicit.unwrap_or(locale), rest))
}

/// Severity label: English value stays in JSON; human reports show
/// 提示/警告/严重/阻断 in Chinese mode.
pub fn severity_zh(name: &str) -> &str {
    match name {
        "info" => "提示",
        "warn" => "警告",
        "high" => "严重",
        "blocker" => "阻断",
        other => other,
    }
}

/// Receipt status label for human reports.
pub fn status_zh(status: &str) -> &str {
    match status {
        "complete" => "通过（完整）",
        "complete_with_warnings" => "完整（有警告）",
        "incomplete" => "不完整",
        "triaged_not_extracted" => "仅分诊、未提取",
        other => other,
    }
}

/// Chinese rendering of a check finding, selected by its stable id.
/// The English `message` remains in the receipt JSON unchanged.
pub fn check_zh(id: &str, en: &str) -> String {
    let zh = match id {
        "ING-CSV-DELIMITER-MISMATCH" => "从内容嗅探到的分隔符与文件扩展名不一致",
        "ING-CSV-FORMULA-LIKE" => {
            "形似电子表格公式的单元格；已原样保留为字符串（修复是 mojivet 的活）"
        }
        "ING-CSV-LONG-NUMBER" => "长数字/前导零的值已保留为字符串，保护精度",
        "ING-CSV-RAGGED" => "字段数与表头不一致的行（已保留，补齐/溢出键处理；见 errors）",
        "ING-EMPTY" => return empty_zh(en),
        "ING-FORMAT-MISMATCH" => "扩展名暗示的格式与内容不一致；已按内容打包",
        "ING-HEADER-RENAMED" => {
            "重复/空/冲突的列头已确定性改名（name#2、c001…）；映射见 tables[].columns 的 source_name -> output_name"
        }
        "ING-JSON-BIG-NUMBER" => "超出 f64 精确范围的整数已保留原始字面量",
        "ING-JSON-DUPLICATE-KEY" => "对象键重复；保留最后一个值，先前的值丢失",
        "ING-JSONL-BAD-LINE" => "不是合法 JSON 的行（计入 rows_errored，不进数据）",
        "ING-PACK-FAILED" => "打包中途失败；这个 .partial 包不完整",
        "ING-PDF-ATTACHMENTS" => "含嵌入文件附件（未提取）",
        "ING-PDF-ENCRYPTED" => "PDF 已加密；未提取任何内容",
        "ING-PDF-NO-TEXT-LAYER" => "未找到文本绘制算子；内容未提取",
        "ING-PDF-SCANNED-SUSPECT" => "无文本层但有页面图像：疑似扫描件；需要 OCR，未提取任何内容",
        "ING-RECONCILIATION" => "内部行数对账失败；包不完整",
        "ING-ROW-ERRORS" => "错误账本非空；位置见 errors[]",
        "ING-SQLITE-BIG-INTEGER" => "超出 JS 安全范围（2^53）的整数已写为字符串",
        "ING-SQLITE-FREELIST" => "freelist 页可能残留已删除行的内容；此处只登记数量",
        "ING-SQLITE-INTEGRITY" => "PRAGMA integrity_check 未返回 ok；包不完整",
        "ING-SQLITE-MIXED-STORAGE" => "列内混有多种 SQLite 存储类型；值按实际存储类型写出",
        "ING-SQLITE-NONFINITE" => "非有限 REAL 值已写为 null；见 errors",
        "ING-SQLITE-TRIGGERS" => "存在触发器（已登记在 format_detail；只打包表/视图数据）",
        "ING-SQLITE-WAL-MISSING" => {
            "数据库是 WAL 模式但旁边没找到 -wal 旁车文件；打包数据可能缺最新事务"
        }
        "ING-SQLITE-WAL-PRESENT" => {
            "最新行部分在 -wal 旁车文件里；只拷 .db 会丢行（本次打包两者都读了）"
        }
        "ING-TEXT-BINARY-SUSPECT" => "NUL 字节表明是二进制内容而非文本；内容未打包",
        "ING-TEXT-CONTROL-CHARS" => "含 NUL/控制字符；JSON 输出中已转义保留",
        "ING-TEXT-DECODE-LOSS" => "无法解码的字节序列变成了 U+FFFD 替换字符",
        "ING-TEXT-ENCODING-UNCERTAIN" => "编码猜测置信度低；修复建议：用 --encoding 重跑确认",
        "ING-TEXT-LONG-LINE" => "超过 1 MiB 的行（原样保留）",
        "ING-TRUNCATED" => "被 --max-rows 排除的行/元素；这个包只是前缀，不是全文件",
        "ING-XLSX-CELL-ERROR" => "错误/无效单元格已写为 null；见 errors 账本",
        "ING-XLSX-COMMENTS-NOT-PACKED" => "含单元格批注/线程批注；批注文本未打包",
        "ING-XLSX-DATE-SERIAL" => "Excel 日期序列已转 ISO 8601（无时区；按存储的墙钟时间）",
        "ING-XLSX-EXTERNAL-LINKS" => "含外部工作簿链接；链接数据未打包，公式缓存可能过期",
        "ING-XLSX-FORMULA-CACHED" => {
            "公式单元格带缓存值（未重算，可能过期）；公式在 .formulas.jsonl 旁车文件里"
        }
        "ING-XLSX-FORMULA-NO-CACHE" => "无缓存值的公式单元格；已写为 null，绝不写 0",
        "ING-XLSX-HIDDEN-INCLUDED" => {
            "hidden/veryHidden 工作表已因 --include-hidden 被打包；其数据在本包内"
        }
        "ING-XLSX-HIDDEN-ROWS-COLS" => "存在隐藏行/列；其数据与可见数据一样打包",
        "ING-XLSX-HIDDEN-SHEET" => {
            "hidden/veryHidden 工作表默认排除并已登记在此；修复建议：加 --include-hidden 重跑打包"
        }
        "ING-XLSX-LONG-NUMBER" => "长数字/前导零的文本值已保留为字符串",
        "ING-XLSX-MACRO-PRESENT" => {
            "含 VBA 宏/ActiveX 部件；宏未打包未执行，缓存的单元格值可能依赖宏"
        }
        "ING-XLSX-MERGED" => "合并区域；只有左上角单元格有值，其余为 null（不向下填充）",
        "ING-XLSX-NUMBER-PRECISION" => {
            "超过 15 位有效数字的数值单元格；源文件可能已丢精度，长整数已保留为字符串"
        }
        "ING-XLSX-PERCENT-FORMAT" => "百分比格式的列；值是小数（0.125 = 12.5%），不要再缩放",
        "ING-XLSX-UNPACKED-PARTS" => {
            "含图表/数据透视缓存/绘图/媒体/嵌入/连接；这些部件未打包（透视缓存可能藏有表外记录）"
        }
        _ => return translate_zh(en),
    };
    zh.to_string()
}

fn empty_zh(en: &str) -> String {
    match en {
        "top-level array is empty" => "顶层数组为空".to_string(),
        "file has no lines" => "文件没有任何行".to_string(),
        "database has no tables or views" => "数据库没有表或视图".to_string(),
        "file is empty: no header, no rows" => "文件为空：无表头、无行".to_string(),
        "file has a header but zero data rows" => "文件有表头但零数据行".to_string(),
        "file is empty" => "文件为空".to_string(),
        "sheet has no content cells" => "工作表没有内容单元格".to_string(),
        _ => "内容为空".to_string(),
    }
}

fn before<'a>(msg: &'a str, pat: &str) -> &'a str {
    msg.split(pat).next().unwrap_or(msg)
}

fn after<'a>(msg: &'a str, pat: &str) -> &'a str {
    msg.split_once(pat).map(|(_, r)| r).unwrap_or("")
}

/// Chinese rendering of an English user-facing message (errors,
/// verify failures, losses, next steps). The English original stays
/// the source of truth in JSON; dynamic parts (paths, numbers, OS
/// error strings) are carried over verbatim.
pub fn translate_zh(msg: &str) -> String {
    let exact = match msg {
        // usage / CLI
        "--delimiter takes one character or 'tab'" => Some("--delimiter 只接受一个字符或 'tab'"),
        "--fail-on must be warn|high|blocker" => Some("--fail-on 只能是 warn|high|blocker"),
        "--max-cell-bytes takes a non-negative integer" => {
            Some("--max-cell-bytes 需要非负整数")
        }
        "--max-rows takes a non-negative integer" => Some("--max-rows 需要非负整数"),
        "pack needs an input file" => Some("pack 需要一个输入文件"),
        "pack needs --out <dir>" => Some("pack 需要 --out <目录>"),
        "check needs an input file" => Some("check 需要一个输入文件"),
        "verify needs a bundle dir" => Some("verify 需要一个包目录"),
        "receipt needs a bundle dir" => Some("receipt 需要一个包目录"),
        "arguments must be an object" => Some("参数必须是对象"),
        "encoding must be string" => Some("encoding 必须是字符串"),
        "fail_on must be string" => Some("fail_on 必须是字符串"),
        "fail_on must be warn|high|blocker" => Some("fail_on 只能是 warn|high|blocker"),
        "include_hidden must be boolean" => Some("include_hidden 必须是布尔值"),
        "max_rows must be a non-negative integer" => Some("max_rows 必须是非负整数"),
        "out_dir must not be /" => Some("out_dir 不能是 /"),
        "out_dir must not be the home directory" => Some("out_dir 不能是主目录"),
        "out_dir must not be the input file" => Some("out_dir 不能是输入文件本身"),
        "file has .pdf extension but no %PDF- header" => {
            Some("文件扩展名是 .pdf 但没有 %PDF- 文件头")
        }
        "workbook declares no sheets" => Some("工作簿未声明任何工作表"),
        "legacy OLE Office file (.xls/.doc/.ppt) is not supported; convert to .xlsx first" => {
            Some("不支持旧版 OLE Office 文件（.xls/.doc/.ppt）；请先转成 .xlsx")
        }
        "docx is not packed by ingestvet (see sendvet for outbound leak checks; use a document converter for extraction)" => {
            Some("ingestvet 不打包 docx（外发泄漏检查见 sendvet；提取请用文档转换器）")
        }
        "pptx is not packed by ingestvet (see sendvet for outbound leak checks)" => {
            Some("ingestvet 不打包 pptx（外发泄漏检查见 sendvet）")
        }
        "zip package without xl/workbook.xml: not an xlsx workbook" => {
            Some("zip 包里没有 xl/workbook.xml：不是 xlsx 工作簿")
        }
        "file has a SQLite extension but no SQLite header (encrypted/SQLCipher databases are not supported)" => {
            Some("文件是 SQLite 扩展名但没有 SQLite 文件头（不支持加密/SQLCipher 数据库）")
        }
        "file has a spreadsheet extension (.xlsx/.xlsm/.xltm/.xltx) but is not a zip/OOXML package" => {
            Some("文件是电子表格扩展名（.xlsx/.xlsm/.xltm/.xltx）但不是 zip/OOXML 包")
        }
        "not a zip package (no end-of-central-directory)" => {
            Some("不是 zip 包（无中央目录结束记录）")
        }
        "corrupt zip" => Some("zip 损坏"),
        "corrupt zip (central directory out of bounds)" => Some("zip 损坏（中央目录越界）"),
        "corrupt zip (bad central directory entry)" => Some("zip 损坏（中央目录条目不合法）"),
        "corrupt zip (name out of bounds)" => Some("zip 损坏（文件名越界）"),
        "corrupt zip (part out of bounds)" => Some("zip 损坏（部件越界）"),
        "xlsx package has no xl/workbook.xml" => Some("xlsx 包里没有 xl/workbook.xml"),
        "bundle incomplete (blocker check); see RECEIPT.json in .partial" => {
            Some("包不完整（阻断级检查）；见 .partial 里的 RECEIPT.json")
        }
        "source file changed during pack (should be impossible); bundle left in .partial" => {
            Some("打包期间源文件变了（本不该发生）；包留在 .partial")
        }
        // next steps / losses
        "identify the real format and re-run; ingestvet does not pack binary blobs as text" => {
            Some("确认真实格式后重跑；ingestvet 不把二进制块当文本打包")
        }
        "PDF content was NOT extracted. Use OCR (scanned) or a dedicated PDF extractor, then pack that output." => {
            Some("PDF 内容未提取。用 OCR（扫描件）或专用 PDF 提取器处理后，再打包其输出。")
        }
        "binary-suspect content triaged only, no data file written" => {
            Some("疑似二进制内容仅分诊，未写数据文件")
        }
        "PDF triaged only; no text/data file written" => {
            Some("PDF 仅分诊；未写文本/数据文件")
        }
        "top-level JSON array written as JSONL (one element per line)" => {
            Some("顶层 JSON 数组已写为 JSONL（每行一个元素）")
        }
        "WAL-mode database packed without its -wal sidecar" => {
            Some("WAL 模式数据库打包时没有 -wal 旁车文件")
        }
        "VBA macro parts are not in this bundle (never executed)" => {
            Some("VBA 宏部件不在本包内（从不执行）")
        }
        "comment parts are not in this bundle" => Some("批注部件不在本包内"),
        "chart/pivot/drawing/media/embedding/connection parts are not in this bundle" => {
            Some("图表/透视/绘图/媒体/嵌入/连接部件不在本包内")
        }
        "re-run with a larger --max-rows" => Some("修复建议：加大 --max-rows 重跑"),
        "re-run without --null-tokens" => Some("修复建议：去掉 --null-tokens 重跑"),
        "re-run next to the original .db + -wal pair" => {
            Some("修复建议：在原始 .db + -wal 成对文件旁重跑")
        }
        "--include-hidden" => Some("修复建议：加 --include-hidden"),
        "--encoding <correct encoding>" => Some("修复建议：--encoding <正确编码>"),
        "deep-check freelist/deleted content before sharing this database (sqlitevet is planned, not yet released)" => {
            Some("分享此数据库前深查 freelist/已删除内容（sqlitevet 规划中，尚未发布）")
        }
        "audit/fix formula-injection-shaped cells before opening in a spreadsheet" => {
            Some("在电子表格打开前审计/修复公式注入形状的单元格")
        }
        "deep-check hidden content/leaks in this xlsx before sending it to anyone" => {
            Some("发给任何人之前深查此 xlsx 的隐藏内容/泄漏")
        }
        // verify failures (exact)
        "schema_version is not ingestvet.receipt/1" => {
            Some("schema_version 不是 ingestvet.receipt/1")
        }
        "bundle_digest missing or not a SHA-256 hex string" => {
            Some("bundle_digest 缺失或不是 SHA-256 十六进制串")
        }
        "input.sha256 missing or not a SHA-256 hex string" => {
            Some("input.sha256 缺失或不是 SHA-256 十六进制串")
        }
        "input.bytes missing" => Some("input.bytes 缺失"),
        "options/format_detail missing" => Some("options/format_detail 缺失"),
        "status is triaged_not_extracted but input is neither pdf nor binary-suspect" => {
            Some("status 是 triaged_not_extracted，但输入既不是 pdf 也不是疑似二进制")
        }
        "pdf/binary-suspect input must have status triaged_not_extracted" => {
            Some("pdf/疑似二进制输入的 status 必须是 triaged_not_extracted")
        }
        "status is complete but tables are excluded or errors/losses are registered" => {
            Some("status 是 complete，但有表被排除或登记了 errors/losses")
        }
        "outputs is empty; a bundle always contains at least INGEST.md" => {
            Some("outputs 为空；包里至少应有 INGEST.md")
        }
        "bundle_digest does not recompute from outputs list" => {
            Some("bundle_digest 无法从 outputs 列表复算一致")
        }
        _ => None,
    };
    if let Some(zh) = exact {
        return zh.to_string();
    }
    // Parameterised messages.
    if let Some(name) = msg.strip_suffix(" needs a value") {
        return format!("{name} 需要一个值");
    }
    if let Some(rest) = msg.strip_prefix("unknown option ") {
        return format!("未知选项 {}", rest.replace("(see --help)", "（见 --help）"));
    }
    if let Some(rest) = msg.strip_prefix("unknown command ") {
        return format!("未知命令 {}", rest.replace("(see --help)", "（见 --help）"));
    }
    if let Some(rest) = msg.strip_prefix("unknown argument ") {
        return format!("未知参数 {rest}");
    }
    if let Some(rest) = msg.strip_prefix("unknown tool ") {
        return format!("未知工具 {rest}");
    }
    if let Some(rest) = msg.strip_prefix("missing required string argument ") {
        return format!("缺少必填字符串参数 {rest}");
    }
    if msg.ends_with(" must be an absolute path") {
        return format!("{} 必须是绝对路径", before(msg, " must be"));
    }
    if let Some(rest) = msg.strip_prefix("demo output ") {
        if let Some(path) = rest.strip_suffix(" exists and is not empty (use --force)") {
            return format!("演示输出 {path} 已存在且非空（用 --force）");
        }
    }
    if let Some(rest) = msg.strip_prefix("output ") {
        if let Some(path) =
            rest.strip_suffix(" already exists and is not empty (use --force to replace)")
        {
            return format!("输出 {path} 已存在且非空（用 --force 替换）");
        }
    }
    for (en, zh) in [
        ("cannot read ", "无法读取 "),
        ("cannot create ", "无法创建 "),
        ("cannot write ", "无法写入 "),
        ("cannot replace ", "无法替换 "),
        ("cannot list ", "无法列出 "),
        ("cannot stat ", "无法 stat "),
        (
            "cannot open sqlite copy read-only: ",
            "无法只读打开 sqlite 副本：",
        ),
        ("cannot read -wal sidecar: ", "无法读取 -wal 旁车文件："),
        ("corrupt xlsx package: ", "xlsx 包损坏："),
        ("corrupt zip package: ", "zip 包损坏："),
        ("invalid JSON: ", "JSON 无效："),
        ("RECEIPT.json invalid: ", "RECEIPT.json 无效："),
        (
            "integrity_check failed to run: ",
            "integrity_check 运行失败：",
        ),
        ("demo sqlite wal: ", "演示 sqlite wal："),
        ("demo sqlite: ", "演示 sqlite："),
        ("demo wal copy: ", "演示 wal 复制："),
        ("temp copy wal: ", "临时复制 wal："),
        ("temp copy: ", "临时复制："),
        ("temp dir: ", "临时目录："),
    ] {
        if let Some(rest) = msg.strip_prefix(en) {
            return format!("{zh}{rest}");
        }
    }
    if let Some(rest) = msg.strip_prefix("cannot move ") {
        if let Some((from, to)) = rest.split_once(" to ") {
            return format!("无法把 {from} 移到 {to}");
        }
    }
    if msg.ends_with(" missing from package") {
        return format!("{} 在包里缺失", before(msg, " missing"));
    }
    for (en, zh) in [
        ("probe ", "探测 "),
        ("reading ", "读取 "),
        ("select from ", "查询 "),
        ("table_info ", "table_info "),
        ("sqlite_master query: ", "sqlite_master 查询："),
    ] {
        if let Some(rest) = msg.strip_prefix(en) {
            if let Some((name, err)) = rest.split_once(": ") {
                return format!("{zh}{name}：{err}");
            }
        }
    }
    // Loss details with counts.
    if let Some(n) = msg.strip_suffix(" duplicate key occurrence(s) overwritten by later values") {
        return format!("{n} 处重复键被后来的值覆盖");
    }
    if let Some(n) = msg.strip_suffix(" element(s) excluded by --max-rows") {
        return format!("{n} 个元素被 --max-rows 排除");
    }
    if let Some(n) = msg.strip_suffix(" line(s) excluded by --max-rows") {
        return format!("{n} 行被 --max-rows 排除");
    }
    if let Some(n) = msg.strip_suffix(" row(s) excluded by --max-rows") {
        // "table 'x': 3 row(s)..." / "sheet 'x': 3 row(s)..." / "3 row(s)..."
        let n = n.replace("table ", "表 ").replace("sheet ", "工作表 ");
        return format!("{n} 行被 --max-rows 排除");
    }
    if let Some(n) = msg.strip_suffix(" line(s) not packed; see errors for line numbers") {
        return format!("{n} 行未打包；行号见 errors");
    }
    if let Some(n) = msg.strip_suffix(" cell(s) converted to null via --null-tokens") {
        return format!("{n} 个单元格经 --null-tokens 转为 null");
    }
    if let Some(n) = msg.strip_suffix(" replacement character(s) from undecodable bytes") {
        return format!("无法解码的字节产生了 {n} 个替换字符");
    }
    if msg.contains(" sheet '") && msg.ends_with(" data rows) excluded by default") {
        // "hidden sheet 'x' (3 data rows) excluded by default"
        let kind = before(msg, " sheet '");
        let name = before(after(msg, " sheet '"), "'");
        let rows = before(after(msg, " (").trim_start(), " data rows");
        let kind_zh = match kind {
            "hidden" => "隐藏",
            "veryHidden" => "深度隐藏",
            other => other,
        };
        return format!("{kind_zh}工作表 '{name}'（{rows} 数据行）默认排除");
    }
    // Verify failures (parameterised).
    if let Some(rest) = msg.strip_prefix("status '") {
        if let Some(status) = rest.strip_suffix("' is not a known receipt status") {
            return format!("status '{status}' 不是已知的回执状态");
        }
        if let Some((status, derived)) = rest
            .strip_suffix("')")
            .and_then(|r| r.split_once("' disagrees with checks (expected '"))
        {
            return format!("status '{status}' 与检查项不一致（应为 '{derived}'）");
        }
    }
    if let Some(field) = msg.strip_suffix(" missing or empty") {
        return format!("{field} 缺失或为空");
    }
    if let Some(field) = msg.strip_suffix(" missing or not an array") {
        return format!("{field} 缺失或不是数组");
    }
    if let Some(rest) = msg.strip_prefix("check '") {
        if let Some(id) = rest.strip_suffix("' has empty id/message or zero count") {
            return format!("检查项 '{id}' 的 id/message 为空或 count 为零");
        }
        if let Some(id) = rest.strip_suffix("' has unknown severity") {
            return format!("检查项 '{id}' 的 severity 未知");
        }
    }
    if let Some(rest) = msg.strip_prefix("output '") {
        if let Some(path) = rest.strip_suffix("' has empty path/kind or bad sha256") {
            return format!("输出 '{path}' 的 path/kind 为空或 sha256 不合法");
        }
        if let Some(path) = rest.strip_suffix("' is not a safe bundle-relative path") {
            return format!("输出 '{path}' 不是安全的包内相对路径");
        }
        if let Some(path) = rest.strip_suffix("' is registered twice") {
            return format!("输出 '{path}' 被登记了两次");
        }
    }
    if let Some(rest) = msg.strip_prefix("triaged bundle must not contain data output '") {
        if let Some(path) = rest.strip_suffix('\'') {
            return format!("仅分诊的包不得含数据输出 '{path}'");
        }
    }
    if let Some(rest) = msg.strip_prefix("table '") {
        if let Some(name) = rest.strip_suffix("' has empty source_name/kind") {
            return format!("表 '{name}' 的 source_name/kind 为空");
        }
        if let Some((name, tail)) = rest.split_once("': ") {
            let tail_zh = match tail {
                "included but output_file is missing" => {
                    Some("已包含但 output_file 缺失".to_string())
                }
                "excluded without a reason" => Some("已排除但没给理由".to_string()),
                "excluded but output_file is set" => Some("已排除但 output_file 有值".to_string()),
                "excluded but rows_out > 0" => Some("已排除但 rows_out > 0".to_string()),
                "included flag missing" => Some("included 标志缺失".to_string()),
                _ => None,
            };
            if let Some(t) = tail_zh {
                return format!("表 '{name}'：{t}");
            }
            if let Some(f) = tail
                .strip_prefix("output_file '")
                .and_then(|r| r.strip_suffix("' is not a registered data output"))
            {
                return format!("表 '{name}'：output_file '{f}' 不是已登记的数据输出");
            }
            if let Some(nums) = tail
                .strip_prefix("reconciliation fails (")
                .and_then(|r| r.strip_suffix(')'))
            {
                return format!("表 '{name}'：对账失败（{nums}）");
            }
        }
    }
    if let Some(rest) = msg.strip_prefix("global reconciliation fails: data outputs rows ") {
        if let Some((a, b)) = rest.split_once(" != tables rows_out ") {
            return format!("全局对账失败：数据输出行数 {a} != 表 rows_out {b}");
        }
    }
    if let Some(rest) = msg.strip_prefix("data output '") {
        if let Some(f) = rest.strip_suffix("' belongs to no table") {
            return format!("数据输出 '{f}' 不属于任何表");
        }
    }
    if let Some(path) = msg.strip_suffix(": sha256 mismatch (file was modified)") {
        return format!("{path}：sha256 不匹配（文件被改过）");
    }
    if let Some(path) = msg.strip_suffix(": byte size mismatch") {
        return format!("{path}：字节大小不匹配");
    }
    if let Some(path) = msg.strip_suffix(": missing from bundle") {
        return format!("{path}：在包里缺失");
    }
    if let Some(path) = msg.strip_suffix(": symlink in bundle is not allowed") {
        return format!("{path}：包内不允许符号链接");
    }
    if let Some(rest) = msg.strip_prefix("too many zip entries (") {
        if let Some(n) = rest.strip_suffix("), refusing") {
            return format!("zip 条目过多（{n}），拒绝处理");
        }
    }
    if let Some(rest) = msg.strip_prefix("zip expands beyond ") {
        if let Some(n) = rest.strip_suffix(" bytes (possible zip bomb), refusing") {
            return format!("zip 解压后超过 {n} 字节（疑似 zip 炸弹），拒绝处理");
        }
    }
    if msg.starts_with("zip part ")
        && msg.ends_with(" compression ratio above 200:1 (possible zip bomb), refusing")
    {
        let name = before(after(msg, "zip part "), " compression ratio");
        return format!("zip 部件 {name} 压缩比超过 200:1（疑似 zip 炸弹），拒绝处理");
    }
    if let Some(rest) = msg.strip_prefix("corrupt zip (bad local header for ") {
        if let Some(name) = rest.strip_suffix(')') {
            return format!("zip 损坏（{name} 的本地头不合法）");
        }
    }
    if let Some(rest) = msg.strip_prefix("cannot inflate ") {
        return format!("无法解压 {rest}");
    }
    if msg.starts_with("zip part ") && msg.ends_with(" larger than declared/cap") {
        let name = before(after(msg, "zip part "), " larger than");
        return format!("zip 部件 {name} 大于声明值/上限");
    }
    if let Some(rest) = msg.strip_prefix("unsupported compression method ") {
        if let Some((m, name)) = rest.split_once(" in ") {
            return format!("不支持的压缩方法 {m}（部件 {name}）");
        }
    }
    if let Some(path) = msg.strip_suffix(": present in bundle but not registered in outputs") {
        return format!("{path}：在包里存在但未登记在 outputs");
    }
    if msg.contains(": line count ") && msg.contains(" != receipt rows ") {
        let path = before(msg, ": line count ");
        let count = before(after(msg, ": line count "), " != ");
        let rows = after(msg, " != receipt rows ");
        return format!("{path}：行数 {count} != 回执 rows {rows}");
    }
    msg.to_string()
}

/// Localize a message for display.
pub fn localize(lang: Lang, msg: &str) -> String {
    match lang {
        Lang::Zh => translate_zh(msg),
        Lang::En => msg.to_string(),
    }
}
