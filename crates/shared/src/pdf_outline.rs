//! PDF の目次と残りの読書時間（#91）。HTML の論文と同じように、PDF にも章・節の一覧と残り時間を出す。
//!
//! - 目次: 各ページの文字から見出しらしい行（「1 Introduction」「2.1 Method」「III. RESULTS」や
//!   「Abstract」「References」など）を拾い、番号が順に進むものだけを残す（表の行や本文の番号を拾わないように）
//! - 残り時間: ページごとの語数を数え、読んでいる位置までの語数を HTML と同じペースの計算（`reading`）に渡す
//!
//! PDF のしおり（アウトライン）は使わない（無い PDF が多く、行き先の解決がまちまちなため）。

use serde::{Deserialize, Serialize};

use crate::pdf_render::TextGlyph;
use crate::pdf_text::{same_line, text_of};

/// 目次の上限（項目の数）
pub const MAX_OUTLINE_ENTRIES: usize = 200;
/// 目次と語数を数えるページの上限（それより後ろは数えない）
pub const MAX_OUTLINE_PAGES: usize = 400;

/// 目次の 1 項目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutlineEntry {
    pub title: String,
    /// 1 = 章、2 = 節、3 = それより下
    pub level: u8,
    /// ページ（1 から）
    pub page: u32,
    /// ページの中の位置（点。上から）
    pub y: f32,
    /// 見出しの左端（点。2 段組で、どちらの段かを分ける）
    #[serde(default)]
    pub x: f32,
}

/// 1 ページから拾った見出しの候補。
#[derive(Debug, Clone, PartialEq)]
pub struct HeadingCandidate {
    pub title: String,
    /// 番号（「2.1」なら [2, 1]、「III」なら [3]）。番号の無い決まった見出しは空
    pub number: Vec<u32>,
    pub x: f32,
    pub y: f32,
}

/// 1 ページの語数（英数字を含むまとまりの数）。
pub fn page_words(glyphs: &[TextGlyph]) -> u32 {
    if glyphs.is_empty() {
        return 0;
    }
    let text = text_of(glyphs, 0, glyphs.len() - 1);
    let n = text
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// 見出しの行の上限（文字数）と、番号のあとの語数の上限
const MAX_HEADING_CHARS: usize = 80;
const MAX_HEADING_WORDS: usize = 10;
/// 本文の文字の高さに対して、これより小さい行は見出しにしない（脚注・図の中の文字）
const MIN_HEADING_HEIGHT: f32 = 0.9;
/// 章の番号の上限
const MAX_CHAPTER: u32 = 30;
/// 番号の無い、決まった見出し（小文字で比べる）
const NAMED_HEADINGS: &[&str] = &[
    "abstract",
    "introduction",
    "related work",
    "related works",
    "background",
    "method",
    "methods",
    "conclusion",
    "conclusions",
    "discussion",
    "references",
    "bibliography",
    "acknowledgment",
    "acknowledgments",
    "acknowledgement",
    "acknowledgements",
    "appendix",
];
const ROMAN: &[&str] = &[
    "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII",
];

/// 1 ページの見出しの候補（上から順）。
pub fn page_headings(glyphs: &[TextGlyph]) -> Vec<HeadingCandidate> {
    let Some(body) = median(glyphs.iter().map(TextGlyph::height)) else {
        return Vec::new();
    };
    lines(glyphs)
        .into_iter()
        .filter_map(|(a, b)| {
            let height = median(glyphs[a..=b].iter().map(TextGlyph::height))?;
            if height < body * MIN_HEADING_HEIGHT {
                return None;
            }
            let title = text_of(glyphs, a, b);
            let number = heading_number(&title)?;
            Some(HeadingCandidate {
                title,
                number,
                x: glyphs[a].x0,
                y: glyphs[a..=b].iter().map(|g| g.y0).fold(f32::MAX, f32::min),
            })
        })
        .collect()
}

/// 文字の並びを行（始まり・終わりの番号）に分ける。
fn lines(glyphs: &[TextGlyph]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for i in 0..glyphs.len() {
        match out.last_mut() {
            Some((_, end)) if same_line(&glyphs[*end], &glyphs[i]) => *end = i,
            _ => out.push((i, i)),
        }
    }
    out
}

fn median(values: impl Iterator<Item = f32>) -> Option<f32> {
    let mut v: Vec<f32> = values.filter(|h| h.is_finite() && *h > 0.0).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    Some(v[v.len() / 2])
}

/// 見出しらしい行なら、その番号（決まった見出しなら空）。
fn heading_number(line: &str) -> Option<Vec<u32>> {
    let n = line.chars().count();
    if !(2..=MAX_HEADING_CHARS).contains(&n) {
        return None;
    }
    let named = line.trim_end_matches(':').to_lowercase();
    if NAMED_HEADINGS.contains(&named.as_str()) {
        return Some(Vec::new());
    }
    let (head, rest) = line.split_once(' ')?;
    let rest = rest.trim();
    let starts_upper = rest.chars().next().is_some_and(char::is_uppercase);
    let words = rest.split_whitespace().count();
    if !starts_upper || words > MAX_HEADING_WORDS || rest.ends_with(['.', ',', ';']) {
        return None;
    }
    let head = head.strip_suffix('.').unwrap_or(head);
    if let Some(r) = ROMAN.iter().position(|r| *r == head) {
        return Some(vec![r as u32 + 1]);
    }
    let number: Vec<u32> = head
        .split('.')
        .map(|p| {
            (!p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    let first = *number.first()?;
    ((1..=MAX_CHAPTER).contains(&first) && number.len() <= 3).then_some(number)
}

/// 全ページの候補から目次を作る。章の番号は 1 つずつ進むもの、節はその章の中のものだけを残す。
pub fn build_outline(pages: &[(u32, Vec<HeadingCandidate>)]) -> Vec<OutlineEntry> {
    let mut out = Vec::new();
    let mut chapter = 0u32;
    let mut named_seen: Vec<String> = Vec::new();
    for (page, cands) in pages {
        for c in cands {
            let level = match c.number.as_slice() {
                [] => {
                    let key = c.title.trim_end_matches(':').to_lowercase();
                    if named_seen.contains(&key) {
                        continue;
                    }
                    named_seen.push(key);
                    1
                }
                [n] if *n == chapter + 1 => {
                    chapter = *n;
                    1
                }
                [n, rest @ ..] if *n == chapter && chapter > 0 && !rest.is_empty() => {
                    (rest.len() + 1).min(3) as u8
                }
                _ => continue,
            };
            out.push(OutlineEntry {
                title: c.title.clone(),
                level,
                page: *page,
                x: c.x,
                y: c.y,
            });
            if out.len() >= MAX_OUTLINE_ENTRIES {
                return out;
            }
        }
    }
    out
}

/// `page`（0 から）の `frac`（0〜1。ページのどこまで読んだか）までに読んだ語数。
pub fn words_read(words: &[u32], page: usize, frac: f32) -> u32 {
    let page = page.min(words.len());
    let before: u32 = words[..page].iter().sum();
    let part = words.get(page).map_or(0, |&w| {
        let f = if frac.is_finite() {
            frac.clamp(0.0, 1.0)
        } else {
            0.0
        };
        (w as f32 * f).round() as u32
    });
    before + part
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` を高さ `h` の 1 行として、左端 `x`・上端 `y` から並べた文字（空白は文字にせずすき間にする）。
    fn line(text: &str, x: f32, y: f32, h: f32) -> Vec<TextGlyph> {
        let w = h * 0.5;
        let mut out = Vec::new();
        let mut cx = x;
        for c in text.chars() {
            if c == ' ' {
                cx += w;
                continue;
            }
            out.push(TextGlyph {
                text: c.to_string(),
                x0: cx,
                y0: y,
                x1: cx + w,
                y1: y + h,
            });
            cx += w;
        }
        out
    }

    fn page(lines: &[(&str, f32)]) -> Vec<TextGlyph> {
        lines
            .iter()
            .enumerate()
            .flat_map(|(i, (t, h))| line(t, 50.0, 50.0 + i as f32 * 20.0, *h))
            .collect()
    }

    #[test]
    fn counts_words_with_letters_or_digits() {
        let g = page(&[("Deep learning is fun.", 10.0), ("- 42 (a) , .", 10.0)]);
        // Deep・learning・is・fun.・42・(a)（記号だけのまとまりは数えない）
        assert_eq!(page_words(&g), 6);
        assert_eq!(page_words(&[]), 0);
    }

    #[test]
    fn finds_numbered_and_named_headings() {
        let g = page(&[
            ("Abstract", 12.0),
            ("We study robots that walk on many surfaces.", 10.0),
            ("1 Introduction", 12.0),
            (
                "Legged robots are useful in many places and they walk.",
                10.0,
            ),
            ("2.1 Policy Learning", 11.0),
            ("III. EXPERIMENTS", 11.0),
        ]);
        let h = page_headings(&g);
        let titles: Vec<(&str, &[u32])> = h
            .iter()
            .map(|c| (c.title.as_str(), c.number.as_slice()))
            .collect();
        assert_eq!(
            titles,
            vec![
                ("Abstract", &[][..]),
                ("1 Introduction", &[1][..]),
                ("2.1 Policy Learning", &[2, 1][..]),
                ("III. EXPERIMENTS", &[3][..]),
            ]
        );
        assert!(h[0].y < h[1].y);
    }

    #[test]
    fn ignores_sentences_long_lines_and_small_print() {
        let g = page(&[
            ("Body text is set at this size in the paper.", 10.0),
            (
                "2 The results show that the method works well in practice.",
                10.0,
            ),
            ("3 Results.", 10.0),
            ("1 Footnote", 6.0),
            ("12345", 10.0),
        ]);
        assert!(page_headings(&g).is_empty(), "{:?}", page_headings(&g));
    }

    fn cand(title: &str, number: &[u32]) -> HeadingCandidate {
        HeadingCandidate {
            title: title.into(),
            number: number.to_vec(),
            x: 0.0,
            y: 0.0,
        }
    }

    #[test]
    fn outline_keeps_numbers_that_advance_in_order() {
        let pages = vec![
            (1, vec![cand("Abstract", &[]), cand("1 Introduction", &[1])]),
            (
                2,
                vec![cand("1.1 Scope", &[1, 1]), cand("3 Table row", &[3])],
            ),
            (3, vec![cand("2 Method", &[2]), cand("5.2 Stray", &[5, 2])]),
            (
                4,
                vec![cand("2.1 Policy", &[2, 1]), cand("References", &[])],
            ),
        ];
        let o = build_outline(&pages);
        let got: Vec<(&str, u8, u32)> = o
            .iter()
            .map(|e| (e.title.as_str(), e.level, e.page))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Abstract", 1, 1),
                ("1 Introduction", 1, 1),
                ("1.1 Scope", 2, 2),
                ("2 Method", 1, 3),
                ("2.1 Policy", 2, 4),
                ("References", 1, 4),
            ]
        );
    }

    #[test]
    fn outline_skips_repeated_named_headings_and_is_capped() {
        let pages = vec![
            (1, vec![cand("Abstract", &[])]),
            (2, vec![cand("Abstract", &[])]),
        ];
        assert_eq!(build_outline(&pages).len(), 1);
        let many: Vec<(u32, Vec<HeadingCandidate>)> = (1..=(MAX_OUTLINE_ENTRIES as u32 + 10))
            .map(|n| (n, vec![cand(&format!("{n} S"), &[n])]))
            .collect();
        assert_eq!(build_outline(&many).len(), MAX_OUTLINE_ENTRIES);
    }

    #[test]
    fn words_read_adds_pages_before_and_part_of_the_current_one() {
        let words = [100, 200, 300];
        assert_eq!(words_read(&words, 0, 0.0), 0);
        assert_eq!(words_read(&words, 1, 0.5), 200);
        assert_eq!(words_read(&words, 2, 1.0), 600);
        // 範囲の外は丸める
        assert_eq!(words_read(&words, 9, 0.5), 600);
        assert_eq!(words_read(&words, 1, -1.0), 100);
    }
}
