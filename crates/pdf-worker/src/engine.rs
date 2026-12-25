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
use paper_reader_shared::pdf_outline::{
    MAX_OUTLINE_PAGES, OutlineEntry, build_outline, page_headings, page_words,
};
use paper_reader_shared::pdf_render::{
    ImageBox, PageSize, TextGlyph, capped_scale, darken_except, image_pixel_rects,
};

/// 文字の枠の、フォントの 1 em（1000）に対する上端・下端（はっきりした値が無いので、一般的な欧文の値）
const ASCENT: f64 = 800.0;
const DESCENT: f64 = -200.0;
/// 送り幅が分からない文字の幅（1000 = 1 em）
const FALLBACK_ADVANCE: f64 = 500.0;
/// 拡大の対象にする画像の大きさの下限（点。線や小さな記号の画像は除く）
const MIN_IMAGE_SIDE: f64 = 24.0;
/// 図の領域: 近い図形をまとめる距離と、図とみなす大きさの下限（点）・図形の数の下限
const FIGURE_GAP: f32 = 8.0;
const FIGURE_MIN_SIDE: f32 = 40.0;
const FIGURE_MIN_SHAPES: usize = 5;
/// 図形がこれより多いページは、まとめる計算をせず画像だけにする（重くならないように）
const MAX_FIGURE_SHAPES: usize = 3_000;
/// ページのこの割合より広い図形は背景とみなし、図に混ぜない
const BACKGROUND_AREA: f32 = 0.5;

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

    /// 暗い地で描く（#92）。ページの中の写真・図の画像は反転させず、そのままの色で残す。
    pub fn render_dark(
        &self,
        doc: u32,
        page: u32,
        scale: f32,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        let (width, height, mut pixels) = self.render(doc, page, scale)?;
        let (w, _) = self.page(doc, page)?.render_dimensions();
        // 実際に描いた倍率（上限で小さくしていることがある）
        let actual = width as f32 / w.max(1.0);
        let collector = self.collect(doc, page)?;
        let keep = image_pixel_rects(&collector.all_images, actual, width, height);
        darken_except(&mut pixels, width, &keep);
        Ok((width, height, pixels))
    }

    /// 全ページ（[`MAX_OUTLINE_PAGES`] まで）の目次と、ページごとの語数（#91）。
    pub fn outline(&self, doc: u32) -> Result<(Vec<OutlineEntry>, Vec<u32>), String> {
        let pdf = self.docs.get(&doc).ok_or("PDF を開いていません")?;
        let count = pdf.pages().len().min(MAX_OUTLINE_PAGES);
        let mut words = Vec::with_capacity(count);
        let mut cands = Vec::with_capacity(count);
        for page in 1..=count as u32 {
            let glyphs = self.collect(doc, page)?.glyphs;
            words.push(page_words(&glyphs));
            cands.push((page, page_headings(&glyphs)));
        }
        Ok((build_outline(&cands), words))
    }

    /// 1 ページを読み、文字・画像・図形を集める（描かない）。
    fn collect(&self, doc: u32, page: u32) -> Result<TextCollector, String> {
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
        Ok(collector)
    }

    /// ページ（1 から）の行と図の枠を測る。読めないページは飛ばす。
    pub fn measure(
        &self,
        doc: u32,
        pages: &[u32],
    ) -> Vec<paper_reader_shared::pdf_column::PageMeasure> {
        pages
            .iter()
            .filter_map(|&n| {
                let (width, height) = self.page(doc, n).ok()?.render_dimensions();
                let (glyphs, figures) = self.text(doc, n).ok()?;
                Some(paper_reader_shared::pdf_column::measure(
                    n,
                    &glyphs,
                    &figures,
                    PageSize { width, height },
                ))
            })
            .collect()
    }

    /// 1 ページの文字と、その枠（点。左上が原点）を PDF に書かれた順に、ページの画像の枠と一緒に返す。
    pub fn text(&self, doc: u32, page: u32) -> Result<(Vec<TextGlyph>, Vec<ImageBox>), String> {
        let (w, h) = self.page(doc, page)?.render_dimensions();
        let collector = self.collect(doc, page)?;
        let page_area = w * h;
        let shapes: Vec<(f32, f32, f32, f32)> = collector
            .shapes
            .iter()
            .copied()
            .filter(|b| (b.2 - b.0) * (b.3 - b.1) < page_area * BACKGROUND_AREA)
            .collect();
        let images: Vec<(f32, f32, f32, f32)> = collector
            .images
            .iter()
            .map(|b| (b.x0, b.y0, b.x1, b.y1))
            .collect();
        // 画像と図形（線・塗り）をまとめて図の領域にする（ベクターで描いた図も押して拡大できるように）
        // 図形の集まり（画像も含めて数える）。画像はそれだけでも図にする（まとめた領域に入っていなければ足す）
        let mut figures = if shapes.len() <= MAX_FIGURE_SHAPES {
            let all: Vec<_> = images.iter().chain(&shapes).copied().collect();
            paper_reader_shared::pdf_text::figure_regions(
                &all,
                FIGURE_GAP,
                FIGURE_MIN_SIDE,
                FIGURE_MIN_SHAPES,
            )
        } else {
            Vec::new()
        };
        for im in &images {
            let inside = figures
                .iter()
                .any(|f| f.0 <= im.0 && f.1 <= im.1 && f.2 >= im.2 && f.3 >= im.3);
            if !inside {
                figures.push(*im);
            }
        }
        let figures = figures
            .into_iter()
            .map(|(x0, y0, x1, y1)| ImageBox { x0, y0, x1, y1 })
            .collect();
        Ok((collector.glyphs, figures))
    }
}

/// 描く代わりに、文字と位置を集める。
#[derive(Default)]
struct TextCollector {
    glyphs: Vec<TextGlyph>,
    images: Vec<ImageBox>,
    /// 小さなものも含めた、すべての画像の枠（暗くするときに残す所）
    all_images: Vec<ImageBox>,
    /// 図形（線・塗り）の枠（点。左上が原点）
    shapes: Vec<(f32, f32, f32, f32)>,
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
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _: &DrawMode) {
        use hayro::hayro_interpret::kurbo::Shape;
        let b = props.transform.transform_rect_bbox(path.bounding_box());
        if [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) {
            self.shapes
                .push((b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32));
        }
    }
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
    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let local = Rect::new(
            0.0,
            0.0,
            f64::from(image.width()),
            f64::from(image.height()),
        );
        let b = props.transform.transform_rect_bbox(local);
        if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) {
            return;
        }
        let image_box = ImageBox {
            x0: b.x0 as f32,
            y0: b.y0 as f32,
            x1: b.x1 as f32,
            y1: b.y1 as f32,
        };
        self.all_images.push(image_box);
        if b.width() < MIN_IMAGE_SIDE && b.height() < MIN_IMAGE_SIDE {
            return;
        }
        self.images.push(image_box);
    }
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
        let (glyphs, _) = e.text(1, 1).unwrap();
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

    /// 72pt・上から 142pt の位置に 100×50pt の画像（インライン画像）を 1 つ置いた PDF。
    fn image_pdf() -> Vec<u8> {
        let content = "q 100 0 0 50 72 600 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \u{0}x EI Q";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>".to_string(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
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
    fn extracts_image_boxes_in_page_points() {
        let mut e = Engine::default();
        e.open(1, image_pdf()).unwrap();
        let (glyphs, images) = e.text(1, 1).unwrap();
        assert!(glyphs.is_empty());
        assert_eq!(images.len(), 1, "{images:?}");
        let b = images[0];
        for (got, want) in [(b.x0, 72.0), (b.y0, 142.0), (b.x1, 172.0), (b.y1, 192.0)] {
            assert!((got - want).abs() < 0.5, "{b:?}");
        }
    }

    #[test]
    fn dark_render_keeps_image_colors() {
        let mut e = Engine::default();
        e.open(1, image_pdf()).unwrap();
        let (w, _, px) = e.render_dark(1, 1, 1.0).unwrap();
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2]]
        };
        // 紙は暗い地に
        assert_eq!(at(10, 10), [28, 28, 28]);
        // 画像（黒い 1 画素を 100×50pt に広げたもの）は黒のまま（反転して明るくならない）
        assert_eq!(at(120, 165), [0, 0, 0]);
    }

    #[test]
    fn outline_counts_words_and_finds_headings() {
        let mut e = Engine::default();
        e.open(1, sample_pdf("1 Introduction")).unwrap();
        let (entries, words) = e.outline(1).unwrap();
        assert_eq!(words, vec![2]);
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].title, "1 Introduction");
        assert_eq!(entries[0].page, 1);
        assert!(e.outline(9).is_err());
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
        let t = std::time::Instant::now();
        let (entries, words) = e.outline(1).unwrap();
        println!(
            "outline: {} entries, {} words in {:?}",
            entries.len(),
            words.iter().sum::<u32>(),
            t.elapsed()
        );
        for en in &entries {
            println!(
                "  {}{} (p.{})",
                "  ".repeat(usize::from(en.level) - 1),
                en.title,
                en.page
            );
        }
        let counts: Vec<usize> = (1..=sizes.len() as u32)
            .map(|p| e.text(1, p).map(|(_, im)| im.len()).unwrap_or(0))
            .collect();
        println!("images per page: {counts:?}");
        // スマホの「読む」表示の列
        let sample = paper_reader_shared::pdf_column::sample_pages(sizes.len(), 1, 48);
        let t = std::time::Instant::now();
        let some = e.measure(1, &sample);
        println!("measure: {} pages in {:?}", some.len(), t.elapsed());
        let col = paper_reader_shared::pdf_column::decide(&some, &sizes, sizes.len());
        println!("column (sample): {col:?}");
        let t = std::time::Instant::now();
        let all = e.measure(1, &(1..=sizes.len() as u32).collect::<Vec<_>>());
        println!("measure all: {} pages in {:?}", all.len(), t.elapsed());
        println!(
            "column (all): {:?}",
            paper_reader_shared::pdf_column::decide(&all, &sizes, sizes.len())
        );
        if let Some(col) = col {
            let ms: Vec<_> = all.into_iter().map(Some).collect();
            let l = paper_reader_shared::pdf_layout::Layout::reading(&sizes, &col, &ms);
            let small: Vec<_> = l.slices.iter().filter(|s| s.k < 0.99).collect();
            println!(
                "layout: {} slices, {} shrunk, pages {:?}",
                l.slices.len(),
                small.len(),
                small
                    .iter()
                    .map(|s| s.page + 1)
                    .take(60)
                    .collect::<Vec<_>>()
            );
            for s in l.slices.iter().take(12) {
                println!("  {s:?}");
            }
        }
        // スマホのダブルタップの拡大（#114）の読む枠
        for (i, size) in sizes.iter().enumerate() {
            let (g, im) = e.text(1, i as u32 + 1).unwrap();
            let boxes: Vec<String> = paper_reader_shared::pdf_panels::panels(&g, &im, *size, 390.0)
                .iter()
                .map(|p| format!("({:.0},{:.0})-({:.0},{:.0})", p.x0, p.y0, p.x1, p.y1))
                .collect();
            println!("panels p{}: {}", i + 1, boxes.join(" "));
        }
        // 段落だけを大きく見せるときの切り出し（`PDF_PARAGRAPHS=<ページ,…>`）
        for page in std::env::var("PDF_PARAGRAPHS")
            .unwrap_or_default()
            .split(',')
            .filter_map(|p| p.parse::<u32>().ok())
        {
            let (g, _) = e.text(1, page).unwrap();
            let mut last = String::new();
            for i in (0..g.len()).step_by(60) {
                let p = paper_reader_shared::pdf_paragraph::paragraph_at(&g, i);
                if let Some(p) = p.filter(|p| p.text != last) {
                    println!("paragraph p{page}: {:?}", p.parts);
                    last = p.text;
                }
            }
        }
        for page in [1, 2] {
            let t = std::time::Instant::now();
            let (w, h, _) = e.render(1, page, 2.0).unwrap();
            println!("render p{page} {w}x{h}: {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let (g, images) = e.text(1, page).unwrap();
            println!("images p{page}: {}", images.len());
            println!("text p{page}: {} glyphs in {:?}", g.len(), t.elapsed());
            let s = paper_reader_shared::pdf_text::text_of(&g, 0, g.len().min(400) - 1);
            println!("  {}", s.chars().take(300).collect::<String>());
        }
    }
}
