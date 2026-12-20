//! iPhone のカメラで、別の Yomu サーバーが書き出した Issue の QR を続けて読む（#80）。
//! 論文の QR（#95）も同じ画面で読む（[`start_paper`]。1 枚読めたら止めて、[`take_paper`] で論文を渡す）。
//!
//! - 画面いっぱいに重ねたカメラの映像を 0.2 秒ごとに縮めて灰色にし、rqrr で QR を探して読む（すべて端末の中。外へ送らない）
//! - 読めた文字列は shared の `issue_qr::Assembler` に入れる。同じ QR は数えず（二重認識を防ぐ）、
//!   何枚目まで読めたかを下に出す。全部そろったら止めて、取り込んだ Issue を [`take_result`] で渡す
//! - カメラは https（または localhost）でだけ使える。✕・Esc で止める（止めたらカメラも切る）

use std::cell::RefCell;

use paper_reader_shared::issue_qr::{Assembler, IssuePacket, ScanEvent};
use paper_reader_shared::paper_packet::{PaperAssembler, PaperPacket};
use paper_reader_shared::share::{ShareTarget, paper_from_scan};

/// QR で読んだ論文（#96）。
#[derive(Debug, Clone)]
pub enum ScannedPaper {
    /// 論文の QR（ID・題名・タグ・メモ）
    Packet(PaperPacket),
    /// 論文のリンク・URL の QR
    Link(ShareTarget),
}
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{
    CanvasRenderingContext2d, HtmlCanvasElement, HtmlElement, HtmlVideoElement, KeyboardEvent,
    MediaStream,
};

const ROOT_ID: &str = "qr-scan";
/// 読み取りの間隔（ミリ秒）
const TICK_MS: i32 = 200;
/// 読み取りに使う映像の幅の上限（大きいと遅い）
const SCAN_WIDTH: u32 = 640;

const ROOT_HTML: &str = r#"<div class="qs-bar">
  <span class="qs-title"><span class="ph" aria-hidden="true">&#xE10E;</span> QR から Issue を取り込む</span>
  <button type="button" class="qs-close" aria-label="読み取りをやめる">✕ やめる</button>
</div>
<video class="qs-video" playsinline muted autoplay></video>
<div class="qs-foot">
  <div class="qs-progress"><div class="qs-fill"></div></div>
  <p class="qs-status" aria-live="polite">カメラを準備しています…</p>
</div>"#;

#[derive(Default)]
struct Scan {
    root: Option<HtmlElement>,
    video: Option<HtmlVideoElement>,
    canvas: Option<HtmlCanvasElement>,
    stream: Option<MediaStream>,
    timer: Option<i32>,
    assembler: Assembler,
    result: Option<IssuePacket>,
    /// 論文の QR を読んでいる（#95・#96）
    paper_mode: bool,
    papers: PaperAssembler,
    paper: Option<ScannedPaper>,
    ctx: Option<eframe::egui::Context>,
}

thread_local! {
    static SCAN: RefCell<Scan> = RefCell::new(Scan::default());
}

/// Issue の QR の読み取りを始める（カメラの許可を求める）。
pub fn start(ctx: &eframe::egui::Context) {
    start_mode(ctx, false);
}

/// 論文の QR の読み取りを始める（#95）。
pub fn start_paper(ctx: &eframe::egui::Context) {
    start_mode(ctx, true);
}

fn start_mode(ctx: &eframe::egui::Context, paper: bool) {
    let Some(root) = root() else {
        return;
    };
    SCAN.with(|s| {
        let mut s = s.borrow_mut();
        s.ctx = Some(ctx.clone());
        s.assembler.reset_partial();
        s.papers.reset_partial();
        s.paper_mode = paper;
    });
    if let Some(t) = root.query_selector(".qs-title").ok().flatten() {
        t.set_text_content(Some(if paper {
            "\u{E10E} QR で論文を開く"
        } else {
            "\u{E10E} QR から Issue を取り込む"
        }));
    }
    set_status("カメラを準備しています…", 0.0);
    root.set_hidden(false);
    wasm_bindgen_futures::spawn_local(async {
        let paper = SCAN.with(|s| s.borrow().paper_mode);
        match open_camera().await {
            Ok(()) if paper => set_status(
                "論文の QR にカメラを向けてください（切り替わる QR を順に読みます）",
                0.0,
            ),
            Ok(()) => set_status(
                "書き出した側の QR にカメラを向けてください（切り替わる QR を順に読みます）",
                0.0,
            ),
            Err(e) => set_status(&e, 0.0),
        }
    });
}

/// 取り込んだ Issue（そろったときだけ。渡したら消える）。
pub fn take_result() -> Option<IssuePacket> {
    SCAN.with(|s| s.borrow_mut().result.take())
}

/// 読めた論文（#95。渡したら消える）。
pub fn take_paper() -> Option<ScannedPaper> {
    SCAN.with(|s| s.try_borrow_mut().ok()?.paper.take())
}

/// 読み取りをやめ、カメラを切る。
pub fn stop() {
    SCAN.with(|s| {
        let mut s = s.borrow_mut();
        if let (Some(t), Some(w)) = (s.timer.take(), web_sys::window()) {
            w.clear_interval_with_handle(t);
        }
        if let Some(stream) = s.stream.take() {
            for t in stream.get_tracks().iter() {
                if let Ok(t) = t.dyn_into::<web_sys::MediaStreamTrack>() {
                    t.stop();
                }
            }
        }
        if let Some(v) = &s.video {
            v.set_src_object(None);
        }
        if let Some(r) = &s.root {
            r.set_hidden(true);
        }
        if let Some(ctx) = &s.ctx {
            ctx.request_repaint();
        }
    });
}

fn is_open() -> bool {
    SCAN.with(|s| s.borrow().root.as_ref().is_some_and(|r| !r.hidden()))
}

/// 背面のカメラを開き、映像を流して、読み取りを繰り返す。
async fn open_camera() -> Result<(), String> {
    let no_camera = "カメラを使えません（https で開いているか、カメラの許可を確かめてください）";
    let devices = web_sys::window()
        .ok_or(no_camera)?
        .navigator()
        .media_devices()
        .map_err(|_| no_camera.to_string())?;
    let video_opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&video_opts, &"facingMode".into(), &"environment".into());
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_video(&video_opts);
    constraints.set_audio(&false.into());
    let promise = devices
        .get_user_media_with_constraints(&constraints)
        .map_err(|_| no_camera.to_string())?;
    let stream: MediaStream = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(|_| "カメラの使用が許可されませんでした".to_string())?
        .dyn_into()
        .map_err(|_| no_camera.to_string())?;
    if !is_open() {
        // 準備しているあいだに閉じられた
        for t in stream.get_tracks().iter() {
            if let Ok(t) = t.dyn_into::<web_sys::MediaStreamTrack>() {
                t.stop();
            }
        }
        return Ok(());
    }
    let video = SCAN.with(|s| s.borrow().video.clone()).ok_or(no_camera)?;
    video.set_src_object(Some(&stream));
    if let Ok(p) = video.play() {
        let _ = wasm_bindgen_futures::JsFuture::from(p).await;
    }
    let tick = Closure::<dyn FnMut()>::new(tick);
    let timer = web_sys::window()
        .ok_or(no_camera)?
        .set_interval_with_callback_and_timeout_and_arguments_0(
            tick.as_ref().unchecked_ref(),
            TICK_MS,
        )
        .map_err(|_| no_camera.to_string())?;
    tick.forget();
    SCAN.with(|s| {
        let mut s = s.borrow_mut();
        s.stream = Some(stream);
        s.timer = Some(timer);
    });
    Ok(())
}

/// 映像の 1 コマから QR を探して読む。
fn tick() {
    let Some(texts) = SCAN.with(|s| {
        let s = s.borrow();
        let (video, canvas) = (s.video.as_ref()?, s.canvas.as_ref()?);
        grab_and_decode(video, canvas)
    }) else {
        return;
    };
    for text in texts {
        handle(&text);
    }
}

/// 映像を縮めて灰色にし、見つかった QR の文字列を返す。
fn grab_and_decode(video: &HtmlVideoElement, canvas: &HtmlCanvasElement) -> Option<Vec<String>> {
    if video.ready_state() < 2 || video.video_width() == 0 {
        return None;
    }
    let (vw, vh) = (video.video_width(), video.video_height());
    let w = vw.min(SCAN_WIDTH);
    let h = (f64::from(vh) * f64::from(w) / f64::from(vw))
        .round()
        .max(1.0) as u32;
    canvas.set_width(w);
    canvas.set_height(h);
    let cx: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
    cx.draw_image_with_html_video_element_and_dw_and_dh(
        video,
        0.0,
        0.0,
        f64::from(w),
        f64::from(h),
    )
    .ok()?;
    let rgba = cx
        .get_image_data(0.0, 0.0, f64::from(w), f64::from(h))
        .ok()?
        .data();
    let (w, h) = (w as usize, h as usize);
    let grey: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000) as u8
        })
        .collect();
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| grey[y * w + x]);
    Some(
        img.detect_grids()
            .into_iter()
            .filter_map(|g| g.decode().ok().map(|(_, text)| text))
            .collect(),
    )
}

/// 読めた文字列を 1 つ入れ、進み具合を出す。そろったら止める。
fn handle(text: &str) {
    if SCAN.with(|s| s.borrow().paper_mode) {
        handle_paper(text);
        return;
    }
    let event = SCAN.with(|s| s.borrow_mut().assembler.push(text));
    match event {
        ScanEvent::NotOurs => set_status("この QR は Yomu の Issue ではありません", -1.0),
        ScanEvent::Duplicate { have, total } => set_status(
            &format!("{have} / {total} 枚（もう読んだ QR です。次の QR を待っています）"),
            have as f64 / total as f64,
        ),
        ScanEvent::Progress { have, total } => set_status(
            &format!("{have} / {total} 枚 読みました（同じ QR は数えません）"),
            have as f64 / total as f64,
        ),
        ScanEvent::AlreadyImported => set_status("この Issue はもう取り込みました", 1.0),
        ScanEvent::Corrupt(e) => set_status(&e, 0.0),
        ScanEvent::Complete(p) => {
            SCAN.with(|s| s.borrow_mut().result = Some(p));
            stop();
        }
    }
}

/// 論文の QR（#96）。小分けの QR を組み立てる。論文のリンク・URL の QR ならそのまま渡す。
fn handle_paper(text: &str) {
    let event = SCAN.with(|s| s.borrow_mut().papers.push(text));
    let done = |paper: ScannedPaper| {
        SCAN.with(|s| s.borrow_mut().paper = Some(paper));
        stop();
    };
    match event {
        ScanEvent::NotOurs => match paper_from_scan(text) {
            Some(target) => done(ScannedPaper::Link(target)),
            None => set_status("この QR は Yomu の論文ではありません", -1.0),
        },
        ScanEvent::Duplicate { have, total } => set_status(
            &format!("{have} / {total} 枚（もう読んだ QR です。次の QR を待っています）"),
            have as f64 / total as f64,
        ),
        ScanEvent::Progress { have, total } => set_status(
            &format!("{have} / {total} 枚 読みました（同じ QR は数えません）"),
            have as f64 / total as f64,
        ),
        ScanEvent::AlreadyImported => set_status("この論文はもう受け取りました", 1.0),
        ScanEvent::Corrupt(e) => set_status(&e, 0.0),
        ScanEvent::Complete(p) => done(ScannedPaper::Packet(p)),
    }
}

/// 下の文と進み具合（`progress` が負なら進み具合は変えない）。
fn set_status(text: &str, progress: f64) {
    SCAN.with(|s| {
        let s = s.borrow();
        let Some(root) = &s.root else {
            return;
        };
        if let Some(el) = root.query_selector(".qs-status").ok().flatten() {
            el.set_text_content(Some(text));
        }
        if progress >= 0.0
            && let Some(el) = root
                .query_selector(".qs-fill")
                .ok()
                .flatten()
                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let _ = el.style().set_property(
                "width",
                &format!("{:.0}%", progress.clamp(0.0, 1.0) * 100.0),
            );
        }
    });
}

/// 重ねる画面を作る（初めて開くときに 1 度だけ）。
fn root() -> Option<HtmlElement> {
    if let Some(r) = SCAN.with(|s| s.borrow().root.clone()) {
        return Some(r);
    }
    let doc = web_sys::window()?.document()?;
    let root: HtmlElement = doc.create_element("div").ok()?.dyn_into().ok()?;
    root.set_id(ROOT_ID);
    let _ = root.set_attribute("role", "dialog");
    let _ = root.set_attribute("aria-label", "QR の読み取り");
    root.set_hidden(true);
    root.set_inner_html(ROOT_HTML);
    doc.body()?.append_child(&root).ok()?;
    let video: HtmlVideoElement = root.query_selector(".qs-video").ok()??.dyn_into().ok()?;
    let canvas: HtmlCanvasElement = doc.create_element("canvas").ok()?.dyn_into().ok()?;
    if let Some(btn) = root.query_selector(".qs-close").ok().flatten() {
        let on_close = Closure::<dyn FnMut()>::new(stop);
        let _ = btn.add_event_listener_with_callback("click", on_close.as_ref().unchecked_ref());
        on_close.forget();
    }
    let on_key = Closure::<dyn FnMut(KeyboardEvent)>::new(|ev: KeyboardEvent| {
        if ev.key() == "Escape" && is_open() {
            ev.prevent_default();
            ev.stop_propagation();
            stop();
        }
    });
    let _ = web_sys::window()?.add_event_listener_with_callback_and_bool(
        "keydown",
        on_key.as_ref().unchecked_ref(),
        true,
    );
    on_key.forget();
    SCAN.with(|s| {
        let mut s = s.borrow_mut();
        s.root = Some(root.clone());
        s.video = Some(video);
        s.canvas = Some(canvas);
    });
    Some(root)
}
