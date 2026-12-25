//! PDF の本文の列を、書類全体の行の並びから割り出す（スマホの「読む」表示。docs/pdf-reading-design.md の 5）。
//!
//! 余白・裁断の印・余白の注に左右されないよう、ページの外枠ではなく「同じ幅の長い行」を数えて決める。
//! 製本用の PDF は奇数と偶数のページで本文の位置が違うので、別々に持つ。

use serde::{Deserialize, Serialize};

use crate::pdf_panels::{panels, segments};
use crate::pdf_render::{ImageBox, PageSize, TextGlyph};

/// 1 行の枠（点）と文字の数。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LineBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub chars: u32,
}

impl LineBox {
    fn width(&self) -> f32 {
        self.x1 - self.x0
    }
}

/// Worker が測った 1 ページ。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageMeasure {
    /// ページ（1 から）
    pub page: u32,
    pub lines: Vec<LineBox>,
    /// 読む枠（段・段をまたぐ題名や図）を読む順に
    pub boxes: Vec<ImageBox>,
    /// 図の枠
    pub figures: Vec<ImageBox>,
}

/// 書類全体の本文の列。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Column {
    pub width: f32,
    /// 奇数ページ・偶数ページの、段の左端（1 段なら 1 つ、2 段なら 2 つ）
    pub lefts: [Vec<f32>; 2],
    /// 利用者が「この幅で読む」で決めた（行がはみ出すページも、この範囲だけを見せる）
    #[serde(default)]
    pub fixed: bool,
}

impl Column {
    /// 利用者が決めた列: ページ（0 から）の `x0` から幅 `width`。反対側のページには、割り出した列の左右の差を足す。
    pub fn fixed(page: usize, x0: f32, width: f32, found: Option<&Column>) -> Self {
        let shift = found
            .filter(|c| c.columns() == 1)
            .map_or(0.0, |c| c.lefts_of(page + 1)[0] - c.lefts_of(page)[0]);
        let mut lefts = [vec![x0], vec![x0]];
        lefts[(page + 1) % 2] = vec![x0 + shift];
        Self {
            width,
            lefts,
            fixed: true,
        }
    }

    /// ページ（0 から）の段の左端。
    pub fn lefts_of(&self, page: usize) -> &[f32] {
        &self.lefts[page % 2]
    }

    pub fn columns(&self) -> usize {
        self.lefts[0].len()
    }

    /// 端末に覚えた値が使えるか（壊れた値で表示を崩さない）。
    pub fn is_valid(&self) -> bool {
        let n = self.columns();
        self.width.is_finite()
            && self.width >= 20.0
            && (1..=2).contains(&n)
            && self
                .lefts
                .iter()
                .all(|l| l.len() == n && l.iter().all(|x| x.is_finite()))
    }
}

/// 列の幅を数えるときの刻み（点）と、その行の文字数の下限
const WIDTH_BIN: f32 = 4.0;
const LONG_LINE: u32 = 25;
/// 最多の山に対して、この割合以上ある山のうちいちばん広いものを列の幅にする
const WIDTH_PEAK: f32 = 0.6;
/// 列の幅とみなすずれ（点）と、その行の文字数の下限
const WIDTH_SLACK: f32 = 6.0;
const FULL_LINE: u32 = 20;
/// 段の左端が決まるのに要る行の数と、最多の左端に対する割合
const MIN_FULL_LINES: usize = 3;
const LEFT_PEAK: f32 = 0.25;
/// 同じ左端とみなすずれ（点）
const LEFT_SLACK: f32 = 6.0;
/// 列が決まったページが、測ったページのこの割合より少なければ決めない
const MIN_DECIDED: f32 = 0.25;
const MIN_PAGES: usize = 3;
/// 決まったページのうち、同じ左端に集まる割合の下限
const MIN_AGREE: f32 = 0.8;
/// 列の幅の範囲（ページの幅に対する割合。1 段・2 段）
const WIDTH_RANGE: [(f32, f32); 2] = [(0.3, 0.92), (0.2, 0.55)];

/// ページの文字と図から測る。
pub fn measure(
    page: u32,
    glyphs: &[TextGlyph],
    figures: &[ImageBox],
    size: PageSize,
) -> PageMeasure {
    let lines = segments(glyphs, size)
        .into_iter()
        .map(|(s, chars)| LineBox {
            x0: s.x0,
            y0: s.y0,
            x1: s.x1,
            y1: s.y1,
            chars: chars as u32,
        })
        .collect::<Vec<_>>();
    let boxes = if lines.is_empty() {
        Vec::new()
    } else {
        // 幅の広い画面として求め、スライドを左右に分けさせない
        panels(glyphs, figures, size, f32::MAX)
            .into_iter()
            .map(|p| ImageBox {
                x0: p.x0,
                y0: p.y0,
                x1: p.x1,
                y1: p.y1,
            })
            .collect()
    };
    PageMeasure {
        page,
        lines,
        boxes,
        figures: figures.to_vec(),
    }
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

/// 列の幅: 長い行の幅の山のうち、いちばん広いもの。
fn column_width(pages: &[PageMeasure]) -> Option<f32> {
    let long: Vec<&LineBox> = pages
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| l.chars >= LONG_LINE)
        .collect();
    let bin = |w: f32| (w / WIDTH_BIN).round().max(0.0) as usize;
    let mut count = vec![0u64; long.iter().map(|l| bin(l.width())).max()? + 3];
    for l in &long {
        count[bin(l.width()) + 1] += u64::from(l.chars);
    }
    let near = |i: usize| count[i - 1] + count[i] + count[i + 1];
    let last = count.len() - 1;
    let top = (1..last).map(near).max()?;
    let peak = (1..last)
        .rev()
        .find(|i| near(*i) as f32 >= top as f32 * WIDTH_PEAK)?;
    // 山の裾（1 つ外）から入ったときは、隣のいちばん高い所へ寄せる
    let peak = (peak.saturating_sub(1).max(1)..=peak).max_by_key(|i| count[*i])?;
    median(
        long.iter()
            .map(|l| l.width())
            .filter(|w| (bin(*w) + 1).abs_diff(peak) <= 1)
            .collect(),
    )
}

/// 1 ページの段の左端（決まらなければ空）。
fn page_lefts(page: &PageMeasure, width: f32) -> Vec<f32> {
    let mut xs: Vec<f32> = page
        .lines
        .iter()
        .filter(|l| l.chars >= FULL_LINE && (l.width() - width).abs() <= WIDTH_SLACK)
        .map(|l| l.x0)
        .collect();
    if xs.len() < MIN_FULL_LINES {
        return Vec::new();
    }
    xs.sort_by(f32::total_cmp);
    let mut groups: Vec<Vec<f32>> = Vec::new();
    for x in xs {
        match groups.last_mut() {
            Some(g) if x - g[0] <= LEFT_SLACK => g.push(x),
            _ => groups.push(vec![x]),
        }
    }
    let top = groups.iter().map(Vec::len).max().unwrap_or(0);
    groups
        .into_iter()
        .filter(|g| g.len() >= MIN_FULL_LINES && g.len() as f32 >= top as f32 * LEFT_PEAK)
        .filter_map(median)
        .collect()
}

fn agrees(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= LEFT_SLACK)
}

/// 測ったページから本文の列を決める。自信がなければ None（紙面のまま見せる）。`total` は全体のページ数。
pub fn decide(pages: &[PageMeasure], sizes: &[PageSize], total: usize) -> Option<Column> {
    let seen: Vec<&PageSize> = pages
        .iter()
        .filter_map(|p| sizes.get((p.page as usize).checked_sub(1)?))
        .collect();
    let landscape = seen.iter().filter(|s| s.width > s.height).count();
    if seen.is_empty() || landscape * 2 >= seen.len() {
        return None;
    }
    let page_w = median(seen.iter().map(|s| s.width).collect())?;
    let width = column_width(pages)?;
    let decided: Vec<(usize, Vec<f32>)> = pages
        .iter()
        .map(|p| (p.page as usize - 1, page_lefts(p, width)))
        .filter(|(_, l)| !l.is_empty())
        .collect();
    let with_text = pages.iter().filter(|p| !p.lines.is_empty()).count();
    if decided.len() < MIN_PAGES.min(total)
        || (decided.len() as f32) < with_text as f32 * MIN_DECIDED
    {
        return None;
    }
    // 段の数は、いちばん多いもの
    let n = [1, 2]
        .into_iter()
        .max_by_key(|n| decided.iter().filter(|(_, l)| l.len() == *n).count())?;
    let range = WIDTH_RANGE[n - 1];
    if !(range.0..=range.1).contains(&(width / page_w)) {
        return None;
    }
    let lefts_where = |keep: &dyn Fn(usize) -> bool| -> (usize, Vec<f32>) {
        let v: Vec<&Vec<f32>> = decided
            .iter()
            .filter(|(p, l)| keep(*p) && l.len() == n)
            .map(|(_, l)| l)
            .collect();
        let lefts = (0..n)
            .filter_map(|i| median(v.iter().map(|l| l[i]).collect()))
            .collect();
        (v.len(), lefts)
    };
    let (_, all) = lefts_where(&|_| true);
    let (odd_n, odd) = lefts_where(&|p| p % 2 == 0);
    let (even_n, even) = lefts_where(&|p| p % 2 == 1);
    let lefts = if odd_n >= MIN_PAGES && even_n >= MIN_PAGES && !agrees(&odd, &even) {
        [odd, even]
    } else {
        [all.clone(), all]
    };
    let column = Column {
        width,
        lefts,
        fixed: false,
    };
    let agree = decided
        .iter()
        .filter(|(p, l)| agrees(l, column.lefts_of(*p)) || (n == 2 && one_of(l, &column, *p)))
        .count();
    (column.is_valid() && agree as f32 >= decided.len() as f32 * MIN_AGREE).then_some(column)
}

/// 2 段組で、片方の段だけが決まったページ（もう片方が図など）か。
fn one_of(lefts: &[f32], column: &Column, page: usize) -> bool {
    lefts.len() == 1
        && column
            .lefts_of(page)
            .iter()
            .any(|x| (x - lefts[0]).abs() <= LEFT_SLACK)
}

/// ページの段の左端: そのページで決まった値が書類の値に近ければそれを、違えば書類の値を使う。
pub fn lefts_on(column: &Column, page: usize, measure: Option<&PageMeasure>) -> Vec<f32> {
    let base = column.lefts_of(page);
    match measure.map(|m| page_lefts(m, column.width)) {
        Some(own) if !column.fixed && agrees(&own, base) => own,
        _ => base.to_vec(),
    }
}

/// 最初に測るページ（1 から）: 今のページの前後と、全体から等間隔に選んだ隣り合う 2 ページずつ。
pub fn sample_pages(total: usize, current: usize, max: usize) -> Vec<u32> {
    if total <= max {
        return (1..=total as u32).collect();
    }
    let near = 4;
    let pairs = (max - near) / 2;
    let from = current.clamp(1, total - near + 1);
    let spread = (0..pairs).flat_map(|i| {
        let p = 1 + i * (total - 2) / (pairs - 1).max(1);
        [p, p + 1]
    });
    let mut out: Vec<u32> = Vec::with_capacity(max);
    for p in (from..from + near).chain(spread) {
        let p = p as u32;
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PageSize = PageSize {
        width: 612.0,
        height: 792.0,
    };

    fn line(x0: f32, x1: f32, y: f32) -> LineBox {
        LineBox {
            x0,
            y0: y,
            x1,
            y1: y + 10.0,
            chars: ((x1 - x0) / 5.0) as u32,
        }
    }

    fn page(n: u32, lefts: &[f32], width: f32) -> PageMeasure {
        let lines = lefts
            .iter()
            .flat_map(|x| (0..20).map(move |i| line(*x, x + width, 100.0 + i as f32 * 12.0)))
            .collect();
        PageMeasure {
            page: n,
            lines,
            boxes: vec![],
            figures: vec![],
        }
    }

    fn book(n: u32) -> Vec<PageMeasure> {
        (1..=n)
            .map(|i| {
                let left = if i % 2 == 1 { 95.0 } else { 134.0 };
                let mut p = page(i, &[left], 381.0);
                // 余白の注と、左に飛び出した見出しの番号
                p.lines.push(line(500.0, 560.0, 300.0));
                p.lines.push(line(left - 36.0, left - 10.0, 400.0));
                p
            })
            .collect()
    }

    fn sizes(n: usize) -> Vec<PageSize> {
        vec![PAGE; n]
    }

    #[test]
    fn a_book_has_different_columns_on_odd_and_even_pages() {
        let c = decide(&book(10), &sizes(10), 10).unwrap();
        assert!((c.width - 381.0).abs() < 1.0);
        assert_eq!(c.lefts, [vec![95.0], vec![134.0]]);
    }

    #[test]
    fn a_paper_has_one_column_for_all_pages() {
        let pages: Vec<_> = (1..=5).map(|i| page(i, &[72.0], 468.0)).collect();
        let c = decide(&pages, &sizes(5), 5).unwrap();
        assert_eq!(c.lefts, [vec![72.0], vec![72.0]]);
    }

    #[test]
    fn two_columns_are_found_and_a_half_empty_page_does_not_hurt() {
        let mut pages: Vec<_> = (1..=8).map(|i| page(i, &[50.0, 309.0], 237.0)).collect();
        pages[3] = page(4, &[309.0], 237.0);
        let c = decide(&pages, &sizes(8), 8).unwrap();
        assert_eq!(c.columns(), 2);
        assert_eq!(c.lefts_of(0), [50.0, 309.0]);
    }

    #[test]
    fn slides_scans_and_scattered_text_are_not_decided() {
        let slide = PageSize {
            width: 1008.0,
            height: 612.0,
        };
        let pages: Vec<_> = (1..=6).map(|i| page(i, &[72.0], 468.0)).collect();
        assert_eq!(decide(&pages, &[slide; 6], 6), None);
        let empty: Vec<_> = (1..=6).map(|i| page(i, &[], 0.0)).collect();
        assert_eq!(decide(&empty, &sizes(6), 6), None);
        assert_eq!(decide(&[], &[], 0), None);
        // 左端がページごとにばらばら
        let loose: Vec<_> = (1..=8)
            .map(|i| page(i, &[40.0 + i as f32 * 15.0], 300.0))
            .collect();
        assert_eq!(decide(&loose, &sizes(8), 8), None);
    }

    #[test]
    fn a_page_keeps_its_own_left_only_when_it_is_close() {
        let c = decide(&book(10), &sizes(10), 10).unwrap();
        assert_eq!(lefts_on(&c, 0, Some(&page(1, &[97.0], 381.0))), [97.0]);
        // 図だけのページ・測っていないページは書類の値
        assert_eq!(lefts_on(&c, 1, Some(&page(2, &[], 0.0))), [134.0]);
        assert_eq!(lefts_on(&c, 3, None), [134.0]);
        assert_eq!(lefts_on(&c, 2, Some(&page(3, &[150.0], 381.0))), [95.0]);
    }

    #[test]
    fn the_sample_covers_the_current_page_and_both_parities() {
        assert_eq!(sample_pages(5, 3, 48), [1, 2, 3, 4, 5]);
        let s = sample_pages(541, 107, 48);
        assert!(s.len() <= 48);
        assert_eq!(&s[..4], [107, 108, 109, 110]);
        assert!(s.iter().all(|p| (1..=541).contains(p)));
        assert!(s.contains(&1) && s.contains(&541));
        let odd = s.iter().filter(|p| *p % 2 == 1).count();
        assert!(odd >= 15 && s.len() - odd >= 15);
        // 最後のページから開いても範囲の外を頼まない
        assert!(sample_pages(541, 541, 48).iter().all(|p| *p <= 541));
    }

    #[test]
    fn a_width_chosen_by_the_reader_is_shifted_on_the_other_side() {
        let found = decide(&book(10), &sizes(10), 10).unwrap();
        let c = Column::fixed(1, 120.0, 400.0, Some(&found));
        assert!(c.fixed && c.is_valid());
        assert_eq!(c.lefts, [vec![81.0], vec![120.0]]);
        // ページごとの値に引っ張られない
        assert_eq!(lefts_on(&c, 1, Some(&page(2, &[122.0], 400.0))), [120.0]);
        assert_eq!(
            Column::fixed(0, 50.0, 300.0, None).lefts,
            [vec![50.0], vec![50.0]]
        );
    }

    #[test]
    fn a_broken_saved_column_is_rejected() {
        let ok = Column {
            width: 300.0,
            lefts: [vec![50.0], vec![60.0]],
            fixed: false,
        };
        assert!(ok.is_valid());
        for bad in [
            Column {
                width: f32::NAN,
                ..ok.clone()
            },
            Column {
                lefts: [vec![], vec![]],
                ..ok.clone()
            },
            Column {
                lefts: [vec![1.0], vec![1.0, 2.0]],
                ..ok.clone()
            },
        ] {
            assert!(!bad.is_valid());
        }
    }
}
