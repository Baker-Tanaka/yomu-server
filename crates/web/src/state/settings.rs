//! 機能（英語・数式・学術）の設定の読み込みと保存。

use eframe::egui;
use paper_reader_shared::FeatureSettings;
use paper_reader_shared::auto_explain::AutoExplain;

use super::SharedRef;

/// 選択に使える機能がすべてオフのときの知らせ。
pub const FEATURES_OFF_MESSAGE: &str =
    "この選択に使える機能はオフです（\u{E272} の「機能のオン・オフと優先順」でオンにできます）";

/// 機能の設定をサーバーから読む（ログイン後に 1 回）。読めなければ既定（すべてオン）のまま動く。
pub fn ensure_features(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        if s.features_requested {
            return;
        }
        s.features_requested = true;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_settings().await;
        let mut s = this.borrow_mut();
        match r {
            Ok(settings) => {
                s.features = settings.features.normalized();
                s.features_error = None;
            }
            Err(e) => s.features_error = Some(format!("機能の設定を読めません: {e}")),
        }
        ctx.request_repaint();
    });
}

/// 機能の設定を変えて保存する（アカウントごと）。画面にはすぐ反映し、保存は後から行う。
pub fn set_features(this: &SharedRef, ctx: &egui::Context, features: FeatureSettings) {
    let features = features.normalized();
    {
        let mut s = this.borrow_mut();
        if s.features == features {
            return;
        }
        // 補助輪モードをオンにしたら、選んだらすぐ解説し、英文はスラッシュリーディングも付ける
        // （あとから個別にオフにできる）
        if features.guided && !s.features.guided {
            s.set_auto_explain(AutoExplain::GUIDED);
            s.set_show_slash(true);
        }
        s.features = features.clone();
        s.features_error = None;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let body = paper_reader_shared::UserSettings { features };
        if let Err(e) = crate::api::put_settings(&body).await {
            this.borrow_mut().features_error = Some(format!("機能の設定を保存できません: {e}"));
            ctx.request_repaint();
        }
    });
}
