//! PDF のページの文字（Worker が取り出した [`TextGlyph`] の並び）から、選んだ文字・語・文脈を求める。
//!
//! 文字は PDF に書かれた順（ふつうは読む順。2 段組なら段ごと）に並んでいるので、選択は「始まりの文字から
//! 終わりの文字まで」の連続した範囲で表す（PDF.js の文字のレイヤーと同じ考え方）。
//! 空白は文字の間のすき間から補い、行末のハイフンで分かれた語はつなぐ。

use crate::pdf_render::TextGlyph;

/// 同じ行とみなす、文字の高さに対する縦のずれ
const SAME_LINE: f32 = 0.5;
/// 空白を補う、文字の高さに対する横のすき間
const SPACE_GAP: f32 = 0.15;
/// 点が文字の枠の外でも、この距離（文字の高さに対する割合）までは同じ行の文字に当てる
const LINE_REACH: f32 = 0.6;
/// 文脈（選択の前後の文）の上限（文字数）
pub const MAX_CONTEXT_CHARS: usize = 2_000;
/// 文脈を探す範囲（選択の前後の文字の数）
const CONTEXT_WINDOW: usize = 1_500;

fn same_line(a: &TextGlyph, b: &TextGlyph) -> bool {
    let h = a.height().max(b.height()).max(0.1);
    (a.center_y() - b.center_y()).abs() < SAME_LINE * h
}

fn is_word_text(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '\'' | '’' | '-'))
}

/// 点 (x, y) にある文字。枠の中に無ければ、同じ高さの行で横にいちばん近い文字（行の外なら None）。
pub fn glyph_at(glyphs: &[TextGlyph], x: f32, y: f32) -> Option<usize> {
    if let Some(i) = glyphs.iter().position(|g| g.contains(x, y)) {
        return Some(i);
    }
    glyphs
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            let reach = LINE_REACH * g.height().max(1.0);
            y >= g.y0 - reach && y <= g.y1 + reach
        })
        .map(|(i, g)| (i, horizontal_distance(g, x)))
        .filter(|(i, d)| *d <= glyphs[*i].height().max(1.0) * 3.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// 点 (x, y) にいちばん近い文字（ドラッグで範囲を広げるとき。余白に出ても近い文字に付く）。
pub fn nearest_glyph(glyphs: &[TextGlyph], x: f32, y: f32) -> Option<usize> {
    glyph_at(glyphs, x, y).or_else(|| {
        glyphs
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let dy = if y < g.y0 {
                    g.y0 - y
                } else if y > g.y1 {
                    y - g.y1
                } else {
                    0.0
                };
                (i, dy * 4.0 + horizontal_distance(g, x))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    })
}

fn horizontal_distance(g: &TextGlyph, x: f32) -> f32 {
    if x < g.x0 {
        g.x0 - x
    } else if x > g.x1 {
        x - g.x1
    } else {
        0.0
    }
}

/// `i` の文字を含む語の範囲（両端を含む）。語の文字でなければその文字だけ。
pub fn word_range(glyphs: &[TextGlyph], i: usize) -> (usize, usize) {
    let joined = |a: usize, b: usize| {
        let (ga, gb) = (&glyphs[a], &glyphs[b]);
        same_line(ga, gb)
            && gb.x0 - ga.x1 <= SPACE_GAP * ga.height().max(gb.height())
            && is_word_text(ga.text.trim())
            && is_word_text(gb.text.trim())
    };
    if i >= glyphs.len() || !is_word_text(glyphs[i].text.trim()) {
        return (i, i);
    }
    let mut start = i;
    while start > 0 && joined(start - 1, start) {
        start -= 1;
    }
    let mut end = i;
    while end + 1 < glyphs.len() && joined(end, end + 1) {
        end += 1;
    }
    (start, end)
}

/// `start..=end` の文字をつないだ文字列と、各文字の始まりの位置（バイト）。
fn build(glyphs: &[TextGlyph], start: usize, end: usize) -> (String, Vec<usize>) {
    let mut out = String::new();
    let mut offsets = Vec::with_capacity(end.saturating_sub(start) + 1);
    let mut prev: Option<&TextGlyph> = None;
    for g in &glyphs[start..=end] {
        if let Some(p) = prev {
            if same_line(p, g) {
                if g.x0 - p.x1 > SPACE_GAP * p.height().max(g.height()) && !out.ends_with(' ') {
                    out.push(' ');
                }
            } else if out.ends_with('-')
                && g.text.chars().next().is_some_and(char::is_lowercase)
                && out.chars().rev().nth(1).is_some_and(char::is_alphabetic)
            {
                // 行末のハイフンで分かれた語をつなぐ（repre- / sentation → representation）
                out.pop();
            } else if !out.ends_with(' ') {
                out.push(' ');
            }
        }
        offsets.push(out.len());
        let text = g.text.replace(char::is_whitespace, " ");
        if text == " " && out.ends_with(' ') {
            // 空白の文字が続くときは 1 つにする
        } else {
            out.push_str(&text);
        }
        prev = Some(g);
    }
    (out, offsets)
}

/// `a` から `b` まで（順は問わない。両端を含む）の文字。前後の空白は落とす。
pub fn text_of(glyphs: &[TextGlyph], a: usize, b: usize) -> String {
    if glyphs.is_empty() {
        return String::new();
    }
    let (start, end) = (a.min(b), a.max(b).min(glyphs.len() - 1));
    if start > end {
        return String::new();
    }
    build(glyphs, start, end).0.trim().to_string()
}

/// 選んだ範囲の前後の文（文脈）。前の 1 文から、選択を含む文、後ろの 1 文まで（MAX_CONTEXT_CHARS まで）。
pub fn context_of(glyphs: &[TextGlyph], a: usize, b: usize) -> String {
    if glyphs.is_empty() {
        return String::new();
    }
    let (sa, sb) = (a.min(b), a.max(b).min(glyphs.len() - 1));
    let start = sa.saturating_sub(CONTEXT_WINDOW);
    let end = (sb + CONTEXT_WINDOW).min(glyphs.len() - 1);
    let (text, offsets) = build(glyphs, start, end);
    let sel_start = offsets[sa - start];
    let sel_end = offsets.get(sb - start + 1).copied().unwrap_or(text.len());
    // 選択の前の文の区切りを 2 つさかのぼる（前の 1 文を含める）
    let before = &text[..sel_start];
    let from = sentence_ends(before).into_iter().rev().nth(1).unwrap_or(0);
    // 選択の後ろの文の区切りを 2 つ進む（後ろの 1 文を含める）
    let after = &text[sel_end..];
    let to = sentence_ends(after)
        .get(1)
        .map_or(text.len(), |e| sel_end + e);
    let context = text[from..to].trim();
    clip_chars(context, MAX_CONTEXT_CHARS)
}

/// 文の終わり（". " などの直後）の位置（バイト）。
fn sentence_ends(s: &str) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut prev_end = false;
    for (i, c) in s.char_indices() {
        if prev_end && c == ' ' {
            ends.push(i + 1);
        }
        prev_end = matches!(c, '.' | '?' | '!' | '。' | '．');
    }
    ends
}

fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 行の文字を作る（文字の幅 5、語の間 3、行の高さ 10）。
    fn line(text: &str, y: f32, x: f32) -> Vec<TextGlyph> {
        let mut out = Vec::new();
        let mut cx = x;
        for c in text.chars() {
            if c == ' ' {
                cx += 3.0;
                continue;
            }
            out.push(TextGlyph {
                text: c.to_string(),
                x0: cx,
                y0: y,
                x1: cx + 5.0,
                y1: y + 10.0,
            });
            cx += 5.0;
        }
        out
    }

    fn page(lines: &[&str]) -> Vec<TextGlyph> {
        lines
            .iter()
            .enumerate()
            .flat_map(|(i, l)| line(l, 20.0 + 14.0 * i as f32, 10.0))
            .collect()
    }

    #[test]
    fn spaces_come_from_gaps() {
        let g = page(&["We propose a model"]);
        assert_eq!(text_of(&g, 0, g.len() - 1), "We propose a model");
        // 順が逆でも同じ
        assert_eq!(text_of(&g, g.len() - 1, 0), "We propose a model");
    }

    #[test]
    fn lines_are_joined_and_hyphens_removed() {
        let g = page(&["the repre-", "sentation is", "well-known"]);
        assert_eq!(
            text_of(&g, 0, g.len() - 1),
            "the representation is well-known"
        );
    }

    #[test]
    fn hyphen_before_capital_is_kept() {
        let g = page(&["Vision-", "Language"]);
        assert_eq!(text_of(&g, 0, g.len() - 1), "Vision- Language");
    }

    #[test]
    fn word_range_stops_at_gaps_and_punctuation() {
        let g = page(&["a state-of-the-art model, indeed"]);
        // "state-of-the-art" の中の文字から
        let i = 3;
        let (s, e) = word_range(&g, i);
        assert_eq!(text_of(&g, s, e), "state-of-the-art");
        // "model" の後ろのカンマは語に入れない
        let m = g.iter().position(|x| x.text == "m").unwrap();
        let (s, e) = word_range(&g, m);
        assert_eq!(text_of(&g, s, e), "model");
        let comma = g.iter().position(|x| x.text == ",").unwrap();
        assert_eq!(word_range(&g, comma), (comma, comma));
    }

    #[test]
    fn glyph_at_hits_inside_and_near_the_line() {
        let g = page(&["ab cd"]);
        assert_eq!(glyph_at(&g, 12.0, 25.0), Some(0));
        // 行の少し上でも、同じ行の文字に当たる
        assert_eq!(glyph_at(&g, 12.0, 17.0), Some(0));
        // 文字の間のすき間は近いほう
        assert_eq!(glyph_at(&g, 21.0, 25.0), Some(1));
        // 行から遠い所は無し
        assert_eq!(glyph_at(&g, 12.0, 80.0), None);
    }

    #[test]
    fn nearest_glyph_reaches_from_the_margin() {
        let g = page(&["first line", "second line"]);
        // 右の余白（2 行目の高さ）から
        let i = nearest_glyph(&g, 500.0, 40.0).unwrap();
        assert_eq!(g[i].text, "e");
        assert!(g[i].y0 > 30.0);
        assert!(nearest_glyph(&[], 0.0, 0.0).is_none());
    }

    #[test]
    fn context_takes_neighbor_sentences() {
        let g = page(&["One. Two is here. We select this word now. Four follows. Five."]);
        let w = g
            .windows(4)
            .position(|q| q.iter().map(|x| x.text.as_str()).collect::<String>() == "word")
            .unwrap();
        let (s, e) = word_range(&g, w);
        assert_eq!(text_of(&g, s, e), "word");
        assert_eq!(
            context_of(&g, s, e),
            "Two is here. We select this word now. Four follows."
        );
    }

    #[test]
    fn context_is_clipped_and_safe_at_edges() {
        let g = page(&["Only one sentence without end"]);
        assert_eq!(context_of(&g, 0, 3), "Only one sentence without end");
        assert_eq!(context_of(&[], 0, 0), "");
        assert_eq!(text_of(&[], 0, 0), "");
    }
}
