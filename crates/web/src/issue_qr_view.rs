//! 💬 の画面の下の、このサーバーの DB に保存した Issue（#80）と、QR での書き出し・取り込み。
//!
//! - 管理者が「DB に保存」を選んでいると、Issue は送り先ではなくこのサーバーに保存され、ここに並ぶ
//! - 「📤 QR で書き出す」で、Issue を小分けにした QR を順に切り替えて見せる（shared の `issue_qr`）
//! - 「📷 QR から取り込む」で、別のサーバーの書き出した QR を iPhone のカメラで続けて読み（`qr_scan`）、
//!   そろったら内容を見せて、自分のアカウントで送り先（GitHub・GitLab）に送る

use std::cell::RefCell;

use eframe::egui::{self, RichText, Stroke, Vec2};
use paper_reader_shared::FeedbackMeta;
use paper_reader_shared::issue::{IssueCreated, StoredIssue, StoredIssuesResponse};
use paper_reader_shared::issue_qr::{IssuePacket, QR_CHUNK_CHARS, encode_chunks};

use crate::theme::{self, Palette};

/// QR を自動で切り替える間隔（秒）
const SWITCH_SECS: f64 = 1.2;
/// QR の 1 辺の大きさの上限（画面の px）
const QR_MAX: f32 = 360.0;
/// QR の周りの白い余白（モジュールの数）
const QUIET: usize = 4;

/// 書き出し中の Issue。
struct Export {
    title: String,
    /// QR ごとの（1 辺のモジュール数, 黒か）
    codes: Vec<(usize, Vec<bool>)>,
    index: usize,
    auto: bool,
    last_switch: f64,
}

#[derive(Default)]
struct View {
    stored: Option<StoredIssuesResponse>,
    loading: bool,
    loaded: bool,
    error: Option<String>,
    export: Option<Export>,
    /// 取り込んだ Issue と、送った結果
    imported: Option<IssuePacket>,
    sending: bool,
    sent: Option<Result<IssueCreated, String>>,
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

fn with<R>(f: impl FnOnce(&mut View) -> R) -> R {
    VIEW.with(|v| f(&mut v.borrow_mut()))
}

/// 💬 の画面の下の欄。`meta` は送り先と DB に保存する設定、`admin` ならほかの人の Issue も消せる。
pub fn section(ui: &mut egui::Ui, p: &Palette, meta: Option<&FeedbackMeta>, admin: bool) {
    let ctx = ui.ctx().clone();
    if let Some(packet) = crate::qr_scan::take_result() {
        with(|v| {
            v.imported = Some(packet);
            v.sent = None;
        });
    }
    import_card(ui, p, meta);
    ui.horizontal_wrapped(|ui| {
        if theme::subtle_button(ui, "\u{E10E} QR から取り込む")
            .on_hover_text(
                "別の Yomu サーバーで「\u{EAF0} QR で書き出す」を押した画面の QR を、カメラで続けて読みます（iPhone で使う前提）",
            )
            .clicked()
        {
            crate::qr_scan::start(&ctx);
        }
    });
    if meta.is_some_and(|m| m.store_db) {
        ui.add_space(6.0);
        stored_list(ui, p, &ctx, admin);
    }
    export_modal(&ctx, p);
}

/// このサーバーに保存した Issue の一覧。
fn stored_list(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, admin: bool) {
    if with(|v| !v.loaded && !v.loading) {
        reload(ctx);
    }
    let (stored, loading, error) = with(|v| (v.stored.clone(), v.loading, v.error.clone()));
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("このサーバーに保存した Issue")
                .size(crate::theme::body())
                .strong()
                .color(p.text),
        );
        if theme::subtle_button(ui, "↻")
            .on_hover_text("読み直す")
            .clicked()
        {
            reload(ctx);
        }
        if loading {
            ui.spinner();
        }
    });
    if let Some(e) = error {
        ui.label(
            RichText::new(e)
                .size(crate::theme::caption())
                .color(p.error),
        );
    }
    let items = stored.map(|s| s.items).unwrap_or_default();
    if items.is_empty() && !loading {
        ui.label(
            RichText::new("まだありません")
                .size(crate::theme::caption())
                .color(p.weak),
        );
    }
    for item in &items {
        stored_row(ui, p, ctx, item, admin);
    }
}

fn stored_row(
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
    item: &StoredIssue,
    admin: bool,
) {
    theme::card(ui, |ui| {
        ui.label(
            RichText::new(format!("#{} {}", item.id, item.title))
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        let mut meta = format!(
            "{}・{}",
            item.author,
            crate::app::format_time(item.created_at)
        );
        if !item.labels.is_empty() {
            meta.push_str(&format!("・{}", item.labels.join(", ")));
        }
        ui.label(
            RichText::new(meta)
                .size(crate::theme::caption())
                .color(p.weak),
        );
        egui::CollapsingHeader::new(RichText::new("本文").size(crate::theme::caption()))
            .id_salt(("stored_issue_body", item.id))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(&item.body)
                        .monospace()
                        .size(crate::theme::caption())
                        .color(p.text),
                );
            });
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "\u{EAF0} QR で書き出す", true)
                .on_hover_text("この Issue を小分けにした QR を順に見せます。別の Yomu サーバーの「\u{E10E} QR から取り込む」で読みます")
                .clicked()
            {
                open_export(item);
            }
            if (item.mine || admin)
                && theme::confirm_delete_button(
                    ui,
                    ("stored_issue_delete", item.id),
                    "削除",
                    "この Issue をサーバーから削除します",
                    true,
                )
            {
                let id = item.id;
                let ctx = ctx.clone();
                with(|v| v.loading = true);
                wasm_bindgen_futures::spawn_local(async move {
                    let r = crate::api::delete_stored_issue(id).await;
                    apply(r);
                    ctx.request_repaint();
                });
            }
        });
    });
    ui.add_space(4.0);
}

fn reload(ctx: &egui::Context) {
    with(|v| v.loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_stored_issues().await;
        apply(r);
        ctx.request_repaint();
    });
}

fn apply(r: Result<StoredIssuesResponse, String>) {
    with(|v| {
        v.loading = false;
        v.loaded = true;
        match r {
            Ok(s) => {
                v.stored = Some(s);
                v.error = None;
            }
            Err(e) => v.error = Some(e),
        }
    });
}

/// 次に 💬 を開いたときに読み直す（保存したあとなど）。
pub fn mark_stale() {
    with(|v| v.loaded = false);
}

/// Issue を QR に小分けにして、書き出しの画面を開く。
fn open_export(item: &StoredIssue) {
    let packet = IssuePacket {
        title: item.title.clone(),
        body: item.body.clone(),
        labels: item.labels.clone(),
    };
    let result = encode_chunks(&packet, QR_CHUNK_CHARS).and_then(|chunks| {
        chunks
            .iter()
            .map(|c| qr_matrix(c))
            .collect::<Result<Vec<_>, _>>()
    });
    with(|v| match result {
        Ok(codes) => {
            v.export = Some(Export {
                title: item.title.clone(),
                codes,
                index: 0,
                auto: true,
                last_switch: 0.0,
            });
        }
        Err(e) => v.error = Some(e),
    });
}

/// 文字列の QR（1 辺のマスの数と、各マスが黒か）。
pub(crate) fn qr_matrix(text: &str) -> Result<(usize, Vec<bool>), String> {
    qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M)
        .map(|q| {
            let dark = q
                .to_colors()
                .into_iter()
                .map(|c| c == qrcode::Color::Dark)
                .collect();
            (q.width(), dark)
        })
        .map_err(|_| "QR を作れませんでした".to_string())
}

/// QR を 1 枚ずつ切り替えて見せる画面。
fn export_modal(ctx: &egui::Context, p: &Palette) {
    let Some((title, total)) =
        with(|v| v.export.as_ref().map(|e| (e.title.clone(), e.codes.len())))
    else {
        return;
    };
    let now = ctx.input(|i| i.time);
    // 自動で次の QR へ
    with(|v| {
        if let Some(e) = v.export.as_mut()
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
    if with(|v| v.export.as_ref().is_some_and(|e| e.auto)) && total > 1 {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("issue_qr_export")).show(ctx, |ui| {
        // スマホでは画面の端に付かないよう、画面の幅から余白を引く
        let screen = ui.ctx().content_rect().width();
        ui.set_max_width((screen - 64.0).clamp(200.0, QR_MAX + 40.0));
        ui.label(RichText::new("\u{EAF0} QR で書き出す").size(crate::theme::body()).strong().color(p.strong));
        ui.label(RichText::new(&title).size(crate::theme::caption()).color(p.text));
        ui.label(
            RichText::new(
                "取り込む側の \u{E16C} の「\u{E10E} QR から取り込む」で、この QR を順に読んでください。全部そろうと取り込めます（同じ QR を何度読んでも大丈夫です）。",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
        ui.add_space(6.0);
        let (index, auto) = with(|v| v.export.as_ref().map_or((0, false), |e| (e.index, e.auto)));
        let side = ui.available_width().min(QR_MAX);
        let codes_ok = with(|v| {
            v.export
                .as_ref()
                .and_then(|e| e.codes.get(index).cloned())
        });
        if let Some((width, dark)) = codes_ok {
            draw_qr(ui, side, width, &dark);
        }
        ui.horizontal(|ui| {
            if theme::subtle_button(ui, "◀").clicked() {
                step(-1, total, now);
            }
            ui.label(
                RichText::new(format!("{} / {total} 枚", index + 1))
                    .size(crate::theme::body())
                    .strong()
                    .color(p.strong),
            );
            if theme::subtle_button(ui, "▶").clicked() {
                step(1, total, now);
            }
            let mut a = auto;
            if ui.checkbox(&mut a, "自動で切り替える").changed() {
                with(|v| {
                    if let Some(e) = v.export.as_mut() {
                        e.auto = a;
                        e.last_switch = now;
                    }
                });
            }
        });
        ui.add_space(4.0);
        if theme::primary_button(ui, "閉じる", true).clicked() {
            close = true;
        }
    });
    if close || modal.should_close() {
        with(|v| v.export = None);
    }
}

fn step(delta: isize, total: usize, now: f64) {
    with(|v| {
        if let Some(e) = v.export.as_mut() {
            e.index = (e.index as isize + delta).rem_euclid(total as isize) as usize;
            e.auto = false;
            e.last_switch = now;
        }
    });
}

/// QR を白地に黒の四角で描く（周りに白い余白）。
pub(crate) fn draw_qr(ui: &mut egui::Ui, side: f32, width: usize, dark: &[bool]) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, egui::Color32::WHITE);
    let cells = (width + QUIET * 2) as f32;
    let m = side / cells;
    for y in 0..width {
        for x in 0..width {
            if dark.get(y * width + x).copied().unwrap_or(false) {
                let min = rect.min + Vec2::new((x + QUIET) as f32 * m, (y + QUIET) as f32 * m);
                painter.rect_filled(
                    egui::Rect::from_min_size(min, Vec2::splat(m + 0.5)),
                    0.0,
                    egui::Color32::BLACK,
                );
            }
        }
    }
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, egui::Color32::GRAY),
        egui::StrokeKind::Inside,
    );
}

/// 取り込んだ Issue: 内容と「送る」「捨てる」。
fn import_card(ui: &mut egui::Ui, p: &Palette, meta: Option<&FeedbackMeta>) {
    let Some((packet, sending, sent)) =
        with(|v| v.imported.clone().map(|i| (i, v.sending, v.sent.clone())))
    else {
        return;
    };
    let ctx = ui.ctx().clone();
    theme::card(ui, |ui| {
        ui.label(
            RichText::new("\u{E10E} 取り込んだ Issue")
                .size(crate::theme::caption())
                .color(p.accent),
        );
        ui.label(
            RichText::new(&packet.title)
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        if !packet.labels.is_empty() {
            ui.label(
                RichText::new(packet.labels.join(", "))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
        egui::ScrollArea::vertical()
            .id_salt("imported_issue_body")
            .max_height(180.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(&packet.body)
                        .monospace()
                        .size(crate::theme::caption())
                        .color(p.text),
                );
            });
        match &sent {
            Some(Ok(created)) => {
                ui.label(
                    RichText::new(format!("Issue #{} を作りました", created.number))
                        .size(crate::theme::body())
                        .strong()
                        .color(p.ok),
                );
                if !created.url.is_empty() {
                    ui.hyperlink_to(
                        RichText::new("開く ↗").size(crate::theme::caption()),
                        &created.url,
                    );
                }
            }
            Some(Err(e)) => {
                ui.label(
                    RichText::new(e)
                        .size(crate::theme::caption())
                        .color(p.error),
                );
            }
            None => {}
        }
        let tracker = meta.and_then(|m| m.tracker.as_ref());
        ui.horizontal_wrapped(|ui| {
            let done = matches!(sent, Some(Ok(_)));
            if let Some(t) = tracker
                && !done
            {
                let label = format!("{} に送る", t.provider.label());
                if sending {
                    ui.spinner();
                } else if theme::primary_button(ui, &label, true)
                    .on_hover_text(format!(
                        "あなたが登録した {} のアカウントで、{} に Issue を作ります（公開リポジトリなら公開されます）",
                        t.provider.label(),
                        t.repo_url()
                    ))
                    .clicked()
                {
                    send_import(&ctx, packet.clone());
                }
            }
            if tracker.is_none() {
                ui.label(
                    RichText::new("このサーバーには Issue の送り先がありません（Webアプリのアドミンが \u{E272} で設定します）")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
            let close = if done { "閉じる" } else { "捨てる" };
            if theme::subtle_button(ui, close).clicked() {
                with(|v| {
                    v.imported = None;
                    v.sent = None;
                });
            }
        });
    });
    ui.add_space(6.0);
}

fn send_import(ctx: &egui::Context, packet: IssuePacket) {
    with(|v| {
        v.sending = true;
        v.sent = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::import_issue(&packet).await;
        with(|v| {
            v.sending = false;
            v.sent = Some(r);
        });
        ctx.request_repaint();
    });
}
