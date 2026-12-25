//! PDF をスマホで読むときの、ダブルタップの拡大（#114）の位置を決める。
//!
//! ページの文字の並びから「読む枠」（段・段をまたぐ題名や図）を読む順に作り、枠の幅を画面の幅に合わせて、
//! 上から画面 1 つ分ずつ進む。2 段組なら 左上 → 左下 → 右上 → 右下 の順になる。
//! 横長のページ（スライド）は、幅に合わせると字が小さすぎるときだけ左右に分ける。
//! 座標はページの点（左上が原点）。画面に依らない計算だけをここに置く。

use crate::pdf_render::{ImageBox, PageSize, TextGlyph};

/// 読む枠。`lines` は中の行（と図）の上端と下端（上から順）で、行の途中で画面を切らないために使う。
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub lines: Vec<(f32, f32)>,
}

/// 進む向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Next,
    Prev,
}

/// 枠の左右に空ける余白（点）
pub const PANEL_PAD: f32 = 8.0;
/// 拡大の上限（点あたりの画面の px）。広い画面（iPad など）で文字が大きくなりすぎないように
pub const MAX_PANEL_SCALE: f32 = 2.6;

/// 同じ行の文字をつなげる、文字の高さに対する横のすき間（段の間はこれより広い）
const JOIN_GAP: f32 = 0.9;
/// 段の境目を探す範囲（ページの幅に対する割合）と、境目をまたいだとみなす重なり（点）
const GUTTER_RANGE: (f32, f32) = (0.3, 0.7);
const CROSS_SLACK: f32 = 4.0;
/// 2 段組とみなすのに要る、左右に並んだ行の数と、その行の幅（ページの幅に対する割合。表の列を段としない）
const MIN_PAIRS: usize = 5;
const MIN_COLUMN_W: f32 = 0.2;
/// 段をまたぐ文字がこれより低く、大きい文字でもなければ、柱（ページの上下の見出し）などとみなして枠にしない（点）
const THIN: f32 = 20.0;
const TITLE_RATIO: f32 = 1.3;
/// 片方の段が図だけなどで並ぶ行が少なくても、幅のある行がこの数以上片側にあり、またぐ行がその 1/5 以下なら 2 段組とみなす
const MIN_ONE_SIDED: usize = 15;
/// 題名や図のそばで、段の部分がこれより低ければ（著者名など）まとめて 1 つの枠にする（点）
const SHORT_COLUMNS: f32 = 60.0;
/// ページの大部分を覆う画像（スキャンした紙）は、図として扱わない
const SCAN_AREA: f32 = 0.8;
/// 文字の無いページを左右に分けるときの重なり（ページの幅に対する割合）
const HALF_OVERLAP: f32 = 0.03;
/// 横長のページは、幅に合わせた倍率（点あたりの px）がこれより小さければ左右に分ける
const SPLIT_BELOW: f32 = 0.7;
/// 左右に分ける位置を探す範囲と、行の途中で切るときの重なり（枠の幅に対する割合）
const SPLIT_RANGE: (f32, f32) = (0.4, 0.6);
const SPLIT_OVERLAP: f32 = 0.04;
/// 1 行とみなす文字の数の下限（余白の縦書きの印は 1〜2 文字ずつの行になる）
const MIN_GLYPHS: usize = 3;
/// 次の画面へは、少なくとも画面の高さのこの割合は進む
const MIN_ADVANCE: f32 = 0.3;
/// 払ったとみなす指の動き（px）
const SWIPE_MIN: f32 = 40.0;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Seg {
    pub(crate) x0: f32,
    pub(crate) y0: f32,
    pub(crate) x1: f32,
    pub(crate) y1: f32,
    image: bool,
}

impl Seg {
    fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    fn cy(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }
    fn crosses(&self, x: f32) -> bool {
        self.x0 < x - CROSS_SLACK && self.x1 > x + CROSS_SLACK
    }
}

/// 文字を行（段ごと）の切れ端にまとめる。縦書きの印・1 文字だけのものなど、細いものは除く。
/// 文字の数も返す。
pub(crate) fn segments(glyphs: &[TextGlyph], page: PageSize) -> Vec<(Seg, usize)> {
    let mut out: Vec<(Seg, usize)> = Vec::new();
    let mut cur: Option<(Seg, usize)> = None;
    for g in glyphs {
        let ok = [g.x0, g.y0, g.x1, g.y1].iter().all(|v| v.is_finite())
            && g.x1 > 0.0
            && g.x0 < page.width
            && g.y1 > 0.0
            && g.y0 < page.height
            && !g.text.trim().is_empty();
        if !ok {
            continue;
        }
        let h = g.height().max(1.0);
        match &mut cur {
            Some((s, n))
                if (s.cy() - g.center_y()).abs() < 0.5 * h.max(s.h())
                    && g.x0 - s.x1 < JOIN_GAP * h
                    && s.x0 - g.x1 < JOIN_GAP * h =>
            {
                s.x0 = s.x0.min(g.x0);
                s.y0 = s.y0.min(g.y0);
                s.x1 = s.x1.max(g.x1);
                s.y1 = s.y1.max(g.y1);
                *n += g.text.chars().count();
            }
            _ => {
                let seg = Seg {
                    x0: g.x0,
                    y0: g.y0,
                    x1: g.x1,
                    y1: g.y1,
                    image: false,
                };
                out.extend(cur.replace((seg, g.text.chars().count())));
            }
        }
    }
    out.extend(cur);
    out.into_iter()
        .filter(|(s, n)| *n >= MIN_GLYPHS && s.w() > s.h())
        .collect()
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// 2 段組なら、段の境目の x: 幅のある行が左右に並ぶ数から、またぐ行の数を引いて、いちばん多い所の真ん中。
fn gutter(segs: &[Seg], page: PageSize) -> Option<f32> {
    let (from, to) = (page.width * GUTTER_RANGE.0, page.width * GUTTER_RANGE.1);
    let wide: Vec<&Seg> = segs
        .iter()
        .filter(|s| s.w() >= page.width * MIN_COLUMN_W)
        .collect();
    let mut best: Option<(i64, usize, f32)> = None; // (点数, 続く長さ, 始まり)
    let mut run: Option<(i64, usize, f32)> = None;
    for i in 0..=(to - from).max(0.0) as usize {
        let x = from + i as f32;
        let right: Vec<&&Seg> = wide.iter().filter(|s| s.x0 >= x).collect();
        let pairs = wide
            .iter()
            .filter(|l| l.x1 <= x && right.iter().any(|r| r.y0 < l.y1 && r.y1 > l.y0))
            .count();
        let crossing = segs.iter().filter(|s| s.x0 < x && s.x1 > x).count();
        let one_sided = right.len() + wide.iter().filter(|s| s.x1 <= x).count();
        let clear = one_sided >= MIN_ONE_SIDED
            && crossing * 5 <= one_sided
            && segs.iter().any(|s| s.x1 <= x)
            && segs.iter().any(|s| s.x0 >= x);
        if pairs < MIN_PAIRS && !clear {
            run = None;
            continue;
        }
        let score = pairs as i64 - crossing as i64;
        let r = match run {
            Some((m, len, start)) if m == score => (m, len + 1, start),
            _ => (score, 1, x),
        };
        run = Some(r);
        if best.is_none_or(|b| r.0 > b.0 || (r.0 == b.0 && r.1 > b.1)) {
            best = Some(r);
        }
    }
    let (_, len, start) = best?;
    Some(start + (len - 1) as f32 / 2.0)
}

fn panel_of(segs: &[Seg]) -> Option<Panel> {
    let first = segs.first()?;
    let mut p = Panel {
        x0: first.x0,
        y0: first.y0,
        x1: first.x1,
        y1: first.y1,
        lines: segs.iter().map(|s| (s.y0, s.y1)).collect(),
    };
    for s in segs {
        p.x0 = p.x0.min(s.x0);
        p.y0 = p.y0.min(s.y0);
        p.x1 = p.x1.max(s.x1);
        p.y1 = p.y1.max(s.y1);
    }
    p.lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(p)
}

/// 上から続く、同じ種類（段をまたぐ・段の中）のまとまり。
struct Band {
    full: bool,
    segs: Vec<Seg>,
}

impl Band {
    fn height(&self) -> f32 {
        panel_of(&self.segs).map_or(0.0, |p| p.y1 - p.y0)
    }
}

/// 隣り合う同じ種類のまとまりをつなぐ。
fn merge(bands: Vec<Band>) -> Vec<Band> {
    let mut out: Vec<Band> = Vec::new();
    for b in bands {
        match out.last_mut() {
            Some(last) if last.full == b.full => last.segs.extend(b.segs),
            _ => out.push(b),
        }
    }
    out
}

/// 段の境目が `x` のページを、上から順のまとまりに分ける。
fn bands(segs: &[Seg], x: f32) -> Vec<Band> {
    let wide_images: Vec<Seg> = segs
        .iter()
        .filter(|s| s.image && s.crosses(x))
        .copied()
        .collect();
    let across: Vec<Seg> = segs
        .iter()
        .filter(|s| !s.image && s.crosses(x))
        .copied()
        .collect();
    let full = |s: &Seg| {
        s.crosses(x)
            // またぐ文字と同じ行のもの（段をまたぐ表の、左右の列）
            || (!s.image && across.iter().any(|a| s.cy() > a.y0 && s.cy() < a.y1))
            || wide_images
                .iter()
                .any(|i| s.cy() > i.y0 && s.cy() < i.y1 && s.x0 >= i.x0 && s.x1 <= i.x1)
    };
    let mut sorted = segs.to_vec();
    sorted.sort_by(|a, b| a.cy().total_cmp(&b.cy()));
    let all = merge(
        sorted
            .into_iter()
            .map(|s| Band {
                full: full(&s),
                segs: vec![s],
            })
            .collect(),
    );
    // 柱や、段からはみ出した 1 行は枠にしない（段の流れを切らない）
    let body = median(segs.iter().filter(|s| !s.image).map(Seg::h).collect());
    let mut kept = merge(
        all.into_iter()
            .filter(|b| {
                !b.full
                    || b.height() >= THIN
                    || b.segs.iter().any(|s| s.image || s.h() > body * TITLE_RATIO)
            })
            .collect(),
    );
    // 題名・図のそばの短い段（著者名、段落の最後の短い行など）は、そのまとまりに入れる
    if kept.iter().any(|b| b.full) {
        for b in &mut kept {
            b.full = b.full || b.height() < SHORT_COLUMNS;
        }
    }
    merge(kept)
}

/// 幅 `view_w`（px）の画面で読むときの、ページの読む枠を、読む順に返す（必ず 1 つ以上）。
pub fn panels(
    glyphs: &[TextGlyph],
    images: &[ImageBox],
    page: PageSize,
    view_w: f32,
) -> Vec<Panel> {
    let mut segs: Vec<Seg> = segments(glyphs, page).into_iter().map(|(s, _)| s).collect();
    if segs.is_empty() {
        return halves(page);
    }
    let landscape = page.width > page.height;
    // 横長のページ（スライド）は段に分けず、左右に分けるだけにする（細かく分かれすぎるため）
    let x = (!landscape).then(|| gutter(&segs, page)).flatten();
    segs.extend(
        images
            .iter()
            .map(|b| Seg {
                x0: b.x0.max(0.0),
                y0: b.y0.max(0.0),
                x1: b.x1.min(page.width),
                y1: b.y1.min(page.height),
                image: true,
            })
            .filter(|s| {
                s.w() > 0.0 && s.h() > 0.0 && s.w() * s.h() < SCAN_AREA * page.width * page.height
            }),
    );
    let groups: Vec<Vec<Seg>> = match x {
        None => vec![segs],
        Some(x) => bands(&segs, x)
            .into_iter()
            .flat_map(|b| {
                if b.full {
                    return [b.segs, Vec::new()];
                }
                let (left, right) = b.segs.into_iter().partition(|s| (s.x0 + s.x1) / 2.0 < x);
                [left, right]
            })
            .collect(),
    };
    groups
        .iter()
        .filter_map(|g| panel_of(g).map(|p| (g, p)))
        .flat_map(|(g, p)| {
            if landscape && panel_scale(&p, view_w) < SPLIT_BELOW {
                split(g, &p)
            } else {
                vec![p]
            }
        })
        .collect()
}

/// 枠を左右に分ける。真ん中の近くで、行をいちばん切らない所で切る（切る行があれば、少し重ねる）。
fn split(segs: &[Seg], p: &Panel) -> Vec<Panel> {
    let w = p.x1 - p.x0;
    let (from, to) = (p.x0 + w * SPLIT_RANGE.0, p.x0 + w * SPLIT_RANGE.1);
    let mid = p.x0 + w / 2.0;
    let cuts = |x: f32| segs.iter().filter(|s| s.x0 < x && s.x1 > x).count();
    let (n, x) = (0..=(to - from) as usize)
        .map(|i| from + i as f32)
        .map(|x| (cuts(x), x))
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then((a.1 - mid).abs().total_cmp(&(b.1 - mid).abs()))
        })
        .unwrap_or((1, mid));
    let over = if n == 0 { 0.0 } else { w * SPLIT_OVERLAP };
    let clip = |a: f32, b: f32| -> Vec<Seg> {
        segs.iter()
            .filter(|s| s.x0 < b && s.x1 > a)
            .map(|s| Seg {
                x0: s.x0.max(a),
                x1: s.x1.min(b),
                ..*s
            })
            .collect()
    };
    [clip(p.x0, x + over), clip(x - over, p.x1)]
        .iter()
        .filter_map(|g| panel_of(g))
        .collect()
}

/// 文字の無いページ（スキャン）は、左半分 → 右半分に分ける。
fn halves(page: PageSize) -> Vec<Panel> {
    let (mid, over) = (page.width / 2.0, page.width * HALF_OVERLAP);
    [(0.0, mid + over), (mid - over, page.width)]
        .into_iter()
        .map(|(x0, x1)| Panel {
            x0,
            y0: 0.0,
            x1,
            y1: page.height,
            lines: Vec::new(),
        })
        .collect()
}

/// 枠の幅を画面の幅 `view_w`（px）に合わせる倍率（点あたりの px）。
pub fn panel_scale(panel: &Panel, view_w: f32) -> f32 {
    let w = (panel.x1 - panel.x0).max(1.0) + 2.0 * PANEL_PAD;
    (view_w.max(1.0) / w).min(MAX_PANEL_SCALE)
}

/// 枠を、高さ `view_h`（点）の画面で上から読むときの、画面の上端の位置（点）。必ず 1 つ以上。
/// 次の画面は、前の画面に下まで入りきらなかった最初の行から始める。
pub fn stops(panel: &Panel, view_h: f32) -> Vec<f32> {
    let mut out = vec![panel.y0];
    if !(view_h.is_finite() && view_h >= 1.0) {
        return out;
    }
    let mut top = panel.y0;
    while top + view_h < panel.y1 - 0.5 {
        let bottom = top + view_h;
        top = panel
            .lines
            .iter()
            .filter(|(y0, y1)| *y1 > bottom && *y0 >= top + view_h * MIN_ADVANCE)
            .map(|(y0, _)| *y0)
            .fold(bottom, f32::min);
        out.push(top);
    }
    out
}

/// 止まる位置: 枠の番号と、画面の上端の位置（ページの点）
pub type Stop = (usize, f32);

/// 画面（幅・高さ、px）を枠の幅に合わせたときに見える高さ（点）。
pub fn view_height(panel: &Panel, view: (f32, f32)) -> f32 {
    view.1 / panel_scale(panel, view.0)
}

/// ページの最初の位置。
pub fn first_stop(panels: &[Panel]) -> Option<Stop> {
    panels.first().map(|p| (0, p.y0))
}

/// 枠 `i` の最後の位置。
fn end_of(panels: &[Panel], i: usize, view: (f32, f32)) -> Option<Stop> {
    let p = panels.get(i)?;
    stops(p, view_height(p, view)).last().map(|y| (i, *y))
}

/// ページの最後の位置。
pub fn last_stop(panels: &[Panel], view: (f32, f32)) -> Option<Stop> {
    end_of(panels, panels.len().checked_sub(1)?, view)
}

/// 押した点が見える位置。
pub fn landing(panels: &[Panel], x: f32, y: f32, view: (f32, f32)) -> Option<Stop> {
    let i = panel_at(panels, x, y)?;
    let p = &panels[i];
    let top = stops(p, view_height(p, view))
        .into_iter()
        .rfind(|t| *t <= y)
        .unwrap_or(p.y0);
    Some((i, top))
}

/// 1 つ進む・戻る。None ならページの端（次・前のページへ）。
/// 今の位置は、画面の高さが変わったあと（シートを動かした・回した）でもよい。
pub fn advance(panels: &[Panel], at: Stop, step: Step, view: (f32, f32)) -> Option<Stop> {
    const EPS: f32 = 0.5;
    let (i, top) = at;
    let p = panels.get(i)?;
    let h = view_height(p, view);
    match step {
        Step::Next => {
            // 今の位置から下を読む
            let rest = Panel {
                y0: top,
                ..p.clone()
            };
            match stops(&rest, h).get(1) {
                Some(y) => Some((i, *y)),
                None => panels.get(i + 1).map(|p| (i + 1, p.y0)),
            }
        }
        Step::Prev => stops(p, h)
            .into_iter()
            .rfind(|y| *y < top - EPS)
            .map(|y| (i, y))
            .or_else(|| end_of(panels, i.checked_sub(1)?, view)),
    }
}

/// 点 (x, y) を含む枠（無ければいちばん近い枠）の番号。
pub fn panel_at(panels: &[Panel], x: f32, y: f32) -> Option<usize> {
    let distance = |p: &Panel| {
        let dx = (p.x0 - x).max(x - p.x1).max(0.0);
        let dy = (p.y0 - y).max(y - p.y1).max(0.0);
        dx.hypot(dy)
    };
    panels
        .iter()
        .enumerate()
        .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
        .map(|(i, _)| i)
}

/// 指の動き（px）が、次・前へ進む動きか。左か上へ払うと次、右か下へ払うと前。
pub fn swipe(dx: f32, dy: f32) -> Option<Step> {
    let main = if dx.abs() >= dy.abs() { dx } else { dy };
    if main <= -SWIPE_MIN {
        Some(Step::Next)
    } else if main >= SWIPE_MIN {
        Some(Step::Prev)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PageSize = PageSize {
        width: 600.0,
        height: 800.0,
    };

    /// iPhone の幅（px）
    const PHONE: f32 = 390.0;
    /// 横長のスライド
    const SLIDE: PageSize = PageSize {
        width: 1000.0,
        height: 600.0,
    };

    /// (x0, y) から x1 まで、幅 5・高さ 10 の文字を並べた 1 行
    fn line(x0: f32, x1: f32, y: f32) -> Vec<TextGlyph> {
        let n = ((x1 - x0) / 5.0) as usize;
        (0..n)
            .map(|i| TextGlyph {
                text: "a".into(),
                x0: x0 + i as f32 * 5.0,
                y0: y,
                x1: x0 + (i + 1) as f32 * 5.0,
                y1: y + 10.0,
            })
            .collect()
    }

    /// y0 から y1 まで 12 点おきの行
    fn block(x0: f32, x1: f32, y0: f32, y1: f32) -> Vec<TextGlyph> {
        let mut out = Vec::new();
        let mut y = y0;
        while y + 10.0 <= y1 {
            out.extend(line(x0, x1, y));
            y += 12.0;
        }
        out
    }

    fn two_columns(y0: f32) -> Vec<TextGlyph> {
        let mut g = block(50.0, 290.0, y0, 750.0);
        g.extend(block(310.0, 550.0, y0, 750.0));
        g
    }

    fn xs(p: &Panel) -> (f32, f32) {
        (p.x0, p.x1)
    }

    #[test]
    fn two_columns_are_read_left_then_right() {
        let p = panels(&two_columns(60.0), &[], PAGE, PHONE);
        assert_eq!(p.len(), 2);
        assert_eq!(xs(&p[0]), (50.0, 290.0));
        assert_eq!(xs(&p[1]), (310.0, 550.0));
        assert_eq!(p[0].y0, 60.0);
    }

    #[test]
    fn two_columns_go_top_left_bottom_left_top_right_bottom_right() {
        let p = panels(&two_columns(60.0), &[], PAGE, PHONE);
        // 画面の高さがページの半分くらい
        let order: Vec<(f32, bool)> = p
            .iter()
            .flat_map(|p| stops(p, 400.0).into_iter().map(|y| (p.x0, y > 300.0)))
            .collect();
        assert_eq!(
            order,
            vec![(50.0, false), (50.0, true), (310.0, false), (310.0, true)]
        );
    }

    #[test]
    fn row_ordered_glyphs_are_still_two_columns() {
        // 左の行 → 右の行 → 次の左の行 … の順に書かれた PDF
        let mut g = Vec::new();
        for i in 0..50 {
            let y = 60.0 + i as f32 * 12.0;
            g.extend(line(50.0, 290.0, y));
            g.extend(line(310.0, 550.0, y));
        }
        assert_eq!(panels(&g, &[], PAGE, PHONE).len(), 2);
    }

    #[test]
    fn a_wide_title_comes_before_the_columns() {
        let mut g = block(100.0, 500.0, 60.0, 130.0);
        g.extend(two_columns(160.0));
        let p = panels(&g, &[], PAGE, PHONE);
        assert_eq!(p.len(), 3);
        assert_eq!(xs(&p[0]), (100.0, 500.0));
        assert_eq!((p[1].x0, p[2].x0), (50.0, 310.0));
        assert!(p[0].y1 <= p[1].y0);
    }

    #[test]
    fn a_wide_figure_splits_the_columns() {
        let mut g = block(50.0, 290.0, 60.0, 300.0);
        g.extend(block(310.0, 550.0, 60.0, 300.0));
        g.extend(block(50.0, 290.0, 520.0, 750.0));
        g.extend(block(310.0, 550.0, 520.0, 750.0));
        let fig = ImageBox {
            x0: 60.0,
            y0: 320.0,
            x1: 540.0,
            y1: 500.0,
        };
        let p = panels(&g, &[fig], PAGE, PHONE);
        let x: Vec<f32> = p.iter().map(|p| p.x0).collect();
        assert_eq!(x, vec![50.0, 310.0, 60.0, 50.0, 310.0]);
    }

    #[test]
    fn a_running_header_does_not_add_a_panel() {
        let mut g = line(150.0, 450.0, 30.0);
        g.extend(two_columns(60.0));
        g.extend(line(295.0, 305.0, 770.0)); // ページの番号
        assert_eq!(panels(&g, &[], PAGE, PHONE).len(), 2);
    }

    #[test]
    fn one_column_is_one_panel_without_margins() {
        let p = panels(&block(90.0, 510.0, 60.0, 750.0), &[], PAGE, PHONE);
        assert_eq!(p.len(), 1);
        assert_eq!(xs(&p[0]), (90.0, 510.0));
    }

    #[test]
    fn a_table_in_one_column_is_not_two_columns() {
        let mut g = block(90.0, 510.0, 60.0, 400.0);
        g.extend(block(90.0, 150.0, 420.0, 700.0));
        g.extend(block(400.0, 460.0, 420.0, 700.0));
        assert_eq!(panels(&g, &[], PAGE, PHONE).len(), 1);
    }

    #[test]
    fn a_vertical_stamp_in_the_margin_is_ignored() {
        // arXiv の左の余白の縦書きの印
        let mut g: Vec<TextGlyph> = (0..30)
            .map(|i| TextGlyph {
                text: "x".into(),
                x0: 10.0,
                y0: 200.0 + i as f32 * 10.0,
                x1: 24.0,
                y1: 210.0 + i as f32 * 10.0,
            })
            .collect();
        g.extend(two_columns(60.0));
        let p = panels(&g, &[], PAGE, PHONE);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].x0, 50.0);
    }

    #[test]
    fn a_stamp_with_wide_glyph_boxes_is_ignored() {
        // 本物の arXiv の印: 回した文字の枠は、幅 20・高さ 5〜14 の横長になる
        let mut g: Vec<TextGlyph> = (0..30)
            .map(|i| TextGlyph {
                text: "i".into(),
                x0: 16.0,
                y0: 500.0 - i as f32 * 6.0,
                x1: 36.0,
                y1: 506.0 - i as f32 * 6.0,
            })
            .collect();
        g.extend(two_columns(60.0));
        assert_eq!(panels(&g, &[], PAGE, PHONE)[0].x0, 50.0);
    }

    #[test]
    fn columns_are_found_next_to_a_wide_table() {
        // 段をまたぐ表（列の間は空いている）が上にあっても、下の 2 段を見つける
        let mut g = Vec::new();
        for i in 0..12 {
            let y = 60.0 + i as f32 * 12.0;
            g.extend(line(50.0, 200.0, y));
            g.extend(line(260.0, 340.0, y));
            g.extend(line(400.0, 550.0, y));
        }
        g.extend(two_columns(240.0));
        let p = panels(&g, &[], PAGE, PHONE);
        assert_eq!(p.len(), 3, "{p:?}");
        assert_eq!((p[1].x0, p[2].x0), (50.0, 310.0));
    }

    #[test]
    fn a_column_of_figure_labels_beside_text_is_still_a_column() {
        // 左の段は図の中の短い文字だけ、右の段は本文
        let mut g = Vec::new();
        for i in 0..20 {
            g.extend(line(120.0, 180.0, 60.0 + i as f32 * 30.0));
        }
        g.extend(block(310.0, 550.0, 60.0, 750.0));
        let p = panels(&g, &[], PAGE, PHONE);
        assert_eq!(p.len(), 2);
        assert_eq!(xs(&p[1]), (310.0, 550.0));
    }

    #[test]
    fn a_slide_is_split_into_left_and_right_on_a_phone() {
        let g = block(40.0, 960.0, 60.0, 560.0);
        let p = panels(&g, &[], SLIDE, PHONE);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].x0, p[1].x1), (40.0, 960.0));
        // 行の途中で切れるので、少し重ねる
        assert!(p[0].x1 > p[1].x0);
        // 画面が低いとき（解説のシートを出しているとき）は 左上 → 左下 → 右上 → 右下
        let n: Vec<usize> = p.iter().map(|p| stops(p, 300.0).len()).collect();
        assert_eq!(n, vec![2, 2]);
        // 広い画面ではそのままで読めるので分けない
        assert_eq!(panels(&g, &[], SLIDE, 1000.0).len(), 1);
    }

    #[test]
    fn a_slide_is_split_where_no_line_is_cut() {
        let mut g = block(40.0, 440.0, 60.0, 90.0);
        g.extend(block(540.0, 960.0, 60.0, 90.0));
        let p = panels(&g, &[], SLIDE, PHONE);
        assert_eq!((xs(&p[0]), xs(&p[1])), ((40.0, 440.0), (540.0, 960.0)));
    }

    #[test]
    fn a_slide_with_columns_is_only_split_in_two() {
        // 見出し・図・2 列の箇条書きがあっても、細かく分けない
        let mut g = block(40.0, 900.0, 40.0, 100.0);
        g.extend(block(40.0, 440.0, 150.0, 500.0));
        g.extend(block(540.0, 960.0, 150.0, 500.0));
        assert_eq!(panels(&g, &[], SLIDE, PHONE).len(), 2);
    }

    #[test]
    fn advancing_walks_every_stop_and_back() {
        let p = panels(&two_columns(60.0), &[], PAGE, PHONE);
        let view = (PHONE, 600.0); // 1.5 倍くらい → 高さは約 390 点
        let mut at = first_stop(&p).unwrap();
        let mut seen = vec![at];
        while let Some(next) = advance(&p, at, Step::Next, view) {
            at = next;
            seen.push(at);
        }
        let order: Vec<(usize, bool)> = seen.iter().map(|(i, y)| (*i, *y > 300.0)).collect();
        assert_eq!(order, vec![(0, false), (0, true), (1, false), (1, true)]);
        assert_eq!(last_stop(&p, view), Some(at));
        // 戻ると同じ所を逆に通る
        let mut back = vec![at];
        while let Some(prev) = advance(&p, at, Step::Prev, view) {
            at = prev;
            back.push(at);
        }
        back.reverse();
        assert_eq!(back, seen);
    }

    #[test]
    fn advancing_still_works_after_the_view_changed_height() {
        // シートを動かして画面の高さが変わり、今の位置がどの止まる位置とも違うとき
        let p = panels(&two_columns(60.0), &[], PAGE, PHONE);
        let view = (PHONE, 600.0);
        assert_eq!(advance(&p, (0, 200.0), Step::Prev, view), Some((0, 60.0)));
        let (i, y) = advance(&p, (0, 200.0), Step::Next, view).unwrap();
        assert!(i == 0 && y > 200.0);
        assert_eq!(advance(&p, (9, 0.0), Step::Next, view), None);
    }

    #[test]
    fn a_tap_lands_on_the_stop_that_shows_it() {
        let p = panels(&two_columns(60.0), &[], PAGE, PHONE);
        let view = (PHONE, 600.0);
        assert_eq!(landing(&p, 400.0, 100.0, view), Some((1, 60.0)));
        let (i, y) = landing(&p, 100.0, 700.0, view).unwrap();
        assert!(i == 0 && y > 300.0 && y <= 700.0);
        assert_eq!(landing(&[], 1.0, 1.0, view), None);
    }

    #[test]
    fn a_page_without_text_is_split_into_halves() {
        // スキャンした PDF: 左半分 → 右半分
        let p = panels(&[], &[], PAGE, PHONE);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].x0, p[1].x1), (0.0, 600.0));
        assert!(p[0].x1 >= 300.0 && p[1].x0 <= 300.0);
        assert_eq!(stops(&p[0], 400.0).len(), 2);
    }

    fn panel(y0: f32, y1: f32, lines: Vec<(f32, f32)>) -> Panel {
        Panel {
            x0: 50.0,
            y0,
            x1: 290.0,
            y1,
            lines,
        }
    }

    #[test]
    fn scale_fits_the_panel_width_and_is_capped() {
        let p = panel(0.0, 100.0, vec![]);
        assert_eq!(panel_scale(&p, 384.0), 384.0 / (240.0 + 2.0 * PANEL_PAD));
        assert_eq!(panel_scale(&p, 2000.0), MAX_PANEL_SCALE);
        // 幅がおかしくても正の数
        assert!(panel_scale(&p, 0.0) > 0.0);
    }

    #[test]
    fn stops_start_at_the_first_line_not_fully_shown() {
        let lines: Vec<(f32, f32)> = (0..20)
            .map(|i| (i as f32 * 12.0, i as f32 * 12.0 + 10.0))
            .collect();
        let s = stops(&panel(0.0, 238.0, lines), 100.0);
        // 100 までに収まるのは 84〜94 の行まで。次は 96 の行から
        assert_eq!(s, vec![0.0, 96.0, 192.0]);
    }

    #[test]
    fn stops_always_advance_past_a_tall_figure() {
        let s = stops(&panel(0.0, 300.0, vec![(0.0, 300.0)]), 100.0);
        assert_eq!(s, vec![0.0, 100.0, 200.0]);
        assert_eq!(stops(&panel(0.0, 80.0, vec![]), 100.0), vec![0.0]);
        // 高さがおかしくても止まる
        assert_eq!(stops(&panel(0.0, 80.0, vec![]), 0.0), vec![0.0]);
        assert_eq!(stops(&panel(0.0, 80.0, vec![]), f32::NAN), vec![0.0]);
    }

    #[test]
    fn tapped_panel_is_found_even_in_the_gutter() {
        let p = panels(&two_columns(60.0), &[], PAGE, PHONE);
        assert_eq!(panel_at(&p, 100.0, 400.0), Some(0));
        assert_eq!(panel_at(&p, 400.0, 400.0), Some(1));
        assert_eq!(panel_at(&p, 303.0, 400.0), Some(1));
        assert_eq!(panel_at(&p, 5.0, 5.0), Some(0));
        assert_eq!(panel_at(&[], 5.0, 5.0), None);
    }

    #[test]
    fn swipes_map_to_steps() {
        assert_eq!(swipe(-80.0, 5.0), Some(Step::Next));
        assert_eq!(swipe(80.0, 5.0), Some(Step::Prev));
        assert_eq!(swipe(3.0, -80.0), Some(Step::Next));
        assert_eq!(swipe(3.0, 80.0), Some(Step::Prev));
        assert_eq!(swipe(-20.0, 10.0), None);
        assert_eq!(swipe(f32::NAN, 0.0), None);
    }
}
