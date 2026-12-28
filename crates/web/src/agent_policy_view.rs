//! AI エージェントの決まり（⚙ → アカウント管理。Web アプリのアドミンだけ）。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::agent::{AgentPolicy, AgentScope};

use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    policy: Option<AgentPolicy>,
    loading: bool,
    error: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 読む（`save` があれば、保存してから）。
fn run(ctx: &egui::Context, save: Option<AgentPolicy>) {
    with(|s| {
        s.loading = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = match &save {
            Some(p) => crate::api::put_agent_policy(p).await,
            None => crate::api::fetch_agent_settings().await,
        };
        with(|s| {
            s.loading = false;
            match r {
                Ok(v) => s.policy = Some(v.policy),
                Err(e) => s.error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

pub fn show(ui: &mut egui::Ui, p: &Palette) {
    theme::section_title(ui, "\u{E6A2} AI エージェント");
    let caption = |ui: &mut egui::Ui, t: &str| {
        ui.label(RichText::new(t).size(theme::caption()).color(p.weak));
    };
    caption(
        ui,
        "利用者がブラウザーの AI エージェント（WebMCP）に渡せるものを決めます。エージェントは社外のサービスのことがあります",
    );
    let (policy, loading, error) = with(|s| (s.policy, s.loading, s.error.clone()));
    if let Some(e) = &error {
        ui.label(RichText::new(e).color(p.error));
    }
    let Some(current) = policy else {
        if !loading && error.is_none() {
            run(ui.ctx(), None);
        }
        ui.spinner();
        return;
    };
    let mut next = current;
    theme::switch_row(
        ui,
        &mut next.enabled,
        "AI エージェントとの連携を使えるようにする",
        Some(
            "オフにすると、ツールを登録せず、呼ばれても断ります。登録は、利用者が画面を開き直したときに消えます",
        ),
    );
    ui.add_enabled_ui(next.enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("渡せる範囲の上限");
            for s in AgentScope::ALL {
                ui.selectable_value(&mut next.max_scope, s, s.label())
                    .on_hover_text(s.hint());
            }
        });
        caption(ui, next.max_scope.hint());
    });
    caption(
        ui,
        "社外秘・極秘のものは、題名も渡しません。渡したものは「操作の記録」の「AI エージェント」に残ります",
    );
    if next != current && !loading {
        run(ui.ctx(), Some(next));
    }
}
