//! PDF のページの文字を、読む順（2 段組なら左の段を下まで、それから右の段）に並べ直した文章にする。
//!
//! ふつうの論文の PDF は段ごとに文字が並んでいるが、特許公報や OCR の PDF には、左右の段を 1 行ずつ交互に並べたものがある。
//! そのまま取り出すと 2 つの段の文が混ざるので、文字の位置から段の境を見つけて並べ直す。選択・画面の表示には使わない。

use crate::pdf_render::TextGlyph;
use crate::pdf_text::{same_line, text_of};

/// 段の境とみなすすき間の幅（文字のある幅に対する割合。語の間の空白より広く、段の間より狭い）。
/// OCR の PDF は文字の枠の高さが当てにならないので、高さとは比べない
const GUTTER_GAP: f32 = 0.015;
/// 段の境を探す範囲（文字のある幅に対する割合）と、調べる位置の数
const GUTTER_RANGE: (f32, f32) = (0.35, 0.65);
const GUTTER_STEPS: usize = 60;
/// 2 段組とみなす条件: 境をまたぐ文字の割合の上限と、左右それぞれの割合の下限
const MAX_CROSSING: f32 = 0.35;
const MIN_SIDE: f32 = 0.15;
/// 境をまたぐもののうち、これより幅の広いもの（題名・表など）だけを、段を区切る行とみなす
const FULL_WIDTH: f32 = 0.5;
/// 段の境の近く（幅に対する割合）
const NEAR_GUTTER: f32 = 0.06;
/// 行の番号（特許公報の段の間に縦に並ぶ 5・10・15…）とみなす、そろい方（幅に対する割合）と最少の数
const ALIGNED: f32 = 0.02;
const MIN_LINE_NUMBERS: usize = 3;

/// 続いた文字のまとまり（行か、行の片側）。
#[derive(Clone)]
struct Segment {
    start: usize,
    end: usize,
    x0: f32,
    x1: f32,
    y: f32,
}

impl Segment {
    fn of(glyphs: &[TextGlyph], start: usize, end: usize) -> Self {
        let part = &glyphs[start..end];
        Self {
            start,
            end,
            x0: part.iter().map(|g| g.x0).fold(f32::MAX, f32::min),
            x1: part.iter().map(|g| g.x1).fold(f32::MIN, f32::max),
            y: part[0].center_y(),
        }
    }

    fn len(&self) -> usize {
        self.end - self.start
    }
}

/// `split(前の文字, 次の文字)` が true の所で分ける。
fn split_by(
    glyphs: &[TextGlyph],
    range: std::ops::Range<usize>,
    split: impl Fn(&TextGlyph, &TextGlyph) -> bool,
) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut start = range.start;
    for i in range.start + 1..range.end {
        if split(&glyphs[i - 1], &glyphs[i]) {
            out.push(Segment::of(glyphs, start, i));
            start = i;
        }
    }
    if start < range.end {
        out.push(Segment::of(glyphs, start, range.end));
    }
    out
}

/// 行（左から右へ続く、同じ高さの文字）に分ける。右から左へ戻ったら別の行。
fn rows(glyphs: &[TextGlyph]) -> Vec<Segment> {
    split_by(glyphs, 0..glyphs.len(), |p, g| {
        !same_line(p, g) || g.x1 < p.x0
    })
}

/// 行が x をまたいでいるか（x の所に文字があるか、語の間くらいの狭いすき間しか無い）。
fn crosses(glyphs: &[TextGlyph], row: &Segment, x: f32, min_gap: f32) -> bool {
    if row.x0 >= x || row.x1 <= x {
        return false;
    }
    let part = &glyphs[row.start..row.end];
    let left = part
        .iter()
        .filter(|g| g.x0 < x)
        .map(|g| g.x1)
        .fold(f32::MIN, f32::max);
    let right = part
        .iter()
        .filter(|g| g.x0 >= x)
        .map(|g| g.x0)
        .fold(f32::MAX, f32::min);
    left > x || right - left < min_gap
}

/// 段の境の x。2 段組でなければ None。
fn gutter(glyphs: &[TextGlyph], rows: &[Segment], left: f32, width: f32) -> Option<f32> {
    let total = glyphs.len().max(1) as f32;
    let mut best: Option<(f32, f32, f32)> = None;
    for i in 0..=GUTTER_STEPS {
        let t = GUTTER_RANGE.0 + (GUTTER_RANGE.1 - GUTTER_RANGE.0) * i as f32 / GUTTER_STEPS as f32;
        let x = left + width * t;
        let crossing = rows
            .iter()
            .filter(|r| crosses(glyphs, r, x, GUTTER_GAP * width))
            .map(Segment::len)
            .sum::<usize>() as f32
            / total;
        let on_left = glyphs.iter().filter(|g| g.x1 <= x).count() as f32 / total;
        let off = (t - 0.5).abs();
        if crossing <= MAX_CROSSING
            && (MIN_SIDE..=1.0 - MIN_SIDE).contains(&on_left)
            && best.is_none_or(|(c, o, _)| crossing < c || (crossing == c && off < o))
        {
            best = Some((crossing, off, x));
        }
    }
    best.map(|(_, _, x)| x)
}

/// 2 段組のページのまとまり: 境をまたがない行を、境の近くのすき間で左右（と、間にある行の番号）に分ける。
fn segments(glyphs: &[TextGlyph], rows: Vec<Segment>, x: f32, width: f32) -> Vec<Segment> {
    let min_gap = GUTTER_GAP * width;
    let reach = NEAR_GUTTER * width;
    rows.into_iter()
        .flat_map(|r| {
            if crosses(glyphs, &r, x, min_gap) {
                return vec![r];
            }
            split_by(glyphs, r.start..r.end, |p, g| {
                g.x0 - p.x1 >= min_gap && p.x1 <= x + reach && g.x0 >= x - reach
            })
        })
        .collect()
}

/// 段の間に縦にそろって並ぶ行の番号を除く（残すと、左右の段が 1 つの行につながって見える）。
fn without_line_numbers(glyphs: &[TextGlyph], left: f32, width: f32) -> Vec<TextGlyph> {
    let digits = |g: &TextGlyph| g.text.trim().bytes().all(|b| b.is_ascii_digit());
    let found: Vec<(std::ops::Range<usize>, f32)> = rows(glyphs)
        .iter()
        .flat_map(|row| {
            // 語（すき間の無い文字の並び）と、数字・ほかの文字の変わり目で分ける
            split_by(glyphs, row.start..row.end, |p, g| {
                g.x0 - p.x1 > 0.5 || digits(p) != digits(g)
            })
        })
        .filter_map(|t| {
            let text: String = glyphs[t.start..t.end]
                .iter()
                .map(|g| g.text.trim())
                .collect();
            let n = text.parse::<u32>().ok()?;
            let at = ((t.x0 + t.x1) / 2.0 - left) / width;
            (n > 0 && n < 100 && n % 5 == 0 && at > GUTTER_RANGE.0 && at < GUTTER_RANGE.1)
                .then_some((t.start..t.end, at))
        })
        .collect();
    let numbers: Vec<&std::ops::Range<usize>> = found
        .iter()
        .filter(|(_, at)| {
            found
                .iter()
                .filter(|(_, b)| (at - b).abs() <= ALIGNED)
                .count()
                >= MIN_LINE_NUMBERS
        })
        .map(|(r, _)| r)
        .collect();
    glyphs
        .iter()
        .enumerate()
        .filter(|(i, _)| !numbers.iter().any(|r| r.contains(i)))
        .map(|(_, g)| g.clone())
        .collect()
}

/// ページの文字を、読む順の文章にする。
pub fn reading_text(glyphs: &[TextGlyph]) -> String {
    if glyphs.is_empty() {
        return String::new();
    }
    let left = glyphs.iter().map(|g| g.x0).fold(f32::MAX, f32::min);
    let right = glyphs.iter().map(|g| g.x1).fold(f32::MIN, f32::max);
    let width = right - left;
    let cleaned = without_line_numbers(glyphs, left, width);
    let glyphs = cleaned.as_slice();
    let Some(last) = glyphs.len().checked_sub(1) else {
        return String::new();
    };
    let rows = rows(glyphs);
    let Some(x) = gutter(glyphs, &rows, left, width) else {
        return text_of(glyphs, 0, last);
    };
    let segs = segments(glyphs, rows, x, width);
    let full = |s: &Segment| s.x0 < x && s.x1 > x && s.x1 - s.x0 >= FULL_WIDTH * width;
    let bars: Vec<f32> = segs.iter().filter(|s| full(s)).map(|s| s.y).collect();
    // 段をまたぐ行で上下に区切り、その間を左の段・右の段の順に読む
    let mut order: Vec<(usize, u8, usize)> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let above = bars.iter().filter(|y| **y < s.y).count();
            let side = match (full(s), (s.x0 + s.x1) / 2.0 < x) {
                (true, _) => 2,
                (false, true) => 0,
                (false, false) => 1,
            };
            (above, side, i)
        })
        .collect();
    order.sort_unstable();
    let sorted: Vec<TextGlyph> = order
        .iter()
        .flat_map(|(_, _, i)| glyphs[segs[*i].start..segs[*i].end].iter().cloned())
        .collect();
    match sorted.len() {
        0 => String::new(),
        n => text_of(&sorted, 0, n - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32) -> Vec<TextGlyph> {
        text.chars()
            .enumerate()
            .filter(|(_, c)| *c != ' ')
            .map(|(i, c)| TextGlyph {
                text: c.to_string(),
                x0: x + i as f32 * 5.0,
                y0: y,
                x1: x + i as f32 * 5.0 + 4.9,
                y1: y + 10.0,
            })
            .collect()
    }

    /// 左右の段が 1 行ずつ交互に並んだページ（右の段は x = 300）。
    fn interleaved() -> Vec<TextGlyph> {
        let mut g = Vec::new();
        for i in 0..8 {
            let y = 40.0 + 12.0 * i as f32;
            g.extend(line(
                &format!("left{i} aaaa bbbb cccc dddd eeee ffff gggg"),
                0.0,
                y,
            ));
            // 段の間の行の番号（左の段にくっついて見えるほど近い）
            if i % 2 == 1 {
                g.extend(line(&((i + 1) * 5).to_string(), 215.0, y));
            }
            g.extend(line(
                &format!("right{i} aaaa bbbb cccc dddd eeee ffff ggg"),
                300.0,
                y,
            ));
        }
        g
    }

    #[test]
    fn separates_interleaved_columns_and_drops_line_numbers() {
        let t = reading_text(&interleaved());
        assert!(t.find("left7").unwrap() < t.find("right0").unwrap(), "{t}");
        assert!(t.contains("gggg left5"), "{t}");
        assert!(!t.contains("20") && !t.contains("30"), "{t}");
    }

    #[test]
    fn works_when_the_boxes_are_much_taller_than_the_letters() {
        let tall: Vec<TextGlyph> = interleaved()
            .into_iter()
            .map(|g| TextGlyph {
                y0: g.y0 - 1.0,
                y1: g.y1 + 9.0,
                ..g
            })
            .map(|g| TextGlyph {
                y0: g.y0 * 3.0,
                y1: g.y0 * 3.0 + 30.0,
                ..g
            })
            .collect();
        let t = reading_text(&tall);
        assert!(t.find("left7").unwrap() < t.find("right0").unwrap(), "{t}");
    }

    #[test]
    fn a_full_width_title_splits_the_page() {
        let mut g = interleaved();
        g.extend(line(&"title ".repeat(16), 10.0, 5.0));
        let t = reading_text(&g);
        assert!(t.starts_with("title"), "{t}");
        assert!(t.find("left7").unwrap() < t.find("right0").unwrap());
    }

    #[test]
    fn single_column_text_is_unchanged() {
        let mut g = Vec::new();
        for i in 0..6 {
            g.extend(line(
                &format!("line{i} {}", "word ".repeat(18)),
                0.0,
                12.0 * i as f32,
            ));
        }
        assert_eq!(reading_text(&g), text_of(&g, 0, g.len() - 1));
        assert_eq!(reading_text(&[]), "");
    }
}
