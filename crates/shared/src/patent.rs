//! 特許の請求項を読み解くための構造化: 請求項の区切り・従属関係・構成要件への分解と、特許の番号。
//!
//! 文章の形だけで決める（LLM は使わない）。権利の範囲を判断するものではない。

use serde::{Deserialize, Serialize};

/// 1 件の特許で扱う請求項の数の上限
pub const MAX_CLAIMS: usize = 300;

/// 請求項 1 つ。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Claim {
    pub number: u32,
    pub text: String,
    /// 引用している請求項（空なら独立請求項）
    pub refers: Vec<u32>,
    /// 構成要件（A・B・C…）
    pub elements: Vec<String>,
}

impl Claim {
    pub fn independent(&self) -> bool {
        self.refers.is_empty()
    }
}

/// `POST /api/claim`（SSE）の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaimRequest {
    pub number: u32,
    pub text: String,
    /// 引用している請求項の文（読むときの前提）
    #[serde(default)]
    pub parent: String,
}

fn half_width(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '\u{3000}' => ' ',
            c => c,
        })
        .collect()
}

/// 特許の本文から請求項を取り出す。見つからなければ空。
pub fn parse_claims(text: &str) -> Vec<Claim> {
    let mut text = half_width(text);
    // OCR の公報には、句読点の前に空白が入ったもの（「1 .」「is :」）がある
    for m in ['.', ',', ';', ':'] {
        text = text.replace(&format!(" {m}"), &m.to_string());
    }
    let mut claims = parse_japanese(&text);
    if claims.is_empty() {
        claims = parse_english(&text);
    }
    claims.truncate(MAX_CLAIMS);
    claims
}

fn claim(number: u32, body: &str, japanese: bool) -> Claim {
    let text = crate::normalize_whitespace(body);
    let refers = if japanese {
        refers_japanese(&text)
    } else {
        refers_english(&text)
    };
    Claim {
        number,
        // 自分より後ろの請求項は引用できない（本文中の別の番号を拾ったもの）
        refers: refers.into_iter().filter(|n| *n < number).collect(),
        elements: split_elements(&text),
        text,
    }
}

/// 「【請求項１】…【請求項２】…」。最後の請求項は次の【見出し】まで。
fn parse_japanese(text: &str) -> Vec<Claim> {
    const MARK: &str = "【請求項";
    let mut out: Vec<Claim> = Vec::new();
    for (i, _) in text.match_indices(MARK) {
        let rest = &text[i + MARK.len()..];
        let Some((num, body)) = rest.split_once('】') else {
            continue;
        };
        let Ok(number) = num.trim().parse::<u32>() else {
            continue;
        };
        let body = body.split('【').next().unwrap_or("");
        // 公報では、訂正などで同じ番号がもう一度出ることがある。最初のものを使う
        if !body.trim().is_empty() && !out.iter().any(|c| c.number == number) {
            out.push(claim(number, body, true));
        }
    }
    out
}

/// 「請求項1に記載の」「請求項1または2」「請求項1から3のいずれか」。
fn refers_japanese(text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for (i, m) in text.match_indices("請求項") {
        let rest = &text[i + m.len()..];
        // 「記載」「いずれか」などの前までにある番号
        let end = rest
            .find(['の', 'に', '記', '、', '。', '項'])
            .unwrap_or(rest.len());
        push_range(
            &rest[..end],
            &["から", "乃至", "ないし", "~", "〜", "～", "-"],
            &mut out,
        );
    }
    out
}

/// 番号の並び（範囲なら間も入れる）を足す。
fn push_range(s: &str, range_marks: &[&str], out: &mut Vec<u32>) {
    let nums: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect();
    let push = |n: u32, out: &mut Vec<u32>| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    match nums.as_slice() {
        [a, b] if range_marks.iter().any(|m| s.contains(m)) && a < b && b - a < 100 => {
            (*a..=*b).for_each(|n| push(n, out));
        }
        _ => nums.into_iter().for_each(|n| push(n, out)),
    }
}

/// 「What is claimed is: 1. A method …; 2. The method of claim 1 …」。
fn parse_english(text: &str) -> Vec<Claim> {
    let lower = text.to_ascii_lowercase();
    let start = [
        "what is claimed is",
        "what is claimed",
        "we claim",
        "i claim",
        "the invention claimed is",
        "claims:",
        "\nclaims\n",
    ]
    .iter()
    .filter_map(|m| lower.rfind(m).map(|i| i + m.len()))
    .max();
    let Some(start) = start else {
        return Vec::new();
    };
    let body = &text[start..];
    let mut marks: Vec<(u32, usize, usize)> = Vec::new();
    let mut want = 1;
    let mut from = 0;
    // 「1.」「2.」…を番号の順に探す（文の途中の数は、順番が合わないので拾わない）
    while let Some((at, end)) = find_number(&body[from..], want) {
        marks.push((want, from + at, from + end));
        from += end;
        want += 1;
    }
    marks
        .iter()
        .enumerate()
        .map(|(i, (n, _, s))| {
            let end = marks.get(i + 1).map_or(body.len(), |m| m.1);
            let text = &body[*s..end];
            // 最後の請求項は、文が終わる所まで（後ろの図の説明などを入れない）
            let text = if i + 1 == marks.len() {
                text.split_once(".\n").map_or(text, |(a, _)| a)
            } else {
                text
            };
            claim(*n, text, false)
        })
        .collect()
}

/// `n.` の後ろに大文字で始まる語が続く所（始まり・本文の始まり）。
fn find_number(s: &str, n: u32) -> Option<(usize, usize)> {
    let mark = format!("{n}.");
    s.match_indices(&mark).find_map(|(i, m)| {
        let before = s[..i].chars().next_back();
        let rest = &s[i + m.len()..];
        let body = rest.trim_start();
        let ok = before.is_none_or(char::is_whitespace)
            && rest.starts_with(char::is_whitespace)
            && body.starts_with(|c: char| c.is_ascii_uppercase());
        ok.then(|| (i, i + m.len()))
    })
}

fn refers_english(text: &str) -> Vec<u32> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    for (i, _) in lower.match_indices("claim") {
        let rest = lower[i + 5..].trim_start_matches('s').trim_start();
        let end = rest
            .char_indices()
            .find(|(j, c)| {
                !(c.is_ascii_digit()
                    || c.is_whitespace()
                    || matches!(c, '-' | ',' | '–')
                    || ["to", "or", "and"].iter().any(|w| {
                        rest[*j..].starts_with(w) || (*j > 0 && rest[j - 1..].starts_with(w))
                    }))
            })
            .map_or(rest.len(), |(j, _)| j);
        push_range(&rest[..end], &["to", "-", "–"], &mut out);
    }
    out
}

/// 構成要件に分ける。英語は「;」と前置きの「:」、日本語は「と、」「、」で終わる節で分ける。
pub fn split_elements(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    if text.contains(';') || text.contains('；') {
        let (head, rest) = match text.split_once([':', '：']) {
            Some((h, r)) => (Some(h), r),
            None => (None, text),
        };
        parts.extend(head.map(str::to_string));
        parts.extend(rest.split([';', '；']).map(str::to_string));
    } else {
        let mut cur = String::new();
        let mut prev = ' ';
        for c in text.chars() {
            cur.push(c);
            // 「…部と、」「…し、」「…であって、」の区切り
            if c == '、' && matches!(prev, 'と' | 'し' | 'て' | 'り' | 'き') {
                parts.push(std::mem::take(&mut cur));
            }
            prev = c;
        }
        parts.push(cur);
    }
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        let p = p.trim().trim_start_matches("and ").trim();
        if p.is_empty() {
            continue;
        }
        // 短すぎるものは前とまとめる
        match out.last_mut() {
            Some(last) if p.chars().count() < 4 => {
                last.push(' ');
                last.push_str(p);
            }
            _ => out.push(p.to_string()),
        }
    }
    out
}

/// 構成要件の記号（A, B, …, Z, AA, …）。
pub fn element_label(i: usize) -> String {
    let letter = |n: usize| char::from(b'A' + (n % 26) as u8);
    if i < 26 {
        letter(i).to_string()
    } else {
        format!("{}{}", letter(i / 26 - 1), letter(i))
    }
}

/// 特許・公開の番号（例: `US10123456B2`・`JP2020123456A`・`WO2020/123456`・`特開2020-123456`）を
/// Google Patents の番号にそろえる。番号でなければ None。
pub fn patent_number(input: &str) -> Option<String> {
    let s = half_width(input.trim());
    let digits = |t: &str| -> String { t.chars().filter(char::is_ascii_digit).collect() };
    for (prefix, kind) in [
        ("特開", "A"),
        ("特表", "A"),
        ("特許第", "B2"),
        ("特許", "B2"),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let rest = rest.trim().trim_end_matches('号');
            let ok = rest
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ' '));
            let d = digits(rest);
            return (ok && (6..=11).contains(&d.len())).then(|| format!("JP{d}{kind}"));
        }
    }
    let up: String = s
        .to_ascii_uppercase()
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '/' | ','))
        .collect();
    let country = up.get(..2)?;
    if ![
        "US", "JP", "WO", "EP", "CN", "KR", "DE", "GB", "FR", "TW", "CA",
    ]
    .contains(&country)
    {
        return None;
    }
    let rest = &up[2..];
    let n = rest.chars().take_while(char::is_ascii_digit).count();
    let kind = &rest[n..];
    let ok = (6..=13).contains(&n)
        && kind.len() <= 2
        && (kind.is_empty() || kind.starts_with(|c: char| c.is_ascii_uppercase()))
        && kind.chars().skip(1).all(|c| c.is_ascii_digit());
    ok.then_some(up)
}

/// 番号のページ（Google Patents）。
pub fn patent_url(number: &str) -> String {
    format!("https://patents.google.com/patent/{number}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_japanese_claims() {
        let t = "【特許請求の範囲】【請求項１】正極と、負極と、前記正極と負極の間に配置された固体電解質層と、を備える全固体電池。\
                 【請求項２】前記固体電解質層が硫化物を含む、請求項１に記載の全固体電池。\
                 【請求項３】請求項１または２に記載の電池を備える車両。\
                 【請求項４】請求項１から３のいずれか１項に記載の電池。【発明の詳細な説明】【０００１】本発明は";
        let c = parse_claims(t);
        assert_eq!(c.len(), 4);
        assert!(c[0].independent());
        assert_eq!(c[0].elements.len(), 4, "{:?}", c[0].elements);
        assert_eq!(c[1].refers, [1]);
        assert_eq!(c[2].refers, [1, 2]);
        assert_eq!(c[3].refers, [1, 2, 3]);
        assert!(!c[3].text.contains("本発明"));
    }

    #[test]
    fn parses_english_claims() {
        let t = "The method of claim 9 is prior art. What is claimed is:\n1. A method comprising: receiving 2.5 V input; heating the cell; and\nstoring data.\n\
                 2. The method of claim 1, wherein the cell is solid.\n3. The method of any of claims 1 to 2, further comprising cooling.\n* * * * *";
        let c = parse_claims(t);
        assert_eq!(c.len(), 3);
        assert!(c[0].independent());
        assert_eq!(
            c[0].elements,
            [
                "A method comprising",
                "receiving 2.5 V input",
                "heating the cell",
                "storing data."
            ]
        );
        assert_eq!(c[1].refers, [1]);
        assert_eq!(c[2].refers, [1, 2]);
        assert!(!c[2].text.contains('*'));
    }

    #[test]
    fn reads_ocr_spacing() {
        let c = parse_claims(
            "What is claimed is :\n1 . A system comprising : a cell ; and a frame .\n2 . The system of claim 1 , wherein x .",
        );
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].elements, ["A system comprising", "a cell", "a frame."]);
        assert_eq!(c[1].refers, [1]);
    }

    #[test]
    fn ordinary_papers_have_no_claims() {
        assert!(parse_claims("1. Introduction\nWe claim nothing special. 2. Method").len() <= 1);
        assert!(parse_claims("We propose a method. 1. Introduction").is_empty());
        assert!(parse_claims("").is_empty());
    }

    #[test]
    fn recognizes_patent_numbers() {
        for (s, want) in [
            ("US 10,123,456 B2", "US10123456B2"),
            ("特開２０２０-１２３４５６", "JP2020123456A"),
            ("特許第6123456号", "JP6123456B2"),
            ("WO2020/123456", "WO2020123456"),
            ("JP2020-123456A", "JP2020123456A"),
        ] {
            assert_eq!(patent_number(s).as_deref(), Some(want), "{s}");
        }
        for s in [
            "1706.03762",
            "US economy",
            "全固体電池",
            "JP",
            "10.1038/nature14539",
            "EPIC123456",
        ] {
            assert_eq!(patent_number(s), None, "{s}");
        }
        assert_eq!(
            (element_label(0), element_label(27)),
            ("A".into(), "AB".into())
        );
    }
}
