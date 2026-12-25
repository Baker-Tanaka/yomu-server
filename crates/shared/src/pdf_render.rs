//! PDF の描画 Worker（crates/pdf-worker、hayro）と画面（crates/web の pdf_app.rs）のやりとり。
//!
//! 制御の内容は JSON（このモジュールの型）で、PDF の中身と描いた画素は ArrayBuffer のまま移す（コピーしない）。
//! 座標はページの点（1/72 インチ）で、左上が原点・下向きが正。

use serde::{Deserialize, Serialize};

/// 画面 → Worker
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerRequest {
    /// PDF を開く（中身は一緒に送る ArrayBuffer）
    Open { doc: u32 },
    /// 1 ページを `scale`（点あたりの画素）で描く。`dark` なら暗い地にする（[`darken`]）
    Render {
        doc: u32,
        page: u32,
        scale: f32,
        req: u64,
        #[serde(default)]
        dark: bool,
    },
    /// 1 ページの文字と位置を取り出す
    Text { doc: u32, page: u32, req: u64 },
    /// 全ページの目次と語数を数える（#91。目次と残りの読書時間）
    Outline { doc: u32, req: u64 },
    /// 本文の列を割り出すために、ページの行と図の枠を測る（スマホの「読む」表示）
    Measure {
        doc: u32,
        /// ページ（1 から）
        pages: Vec<u32>,
        req: u64,
    },
    /// 閉じる（覚えている PDF を捨てる）
    Close { doc: u32 },
}

/// Worker → 画面
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerResponse {
    /// Worker が動き始めた
    Ready,
    Opened {
        doc: u32,
        pages: Vec<PageSize>,
    },
    /// 描いた画素（RGBA、乗算済み）は一緒に送る ArrayBuffer
    Rendered {
        doc: u32,
        page: u32,
        req: u64,
        width: u32,
        height: u32,
    },
    Text {
        doc: u32,
        page: u32,
        req: u64,
        glyphs: Vec<TextGlyph>,
        /// ページの画像（ラスター）の枠。押すと拡大して見せる（#71）
        #[serde(default)]
        images: Vec<ImageBox>,
    },
    /// 目次と、ページごとの語数（数えたページの分だけ）
    Outline {
        doc: u32,
        req: u64,
        entries: Vec<crate::pdf_outline::OutlineEntry>,
        words: Vec<u32>,
    },
    /// 測ったページ（読めなかったページは入らない）
    Measured {
        doc: u32,
        req: u64,
        pages: Vec<crate::pdf_column::PageMeasure>,
    },
    Error {
        doc: u32,
        #[serde(default)]
        req: Option<u64>,
        message: String,
    },
}

/// ページの大きさ（点）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// ページの画像の枠（点。左上が原点）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ImageBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// ページの 1 文字（合字などで複数の文字のこともある）と、その枠（点。左上が原点）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextGlyph {
    pub text: String,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl TextGlyph {
    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn center_y(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
}

/// 暗くしたページの地の明るさと、いちばん明るい所（真っ白・真っ黒にしない。目に優しく）
const DARK_FLOOR: f32 = 28.0;
const DARK_CEIL: f32 = 225.0;

/// 描いたページ（RGBA。不透明）を暗くする: 色合いは保ったまま明るさだけを反転する
/// （白い紙は暗い地に、黒い文字は明るい文字に。図の色は大きく変えない）。
pub fn darken(rgba: &mut [u8]) {
    let range = (DARK_CEIL - DARK_FLOOR) / 255.0;
    for px in rgba.as_chunks_mut::<4>().0 {
        let (r, g, b) = (f32::from(px[0]), f32::from(px[1]), f32::from(px[2]));
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        // c - Y（色の成分）はそのまま、明るさ Y を 255 - Y にする
        let shift = 255.0 - 2.0 * luma;
        for (i, c) in [r, g, b].into_iter().enumerate() {
            let v = (c + shift).clamp(0.0, 255.0);
            px[i] = (DARK_FLOOR + v * range).round() as u8;
        }
    }
}

/// 画素の枠（左上を含み、右下を含まない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

/// ページの画像の枠（点）を、`scale`（点あたりの画素）で描いた `width`×`height` の画素の枠にする（はみ出しは切る）。
pub fn image_pixel_rects(
    boxes: &[ImageBox],
    scale: f32,
    width: u32,
    height: u32,
) -> Vec<PixelRect> {
    let to_px = |v: f32, max: u32| -> u32 {
        if v.is_nan() || v <= 0.0 {
            0
        } else {
            (v.round() as u32).min(max)
        }
    };
    boxes
        .iter()
        .map(|b| PixelRect {
            x0: to_px(b.x0 * scale, width),
            y0: to_px(b.y0 * scale, height),
            x1: to_px(b.x1 * scale, width),
            y1: to_px(b.y1 * scale, height),
        })
        .filter(|r| r.x1 > r.x0 && r.y1 > r.y0)
        .collect()
}

/// [`darken`] と同じく暗くするが、`keep` の枠（ページの中の写真・図の画像）はそのままの色で残す（#92）。
pub fn darken_except(rgba: &mut [u8], width: u32, keep: &[PixelRect]) {
    if keep.is_empty() || width == 0 {
        darken(rgba);
        return;
    }
    let row_bytes = width as usize * 4;
    for (y, row) in rgba.chunks_mut(row_bytes).enumerate() {
        let y = y as u32;
        // この行で残す範囲（画素の x）。重なりはそのまま（同じ画素を 2 回残すだけ）
        let mut spans: Vec<(usize, usize)> = keep
            .iter()
            .filter(|r| r.y0 <= y && y < r.y1)
            .map(|r| (r.x0 as usize * 4, (r.x1 as usize * 4).min(row.len())))
            .collect();
        spans.sort_unstable();
        let mut at = 0;
        for (a, b) in spans {
            if a > at {
                darken(&mut row[at..a]);
            }
            at = at.max(b);
        }
        if at < row.len() {
            darken(&mut row[at..]);
        }
    }
}

/// 描く画素の上限（1 ページ）。iOS の Safari・端末のメモリに収まるように抑える
pub const MAX_RENDER_PIXELS: f32 = 16_000_000.0;
/// 1 辺の画素の上限（hayro の画像の幅・高さは u16。少し余裕を見る）
pub const MAX_RENDER_SIDE: f32 = 65_000.0;

/// 1 ページを描く倍率（点あたりの画素）を、画素数と 1 辺の上限に収める。
pub fn capped_scale(page: PageSize, scale: f32) -> f32 {
    let area = page.width * page.height;
    if !(scale.is_finite() && scale > 0.0) {
        return 1.0;
    }
    if area.is_nan() || area <= 0.0 {
        return scale;
    }
    let side = page.width.max(page.height);
    scale
        .min((MAX_RENDER_PIXELS / area).sqrt())
        .min(MAX_RENDER_SIDE / side)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip_as_tagged_json() {
        let r = WorkerRequest::Render {
            doc: 1,
            page: 3,
            scale: 2.0,
            req: 9,
            dark: true,
        };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"kind\":\"render\""), "{json}");
        assert_eq!(serde_json::from_str::<WorkerRequest>(&json).unwrap(), r);
    }

    #[test]
    fn error_without_req_parses() {
        let v: WorkerResponse =
            serde_json::from_str(r#"{"kind":"error","doc":2,"message":"x"}"#).unwrap();
        assert_eq!(
            v,
            WorkerResponse::Error {
                doc: 2,
                req: None,
                message: "x".into()
            }
        );
    }

    #[test]
    fn darken_inverts_lightness_and_keeps_hue() {
        let mut px = [
            255, 255, 255, 255, // 白い紙
            0, 0, 0, 255, // 黒い文字
            200, 40, 40, 255, // 赤い線
        ];
        darken(&mut px);
        assert_eq!(&px[0..4], &[28, 28, 28, 255]);
        assert_eq!(&px[4..8], &[225, 225, 225, 255]);
        // 赤は赤のまま（R がいちばん大きい）
        assert!(px[8] > px[9] && px[8] > px[10], "{:?}", &px[8..12]);
        assert_eq!(px[11], 255);
    }

    #[test]
    fn render_without_dark_parses() {
        let v: WorkerRequest =
            serde_json::from_str(r#"{"kind":"render","doc":1,"page":2,"scale":1.5,"req":3}"#)
                .unwrap();
        assert!(matches!(v, WorkerRequest::Render { dark: false, .. }));
    }

    #[test]
    fn scale_is_capped_by_pixels() {
        let a4 = PageSize {
            width: 595.0,
            height: 842.0,
        };
        assert_eq!(capped_scale(a4, 2.0), 2.0);
        let s = capped_scale(a4, 50.0);
        assert!(a4.width * s * a4.height * s <= MAX_RENDER_PIXELS + 1.0);
        assert_eq!(capped_scale(a4, f32::NAN), 1.0);
        // 細長いページは 1 辺の上限（u16）にも収める
        let tall = PageSize {
            width: 50.0,
            height: 20_000.0,
        };
        let s = capped_scale(tall, 4.0);
        assert!(tall.height * s <= MAX_RENDER_SIDE, "{s}");
        assert_eq!(capped_scale(a4, 0.0), 1.0);
    }

    #[test]
    fn image_rects_are_scaled_and_clipped_to_the_pixmap() {
        let boxes = [
            ImageBox {
                x0: 10.0,
                y0: 20.0,
                x1: 30.0,
                y1: 40.0,
            },
            ImageBox {
                x0: -5.0,
                y0: 90.0,
                x1: 200.0,
                y1: 300.0,
            },
            // 全部はみ出したものは出さない
            ImageBox {
                x0: 500.0,
                y0: 500.0,
                x1: 600.0,
                y1: 600.0,
            },
        ];
        let r = image_pixel_rects(&boxes, 2.0, 100, 200);
        assert_eq!(
            r,
            vec![
                PixelRect {
                    x0: 20,
                    y0: 40,
                    x1: 60,
                    y1: 80
                },
                PixelRect {
                    x0: 0,
                    y0: 180,
                    x1: 100,
                    y1: 200
                },
            ]
        );
    }

    #[test]
    fn darken_except_leaves_images_untouched() {
        // 2×2 の白いページ。右上の 1 画素が画像
        let mut px = [255u8; 16];
        let keep = [PixelRect {
            x0: 1,
            y0: 0,
            x1: 2,
            y1: 1,
        }];
        darken_except(&mut px, 2, &keep);
        assert_eq!(&px[0..4], &[28, 28, 28, 255]);
        assert_eq!(&px[4..8], &[255, 255, 255, 255]);
        assert_eq!(&px[8..12], &[28, 28, 28, 255]);
        assert_eq!(&px[12..16], &[28, 28, 28, 255]);
    }

    #[test]
    fn darken_except_without_images_matches_darken() {
        let mut a = [200u8, 40, 40, 255, 0, 0, 0, 255];
        let mut b = a;
        darken(&mut a);
        darken_except(&mut b, 2, &[]);
        assert_eq!(a, b);
    }
}
