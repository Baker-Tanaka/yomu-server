//! 論文を QR で別の Yomu サーバーへ運ぶ（#96）。Issue の QR（issue_qr_view.rs）と同じく、論文の情報そのもの
//! （ID・題名・著者と、自分のタグ・メモ）を QR にし、別のサーバーのアプリの「📷 QR で論文を開く」（qr_scan.rs）で読む。
//!
//! - 書き出し: 共有（🔗）の「📱 QR で見せる」。メモが長いと何枚かになり、自動で切り替えて見せる
//! - 受け取り: 読めたら「論文」タブに「受け取った論文」のカードを出し、マイライブラリに登録（タグは今のタグに足し、
//!   メモはまだ無いときだけ入れる）するか、開くだけにするかを選ぶ

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::mylib::{MyLibraryPut, TagsPut};
use paper_reader_shared::note::NotePut;
use paper_reader_shared::paper_packet::PaperPacket;

use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// QR の 1 辺の上限（px）
const QR_MAX: f32 = 320.0;
/// 自動で次の QR へ切り替える間隔（秒）
const SWITCH_SECS: f64 = 1.2;

struct Shown {
    title: String,
    codes: Vec<(usize, Vec<bool>)>,
    index: usize,
    auto: bool,
    last_switch: f64,
}

#[derive(Default)]
struct State {
    shown: Option<Shown>,
    received: Option<PaperPacket>,
    saving: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 小分けにした QR の文字列を見せる。作れなければ理由を返す。
pub fn open(chunks: &[String], title: &str) -> Result<(), String> {
    let codes = chunks
        .iter()
        .map(|c| crate::issue_qr_view::qr_matrix(c))
        .collect::<Result<Vec<_>, _>>()?;
    with(|s| {
        s.shown = Some(Shown {
            title: title.to_string(),
            codes,
            index: 0,
            auto: true,
            last_switch: 0.0,
        });
    });
    Ok(())
}

/// QR で受け取った論文を、「論文」タブのカードに出す。
pub fn receive(packet: PaperPacket) {
    with(|s| s.received = Some(packet));
}

/// 見せている QR の画面（毎フレーム呼ぶ。見せていなければ何もしない）。
pub fn show(ctx: &egui::Context, p: &Palette) {
    let Some((title, total)) = with(|s| s.shown.as_ref().map(|e| (e.title.clone(), e.codes.len())))
    else {
        return;
    };
    let now = ctx.input(|i| i.time);
    with(|s| {
        if let Some(e) = s.shown.as_mut()
            && e.auto
            && total > 1
        {
            if e.last_switch == 0.0 {
                e.last_switch = now;
            } else if now - e.last_switch >= SWITCH_SECS {
                e.index = (e.index + 1) % total;
                e.last_switch = now;
            }
        }
    });
    if total > 1 && with(|s| s.shown.as_ref().is_some_and(|e| e.auto)) {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("paper_qr")).show(ctx, |ui| {
        let screen = ui.ctx().content_rect().width();
        ui.set_max_width((screen - 64.0).clamp(200.0, QR_MAX + 40.0));
        ui.label(
            RichText::new("\u{E1E0} 論文を QR で渡す")
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        ui.label(RichText::new(&title).size(crate::theme::caption()).color(p.text));
        ui.label(
            RichText::new(
                "受け取る側の Yomu の論文ライブラリの「論文を探す」にある「\u{E10E} QR で論文を受け取る」で、この QR を読んでください。論文の ID・題名と、あなたのタグ・メモが渡ります（同じ QR を何度読んでも大丈夫です）。",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
        ui.add_space(6.0);
        let (index, auto, code) = with(|s| {
            s.shown.as_ref().map_or((0, false, None), |e| {
                (e.index, e.auto, e.codes.get(e.index).cloned())
            })
        });
        if let Some((width, dark)) = code {
            let side = ui.available_width().min(QR_MAX);
            crate::issue_qr_view::draw_qr(ui, side, width, &dark);
        }
        if total > 1 {
            ui.horizontal(|ui| {
                let mut step = 0isize;
                if theme::subtle_button(ui, "◀").clicked() {
                    step = -1;
                }
                ui.label(
                    RichText::new(format!("{} / {total} 枚", index + 1))
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                );
                if theme::subtle_button(ui, "▶").clicked() {
                    step = 1;
                }
                let mut a = auto;
                let toggled = ui.checkbox(&mut a, "自動で切り替える").changed();
                with(|s| {
                    if let Some(e) = s.shown.as_mut() {
                        if step != 0 {
                            e.index = (e.index as isize + step).rem_euclid(total as isize) as usize;
                            e.auto = false;
                            e.last_switch = now;
                        }
                        if toggled {
                            e.auto = a;
                            e.last_switch = now;
                        }
                    }
                });
            });
        }
        ui.add_space(4.0);
        if theme::primary_button(ui, "閉じる", true).clicked() {
            close = true;
        }
    });
    if close || modal.should_close() {
        with(|s| s.shown = None);
    }
}

/// 「論文」タブの上の「受け取った論文」のカード（受け取っていなければ何もしない）。
pub fn received_card(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let Some((packet, saving)) = with(|s| s.received.clone().map(|r| (r, s.saving))) else {
        return;
    };
    theme::card(ui, |ui| {
        ui.label(
            RichText::new("\u{E010} QR で受け取った論文")
                .size(crate::theme::caption())
                .color(p.accent),
        );
        ui.label(
            RichText::new(&packet.title)
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        let mut meta = packet.id.clone();
        if !packet.authors.is_empty() {
            meta = format!("{meta}・{}", crate::app::authors_line(&packet.authors));
        }
        ui.label(
            RichText::new(meta)
                .size(crate::theme::caption())
                .color(p.weak),
        );
        if !packet.tags.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for t in &packet.tags {
                    theme::chip(ui, &format!("#{t}"), p.accent, p.accent_soft);
                }
            });
        }
        if !packet.note.is_empty() {
            ui.label(
                RichText::new(format!(
                    "\u{E34C} {}",
                    paper_reader_shared::note::note_preview(&packet.note, 80)
                ))
                .size(crate::theme::caption())
                .color(p.text),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "\u{E46A} マイライブラリに登録（タグ・メモも）", !saving)
                .on_hover_text(
                    "マイライブラリに登録し、タグは今のタグに足し、メモはまだ書いていなければ入れます（自分だけのメモ）",
                )
                .clicked()
            {
                save(ui.ctx(), this, packet.clone());
            }
            if theme::subtle_button(ui, "\u{E0E6} 開く").clicked() {
                crate::state::open_by_id(this, ui.ctx(), &packet.id);
            }
            if theme::subtle_button(ui, "捨てる").clicked() {
                with(|s| s.received = None);
            }
            if saving {
                ui.spinner();
            }
        });
    });
    ui.add_space(8.0);
}

/// マイライブラリに登録し、タグを足し、メモがまだ無ければ入れる。
fn save(ctx: &egui::Context, this: &SharedRef, packet: PaperPacket) {
    with(|s| s.saving = true);
    let ctx = ctx.clone();
    let this = this.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = save_all(&packet).await;
        with(|s| {
            s.saving = false;
            if result.is_ok() {
                s.received = None;
            }
        });
        crate::mylib_view::mark_stale();
        match result {
            Ok(()) => crate::state::toast(
                &this,
                &ctx,
                format!("「{}」をマイライブラリに登録しました", packet.title),
                false,
            ),
            Err(e) => crate::state::toast(&this, &ctx, format!("登録できません: {e}"), true),
        }
    });
}

async fn save_all(packet: &PaperPacket) -> Result<(), String> {
    let lib = crate::api::put_my_library(&MyLibraryPut {
        paper_id: packet.id.clone(),
        title: packet.title.clone(),
        authors: packet.authors.clone(),
        url: String::new(),
    })
    .await?;
    if !packet.tags.is_empty() {
        let mut tags: Vec<String> = lib
            .item_tags
            .iter()
            .find(|(k, _)| *k == packet.id)
            .map(|(_, t)| t.clone())
            .unwrap_or_default();
        for t in &packet.tags {
            if tags.len() >= paper_reader_shared::mylib::MAX_TAGS_PER_ITEM {
                break;
            }
            if !tags.iter().any(|x| x.to_lowercase() == t.to_lowercase()) {
                tags.push(t.clone());
            }
        }
        crate::api::put_tags(&TagsPut {
            key: packet.id.clone(),
            tags,
        })
        .await?;
    }
    if !packet.note.is_empty() {
        let notes = crate::api::fetch_notes(&packet.id).await?;
        if notes.mine.is_none() {
            crate::api::put_note(&NotePut {
                key: packet.id.clone(),
                body: packet.note.clone(),
                shared: false,
            })
            .await?;
        }
    }
    Ok(())
}
