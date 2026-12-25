//! PDF のページの並べ方と、画面 ↔ ページの座標の変換（docs/pdf-reading-design.md の 6）。
//!
//! ページそのものではなく「切り片」（ページの一部）を縦に並べる。紙面は切り片がページ全体の場合で、
//! 「読む」表示は本文の列だけを画面の幅に合わせて並べる。座標は並べたあとの単位（倍率を掛ける前）。

use crate::pdf_column::{Column, PageMeasure, lefts_on};
use crate::pdf_render::{ImageBox, PageSize};

/// 紙面の、ページの周りの余白とページの間（点）
pub const PAD_PT: f32 = 16.0;
pub const GAP_PT: f32 = 14.0;
/// 読む表示の、列の左右の余白・文字の上下の余白・ページの間・同じページの切り片の間（点）
pub const COLUMN_PAD: f32 = 6.0;
const TEXT_PAD: f32 = 10.0;
const PAGE_GAP: f32 = 18.0;
const PART_GAP: f32 = 4.0;
/// 列からこれより出た行は、列に収まっていないとみなす（点）
const OVERHANG: f32 = 12.0;
/// 列に収まらない文字がこの割合より多いページは、ページ全体を見せる
const MISFIT: f32 = 0.25;
/// 2 段組で、段とみなす枠の幅（列の幅に対する割合）
const COLUMN_BOX: f32 = 1.12;

/// ページの点での範囲。
pub type RectPt = ImageBox;

/// 並べる 1 片。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slice {
    /// ページ（0 から）
    pub page: usize,
    /// 見せる範囲（ページの点）。横は、外も隣に続けて見せてよければページの幅
    pub clip: RectPt,
    /// 上端の位置
    pub top: f32,
    /// ページの x = 0 の位置
    pub x: f32,
    /// 点あたりの大きさ（本文は 1。段をまたぐ題名・図は画面の幅に縮める）
    pub k: f32,
}

impl Slice {
    pub fn height(&self) -> f32 {
        (self.clip.y1 - self.clip.y0) * self.k
    }

    pub fn bottom(&self) -> f32 {
        self.top + self.height()
    }

    fn y_of(&self, y: f32) -> f32 {
        self.top + (y - self.clip.y0) * self.k
    }
}

/// 画面の大きさ・拡大率・表示の種類によらない位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub slices: Vec<Slice>,
    pub width: f32,
    pub height: f32,
}

fn whole(size: PageSize) -> RectPt {
    ImageBox {
        x0: 0.0,
        y0: 0.0,
        x1: size.width,
        y1: size.height,
    }
}

impl Layout {
    /// ページをそのまま並べる（幅の広いページに合わせ、真ん中に揃える）。
    pub fn paper(pages: &[PageSize]) -> Self {
        let max_w = pages.iter().map(|p| p.width).fold(1.0, f32::max);
        let width = max_w + 2.0 * PAD_PT;
        let mut top = PAD_PT;
        let slices = pages
            .iter()
            .enumerate()
            .map(|(page, size)| {
                let s = Slice {
                    page,
                    clip: whole(*size),
                    top,
                    x: (width - size.width) / 2.0,
                    k: 1.0,
                };
                top = s.bottom() + GAP_PT;
                s
            })
            .collect();
        Self {
            slices,
            width,
            height: top - GAP_PT + PAD_PT,
        }
    }

    /// 本文の列だけを並べる。`measures` はページごと（測っていなければ None）。
    pub fn reading(pages: &[PageSize], column: &Column, measures: &[Option<PageMeasure>]) -> Self {
        let width = column.width + 2.0 * COLUMN_PAD;
        let mut top = COLUMN_PAD;
        let mut slices = Vec::with_capacity(pages.len());
        for (page, size) in pages.iter().enumerate() {
            let measure = measures.get(page).and_then(Option::as_ref);
            for mut s in page_slices(page, *size, column, measure, width) {
                s.top = top;
                top = s.bottom() + PART_GAP;
                slices.push(s);
            }
            top += PAGE_GAP - PART_GAP;
        }
        Self {
            slices,
            width,
            height: top,
        }
    }

    /// 高さ `y0`〜`y1` に見える切り片の番号の範囲。
    pub fn visible(&self, y0: f32, y1: f32) -> std::ops::Range<usize> {
        let from = self.slices.partition_point(|s| s.bottom() < y0);
        let to = self.slices.partition_point(|s| s.top <= y1);
        from..to.max(from)
    }

    /// 高さ `y` の切り片（間なら次の、終わりなら最後の）。
    pub fn slice_at(&self, y: f32) -> Option<&Slice> {
        let i = self.slices.partition_point(|s| s.bottom() < y);
        self.slices.get(i).or(self.slices.last())
    }

    /// 並べた位置 → ページの位置（切り片の外は、いちばん近い端の高さに）。
    pub fn to_page(&self, x: f32, y: f32) -> Option<Anchor> {
        let s = self.slice_at(y)?;
        Some(Anchor {
            page: s.page,
            x: (x - s.x) / s.k,
            y: (s.clip.y0 + (y - s.top) / s.k).clamp(s.clip.y0, s.clip.y1),
        })
    }

    /// ページの位置を見せている切り片（切り落とした所なら、いちばん近いもの）。
    pub fn slice_of(&self, a: Anchor) -> Option<&Slice> {
        let from = self.slices.partition_point(|s| s.page < a.page);
        let distance = |s: &Slice| {
            let dx = (s.clip.x0 - a.x).max(a.x - s.clip.x1).max(0.0);
            let dy = (s.clip.y0 - a.y).max(a.y - s.clip.y1).max(0.0);
            dx.hypot(dy)
        };
        self.slices[from..]
            .iter()
            .take_while(|s| s.page == a.page)
            .min_by(|p, q| distance(p).total_cmp(&distance(q)))
    }

    /// ページの位置 → 並べた位置。
    pub fn to_content(&self, a: Anchor) -> Option<(f32, f32)> {
        let s = self.slice_of(a)?;
        let y = a.y.clamp(s.clip.y0, s.clip.y1);
        Some((s.x + a.x * s.k, s.y_of(y)))
    }

    /// ページ（0 から）のいちばん上の位置。
    pub fn page_top(&self, page: usize) -> Option<f32> {
        let i = self.slices.partition_point(|s| s.page < page);
        self.slices.get(i).map(|s| s.top)
    }
}

/// 1 ページの切り片（top は後で決める）。必ず 1 つ以上。
fn page_slices(
    page: usize,
    size: PageSize,
    column: &Column,
    measure: Option<&PageMeasure>,
    width: f32,
) -> Vec<Slice> {
    let full = Slice {
        page,
        clip: whole(size),
        top: 0.0,
        x: 0.0,
        k: width / size.width.max(1.0),
    };
    let lefts = lefts_on(column, page, measure);
    let Some(m) = measure else {
        // 測るまでは、列に合わせて上下は切らない（2 段組は分け方が分からないのでページ全体）
        return match lefts.as_slice() {
            [left] => vec![Slice {
                x: COLUMN_PAD - left,
                k: 1.0,
                ..full
            }],
            _ => vec![full],
        };
    };
    if m.lines.is_empty() {
        return vec![full];
    }
    match lefts.as_slice() {
        [left] if column.fixed || misfit(m, *left, column.width) <= MISFIT => {
            let (y0, y1) = text_range(m, size);
            vec![Slice {
                clip: ImageBox {
                    y0,
                    y1,
                    ..full.clip
                },
                x: COLUMN_PAD - left,
                k: 1.0,
                ..full
            }]
        }
        [_] => vec![full],
        lefts => {
            let parts: Vec<Slice> = m
                .boxes
                .iter()
                .map(|b| part(page, size, b, lefts, column.width, width))
                .collect();
            if parts.is_empty() { vec![full] } else { parts }
        }
    }
}

/// 文字と図の上端と下端（少し余白を付ける）。
fn text_range(m: &PageMeasure, size: PageSize) -> (f32, f32) {
    let y0 = m.lines.iter().map(|l| l.y0).fold(f32::MAX, f32::min);
    let y1 = m.lines.iter().map(|l| l.y1).fold(0.0, f32::max);
    // 図は、文字の範囲と重なるものだけ（裁断の印のような、ページの端のものは数えない）
    let edge =
        |b: &&ImageBox| b.y0 > size.height * 0.05 && b.y1 < size.height * 0.95 && b.y1 > y0 - 200.0;
    let f0 = m
        .figures
        .iter()
        .filter(edge)
        .map(|b| b.y0)
        .fold(y0, f32::min);
    let f1 = m
        .figures
        .iter()
        .filter(edge)
        .map(|b| b.y1)
        .fold(y1, f32::max);
    (
        (f0 - TEXT_PAD).max(0.0),
        (f1 + TEXT_PAD).min(size.height).max(f0),
    )
}

/// 列に収まらない文字の割合。余白の注（列の外だけにある行）は数えない。
fn misfit(m: &PageMeasure, left: f32, width: f32) -> f32 {
    let (x0, x1) = (left - OVERHANG, left + width + OVERHANG);
    let total: u32 = m.lines.iter().map(|l| l.chars).sum();
    let out: u32 = m
        .lines
        .iter()
        .filter(|l| l.x1 > left && l.x0 < left + width)
        .filter(|l| l.x0 < x0 || l.x1 > x1)
        .map(|l| l.chars)
        .sum();
    out as f32 / total.max(1) as f32
}

/// 2 段組の 1 つの枠: 段ならその段に合わせ、またぐもの（題名・図）は画面の幅に縮める。
fn part(
    page: usize,
    size: PageSize,
    b: &ImageBox,
    lefts: &[f32],
    column_w: f32,
    width: f32,
) -> Slice {
    let (y0, y1) = ((b.y0 - 3.0).max(0.0), (b.y1 + 3.0).min(size.height));
    let left = lefts
        .iter()
        .copied()
        .min_by(|p, q| (p - b.x0).abs().total_cmp(&(q - b.x0).abs()))
        .unwrap_or(b.x0);
    if b.x1 - b.x0 <= column_w * COLUMN_BOX && b.x0 > left - OVERHANG {
        return Slice {
            page,
            clip: ImageBox {
                x0: (left - COLUMN_PAD).max(0.0),
                y0,
                x1: (left + column_w + COLUMN_PAD).min(size.width),
                y1,
            },
            top: 0.0,
            x: COLUMN_PAD - left,
            k: 1.0,
        };
    }
    let k = (width / (b.x1 - b.x0 + 2.0 * COLUMN_PAD)).min(1.0);
    Slice {
        page,
        clip: ImageBox {
            x0: (b.x0 - COLUMN_PAD).max(0.0),
            y0,
            x1: (b.x1 + COLUMN_PAD).min(size.width),
            y1,
        },
        top: 0.0,
        x: (COLUMN_PAD - b.x0) * k,
        k,
    }
}

/// 列の外にあるもの（余白の注・はみ出す図・左に飛び出した見出しの番号）。画面の端の印と、のぞく量に使う。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outside {
    pub y0: f32,
    pub y1: f32,
    /// 列の左の外なら true
    pub left: bool,
    /// いちばん外の x（ページの点）
    pub reach: f32,
}

/// 1 段組のページの、列の外にあるもの（上から。近いものはまとめる）。
pub fn outside(m: &PageMeasure, left: f32, width: f32) -> Vec<Outside> {
    /// 画面に見えている余白より外に出た分だけを数える
    const SLACK: f32 = COLUMN_PAD + 2.0;
    const NEAR: f32 = 14.0;
    let right = left + width;
    let boxes = m
        .lines
        .iter()
        .map(|l| (l.x0, l.y0, l.x1, l.y1))
        .chain(m.figures.iter().map(|b| (b.x0, b.y0, b.x1, b.y1)));
    let mut out: Vec<Outside> = boxes
        .flat_map(|(x0, y0, x1, y1)| {
            let l = (x0 < left - SLACK).then_some(Outside {
                y0,
                y1,
                left: true,
                reach: x0,
            });
            let r = (x1 > right + SLACK).then_some(Outside {
                y0,
                y1,
                left: false,
                reach: x1,
            });
            [l, r]
        })
        .flatten()
        .collect();
    out.sort_by(|a, b| a.left.cmp(&b.left).then(a.y0.total_cmp(&b.y0)));
    let mut merged: Vec<Outside> = Vec::new();
    for o in out {
        match merged.last_mut() {
            Some(m) if m.left == o.left && o.y0 - m.y1 < NEAR => {
                m.y1 = m.y1.max(o.y1);
                m.reach = if m.left {
                    m.reach.min(o.reach)
                } else {
                    m.reach.max(o.reach)
                };
            }
            _ => merged.push(o),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf_column::LineBox;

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

    fn body(page: u32, left: f32, width: f32, y0: f32, y1: f32) -> PageMeasure {
        let n = ((y1 - 10.0 - y0) / 12.0) as usize;
        let mut lines: Vec<_> = (0..n)
            .map(|i| line(left, left + width, y0 + i as f32 * 12.0))
            .collect();
        lines.push(line(left, left + width, y1 - 10.0));
        PageMeasure {
            page,
            lines,
            boxes: vec![],
            figures: vec![],
        }
    }

    fn book() -> (Vec<PageSize>, Column, Vec<Option<PageMeasure>>) {
        let column = Column {
            width: 381.0,
            lefts: [vec![95.0], vec![134.0]],
            fixed: false,
        };
        let measures = (0..6)
            .map(|i| {
                let left = if i % 2 == 0 { 95.0 } else { 134.0 };
                Some(body(i + 1, left, 381.0, 108.0, 724.0))
            })
            .collect();
        (vec![PAGE; 6], column, measures)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn paper_keeps_pages_whole_and_centered() {
        let narrow = PageSize {
            width: 412.0,
            height: 500.0,
        };
        let l = Layout::paper(&[PAGE, narrow]);
        assert!(close(l.width, 612.0 + 32.0));
        assert!(close(l.slices[1].top, 16.0 + 792.0 + 14.0));
        assert!(close(l.slices[1].x, 116.0));
        assert!(close(l.height, 16.0 + 792.0 + 14.0 + 500.0 + 16.0));
    }

    #[test]
    fn reading_puts_the_text_of_every_page_at_the_same_x() {
        let (pages, column, measures) = book();
        let l = Layout::reading(&pages, &column, &measures);
        assert_eq!(l.slices.len(), 6);
        assert!(close(l.width, 393.0));
        for (i, left) in [(0, 95.0), (1, 134.0), (2, 95.0), (3, 134.0)] {
            let (x, _) = l
                .to_content(Anchor {
                    page: i,
                    x: left,
                    y: 400.0,
                })
                .unwrap();
            assert!(close(x, 6.0), "{i}: {x}");
        }
        // 上下の余白を詰める（行は切らない）
        assert!(close(l.slices[0].clip.y0, 98.0) && close(l.slices[0].clip.y1, 734.0));
    }

    #[test]
    fn positions_round_trip_in_both_layouts() {
        let (pages, column, measures) = book();
        for l in [
            Layout::paper(&pages),
            Layout::reading(&pages, &column, &measures),
        ] {
            for page in 0..6 {
                let a = Anchor {
                    page,
                    x: 200.0,
                    y: 333.0,
                };
                let (x, y) = l.to_content(a).unwrap();
                let b = l.to_page(x, y).unwrap();
                assert!(
                    b.page == page && close(b.x, a.x) && close(b.y, a.y),
                    "{b:?}"
                );
            }
        }
    }

    #[test]
    fn pages_that_are_not_measured_yet_are_not_cut() {
        let (pages, column, mut measures) = book();
        measures[2] = None;
        let l = Layout::reading(&pages, &column, &measures);
        assert!(close(l.slices[2].clip.y0, 0.0) && close(l.slices[2].clip.y1, 792.0));
        assert!(close(l.slices[2].x, 6.0 - 95.0));
    }

    #[test]
    fn pages_without_text_or_with_wide_text_are_shown_whole() {
        let (pages, column, mut measures) = book();
        measures[1] = Some(PageMeasure {
            page: 2,
            lines: vec![],
            boxes: vec![],
            figures: vec![],
        });
        measures[2] = Some(body(3, 40.0, 530.0, 100.0, 700.0));
        let l = Layout::reading(&pages, &column, &measures);
        for i in [1, 2] {
            assert!(close(l.slices[i].k, 393.0 / 612.0), "{i}");
            assert!(close(l.slices[i].x, 0.0));
        }
        assert!(close(l.slices[3].k, 1.0));
    }

    #[test]
    fn two_columns_are_stacked_in_reading_order() {
        let column = Column {
            width: 240.0,
            lefts: [vec![50.0, 310.0], vec![50.0, 310.0]],
            fixed: false,
        };
        let b = |x0, y0, x1, y1| ImageBox { x0, y0, x1, y1 };
        let mut m = body(1, 50.0, 240.0, 200.0, 700.0);
        m.lines.extend(body(1, 310.0, 240.0, 200.0, 700.0).lines);
        m.boxes = vec![
            b(100.0, 80.0, 512.0, 150.0),
            b(50.0, 200.0, 290.0, 700.0),
            b(310.0, 200.0, 550.0, 700.0),
        ];
        let l = Layout::reading(&[PAGE], &column, &[Some(m)]);
        assert_eq!(l.slices.len(), 3);
        assert!(l.slices[0].k < 1.0);
        assert!(l.slices.windows(2).all(|w| w[1].top > w[0].bottom()));
        // 右の段の文字は右の段の切り片に、同じ高さの左の段は左の切り片に
        let at = |x, y| l.to_content(Anchor { page: 0, x, y }).unwrap();
        assert!(close(at(310.0, 300.0).0, 6.0) && close(at(50.0, 300.0).0, 6.0));
        assert!(at(310.0, 300.0).1 > at(50.0, 690.0).1);
        // 題名は画面の幅に収まる
        let right = at(512.0, 100.0).0;
        assert!(right <= l.width);
    }

    #[test]
    fn visible_and_slice_at_handle_the_ends() {
        let (pages, column, measures) = book();
        let l = Layout::reading(&pages, &column, &measures);
        assert_eq!(l.visible(-10.0, 5.0).len(), 0);
        assert_eq!(l.visible(0.0, 100.0), 0..1);
        assert_eq!(l.visible(0.0, l.height), 0..6);
        assert_eq!(l.slice_at(l.height + 100.0).unwrap().page, 5);
        assert_eq!(Layout::default().to_page(0.0, 0.0), None);
    }

    #[test]
    fn things_outside_the_column_are_marked_on_their_side() {
        let mut m = body(1, 95.0, 381.0, 108.0, 724.0);
        m.lines.push(line(59.0, 80.0, 400.0));
        m.lines.push(line(500.0, 560.0, 300.0));
        m.lines.push(line(500.0, 540.0, 312.0));
        m.figures = vec![ImageBox {
            x0: 60.0,
            y0: 600.0,
            x1: 540.0,
            y1: 680.0,
        }];
        let o = outside(&m, 95.0, 381.0);
        let left: Vec<_> = o.iter().filter(|o| o.left).collect();
        let right: Vec<_> = o.iter().filter(|o| !o.left).collect();
        assert_eq!((left.len(), right.len()), (2, 2));
        // 2 行の注は 1 つの印にし、遠い方まで見せる
        assert!(close(right[0].y1, 322.0) && close(right[0].reach, 560.0));
        assert!(outside(&body(1, 95.0, 381.0, 108.0, 724.0), 95.0, 381.0).is_empty());
    }
}
