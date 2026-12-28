//! 開いている Sheaf の中身（知りたいこと・結論・比較表・下書き・履歴）を持つ所。タブの画面はここから読み、ここを通して書く。

use std::cell::RefCell;
use std::future::Future;

use eframe::egui;
use paper_reader_shared::sheaf::SheafDetail;
use paper_reader_shared::sheaf_body::SheafBody;

#[derive(Default)]
struct State {
    /// 見ている Sheaf の番号
    id: i64,
    data: Option<SheafDetail>,
    busy: bool,
    /// 読み直す（AI が下書きに書いたなど）
    stale: bool,
    error: Option<String>,
    /// うまくいった知らせ
    notice: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 画面に渡す写し。
pub struct Snapshot {
    pub data: Option<SheafDetail>,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

/// 読んだ中身（まだなら読みに行く）。
pub fn get(ctx: &egui::Context, id: i64) -> Snapshot {
    let load = with(|s| {
        if s.id != id {
            *s = State {
                id,
                ..Default::default()
            };
        }
        let load = !s.busy && (s.stale || (s.data.is_none() && s.error.is_none()));
        if load {
            s.stale = false;
        }
        load
    });
    if load {
        send(ctx, id, crate::api::fetch_sheaf(id), |_| {});
    }
    with(|s| Snapshot {
        data: s.data.clone(),
        busy: s.busy,
        error: s.error.clone(),
        notice: s.notice.clone(),
    })
}

/// 次に描くときに読み直す（失敗していたら、もう一度試す）。
pub fn mark_stale() {
    with(|s| {
        s.stale = true;
        s.error = None;
    });
}

pub fn set_notice(text: Option<String>) {
    with(|s| s.notice = text);
}

/// 要求を送り、応答の中身で置き換える。うまくいったら `done`。
pub fn send(
    ctx: &egui::Context,
    id: i64,
    request: impl Future<Output = Result<SheafDetail, String>> + 'static,
    done: impl FnOnce(&SheafDetail) + 'static,
) {
    with(|s| {
        s.busy = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = request.await;
        // 待っている間に別の Sheaf へ移っていたら、捨てる
        if with(|s| s.id) == id {
            with(|s| s.busy = false);
            match result {
                Ok(d) => {
                    with(|s| s.data = Some(d.clone()));
                    done(&d);
                }
                Err(e) => with(|s| s.error = Some(e)),
            }
        }
        ctx.request_repaint();
    });
}

/// 中身を直して保存する。
pub fn save(
    ctx: &egui::Context,
    d: &SheafDetail,
    body: SheafBody,
    done: impl FnOnce(&SheafDetail) + 'static,
) {
    let (id, rev) = (d.id, d.rev);
    send(ctx, id, crate::api::put_sheaf_body(id, body, rev), done);
}
