//! Sheaf の「Obsidian に書き出す」（#123）。中身の作り方は shared の `obsidian`、書くのは vault.rs。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::obsidian::{Export, NotePaper, notes, zip_of};
use paper_reader_shared::sheaf::{SheafDetail, SheafInfo};

use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    busy: bool,
    /// 社外秘の論文も入れる（Sheaf の番号。ほかの Sheaf には引き継がない）
    secret_of: i64,
    /// 書いた保管庫と、最初のノート
    done: Option<(i64, String, String)>,
    /// 書いた結果（ボタンのすぐ下に出す）
    said: Option<(i64, Result<String, String>)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn export(info: &SheafInfo, d: &SheafDetail, with_secret: bool) -> Export {
    let today: String = crate::tree_png::today();
    Export {
        id: info.id,
        name: info.name.clone(),
        updated: today,
        body: d.body.clone(),
        papers: info
            .papers
            .iter()
            .map(|p| NotePaper {
                key: p.key.clone(),
                title: p.title.clone(),
                authors: p.authors.clone(),
                secret: d.secret.contains(&p.key),
            })
            .collect(),
        with_secret,
    }
}

/// 「報告」の行に置くボタン。
pub fn buttons(ui: &mut egui::Ui, info: &SheafInfo, d: &SheafDetail) {
    let secret = with(|s| s.secret_of == info.id);
    let direct = crate::vault::supported();
    let busy = with(|s| s.busy);
    let hint = if direct {
        "保管庫のフォルダに、結論・比較表・論文ごとのノートを書きます。前に書いたノートは、自分で足した所を残して新しくします"
    } else {
        "このブラウザーは保管庫に直接書けないので、ZIP で保存します。保管庫のフォルダに展開してください"
    };
    let clicked = ui
        .add_enabled_ui(!busy, |ui| theme::subtle_button(ui, "Obsidian に書き出す"))
        .inner
        .on_hover_text(hint)
        .clicked();
    let again = direct
        && with(|s| s.done.as_ref().is_some_and(|x| x.0 == info.id))
        && theme::quiet_button(ui, "別の保管庫に").clicked();
    if clicked || again {
        write(ui.ctx(), &export(info, d, secret), direct, again);
    }
}

/// 社外秘の論文があるときの選択と、書いたノートへのリンク。
pub fn after(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, d: &SheafDetail) {
    if !d.secret.is_empty() {
        let mut on = with(|s| s.secret_of == info.id);
        if ui
            .checkbox(&mut on, "Obsidian に、社外秘の論文も入れる")
            .on_hover_text("外すと、社外秘の論文・結論・未解決の点は書きません")
            .changed()
        {
            with(|s| s.secret_of = if on { info.id } else { 0 });
        }
        if on {
            ui.label(
                RichText::new("保管庫を同期・共有していると、社外秘の内容が外に出ます")
                    .size(theme::caption())
                    .color(p.warn),
            );
        }
    }
    let Some((_, said)) = with(|s| s.said.clone()).filter(|x| x.0 == info.id) else {
        return;
    };
    let (text, color) = match &said {
        Ok(t) => (t, p.text),
        Err(t) => (t, p.error),
    };
    ui.add(egui::Label::new(RichText::new(text).size(theme::caption()).color(color)).wrap());
    let done = with(|s| s.done.clone()).filter(|x| x.0 == info.id && said.is_ok());
    let Some((_, vault, file)) = done else {
        return;
    };
    let part = |s: &str| String::from(js_sys::encode_uri_component(s));
    let file = file.trim_end_matches(".md");
    let url = format!("obsidian://open?vault={}&file={}", part(&vault), part(file));
    ui.hyperlink_to("Obsidian で開く", url);
}

fn write(ctx: &egui::Context, e: &Export, direct: bool, again: bool) {
    let files = notes(e);
    if !direct {
        let name = format!("{}.zip", paper_reader_shared::obsidian::file_name(&e.name));
        let (ok, text) =
            crate::lineage_view::download_bytes(&name, "application/zip", &zip_of(&files));
        let said = if ok { Ok(text) } else { Err(text) };
        with(|s| s.said = Some((e.id, said)));
        return;
    }
    let (id, ctx) = (e.id, ctx.clone());
    with(|s| s.busy = true);
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::vault::write(&files, again).await;
        with(|s| s.busy = false);
        ctx.request_repaint();
        let said = match r {
            Ok(None) => return,
            Ok(Some(w)) => {
                let mut text = format!("「{}」に {} 個のファイルを書きました", w.folder, w.files);
                if !w.kept.is_empty() {
                    text.push_str(&format!(
                        "。次は、あなたが直したものか別の Sheaf のものなので、触っていません: {}",
                        w.kept.join("、")
                    ));
                }
                with(|s| s.done = Some((id, w.folder, w.first)));
                Ok(text)
            }
            Err(e) => Err(e),
        };
        with(|s| s.said = Some((id, said)));
    });
}
