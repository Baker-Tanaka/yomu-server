//! PDF をスマホで読むときの、ダブルタップの拡大（#114）の位置を決める。
//!
//! ページの文字の並びから「読む枠」（段・段をまたぐ題名や図）を読む順に作り、枠の幅を画面の幅に合わせて、
//! 上から画面 1 つ分ずつ進む。2 段組なら 左上 → 左下 → 右上 → 右下 の順になる。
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

pub fn panels(_glyphs: &[TextGlyph], _images: &[ImageBox], _page: PageSize) -> Vec<Panel> {
    todo!()
}

/// 枠の幅を画面の幅 `view_w`（px）に合わせる倍率（点あたりの px）。
pub fn panel_scale(_panel: &Panel, _view_w: f32) -> f32 {
    todo!()
}

/// 枠を、高さ `view_h`（点）の画面で上から読むときの、画面の上端の位置（点）。必ず 1 つ以上。
pub fn stops(_panel: &Panel, _view_h: f32) -> Vec<f32> {
    todo!()
}

/// 点 (x, y) を含む枠（無ければいちばん近い枠）の番号。
pub fn panel_at(_panels: &[Panel], _x: f32, _y: f32) -> Option<usize> {
    todo!()
}

/// 指の動き（px）が、次・前へ進む動きか。左か上へ払うと次、右か下へ払うと前。
pub fn swipe(_dx: f32, _dy: f32) -> Option<Step> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PageSize = PageSize {
        width: 600.0,
        height: 800.0,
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
        let p = panels(&two_columns(60.0), &[], PAGE);
        assert_eq!(p.len(), 2);
        assert_eq!(xs(&p[0]), (50.0, 290.0));
        assert_eq!(xs(&p[1]), (310.0, 550.0));
        assert_eq!(p[0].y0, 60.0);
    }

    #[test]
    fn two_columns_go_top_left_bottom_left_top_right_bottom_right() {
        let p = panels(&two_columns(60.0), &[], PAGE);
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
        assert_eq!(panels(&g, &[], PAGE).len(), 2);
    }

    #[test]
    fn a_wide_title_comes_before_the_columns() {
        let mut g = block(100.0, 500.0, 60.0, 130.0);
        g.extend(two_columns(160.0));
        let p = panels(&g, &[], PAGE);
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
        let p = panels(&g, &[fig], PAGE);
        let x: Vec<f32> = p.iter().map(|p| p.x0).collect();
        assert_eq!(x, vec![50.0, 310.0, 60.0, 50.0, 310.0]);
    }

    #[test]
    fn a_running_header_does_not_add_a_panel() {
        let mut g = line(150.0, 450.0, 30.0);
        g.extend(two_columns(60.0));
        g.extend(line(295.0, 305.0, 770.0)); // ページの番号
        assert_eq!(panels(&g, &[], PAGE).len(), 2);
    }

    #[test]
    fn one_column_is_one_panel_without_margins() {
        let p = panels(&block(90.0, 510.0, 60.0, 750.0), &[], PAGE);
        assert_eq!(p.len(), 1);
        assert_eq!(xs(&p[0]), (90.0, 510.0));
    }

    #[test]
    fn a_table_in_one_column_is_not_two_columns() {
        let mut g = block(90.0, 510.0, 60.0, 400.0);
        g.extend(block(90.0, 150.0, 420.0, 700.0));
        g.extend(block(400.0, 460.0, 420.0, 700.0));
        assert_eq!(panels(&g, &[], PAGE).len(), 1);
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
        let p = panels(&g, &[], PAGE);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].x0, 50.0);
    }

    #[test]
    fn a_page_without_text_is_split_into_halves() {
        // スキャンした PDF: 左半分 → 右半分
        let p = panels(&[], &[], PAGE);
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
        let p = panels(&two_columns(60.0), &[], PAGE);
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
