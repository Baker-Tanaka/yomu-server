//! PDF を開き、ページを描き、文字と位置を取り出す（hayro）。ブラウザに依らないので、ネイティブでもテストできる。

use std::collections::HashMap;
use std::sync::Arc;

use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::kurbo::{Affine, BezPath, Point, Rect};
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use paper_reader_shared::pdf_render::{PageSize, TextGlyph, capped_scale};

/// 文字の枠の、フォントの 1 em（1000）に対する上端・下端（はっきりした値が無いので、一般的な欧文の値）
const ASCENT: f64 = 800.0;
const DESCENT: f64 = -200.0;
/// 送り幅が分からない文字の幅（1000 = 1 em）
const FALLBACK_ADVANCE: f64 = 500.0;

/// 開いている PDF（番号ごと）。
#[derive(Default)]
pub struct Engine {
    docs: HashMap<u32, Pdf>,
}

impl Engine {
    /// PDF を開き、各ページの大きさ（点）を返す。
    pub fn open(&mut self, doc: u32, data: Vec<u8>) -> Result<Vec<PageSize>, String> {
        let pdf = Pdf::new(Arc::new(data)).map_err(|e| match e {
            LoadPdfError::Decryption(_) => "パスワードで保護された PDF は開けません".to_string(),
            LoadPdfError::Invalid => {
                "PDF を読めません（壊れているか、PDF ではありません）".to_string()
            }
        })?;
        let sizes = pdf
            .pages()
            .iter()
            .map(|p| {
                let (width, height) = p.render_dimensions();
                PageSize { width, height }
            })
            .collect::<Vec<_>>();
        if sizes.is_empty() {
            return Err("ページがありません".into());
        }
        self.docs.insert(doc, pdf);
        Ok(sizes)
    }

    pub fn close(&mut self, doc: u32) {
        self.docs.remove(&doc);
    }

    fn page(&self, doc: u32, page: u32) -> Result<&Page<'_>, String> {
        let pdf = self.docs.get(&doc).ok_or("PDF を開いていません")?;
        let i = usize::try_from(
            page.checked_sub(1)
                .ok_or("ページの番号が正しくありません")?,
        )
        .map_err(|_| "ページの番号が正しくありません")?;
        pdf.pages()
            .get(i)
            .ok_or_else(|| "ページがありません".to_string())
    }

    /// 1 ページを白の地で描く（`scale` は点あたりの画素。画素数の上限に収める）。(幅, 高さ, RGBA)
    pub fn render(&self, doc: u32, page: u32, scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
        let p = self.page(doc, page)?;
        let (w, h) = p.render_dimensions();
        let scale = capped_scale(
            PageSize {
                width: w,
                height: h,
            },
            scale,
        );
        let cache = RenderCache::new();
        let pixmap = hayro::render(
            p,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        Ok((
            u32::from(pixmap.width()),
            u32::from(pixmap.height()),
            pixmap.data_as_u8_slice().to_vec(),
        ))
    }

    /// 1 ページの文字と、その枠（点。左上が原点）を、PDF に書かれた順に返す。
    pub fn text(&self, doc: u32, page: u32) -> Result<Vec<TextGlyph>, String> {
        let p = self.page(doc, page)?;
        let (w, h) = p.render_dimensions();
        let cache = InterpreterCache::new();
        let transform = p.initial_transform(true).to_kurbo();
        let mut context = Context::new(
            transform,
            Rect::new(0.0, 0.0, f64::from(w), f64::from(h)),
            &cache,
            p.xref(),
            InterpreterSettings::default(),
        );
        let mut collector = TextCollector::default();
        interpret_page(p, &mut context, &mut collector);
        Ok(collector.glyphs)
    }
}

/// 描く代わりに、文字と位置を集める。
#[derive(Default)]
struct TextCollector {
    glyphs: Vec<TextGlyph>,
}

impl TextCollector {
    fn push(&mut self, text: String, transform: Affine, advance: f64) {
        let corners = [
            Point::new(0.0, DESCENT),
            Point::new(advance, DESCENT),
            Point::new(advance, ASCENT),
            Point::new(0.0, ASCENT),
        ]
        .map(|p| transform * p);
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for c in corners {
            x0 = x0.min(c.x);
            y0 = y0.min(c.y);
            x1 = x1.max(c.x);
            y1 = y1.max(c.y);
        }
        if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
            return;
        }
        self.glyphs.push(TextGlyph {
            text,
            x0: x0 as f32,
            y0: y0 as f32,
            x1: x1 as f32,
            y1: y1 as f32,
        });
    }
}

fn unicode(s: BfString) -> String {
    match s {
        BfString::Char(c) => c.to_string(),
        BfString::String(s) => s,
    }
}

impl<'a> Device<'a> for TextCollector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for g in run.glyphs() {
            let Some(text) = g.as_unicode().map(unicode) else {
                continue;
            };
            // 文字に当たらない制御文字は選べないので入れない
            if text.is_empty() || text.chars().all(char::is_control) {
                continue;
            }
            let advance = match &**g {
                hayro::hayro_interpret::font::Glyph::Outline(o) => o.advance_width(),
                hayro::hayro_interpret::font::Glyph::Type3(t) => t.advance_width(),
            }
            .map_or(FALLBACK_ADVANCE, f64::from)
            .max(1.0);
            self.push(text, props.transform * g.transform(), advance);
        }
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 標準フォント（Helvetica）で 1 行を書いた、最小の PDF。
    fn sample_pdf(text: &str) -> Vec<u8> {
        let content = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn opens_and_reports_page_sizes() {
        let mut e = Engine::default();
        let sizes = e.open(1, sample_pdf("Hello")).unwrap();
        assert_eq!(
            sizes,
            vec![PageSize {
                width: 612.0,
                height: 792.0
            }]
        );
    }

    #[test]
    fn rejects_broken_pdf() {
        let mut e = Engine::default();
        assert!(e.open(1, b"not a pdf".to_vec()).is_err());
    }

    #[test]
    fn renders_at_scale_on_white() {
        let mut e = Engine::default();
        e.open(1, sample_pdf("Hello")).unwrap();
        let (w, h, px) = e.render(1, 1, 0.5).unwrap();
        assert_eq!((w, h), (306, 396));
        assert_eq!(px.len(), (w * h * 4) as usize);
        // 左上は白い地
        assert_eq!(&px[..4], &[255, 255, 255, 255]);
        // 文字のどこかは白ではない
        assert!(px.chunks(4).any(|c| c[0] < 128));
        assert!(e.render(1, 2, 1.0).is_err());
        assert!(e.render(9, 1, 1.0).is_err());
    }

    #[test]
    fn extracts_text_in_page_points_from_top_left() {
        let mut e = Engine::default();
        e.open(1, sample_pdf("Hi you")).unwrap();
        let glyphs = e.text(1, 1).unwrap();
        let text: String = glyphs.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(text.replace(' ', ""), "Hiyou");
        let h = &glyphs[0];
        // 72pt から、ベースラインは上から 792-700 = 92pt
        assert!((h.x0 - 72.0).abs() < 0.5, "{h:?}");
        assert!(h.y0 < 92.0 && h.y1 > 92.0, "{h:?}");
        assert!(glyphs[1].x0 >= h.x1 - 0.5);
        // 文字の並びから語をつなげる
        let all = paper_reader_shared::pdf_text::text_of(&glyphs, 0, glyphs.len() - 1);
        assert_eq!(all, "Hi you");
    }

    #[test]
    fn close_forgets_the_document() {
        let mut e = Engine::default();
        e.open(3, sample_pdf("x")).unwrap();
        e.close(3);
        assert!(e.text(3, 1).is_err());
    }
}

/// 本物の PDF で確かめる（`PDF_SAMPLE=<path> cargo test --release -p paper-reader-pdf-worker -- --ignored --nocapture`）。
#[cfg(test)]
mod sample {
    use super::*;

    #[test]
    #[ignore]
    fn real_pdf() {
        let Ok(path) = std::env::var("PDF_SAMPLE") else {
            return;
        };
        let mut e = Engine::default();
        let t = std::time::Instant::now();
        let sizes = e.open(1, std::fs::read(path).unwrap()).unwrap();
        println!("open: {} pages in {:?}", sizes.len(), t.elapsed());
        for page in [1, 2] {
            let t = std::time::Instant::now();
            let (w, h, _) = e.render(1, page, 2.0).unwrap();
            println!("render p{page} {w}x{h}: {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let g = e.text(1, page).unwrap();
            println!("text p{page}: {} glyphs in {:?}", g.len(), t.elapsed());
            let s = paper_reader_shared::pdf_text::text_of(&g, 0, g.len().min(400) - 1);
            println!("  {}", s.chars().take(300).collect::<String>());
        }
    }
}
