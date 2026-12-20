//! PDF の付箋（#112）。HTML の付箋（段落の番号と文字の位置）と同じ `Bookmark` に、
//! PDF ではページ（1 から）と、そのページの上端からの位置（点）を入れる。
//!
//! - `block` = ページ（1 から）、`offset` = ページの上端からの位置（点、整数）
//! - 書き出しは、その位置より下にある最初の行の文字（ページに文字が無ければ「p. 3」）

use crate::pdf_render::TextGlyph;
use crate::{Bookmark, BookmarkPut, MAX_BOOKMARK_SNIPPET_CHARS};

/// PDF の中の位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfSpot {
    /// ページ（1 から）
    pub page: u32,
    /// ページの上端からの位置（点）
    pub y: f32,
}

/// 貼る付箋の本文を作る。
pub fn to_put(paper_id: &str, spot: PdfSpot, snippet: &str) -> BookmarkPut {
    let y = if spot.y.is_finite() {
        spot.y.max(0.0)
    } else {
        0.0
    };
    BookmarkPut {
        paper_id: paper_id.to_string(),
        block: spot.page.max(1),
        offset: y.round() as u32,
        snippet: snippet.to_string(),
    }
}

/// 保存した付箋を、`page_count` ページの PDF の位置に戻す。ページが無ければ None（別の PDF・版が変わった）。
pub fn spot_of(bookmark: &Bookmark, page_count: u32) -> Option<PdfSpot> {
    (1..=page_count)
        .contains(&bookmark.block)
        .then_some(PdfSpot {
            page: bookmark.block,
            y: bookmark.offset as f32,
        })
}

/// 付箋の書き出し: `y` より下（その行を含む）の最初の行の文字。文字が無ければ「p. <page>」。
pub fn snippet_at(glyphs: &[TextGlyph], page: u32, y: f32) -> String {
    // その位置を含む行（下端が位置より下）のうち、いちばん上の行
    let line_top = glyphs
        .iter()
        .filter(|g| g.y1 > y && !g.text.trim().is_empty())
        .map(|g| g.y0)
        .min_by(f32::total_cmp);
    let Some(top) = line_top else {
        return format!("p. {page}");
    };
    // その行の文字（取り出した順）。語の間の空白は pdf_text の組み立てに任せる
    let on_line = |g: &TextGlyph| {
        (g.center_y() - (top + g.height() / 2.0)).abs() <= g.height().max(1.0) / 2.0
    };
    let first = glyphs.iter().position(on_line);
    let last = glyphs.iter().rposition(on_line);
    let (Some(first), Some(last)) = (first, last) else {
        return format!("p. {page}");
    };
    let text = crate::pdf_text::text_of(glyphs, first, last);
    if text.is_empty() {
        return format!("p. {page}");
    }
    text.chars().take(MAX_BOOKMARK_SNIPPET_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(text: &str, x0: f32, y0: f32) -> TextGlyph {
        TextGlyph {
            text: text.into(),
            x0,
            y0,
            x1: x0 + 5.0,
            y1: y0 + 10.0,
        }
    }

    fn bookmark(block: u32, offset: u32) -> Bookmark {
        Bookmark {
            block,
            offset,
            snippet: String::new(),
            updated_at: 0,
        }
    }

    #[test]
    fn put_stores_page_and_rounded_position() {
        let put = to_put("pdf-4", PdfSpot { page: 3, y: 120.6 }, "Intro");
        assert_eq!(put.paper_id, "pdf-4");
        assert_eq!(put.block, 3);
        assert_eq!(put.offset, 121);
        assert_eq!(put.snippet, "Intro");
    }

    #[test]
    fn put_clamps_negative_and_non_finite_positions_to_the_page_top() {
        assert_eq!(to_put("pdf-1", PdfSpot { page: 1, y: -8.0 }, "").offset, 0);
        assert_eq!(
            to_put(
                "pdf-1",
                PdfSpot {
                    page: 1,
                    y: f32::NAN
                },
                ""
            )
            .offset,
            0
        );
        // ページ 0 は無いので 1 にする
        assert_eq!(to_put("pdf-1", PdfSpot { page: 0, y: 5.0 }, "").block, 1);
    }

    #[test]
    fn spot_round_trips_through_a_saved_bookmark() {
        let put = to_put("pdf-4", PdfSpot { page: 2, y: 300.0 }, "x");
        let saved = bookmark(put.block, put.offset);
        assert_eq!(spot_of(&saved, 10), Some(PdfSpot { page: 2, y: 300.0 }));
    }

    #[test]
    fn spot_on_a_missing_page_is_none() {
        assert_eq!(spot_of(&bookmark(11, 0), 10), None);
        assert_eq!(spot_of(&bookmark(0, 0), 10), None);
        assert_eq!(spot_of(&bookmark(1, 0), 0), None);
    }

    #[test]
    fn snippet_is_the_first_line_at_or_below_the_position() {
        let glyphs = vec![
            g("A", 0.0, 10.0),
            g("b", 6.0, 10.0),
            g("N", 0.0, 50.0),
            g("e", 6.0, 50.0),
            g("x", 12.0, 50.0),
            g("t", 0.0, 70.0),
        ];
        assert_eq!(snippet_at(&glyphs, 1, 45.0), "Nex");
        // 行の途中（行の上端より下）でも、その行から
        assert_eq!(snippet_at(&glyphs, 1, 55.0), "Nex");
        assert_eq!(snippet_at(&glyphs, 1, 0.0), "Ab");
    }

    #[test]
    fn snippet_keeps_the_space_between_words() {
        // 語の間が空いている（実際の PDF の見出し「OmniVLA-RL A PREPRINT」で、空白が落ちていた）
        let glyphs = vec![g("A", 0.0, 10.0), g("B", 40.0, 10.0)];
        assert_eq!(snippet_at(&glyphs, 1, 0.0), "A B");
    }

    #[test]
    fn snippet_falls_back_to_the_page_number() {
        assert_eq!(snippet_at(&[], 3, 0.0), "p. 3");
        assert_eq!(snippet_at(&[g("A", 0.0, 10.0)], 3, 500.0), "p. 3");
    }

    #[test]
    fn snippet_is_trimmed_to_the_bookmark_limit() {
        let glyphs: Vec<TextGlyph> = (0..200).map(|i| g("a", i as f32 * 6.0, 10.0)).collect();
        assert_eq!(
            snippet_at(&glyphs, 1, 0.0).chars().count(),
            MAX_BOOKMARK_SNIPPET_CHARS
        );
    }
}
