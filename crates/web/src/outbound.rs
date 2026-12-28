//! 表示中の文書を、社外のサービス（Web 検索）に送ってよいか。分かるまでは送らない側にする。

use std::cell::RefCell;

use eframe::egui;
use paper_reader_shared::governance::check_outbound;

use crate::state::SharedRef;

#[derive(Default)]
struct State {
    /// 確かめた文書（無ければ、何も開いていない）
    key: Option<String>,
    blocked: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// 表示中の文書の文を、社外に送れないか。
pub fn blocked() -> bool {
    STATE.with(|s| s.borrow().blocked)
}

/// 区分を変えたら呼ぶ（次の描画で確かめ直す）。
pub fn invalidate() {
    STATE.with(|s| *s.borrow_mut() = State::default());
}

/// 毎フレーム呼ぶ（文書が変わったときだけ問い合わせる）。
pub fn tick(this: &SharedRef, ctx: &egui::Context) {
    let key = this.borrow().item_key();
    let changed = STATE.with(|s| s.borrow().key != key);
    if !changed {
        return;
    }
    STATE.with(|s| {
        *s.borrow_mut() = State {
            blocked: key.is_some(),
            key: key.clone(),
        };
    });
    let Some(key) = key else {
        return;
    };
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let allowed = crate::api::fetch_secrecy(&key)
            .await
            .is_ok_and(|s| check_outbound(s.effective).is_ok());
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.key.as_ref() == Some(&key) {
                s.blocked = !allowed;
            }
        });
        ctx.request_repaint();
    });
}
