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
}
