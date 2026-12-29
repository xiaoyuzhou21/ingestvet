# ingestvet

> 🧭 **统一入口**：这个小工具现在收在 [guardvet 守验](https://github.com/xiaoyuzhou21/guardvet) 一个入口里（`guardvet ingest pack|verify|...`）
> （一个二进制 + 一个 MCP 服务器 + 一个路由 Skill，全部工具清单与安装方法都在里面）。
> 本仓保留、照常可用，维护降频为周巡检，修 bug 和真实反馈照样欢迎。
> 主线在 [pipefit](https://github.com/xiaoyuzhou21/pipefit)，主推 [unpackvet](https://github.com/xiaoyuzhou21/unpackvet)。

**文件喂给 agent 之前，先确定性打包 + 出回执。**

**🌐 语言 / Language：简体中文 · [English](README.en.md)**

**安装：** 从 [Releases](https://github.com/xiaoyuzhou21/ingestvet/releases)
下载预编译包（用 `SHA256SUMS.txt` 校验），或源码构建：
`git clone https://github.com/xiaoyuzhou21/ingestvet && cd ingestvet && cargo build --release`

agent 读文件最常见的假成功不是读不到，而是读到了错的、少的、
变形的，却以为读全了：xlsx 有隐藏表只看到可见表；公式只有缓存值
甚至是 `#DIV/0!`；百分比 `12.5%` 底层是 `0.125` 被写成 `12.5`
差 100 倍；GBK 的 CSV 按 UTF-8 硬解成乱码还照样总结；18 位订单号
转浮点尾数变 `...000`；SQLite 只拷了 `.db` 没拷 `-wal`，最新几百行
不在包里。

ingestvet 把文件打包成 JSONL + 一张可机读的 `RECEIPT.json`：
包含什么、排除了什么、丢了什么、变形了什么，全部写明，行数必须
对账（`rows_source = rows_out + rows_excluded + rows_errored`）。
agent 先读回执再读数据；回执说不完整的，不许声称读全了。

内置 demo 的真实输出（节选；16 个样例：隐藏表、GBK、WAL、扫描 PDF……）：

```console
$ ingestvet demo --out ingestvet-demo
demo samples + bundles in ingestvet-demo
  hidden.xlsx      complete_with_warnings   exit=1 checks=ING-XLSX-HIDDEN-SHEET
  gbk.csv          complete                 exit=0 checks=-
  text.pdf         triaged_not_extracted    exit=1 checks=-
  scanned.pdf      triaged_not_extracted    exit=1 checks=ING-PDF-SCANNED-SUSPECT
  wal-missing.db   complete_with_warnings   exit=1 checks=ING-SQLITE-WAL-MISSING,ING-EMPTY
  ... (16 samples total)
$ ingestvet pack ingestvet-demo/samples/hidden.xlsx --out bundle/
hidden.xlsx (xlsx) -> complete_with_warnings
  table 销售: 3/3 rows
  table 内部成本: EXCLUDED (hidden_sheet_default), 2 rows
  table 底价: EXCLUDED (hidden_sheet_default), 1 rows
  [high] ING-XLSX-HIDDEN-SHEET x2: hidden/veryHidden sheets excluded by default and registered here; re-run with --include-hidden to pack them
$ ingestvet verify bundle/
verify OK: bundle/
```

退出码 `1` 不是崩溃，而是「已打包，但先看回执再用数据」。


**不想用命令行？** 有[桌面 App](https://github.com/xiaoyuzhou21/ingestvet/releases/tag/app-v0.1.3)：把文件拖进来体检打包（macOS 双架构 .dmg / Windows setup.exe / Linux .deb 与 AppImage，未签名，首次打开方式见 Release 说明）。下面的 tar.gz/zip 是命令行版，给终端和 AI agent 用。

## 格式（按内容嗅探，扩展名只是提示）

| 格式 | 输出 |
|---|---|
| xlsx / xlsm / xltm / xltx | 每张纳入的表一个 `data/<表>.jsonl` + 公式侧车 `<表>.formulas.jsonl`；VBA 宏登记（`ING-XLSX-MACRO-PRESENT`，high），绝不执行 |
| csv / tsv / psv | 一个 `.jsonl`（编码与分隔符自动嗅探） |
| sqlite | 每表/视图一个 `.jsonl` |
| json | 顶层数组转 `.jsonl`，否则规范化 `.json` |
| jsonl / ndjson | 规范化 `.jsonl`，坏行定位计数 |
| txt / md / log | 规范化 UTF-8/LF `.txt` |
| pdf | **只分诊**：`triage.json`，状态恒为 `triaged_not_extracted`，绝不提取正文 |

## 回执保证

- **对账必平**：对不上账的包状态 `incomplete`，只留 `<out>.partial/`。
- **排除必登记**：隐藏表、截断行、坏行、超限单元格——没进数据文件的
  都在回执里有计数、原因和可恢复的旗标。
- **错误不许变 0**：公式错误、无缓存、解码失败一律 `null` + 错误账本；
  输出永不出现裸 `NaN`/`Infinity`。
- **确定性**：同输入同选项同版本 → 包逐字节一致（含回执；无墙钟字段、
  JSON 键排序、LF）。`bundle_digest` 覆盖输出清单，`verify` 能抓篡改
  （退出码 4）。
- **源文件零修改**：SQLite 先连同 `-wal` 拷到临时目录再只读打开，
  不 checkpoint 你的库。
- **回执不泄漏值**：位置只给坐标（`Sheet1!C42`、`line 128`），不给值。

各格式要点：xlsx 隐藏/veryHidden 表默认排除但登记
（`--include-hidden` 才打包并标 `hidden`）；百分比保持分数
`0.125` 并给格式提示，绝不擅自 ×100；日期序列号转 ISO 8601。
CSV 编码嗅探（UTF-8/UTF-16 BOM，其后 GB18030 与 Big5 双解码评分），
置信度进回执；长数字与前导零保字符串；ragged 行保留（补 null /
`_extra`）并登记；重复/空表头确定性改名（`name#2`、`c001`）并登记
（`ING-HEADER-RENAMED`），真表头叫 `_extra` 时溢出键让位为 `_extra#2`
不撞名；公式形态单元格警告但原样保留。JSON 重复键登记
（保留最后一个），大整数保留原字面量。SQLite 登记 WAL
存在/缺失、freelist 页数、`integrity_check`；WAL 模式库缺 `-wal`
侧车是 high 检查项，绝不静默报完整。

## 命令

```
ingestvet pack <input> --out <dir> [选项]   打包 + RECEIPT.json
ingestvet check <input> [--json]            只分诊，不写包
ingestvet verify <bundle-dir> [--json]      哈希/行数/对账校验
ingestvet receipt <bundle-dir> [--json]     打印回执摘要
ingestvet demo [--out <dir>] [--force]      生成样例并逐个打包
ingestvet mcp                               MCP stdio 服务
```

pack 选项：`--force`、`--include-hidden`、`--encoding <名称>`、
`--delimiter <字符|tab>`、`--null-tokens <a,b,c>`、`--max-rows <n>`、
`--max-cell-bytes <n>`、`--include-original`、
`--fail-on <warn|high|blocker>`、`--json`、`--lang <zh|en>`（界面/报告语言，任意位置，默认跟随 locale：`LC_ALL` > `LC_MESSAGES` > `LANG`，含 `zh` 用中文）。详见 `ingestvet --lang zh --help`。

退出码：`0` 成功 · `1` 已打包/已分诊但有检查项达到 `--fail-on`
（PDF/二进制分诊恒为 1，因为什么都没提取）· `2` 用法错误/不支持/
输出冲突 · `3` 打包失败或不完整（只留 `.partial`）· `4` verify 不通过。

MCP 工具：`ingest_check` / `ingest_pack` / `ingest_verify` /
`ingest_receipt`，路径必须为绝对路径，MCP 不提供强制覆盖。
随仓附 agent skill：[`skills/ingestvet/SKILL.md`](skills/ingestvet/SKILL.md)。

## 非目标

- 不做 OCR、不做 PDF 正文提取、不做 docx/pptx。
- 不做 Parquet/Arrow/Excel 写回；输出只有 JSONL/JSON/TXT + 回执。
- 不做数据清洗：不去重、不填缺失、不把 `"NULL"`/`"NA"` 猜成 null
  （除非显式 `--null-tokens`）、不猜语义、不猜 CSV 日期。
- 不调 LLM、不联网、不上传。纯本地、确定性。
- 不修文件：源文件只读，永不回写。

## 家族分工

| 工具 | 方向 | 职责 |
|---|---|---|
| **ingestvet** | 入站（喂 agent 前） | 确定性打包 + 回执 + verify |
| [sendvet](https://github.com/xiaoyuzhou21/sendvet) | 出站（发给别人前） | Office 泄漏深查：隐藏表/修订/批注/宏/元数据 |
| [mojivet](https://github.com/xiaoyuzhou21/mojivet) | CSV 修复 | GBK 乱码修复、长数字保护写回、公式注入审计与修复 |
| sqlitevet（储备） | 出站（分享库前） | freelist/已删行深查 |

ingestvet 只登记问题并在回执 `see_also` 指路，不复制兄弟工具的检查。

## 已知限制（MVP，明说）

- 文件与表在内存中处理（有硬上限：zip 解压 ≤512 MiB、JSON 深度
  ≤512、JSONL 单行 ≤16 MiB、单格默认 ≤1 MiB）。超大文件需要足够
  内存，暂无流式模式。
- xlsx/xlsm：第一行有内容的行视为表头。VBA 宏、批注、图表、
  透视缓存、绘图/媒体/嵌入对象与外部链接数据不打包，但每个在场
  部件都按部件名登记（`ING-XLSX-MACRO-PRESENT` /
  `ING-XLSX-COMMENTS-NOT-PACKED` / `ING-XLSX-UNPACKED-PARTS` /
  `ING-XLSX-EXTERNAL-LINKS`；部件名在
  `format_detail.unpacked_parts`，绝不含其内容）。共享公式在侧车里
  记录主单元格引用，不逐格翻译。合并单元格不向下填充。
- csv：空单元格转 `null`；`1.0` 转数值 `1.0`；日期保持字符串；
  文件中间的空行算 ragged 行。
- sqlite：临时副本是快照——打包时若有其他进程正在写库，请先自行
  拷贝。加密库（SQLCipher）明确拒绝。`secure_delete` 状态不报
  （文件里没存）。不做已删内容恢复。
- pdf 分诊是启发式：页数来自页树 `/Count` 或页面字典（会解压对象
  流），文本层靠文本算子存在性判断。只是分诊信号，不是解析。
- 人类可读输出支持中文（`--lang zh` 或中文 locale）：help、体检报告、错误与 `INGEST.md`；JSON 字段名、检查项 id 与 severity/status 值恒英文。

## 安装

下载对应平台的 release 包（当前版本 **v0.1.3**）并用 `SHA256SUMS.txt` 校验：

| 平台 | 资产文件 |
| --- | --- |
| Linux（x86_64） | `ingestvet-v0.1.3-linux-x86_64.tar.gz` |
| Linux（arm64） | `ingestvet-v0.1.3-linux-arm64.tar.gz` |
| macOS（Apple Silicon，arm64） | `ingestvet-v0.1.3-macos-arm64.tar.gz` |
| macOS（Intel，x86_64） | `ingestvet-v0.1.3-macos-x86_64.tar.gz` |
| Windows（x86_64） | `ingestvet-v0.1.3-windows-x86_64.zip` |
| 离线演示页 | `ingestvet-demo.html` |
| 校验和 | `SHA256SUMS.txt` |

或源码构建：

```console
$ cargo build --release
```

有 Rust 工具链也可以从 [crates.io](https://crates.io/crates/ingestvet) 装：`cargo install ingestvet`。

依赖克制：`encoding_rs`（GB18030/Big5 表）、`flate2`（OOXML/PDF
解压）、`rusqlite` bundled（可靠读取 WAL/视图/`integrity_check`
且不碰源库的唯一办法）。bundled 引擎使二进制比兄弟工具大：
Linux x86_64 release 实测 **1.91 MiB（1,999,440 字节）**。其余——带重复键/
大数感知的 JSON、SHA-256、zip/OOXML 解析、CSV、PDF 分诊、MCP、
CLI——全部手写于 `std` 之上，`#![forbid(unsafe_code)]`。

MIT © Alejandro

## MCP Registry

- MCP Registry name: `mcp-name: io.github.xiaoyuzhou21/ingestvet`
- 作为 MCP 服务器运行 / Run as an MCP server (stdio): `ingestvet mcp`
