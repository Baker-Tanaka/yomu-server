//! PDF の文字の並びから、1 つの段落を取り出す（スマホで段落だけを大きく組み直して見せる。docs/pdf-reading-design.md の 8）。
//!
//! 行間・字下げ・行の終わり・文字の大きさの変わり目で段落を区切る。数式の多い行は組み直すと崩れるので、絵で見せる。

use crate::pdf_render::{ImageBox, TextGlyph};
use crate::pdf_text::text_of;

/// 段落の中の 1 つのまとまり。
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// 組み直す文
    Text(String),
    /// ページの絵のまま見せる範囲（点）
    Image(ImageBox),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub parts: Vec<Part>,
    /// 解説に渡す文（数式の行も文字のまま入れる）
    pub text: String,
    pub area: ImageBox,
    /// 本文の文字の高さ（点）
    pub height: f32,
}

/// 行をつなげる横のすき間・同じ行とみなす縦の重なり（文字の高さに対する割合）
const JOIN_GAP: f32 = 1.5;
const SAME_ROW: f32 = 0.5;
/// 次の行までの送りが、ふつうの行間のこの倍を超えたら別の段落
const LINE_STEP: f32 = 1.45;
/// 字下げ・行の終わりの短さとみなす幅（文字の高さに対する割合）
const INDENT: f32 = 0.8;
const SHORT_END: f32 = 2.0;
/// 同じ段落とみなす文字の高さの違い
const HEIGHT_RATIO: f32 = 1.25;
/// 同じ文字を二重に書いたとみなすずれ（文字の幅に対する割合）
const DOUBLED: f32 = 0.35;
/// 上の行がこれより右から始まっていたら（式の番号など）、続きとみなさない（文字の高さに対する割合）
const MAX_FIRST_INDENT: f32 = 4.0;
/// 語になっている文字がこの割合より少ない行は、数式とみなす
const WORDY: f32 = 0.55;
/// 段落の長さの上限（行の数）
const MAX_LINES: usize = 80;

/// 1 行。PDF に書かれた順はページの見た目の順とは限らないので、位置で組み立てる。
#[derive(Debug, Clone)]
struct Line {
    /// 文字の範囲（左から順。行の途中で書かれた順が飛ぶことがある）
    runs: Vec<(usize, usize)>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    /// 文字の高さの中央値
    h: f32,
    /// ベースラインの代わりに使う、文字の下端の中央値
    base: f32,
}

impl Line {
    fn contains(&self, i: usize) -> bool {
        self.runs.iter().any(|(a, b)| (*a..=*b).contains(&i))
    }

    fn overlaps(&self, o: &Line) -> bool {
        self.x1.min(o.x1) > self.x0.max(o.x0)
    }

    fn glyphs<'a>(&'a self, all: &'a [TextGlyph]) -> impl Iterator<Item = &'a TextGlyph> {
        self.runs
            .iter()
            .flat_map(|(a, b)| &all[*a..=*b])
            .filter(|g| !g.text.trim().is_empty())
    }

    /// 同じ行として続いているか（添字・指数は同じ行に入れる）。
    fn joins(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
        let h = (y1 - y0).max(1.0);
        let overlap = self.y1.min(y1) - self.y0.max(y0);
        let gap = (x0 - self.x1).max(self.x0 - x1);
        overlap >= SAME_ROW * h.min(self.y1 - self.y0) && gap < JOIN_GAP * h.max(self.h)
    }

    fn grow(&mut self, o: &Line) {
        self.x0 = self.x0.min(o.x0);
        self.x1 = self.x1.max(o.x1);
        self.y0 = self.y0.min(o.y0);
        self.y1 = self.y1.max(o.y1);
    }
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// 書かれた順に続く文字の切れ端。
fn pieces(glyphs: &[TextGlyph]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for (i, g) in glyphs.iter().enumerate() {
        let ok = [g.x0, g.y0, g.x1, g.y1].iter().all(|v| v.is_finite());
        if !ok || g.text.trim().is_empty() {
            continue;
        }
        let new = Line {
            runs: vec![(i, i)],
            x0: g.x0,
            y0: g.y0,
            x1: g.x1,
            y1: g.y1,
            h: g.height().max(1.0),
            base: g.y1,
        };
        match out.last_mut() {
            Some(l) if l.joins(g.x0, g.y0, g.x1, g.y1) => {
                l.grow(&new);
                l.runs[0].1 = i;
            }
            _ => out.push(new),
        }
    }
    out
}

/// 文字を行にまとめ、上から順に返す。
fn lines(glyphs: &[TextGlyph]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut all = pieces(glyphs);
    for l in &mut all {
        l.h = median(l.glyphs(glyphs).map(TextGlyph::height).collect()).max(1.0);
        l.base = median(l.glyphs(glyphs).map(|g| g.y1).collect());
    }
    all.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    for piece in all {
        match out
            .iter_mut()
            .find(|l| l.joins(piece.x0, piece.y0, piece.x1, piece.y1))
        {
            Some(l) => {
                l.grow(&piece);
                l.runs.extend(piece.runs);
            }
            None => out.push(piece),
        }
    }
    for l in &mut out {
        l.h = median(l.glyphs(glyphs).map(TextGlyph::height).collect()).max(1.0);
        l.base = median(l.glyphs(glyphs).map(|g| g.y1).collect());
    }
    out.sort_by(|a, b| a.base.total_cmp(&b.base).then(a.x0.total_cmp(&b.x0)));
    out
}

/// 行の並びの文（空白を補い、行末のハイフンをつなぐ）。
fn text_of_lines(glyphs: &[TextGlyph], rows: &[&Line]) -> String {
    let mut ordered: Vec<TextGlyph> = Vec::new();
    for l in rows {
        let start = ordered.len();
        for g in l.glyphs(glyphs) {
            // 塊の境目の文字を、同じ場所に二重に書いている PDF がある
            let twice = ordered[start..].iter().any(|o| {
                o.text == g.text && (o.x0 - g.x0).abs() < DOUBLED * (g.x1 - g.x0).max(1.0)
            });
            if !twice {
                ordered.push(g.clone());
            }
        }
    }
    let text = text_of(&ordered, 0, ordered.len().saturating_sub(1));
    join_cjk(&text)
}

/// 日本語の行末・行頭の間に補われた空白を取る。
fn join_cjk(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            let side = |k: Option<usize>| k.and_then(|k| chars.get(k)).copied().is_some_and(is_cjk);
            !(**c == ' ' && side(i.checked_sub(1)) && side(Some(i + 1)))
        })
        .map(|(_, c)| *c)
        .collect()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3001..=0x30FF | 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

/// 語（3 文字以上のつづり・仮名・漢字）になっている文字の割合。
fn wordy(text: &str) -> f32 {
    let total = text.chars().filter(|c| !c.is_whitespace()).count();
    let words: usize = text
        .split(|c: char| !(c.is_ascii_alphabetic() || is_cjk(c) || c == '-' || c == '’'))
        .filter(|w| w.chars().count() >= 3 || w.chars().any(is_cjk) || is_short_word(w))
        .map(|w| w.chars().count())
        .sum();
    words as f32 / total.max(1) as f32
}

fn is_short_word(w: &str) -> bool {
    matches!(
        w.to_ascii_lowercase().as_str(),
        "a" | "an"
            | "as"
            | "at"
            | "be"
            | "by"
            | "do"
            | "he"
            | "if"
            | "in"
            | "is"
            | "it"
            | "no"
            | "of"
            | "on"
            | "or"
            | "so"
            | "to"
            | "up"
            | "us"
            | "we"
    )
}

/// 箇条書きの印で始まる行か（2 行目からは字下げされる）。
fn is_item(glyphs: &[TextGlyph], l: &Line) -> bool {
    let head: String = l.glyphs(glyphs).take(3).map(|g| g.text.as_str()).collect();
    let c: Vec<char> = head.chars().collect();
    match c.as_slice() {
        ['•' | '·' | '–' | '・' | '■' | '●' | '◦' | '*', ..] => true,
        // (1)・(a)
        ['(', x, ')', ..] => x.is_alphanumeric(),
        // 1.・1)（3.1 のような番号は見出し）
        [d, '.' | ')', next, ..] => d.is_ascii_digit() && !next.is_ascii_digit(),
        [d, e, '.' | ')'] => d.is_ascii_digit() && e.is_ascii_digit(),
        _ => false,
    }
}

/// 段落の行の、ふつうの送りと右端。
struct Setting {
    step: f32,
    right: f32,
}

/// 上の行 `p` と下の行 `n` が同じ段落か。
fn continues(glyphs: &[TextGlyph], p: &Line, n: &Line, s: &Setting) -> bool {
    let ratio = p.h.max(n.h) / p.h.min(n.h);
    let down = n.base - p.base;
    let indent = if is_item(glyphs, p) { 3.0 } else { INDENT };
    ratio <= HEIGHT_RATIO
        && p.overlaps(n)
        && down > 0.3 * p.h
        && down <= s.step * LINE_STEP
        // 前の行が短く終わっていれば、そこで段落が終わっている
        && p.x1 >= s.right - SHORT_END * p.h
        && p.x0 - n.x0 <= MAX_FIRST_INDENT * p.h
        // 次の行が字下げか、箇条書きの印で始まっていれば、新しい段落
        && n.x0 <= p.x0 + indent * n.h
        && !is_item(glyphs, n)
}

/// 文字 `i` を含む段落。
pub fn paragraph_at(glyphs: &[TextGlyph], i: usize) -> Option<Paragraph> {
    let all = lines(glyphs);
    let at = all.iter().position(|l| l.contains(i))?;
    build(glyphs, &rows_around(glyphs, &all, at))
}

fn rows_around<'a>(glyphs: &[TextGlyph], all: &'a [Line], at: usize) -> Vec<&'a Line> {
    let me = &all[at];
    // 同じ段の行だけを上から順に（余白の注や隣の段は入れない）
    let same: Vec<&Line> = all.iter().filter(|l| l.overlaps(me)).collect();
    let Some(at) = same.iter().position(|l| std::ptr::eq(*l, me)) else {
        return vec![me];
    };
    let setting = setting(&same, at);
    let (mut from, mut to) = (at, at);
    while from > 0
        && to - from < MAX_LINES
        && continues(glyphs, same[from - 1], same[from], &setting)
    {
        from -= 1;
    }
    while to + 1 < same.len()
        && to - from < MAX_LINES
        && continues(glyphs, same[to], same[to + 1], &setting)
    {
        to += 1;
    }
    same[from..=to].to_vec()
}

/// 近くの同じ大きさの行から、ふつうの行間と右端を求める。
fn setting(same: &[&Line], at: usize) -> Setting {
    let me = same[at];
    let near: Vec<&&Line> = same[at.saturating_sub(12)..(at + 13).min(same.len())]
        .iter()
        .filter(|l| l.h.max(me.h) / l.h.min(me.h) <= HEIGHT_RATIO)
        .collect();
    let mut steps: Vec<f32> = near
        .windows(2)
        .map(|w| w[1].base - w[0].base)
        .filter(|d| *d > 0.5 * me.h && *d < 3.0 * me.h)
        .collect();
    steps.sort_by(f32::total_cmp);
    Setting {
        // 小さい方から 1/3（段落の間の広い行間に引っ張られない）
        step: steps.get(steps.len() / 3).copied().unwrap_or(me.h * 1.4),
        right: near.iter().map(|l| l.x1).fold(me.x1, f32::max),
    }
}

fn build(glyphs: &[TextGlyph], rows: &[&Line]) -> Option<Paragraph> {
    let height = median(rows.iter().map(|l| l.h).collect());
    let mut parts: Vec<Part> = Vec::new();
    let mut run: Vec<&Line> = Vec::new();
    for l in rows {
        let tall = l.y1 - l.y0 > 2.0 * height;
        if !tall && wordy(&text_of_lines(glyphs, &[*l])) >= WORDY {
            run.push(l);
            continue;
        }
        if !run.is_empty() {
            parts.push(Part::Text(text_of_lines(glyphs, &run)));
            run.clear();
        }
        parts.push(Part::Image(ImageBox {
            x0: l.x0,
            y0: l.y0,
            x1: l.x1,
            y1: l.y1,
        }));
    }
    if !run.is_empty() {
        parts.push(Part::Text(text_of_lines(glyphs, &run)));
    }
    if parts.is_empty() {
        return None;
    }
    let area = rows.iter().fold(
        ImageBox {
            x0: f32::MAX,
            y0: f32::MAX,
            x1: 0.0,
            y1: 0.0,
        },
        |a, l| ImageBox {
            x0: a.x0.min(l.x0),
            y0: a.y0.min(l.y0),
            x1: a.x1.max(l.x1),
            y1: a.y1.max(l.y1),
        },
    );
    Some(Paragraph {
        parts,
        text: text_of_lines(glyphs, rows),
        area,
        height,
    })
}

/// 段落 `p` がページの終わりで切れていれば、次のページの続きの段落。
/// 文の途中で終わり、次のページの最初の本文の行が小文字で始まるときだけつなぐ（柱や見出しをつながない）。
pub fn continuation(p: &Paragraph, page: &[TextGlyph], next: &[TextGlyph]) -> Option<Paragraph> {
    let ended = p
        .text
        .trim_end()
        .chars()
        .next_back()
        .is_none_or(|c| matches!(c, '.' | '!' | '?' | ':' | '。' | '．'));
    let width = p.area.x1 - p.area.x0;
    let body = |l: &Line| {
        l.h.max(p.height) / l.h.min(p.height) <= HEIGHT_RATIO && l.x1 - l.x0 >= width * 0.6
    };
    let below = lines(page)
        .iter()
        .any(|l| body(l) && l.y0 > p.area.y1 && l.x0 < p.area.x1 && l.x1 > p.area.x0);
    if ended || below {
        return None;
    }
    let rows = lines(next);
    let first = rows.iter().find(|l| body(l))?;
    let head = first.runs.first()?.0;
    let starts_lower = next[head]
        .text
        .chars()
        .next()
        .is_some_and(char::is_lowercase);
    starts_lower.then(|| paragraph_at(next, head)).flatten()
}

/// `max` 文字までの、文の切れ目で終わる長さにする（切れ目が無ければそこで切る）。
pub fn clip_sentences(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    let end = head
        .char_indices()
        .rev()
        .find(|(i, c)| matches!(c, '。' | '．') || (*c == '.' && head[i + 1..].starts_with(' ')))
        .map(|(i, c)| i + c.len_utf8());
    match end {
        Some(end) => head[..end].to_string(),
        None => head,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 幅 5 の文字で 1 行を置く。
    fn put(out: &mut Vec<TextGlyph>, text: &str, x: f32, y: f32, h: f32) {
        for (i, c) in text.chars().enumerate() {
            if c == ' ' {
                continue;
            }
            let x0 = x + i as f32 * 5.0;
            out.push(TextGlyph {
                text: c.to_string(),
                x0,
                y0: y,
                x1: x0 + 5.0,
                y1: y + h,
            });
        }
    }

    fn at(glyphs: &[TextGlyph], y: f32) -> usize {
        glyphs.iter().position(|g| g.y0 == y).unwrap()
    }

    fn page() -> Vec<TextGlyph> {
        let mut g = Vec::new();
        put(&mut g, "7.5 Parameter initialization", 60.0, 60.0, 14.0);
        put(
            &mut g,
            "The first paragraph starts here and it con-",
            100.0,
            100.0,
            10.0,
        );
        put(
            &mut g,
            "tinues on the second line of this text here",
            100.0,
            112.0,
            10.0,
        );
        put(&mut g, "and then it ends.", 100.0, 124.0, 10.0);
        put(
            &mut g,
            "A new paragraph is indented like this one",
            115.0,
            136.0,
            10.0,
        );
        put(
            &mut g,
            "and has a second line that fills the column",
            100.0,
            148.0,
            10.0,
        );
        g
    }

    fn texts(p: &Paragraph) -> Vec<&str> {
        p.parts
            .iter()
            .map(|p| match p {
                Part::Text(t) => t.as_str(),
                Part::Image(_) => "[図]",
            })
            .collect()
    }

    #[test]
    fn a_paragraph_is_found_from_any_line_and_hyphens_are_joined() {
        let g = page();
        let want = "The first paragraph starts here and it continues on the second line of this text here and then it ends.";
        for y in [100.0, 112.0, 124.0] {
            let p = paragraph_at(&g, at(&g, y)).unwrap();
            assert_eq!(texts(&p), [want], "{y}");
            assert_eq!(p.text, want);
        }
    }

    #[test]
    fn an_indent_a_short_line_and_a_heading_end_the_paragraph() {
        let g = page();
        let p = paragraph_at(&g, at(&g, 148.0)).unwrap();
        assert!(p.text.starts_with("A new paragraph") && p.text.ends_with("the column"));
        let h = paragraph_at(&g, 0).unwrap();
        assert_eq!(h.text, "7.5 Parameter initialization");
    }

    #[test]
    fn a_line_of_symbols_is_shown_as_an_image() {
        let mut g = Vec::new();
        put(
            &mut g,
            "The loss is defined by the following values",
            100.0,
            100.0,
            10.0,
        );
        put(
            &mut g,
            "L[φ] = Σ (f[x, φ] − y)² = (φ0 + φ1x − y)²,,",
            100.0,
            112.0,
            10.0,
        );
        put(
            &mut g,
            "and it is minimized by the gradient descent",
            100.0,
            124.0,
            10.0,
        );
        let p = paragraph_at(&g, 0).unwrap();
        assert_eq!(p.parts.len(), 3);
        assert!(matches!(p.parts[1], Part::Image(b) if b.y0 == 112.0 && b.y1 == 122.0));
    }

    #[test]
    fn a_sentence_cut_by_the_page_end_continues_on_the_next_page() {
        let mut a = Vec::new();
        put(
            &mut a,
            "This sentence is not finished at the end of",
            100.0,
            700.0,
            10.0,
        );
        put(&mut a, "footer", 200.0, 740.0, 7.0);
        let mut b = Vec::new();
        put(&mut b, "7.5 Header", 100.0, 60.0, 10.0);
        put(
            &mut b,
            "the page but goes on until the next period.",
            100.0,
            90.0,
            10.0,
        );
        let p = paragraph_at(&a, 0).unwrap();
        let n = continuation(&p, &a, &b).unwrap();
        assert!(n.text.starts_with("the page but"));
        // 大文字で始まる（新しい段落）ならつながない。文が終わっていてもつながない
        let mut c = Vec::new();
        put(
            &mut c,
            "The next page begins with another sentence.",
            100.0,
            90.0,
            10.0,
        );
        assert_eq!(continuation(&p, &a, &c), None);
        let done = Paragraph {
            text: "It is finished.".into(),
            ..p
        };
        assert_eq!(continuation(&done, &a, &b), None);
    }

    #[test]
    fn a_margin_note_between_the_lines_does_not_cut_the_paragraph() {
        let mut g = Vec::new();
        put(
            &mut g,
            "Moreover it is possible to do the following",
            100.0,
            100.0,
            10.0,
        );
        put(&mut g, "Problem 7.11", 340.0, 104.0, 8.0);
        put(
            &mut g,
            "in parallel if the model does not need more",
            100.0,
            112.0,
            10.0,
        );
        let p = paragraph_at(&g, 0).unwrap();
        assert!(p.text.contains("following in parallel") && !p.text.contains("Problem"));
    }

    #[test]
    fn a_list_item_keeps_its_hanging_lines_and_the_next_item_is_separate() {
        let mut g = Vec::new();
        put(
            &mut g,
            "• If the variance is small, each element is",
            100.0,
            100.0,
            10.0,
        );
        put(
            &mut g,
            "a weighted sum that gets smaller and sm-",
            115.0,
            112.0,
            10.0,
        );
        put(
            &mut g,
            "• If the variance is large, each element is",
            100.0,
            124.0,
            10.0,
        );
        let p = paragraph_at(&g, 0).unwrap();
        assert!(p.text.contains("is a weighted sum") && !p.text.contains("large"));
    }

    #[test]
    fn lines_are_rebuilt_from_positions_when_the_stored_order_is_not_by_line() {
        // 左の塊を 2 行、右の塊を 2 行の順に書いた PDF
        let mut g = Vec::new();
        put(&mut g, "本論文では四脚歩行", 100.0, 100.0, 10.0);
        put(&mut g, "の軌道を設計して，", 100.0, 112.0, 10.0);
        put(&mut g, "行ロボットの目標位置へ", 140.0, 100.0, 10.0);
        put(&mut g, "最短の時間で移動する", 145.0, 112.0, 10.0);
        let p = paragraph_at(&g, 0).unwrap();
        assert_eq!(
            p.text,
            "本論文では四脚歩行ロボットの目標位置への軌道を設計して，最短の時間で移動する"
        );
    }

    #[test]
    fn long_text_is_clipped_at_a_sentence() {
        assert_eq!(clip_sentences("One. Two. Three.", 100), "One. Two. Three.");
        assert_eq!(clip_sentences("One. Two. Three.", 12), "One. Two.");
        assert_eq!(clip_sentences("一つ目。二つ目。", 5), "一つ目。");
        assert_eq!(clip_sentences("abcdef", 3), "abc");
    }

    #[test]
    fn empty_pages_and_bad_positions_are_none() {
        assert_eq!(paragraph_at(&[], 0), None);
        assert_eq!(paragraph_at(&page(), 9_999), None);
    }
}
