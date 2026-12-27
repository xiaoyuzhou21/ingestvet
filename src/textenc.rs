//! Deterministic text-encoding sniffing: BOM, then UTF-8 validity,
//! then GB18030 vs Big5 scored decoding. Same bytes -> same answer,
//! always; the guess and its confidence go into the receipt.

#[derive(Debug, Clone)]
pub struct Decoded {
    pub text: String,
    pub encoding: String,   // utf-8 | utf-16le | utf-16be | gb18030 | big5 | ...
    pub confidence: String, // high | medium | low
    pub source: String,     // sniffed | forced | bom
    pub replacement_count: u64,
}

const COMMON_CJK: &str = "的一是不了人我在有他这为之大来以个中上们到说国和地也子时道出而要于就下得可你年生自会那后能对着事其里所去行过家十用发天如然作方成者多日都三小军二无同么经法当起与好看学进种将还分此心前面又定见只主没公从订单号城市金额北京上海广州深圳天津重庆年月时分秒元万亿千百价格数量名称地址电话手机邮箱用户客户产品销售收入支出成本利润公司部门员工经理项目状态类型备注说明日期时间开始结束完成取消成功失败错误警告信息数据文件系统管理设置默认选择输入输出创建更新删除查询添加编辑保存取消确认返回首页登录注册密码账号权限角色组织团队成员邀请通知消息评论点赞收藏分享关注粉丝文章视频图片音频链接标题内容摘要标签分类频道订阅播放下载上传发布审核通过拒绝待处理已完成进行中未开始优先级重要紧急普通低高低中左右上下前后内外大小多少长短高低新旧好坏快慢强弱明暗冷热干湿软硬轻重远近深浅宽窄厚薄粗细";

fn score(text: &str) -> i64 {
    let mut s: i64 = 0;
    for c in text.chars() {
        if c == '\u{FFFD}' {
            s -= 10;
        } else if COMMON_CJK.contains(c) {
            s += 4;
        } else if ('\u{4E00}'..='\u{9FFF}').contains(&c) {
            // Neutral: mis-decoded text also lands in this block.
        } else if ('\u{3400}'..='\u{4DBF}').contains(&c)
            || ('\u{3040}'..='\u{30FF}').contains(&c)
            || ('\u{E000}'..='\u{F8FF}').contains(&c)
        {
            s -= 3;
        } else if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
            s -= 5;
        }
    }
    s
}

fn decode_with(enc: &'static encoding_rs::Encoding, bytes: &[u8]) -> (String, bool) {
    let (cow, _, had_errors) = enc.decode(bytes);
    (cow.into_owned(), had_errors)
}

fn count_replacements(text: &str) -> u64 {
    text.chars().filter(|&c| c == '\u{FFFD}').count() as u64
}

fn decode_utf16(bytes: &[u8], little: bool) -> (String, u64) {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        units.push(if little {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        });
    }
    let mut replacements = 0u64;
    let mut text = String::new();
    for r in char::decode_utf16(units) {
        match r {
            Ok(c) => text.push(c),
            Err(_) => {
                text.push('\u{FFFD}');
                replacements += 1;
            }
        }
    }
    if bytes.len() % 2 == 1 {
        text.push('\u{FFFD}');
        replacements += 1;
    }
    (text, replacements)
}

pub fn forced_encoding(name: &str) -> Option<&'static encoding_rs::Encoding> {
    encoding_rs::Encoding::for_label(name.trim().as_bytes())
}

/// Decode `bytes`. `forced` is the user's --encoding value if any.
/// Err only for an unknown forced encoding name.
pub fn decode(bytes: &[u8], forced: Option<&str>) -> Result<Decoded, String> {
    if let Some(name) = forced {
        let lower = name.to_ascii_lowercase();
        if lower == "utf-16le" || lower == "utf-16be" {
            let body = strip_bom(bytes, &lower);
            let (text, reps) = decode_utf16(body, lower == "utf-16le");
            return Ok(Decoded {
                text,
                encoding: lower,
                confidence: "high".into(),
                source: "forced".into(),
                replacement_count: reps,
            });
        }
        let enc = forced_encoding(name).ok_or_else(|| {
            format!("unknown encoding '{name}' (try utf-8, gbk, gb18030, big5, utf-16le)")
        })?;
        let body = if enc == encoding_rs::UTF_8 {
            strip_bom(bytes, "utf-8")
        } else {
            bytes
        };
        let (text, had_errors) = decode_with(enc, body);
        return Ok(Decoded {
            replacement_count: if had_errors {
                count_replacements(&text)
            } else {
                0
            },
            text,
            encoding: enc.name().to_ascii_lowercase(),
            confidence: "high".into(),
            source: "forced".into(),
        });
    }

    // BOMs first.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (text, had) = decode_with(encoding_rs::UTF_8, &bytes[3..]);
        return Ok(Decoded {
            replacement_count: if had { count_replacements(&text) } else { 0 },
            text,
            encoding: "utf-8".into(),
            confidence: "high".into(),
            source: "bom".into(),
        });
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, reps) = decode_utf16(&bytes[2..], true);
        return Ok(Decoded {
            text,
            encoding: "utf-16le".into(),
            confidence: "high".into(),
            source: "bom".into(),
            replacement_count: reps,
        });
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, reps) = decode_utf16(&bytes[2..], false);
        return Ok(Decoded {
            text,
            encoding: "utf-16be".into(),
            confidence: "high".into(),
            source: "bom".into(),
            replacement_count: reps,
        });
    }

    // Valid UTF-8 (incl. pure ASCII) wins outright.
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(Decoded {
            text: text.to_string(),
            encoding: "utf-8".into(),
            confidence: "high".into(),
            source: "sniffed".into(),
            replacement_count: 0,
        });
    }

    // GB18030 vs Big5, scored.
    let (gb_text, gb_err) = decode_with(encoding_rs::GB18030, bytes);
    let (big5_text, big5_err) = decode_with(encoding_rs::BIG5, bytes);
    let gb_score = score(&gb_text);
    let big5_score = score(&big5_text);
    let (text, encoding, had_errors, winner, loser, loser_err) = if gb_score >= big5_score {
        (gb_text, "gb18030", gb_err, gb_score, big5_score, big5_err)
    } else {
        (big5_text, "big5", big5_err, big5_score, gb_score, gb_err)
    };
    let confidence = if !had_errors && (loser_err || winner > loser + 10) {
        "high"
    } else if winner > loser {
        "medium"
    } else {
        "low"
    };
    Ok(Decoded {
        replacement_count: if had_errors {
            count_replacements(&text)
        } else {
            0
        },
        text,
        encoding: encoding.into(),
        confidence: confidence.into(),
        source: "sniffed".into(),
    })
}

fn strip_bom<'a>(bytes: &'a [u8], encoding: &str) -> &'a [u8] {
    match encoding {
        "utf-8" if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) => &bytes[3..],
        "utf-16le" if bytes.starts_with(&[0xFF, 0xFE]) => &bytes[2..],
        "utf-16be" if bytes.starts_with(&[0xFE, 0xFF]) => &bytes[2..],
        _ => bytes,
    }
}

/// Register encoding findings shared by csv/txt/json packers.
pub fn register(ctx: &mut crate::core::Ctx, d: &Decoded) {
    use crate::core::Sev;
    use crate::json::Json;
    ctx.detail("encoding", Json::s(&d.encoding));
    ctx.detail("encoding_confidence", Json::s(&d.confidence));
    ctx.detail("encoding_source", Json::s(&d.source));
    if d.confidence == "low" {
        ctx.check(
            "ING-TEXT-ENCODING-UNCERTAIN",
            Sev::High,
            1,
            vec![],
            "encoding guess has low confidence; re-run with --encoding to be sure",
        );
    }
    if d.replacement_count > 0 {
        ctx.check(
            "ING-TEXT-DECODE-LOSS",
            Sev::High,
            d.replacement_count,
            vec![],
            "undecodable byte sequences became U+FFFD replacement characters",
        );
        ctx.loss(
            "decode_loss",
            &format!(
                "{} replacement character(s) from undecodable bytes",
                d.replacement_count
            ),
            Some("--encoding <correct encoding>"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gbk_sniffed() {
        let (bytes, _, _) = encoding_rs::GBK.encode("订单号,金额\n一二三,四五六\n");
        let d = decode(&bytes, None).unwrap();
        assert_eq!(d.encoding, "gb18030");
        assert!(d.text.contains("订单号"));
        assert_eq!(d.replacement_count, 0);
    }
    #[test]
    fn utf8_and_bom() {
        let d = decode("héllo 世界".as_bytes(), None).unwrap();
        assert_eq!(d.encoding, "utf-8");
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("abc".as_bytes());
        let d = decode(&bom, None).unwrap();
        assert_eq!(d.text, "abc");
        assert_eq!(d.source, "bom");
    }
    #[test]
    fn forced() {
        let (bytes, _, _) = encoding_rs::GBK.encode("中文");
        let d = decode(&bytes, Some("gbk")).unwrap();
        assert_eq!(d.text, "中文");
        assert_eq!(d.source, "forced");
        assert!(decode(b"x", Some("nope-encoding")).is_err());
    }
}
