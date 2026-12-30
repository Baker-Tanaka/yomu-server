//! 本文を「場所つきの段落」に分けたもの。要点カード・ライブラリへの質問・全文の対訳・請求項の読み解きの土台。
//!
//! 画面が、HTML の論文は段落の番号（付箋と同じ）、PDF はページの番号を付けて取り出し、サーバーに渡す。
//! 答えには必ずこの場所を付け、押すと本文のその場所へ移れるようにする。

use crate::{ChatMessage, ChatRole};
use serde::{Deserialize, Serialize};

/// 1 段落の長さの目安（これより短いものは次とつなぎ、長いものは文の切れ目で分ける）
pub const MIN_PASSAGE_CHARS: usize = 300;
pub const MAX_PASSAGE_CHARS: usize = 1_000;
/// 1 つの文書の段落の数と、全体の文字数の上限
pub const MAX_PASSAGES: usize = 600;
pub const MAX_DOC_CHARS: usize = 600_000;
/// 質問の長さの上限（文字数）
pub const MAX_QUESTION_CHARS: usize = 500;

/// 場所つきの文章。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Passage {
    /// HTML は段落の番号（0 から）、PDF はページ（1 から）
    pub loc: u32,
    pub text: String,
}

/// 文の終わりか（次の文字が空白・改行・終わりのとき）。
fn is_sentence_end(c: char) -> bool {
    matches!(c, '.' | '?' | '!' | '。' | '．')
}

/// `max` 文字以内で、できるだけ文の切れ目で切った位置（バイト）。
fn split_at(text: &str, max: usize) -> usize {
    let mut last_end = None;
    let mut last_space = None;
    let mut hard = text.len();
    let mut chars = text.char_indices().peekable();
    let mut n = 0;
    while let Some((i, c)) = chars.next() {
        if n >= max {
            hard = i;
            break;
        }
        n += 1;
        let after = i + c.len_utf8();
        let next = chars.peek().map(|(_, c)| *c);
        if is_sentence_end(c) && (c == '。' || c == '．' || next.is_none_or(char::is_whitespace))
        {
            last_end = Some(after);
        } else if c.is_whitespace() {
            last_space = Some(after);
        }
    }
    if hard == text.len() {
        return hard;
    }
    last_end
        .filter(|e| *e > text.len().min(hard) / 3)
        .or(last_space)
        .unwrap_or(hard)
}

/// 参考文献の見出しか（ここから先は使わない）。
fn is_references_heading(s: &str) -> bool {
    let t: String = s
        .trim()
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ')
        .to_ascii_lowercase();
    matches!(
        t.as_str(),
        "references" | "bibliography" | "参考文献" | "引用文献" | "文献"
    )
}

/// 取り出した文章を、ちょうどよい長さの段落にそろえる。
/// 短いものは次とつなぎ（場所は最初のもの）、長いものは文の切れ目で分ける。参考文献から先は捨てる。
pub fn chunk(raw: &[Passage]) -> Vec<Passage> {
    let mut out: Vec<Passage> = Vec::new();
    let mut cur: Option<Passage> = None;
    let mut total = 0;
    for p in raw {
        if is_references_heading(&p.text) {
            break;
        }
        let mut rest = crate::normalize_whitespace(&p.text);
        while !rest.is_empty() {
            let have = cur.as_ref().map_or(0, |c| c.text.chars().count());
            let room = MAX_PASSAGE_CHARS.saturating_sub(have);
            // 残りが少なくて半端になるなら、いまの段落を閉じてから入れる
            if have >= MIN_PASSAGE_CHARS && rest.chars().count() > room {
                out.extend(cur.take());
                continue;
            }
            let at = split_at(&rest, room.max(1));
            let head = rest[..at].trim().to_string();
            let c = cur.get_or_insert(Passage {
                loc: p.loc,
                text: String::new(),
            });
            if !c.text.is_empty() {
                c.text.push(' ');
            }
            c.text.push_str(&head);
            total += head.chars().count();
            rest = rest[at..].trim_start().to_string();
            if !rest.is_empty() {
                out.extend(cur.take());
            }
            if out.len() >= MAX_PASSAGES || total >= MAX_DOC_CHARS {
                out.extend(cur.take());
                out.truncate(MAX_PASSAGES);
                return out;
            }
        }
        if cur
            .as_ref()
            .is_some_and(|c| c.text.chars().count() >= MIN_PASSAGE_CHARS)
        {
            out.extend(cur.take());
        }
    }
    out.extend(cur);
    out
}

/// 答えの中の数のうち、根拠の段落に無いもの（作られた数かもしれないので、画面で注意を出す）。
/// 1 桁の整数は、数え上げに使うので見ない。
pub fn unsupported_numbers(answer: &str, sources: &[&str]) -> Vec<String> {
    // 「450万」と「4.5 million」、「12」と「twelve」を同じ数として比べる
    let same = |s: &str| expand_units(&spelled_out(&s.replace([',', '，'], "")));
    let known: Vec<String> = sources.iter().flat_map(|s| numbers(&same(s))).collect();
    let mut out: Vec<String> = Vec::new();
    for n in numbers(&same(answer)) {
        if n.len() > 1 && !known.contains(&n) && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// 全角の数字を半角にし、英語の数詞（twelve・twenty-five）を数字にする。
fn spelled_out(s: &str) -> String {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let at = |list: &[&str], w: &str| list.iter().position(|x| x.eq_ignore_ascii_case(w));
    let half: Vec<char> = s
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '．' => '.',
            c => c,
        })
        .collect();
    let word = |from: usize| -> String {
        half[from.min(half.len())..]
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect()
    };
    let mut out = String::new();
    let mut i = 0;
    while i < half.len() {
        let w = word(i);
        if w.is_empty() {
            out.push(half[i]);
            i += 1;
            continue;
        }
        i += w.len();
        if let Some(n) = at(&ONES, &w) {
            out.push_str(&n.to_string());
        } else if let Some(t) = at(&TENS, &w) {
            let next = matches!(half.get(i), Some('-' | ' ')).then(|| word(i + 1));
            let one = next.and_then(|w| at(&ONES[..10], &w).map(|n| (n, w.len())));
            let (n, len) = one.filter(|(n, _)| *n > 0).unwrap_or((0, 0));
            out.push_str(&((t + 2) * 10 + n).to_string());
            i += if len > 0 { len + 1 } else { 0 };
        } else {
            out.push_str(&w);
        }
    }
    out
}

/// 「450万」「4.5 million」「12k」を同じ数の書き方にそろえる。
fn expand_units(s: &str) -> String {
    const UNITS: &[(&str, f64)] = &[
        ("thousand", 1e3),
        ("million", 1e6),
        ("billion", 1e9),
        ("万", 1e4),
        ("億", 1e8),
        ("兆", 1e12),
        ("k", 1e3),
        ("M", 1e6),
        ("B", 1e9),
    ];
    let chars: Vec<char> = s.replace([',', '，'], "").chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
            i += 1;
        }
        let number: String = chars[start..i].iter().collect();
        let rest: String = chars[i..].iter().take(10).collect();
        let tail = rest.trim_start();
        // 「4.5 Meters」のような語の頭は単位にしない
        let unit = UNITS.iter().find(|(u, _)| {
            tail.strip_prefix(u).is_some_and(|after| {
                !u.is_ascii() || !after.starts_with(|c: char| c.is_ascii_alphabetic())
            })
        });
        match (unit, number.trim_end_matches('.').parse::<f64>()) {
            (Some((u, scale)), Ok(v)) => {
                out.push_str(&format!("{}", (v * scale).round()));
                i += rest.chars().count() - tail.chars().count() + u.chars().count();
            }
            _ => out.push_str(&number),
        }
    }
    out
}

/// 文字列の中の数（小数点を含む）。全角は半角にして比べる。
fn numbers(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars().chain([' ']) {
        let c = match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '．' => '.',
            c => c,
        };
        if c.is_ascii_digit() || (c == '.' && !cur.is_empty() && !cur.contains('.')) {
            cur.push(c);
        } else if !cur.is_empty() {
            let t = cur.trim_end_matches('.');
            out.push(t.to_string());
            cur.clear();
        }
    }
    out
}

/// `PUT /api/passages` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PassagesPut {
    pub key: String,
    pub title: String,
    pub passages: Vec<Passage>,
}

/// 文書の取り込みの状態。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexState {
    /// 取り込んだ段落の数（0 なら取り込んでいない）
    pub passages: usize,
    /// 質問に使えるようになった段落の数
    pub embedded: usize,
}

/// 本文の場所。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceRef {
    pub loc: u32,
    /// その段落の書き出し
    pub quote: String,
}

/// 要点カードの項目。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum CardField {
    Goal,
    Method,
    Result,
    Limit,
}

impl CardField {
    pub const ALL: [Self; 4] = [Self::Goal, Self::Method, Self::Result, Self::Limit];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Goal => "goal",
            Self::Method => "method",
            Self::Result => "result",
            Self::Limit => "limit",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Goal => "目的",
            Self::Method => "手法",
            Self::Result => "結果",
            Self::Limit => "限界",
        }
    }
}

/// 要点 1 つと、その根拠。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardPoint {
    pub text: String,
    pub sources: Vec<SourceRef>,
    /// 根拠の段落に見つからない数（確かめてほしいもの）
    #[serde(default)]
    pub unsupported: Vec<String>,
}

/// 項目 1 つ分の要点。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardEntry {
    pub field: CardField,
    pub points: Vec<CardPoint>,
}

/// `POST /api/card` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardRequest {
    pub key: String,
    pub field: CardField,
    #[serde(default)]
    pub regenerate: bool,
}

/// `GET /api/card?key=` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardResponse {
    pub index: IndexState,
    pub entries: Vec<CardEntry>,
}

/// `POST /api/ask` の body（SSE）。自分の論文・PDF の全体か、絞った範囲に質問する。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AskRequest {
    pub question: String,
    /// この文書だけに聞く（空なら全部）
    #[serde(default)]
    pub key: String,
    /// このタグが付いたものだけに聞く
    #[serde(default)]
    pub tag: String,
    /// これまでの会話（古い順）
    #[serde(default)]
    pub history: Vec<ChatMessage>,
}

/// 答えの根拠 1 つ（答えの中の [番号] と対応する）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AskSource {
    pub n: usize,
    pub key: String,
    pub title: String,
    pub loc: u32,
    pub quote: String,
}

/// `GET /api/ask` の応答: 質問に使える文書の数。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AskScope {
    pub docs: Vec<(String, String)>,
}

/// 場所の表示（PDF は「p. 3」、HTML は段落）。
pub fn loc_label(key: &str, loc: u32) -> String {
    if key.starts_with("pdf:") {
        format!("p. {loc}")
    } else {
        format!("段落 {}", loc + 1)
    }
}

/// 対訳の 1 段落。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslatedPassage {
    pub seq: usize,
    pub loc: u32,
    pub text: String,
    /// 訳（まだなら空）
    pub translation: String,
}

/// `GET /api/translation?key=` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslationResponse {
    pub items: Vec<TranslatedPassage>,
}

/// `POST /api/translation/block` の body: 画面で指した段落の文章を訳す。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlockRequest {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlockTranslation {
    pub translation: String,
}

/// `POST /api/translation` の body: 1 段落を訳す。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslateRequest {
    pub key: String,
    pub seq: usize,
}

/// `POST /api/figure`（SSE）の body: 図・表の画像を読み解く。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FigureRequest {
    /// この図についてのこれまでの会話（古い順）
    #[serde(default)]
    pub history: Vec<ChatMessage>,
    /// `data:image/png;base64,…` か `data:image/jpeg;base64,…`
    pub image: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub question: String,
}

/// 続きの質問で送り返す往復の数と、1 件の長さ
pub const MAX_HISTORY_TURNS: usize = 3;
pub const MAX_HISTORY_CHARS: usize = 1_200;

/// 会話のうち、LLM に送り返す分: 問いと答えがそろった新しい往復だけを、長さを切って。
pub fn recent_turns(history: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut pairs: Vec<[&ChatMessage; 2]> = Vec::new();
    for w in history.windows(2) {
        if w[0].role == ChatRole::User && w[1].role == ChatRole::Assistant {
            pairs.push([&w[0], &w[1]]);
        }
    }
    let skip = pairs.len().saturating_sub(MAX_HISTORY_TURNS);
    pairs
        .into_iter()
        .skip(skip)
        .flatten()
        .map(|m| ChatMessage {
            role: m.role,
            content: m.content.chars().take(MAX_HISTORY_CHARS).collect(),
        })
        .collect()
}

/// 訳を、文章と数式（`$…$`・`$$…$$`）に分ける。（数式か, 中身）
pub fn math_segments(text: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        let mark = if rest[start..].starts_with("$$") {
            "$$"
        } else {
            "$"
        };
        let body = &rest[start + mark.len()..];
        let found = body.find(mark).filter(|&end| {
            let inner = &body[..end];
            !inner.is_empty()
                && !inner.starts_with(char::is_whitespace)
                && !inner.ends_with(char::is_whitespace)
        });
        match found {
            Some(end) => {
                plain.push_str(&rest[..start]);
                if !plain.is_empty() {
                    out.push((false, std::mem::take(&mut plain)));
                }
                out.push((true, body[..end].to_string()));
                rest = &body[end + mark.len()..];
            }
            None => {
                plain.push_str(&rest[..start + mark.len()]);
                rest = body;
            }
        }
    }
    plain.push_str(rest);
    if !plain.is_empty() {
        out.push((false, plain));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(loc: u32, text: &str) -> Passage {
        Passage {
            loc,
            text: text.into(),
        }
    }

    #[test]
    fn joins_short_and_splits_long_passages_at_sentences() {
        let short = chunk(&[p(0, "Title"), p(1, "Abstract"), p(2, "We propose X.")]);
        assert_eq!(short, vec![p(0, "Title Abstract We propose X.")]);
        let long = "This is a sentence of forty characters. ".repeat(60);
        let out = chunk(&[p(3, &long)]);
        assert!(out.len() >= 3);
        for c in &out {
            assert_eq!(c.loc, 3);
            assert!(c.text.chars().count() <= MAX_PASSAGE_CHARS);
            assert!(c.text.ends_with('.'), "{}", c.text);
        }
        let joined: String = out
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, long.trim());
    }

    #[test]
    fn keeps_locations_and_drops_references() {
        let body = "a".repeat(400);
        let out = chunk(&[p(1, &body), p(2, &body), p(3, "7. References"), p(4, &body)]);
        assert_eq!(out.iter().map(|c| c.loc).collect::<Vec<_>>(), [1, 2]);
        // 空白も文の切れ目も無い長い文字列でも、止まらずに分ける
        let out = chunk(&[p(1, &"あ".repeat(5_000))]);
        assert_eq!(out.len(), 5);
    }

    #[test]
    fn finds_numbers_not_in_the_sources() {
        let src = ["Accuracy improved from 71.2% to 84.5% on 1,024 samples."];
        assert!(
            unsupported_numbers("精度は 71.2% から 84.5% に上がった（1024 件）", &src).is_empty()
        );
        assert_eq!(
            unsupported_numbers("精度は 90.1% で、3 つの利点がある", &src),
            ["90.1"]
        );
        assert!(unsupported_numbers("８４．５％", &src).is_empty());
    }

    #[test]
    fn only_the_last_complete_turns_are_sent_back() {
        use crate::{ChatMessage, ChatRole};
        let m = |role, content: &str| ChatMessage {
            role,
            content: content.into(),
        };
        let mut h = vec![m(ChatRole::Assistant, "先頭の半端")];
        for i in 0..5 {
            h.push(m(ChatRole::User, &format!("問{i}")));
            h.push(m(
                ChatRole::Assistant,
                &format!("答{i}{}", "長".repeat(3000)),
            ));
        }
        h.push(m(ChatRole::User, "答えの無い問い"));
        let got = recent_turns(&h);
        assert_eq!(got.len(), MAX_HISTORY_TURNS * 2);
        assert_eq!(
            (got[0].role, got[0].content.as_str()),
            (ChatRole::User, "問2")
        );
        assert!(
            got.iter()
                .all(|x| x.content.chars().count() <= MAX_HISTORY_CHARS)
        );
        assert!(recent_turns(&[]).is_empty());
    }

    #[test]
    fn formulas_in_a_translation_are_split_from_the_text() {
        let parts = math_segments(r"損失 $L = \sum_i x_i$ を最小化し、$$y$$ とする。$5 と書く");
        assert_eq!(
            parts,
            vec![
                (false, "損失 ".to_string()),
                (true, r"L = \sum_i x_i".into()),
                (false, " を最小化し、".into()),
                (true, "y".into()),
                (false, " とする。$5 と書く".into()),
            ]
        );
        assert_eq!(
            math_segments("数式なし"),
            vec![(false, "数式なし".to_string())]
        );
    }

    #[test]
    fn the_same_amount_written_differently_is_supported() {
        for (answer, source) in [
            (
                "対訳 450万文と 3600万文で学習",
                "about 4.5 million sentence pairs and 36M sentences",
            ),
            ("12 時間、8 GPU", "trained for twelve hours on eight GPUs"),
            ("25 層", "a stack of twenty-five layers"),
            ("1.2億件", "120 million samples"),
            ("13B のモデル", "13 billion parameters"),
        ] {
            assert!(
                unsupported_numbers(answer, &[source]).is_empty(),
                "{answer}: {:?}",
                unsupported_numbers(answer, &[source])
            );
        }
        assert_eq!(
            unsupported_numbers("460万文", &["4.5 million pairs"]).len(),
            1
        );
        assert_eq!(unsupported_numbers("14 時間", &["twelve hours"]), ["14"]);
        // 語の一部は数として読まない
        assert_eq!(
            unsupported_numbers("10 件", &["attention and often"]),
            ["10"]
        );
    }
}
