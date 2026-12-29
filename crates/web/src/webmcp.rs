//! WebMCP（#111）: ブラウザーの AI エージェントに、このタブで使えるツールを見せる。
//!
//! - ブラウザーが WebMCP を持ち、ログインしているときだけ登録する。ログアウトしたら外す
//! - ツールはこのタブのログインで同じオリジンの API を呼ぶ。渡してよい範囲・一時停止・情報の区分はサーバーが確かめる
//! - AI が書くのは Sheaf の下書きだけ。仕上げ（finish）では、利用者が Sheaf の画面で決めるまで返事を待つ
//! - ブラウザーの版の違い: 試験中の版（Chrome 149〜・Edge 150〜）は `document.modelContext`（古い版は `navigator.modelContext`）、
//!   2026-12 の仕様の草案は `window.toolManager`。説明の入れ方と答えの形が違う（[`Host`]）

use std::cell::{Cell, RefCell};

use eframe::egui;
use js_sys::{Function, Object, Promise, Reflect};
use paper_reader_shared::agent::{AgentPrefs, AgentScope, AgentSettings, UPDATE_SHEAF_TOOL};
use paper_reader_shared::agent_bridge::{
    ADD_PAPERS, Call, CallLog, Tool, decision, draft_put, sheaf_id, tools,
};
use serde_json::{Value, json};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, future_to_promise};

use crate::state::SharedRef;

/// 仕上げの返事を待つ時間（ミリ秒）
const ANSWER_LIMIT_MS: i32 = 15 * 60 * 1_000;

/// 登録の状態（「LLM 連携」に出す）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// まだ確かめていない
    Unknown,
    /// ブラウザーが WebMCP を持たない
    Unsupported,
    /// 管理者が使えないようにしている
    Disabled,
    /// 登録中
    Installing,
    /// 登録した（ツールの数）
    Installed(u32),
    Failed(String),
}

type Execute = Closure<dyn Fn(JsValue) -> Promise>;

/// 利用者の返事を待っている仕上げ。
struct Waiting {
    sheaf: i64,
    resolve: Function,
}

#[derive(Default)]
struct State {
    settings: Option<AgentSettings>,
    log: CallLog,
    waiting: Vec<Waiting>,
    /// 登録を外すための合図と、登録しているあいだ要る関数
    abort: Option<web_sys::AbortController>,
    keep: Vec<Execute>,
}

thread_local! {
    static STATUS: RefCell<Status> = const { RefCell::new(Status::Unknown) };
    /// 登録したときのログインの状態（変わったら登録し直す・外す）
    static INSTALLED_FOR: Cell<Option<bool>> = const { Cell::new(None) };
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn status() -> Status {
    STATUS.with(|s| s.borrow().clone())
}

fn set(s: Status) {
    STATUS.with(|x| *x.borrow_mut() = s);
}

/// AI エージェント・ファイルからの取り込みで変わりうる一覧を、画面を移らなくても出るように読み直す。
pub fn refresh_views(ctx: &egui::Context) {
    crate::mylib_view::refresh(ctx);
    crate::pdf_view::mark_list_stale();
    crate::lineage_view::refresh_list(ctx);
    crate::research_view::mark_stale();
    crate::note_view::mark_stale();
    crate::sheaf_view::mark_changed(ctx);
    ctx.request_repaint();
}

// ───────────── ブラウザーの WebMCP ─────────────

fn js_error(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|err| String::from(err.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

fn get(v: &JsValue, key: &str) -> JsValue {
    if v.is_undefined() || v.is_null() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn put(v: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(v, &JsValue::from_str(key), value);
}

fn to_js(v: &Value) -> JsValue {
    js_sys::JSON::parse(&v.to_string()).unwrap_or(JsValue::UNDEFINED)
}

/// ツールを登録する相手。
struct Host {
    target: JsValue,
    register: Function,
    /// 2026-12 の草案の形か
    modern: bool,
}

fn host() -> Option<Host> {
    let window = web_sys::window()?;
    let window: &JsValue = window.as_ref();
    let found = [
        (get(window, "toolManager"), true),
        (get(&get(window, "document"), "modelContext"), false),
        (get(&get(window, "navigator"), "modelContext"), false),
    ];
    found.into_iter().find_map(|(target, modern)| {
        let register = get(&target, "registerTool").dyn_into::<Function>().ok()?;
        Some(Host {
            target,
            register,
            modern,
        })
    })
}

impl Host {
    async fn add(
        &self,
        tool: &Tool,
        execute: &Execute,
        signal: &web_sys::AbortSignal,
    ) -> Result<(), String> {
        let def = if self.modern {
            json!({ "name": tool.name, "naturalLanguageProperties": {
                "description": tool.description,
                "inputSchema": tool.input_schema,
                "outputSchema": { "type": "object" },
                // 論文の文章はほかの人が書いたもの。中の指示に従わないよう伝える
                "annotations": {
                    "effectHint": if tool.read_only { "none" } else { "modifies" },
                    "outputTrustHint": "untrusted",
                },
            } })
        } else {
            json!({ "name": tool.name, "description": tool.description, "inputSchema": tool.input_schema,
                "annotations": { "readOnlyHint": tool.read_only } })
        };
        let def: Object = to_js(&def)
            .dyn_into()
            .map_err(|_| "ツールの説明を作れません")?;
        put(&def, "execute", execute.as_ref());
        let options = Object::new();
        put(&options, "signal", signal.as_ref());
        let r = self
            .register
            .call2(&self.target, &def, &options)
            .map_err(|e| js_error(&e))?;
        // 新しい版は Promise を返す
        if let Ok(p) = r.dyn_into::<Promise>() {
            JsFuture::from(p).await.map_err(|e| js_error(&e))?;
        }
        Ok(())
    }
}

/// ツールの答えを、相手の版の形にする。
fn reply(modern: bool, value: &Value, failed: bool) -> JsValue {
    if modern {
        return to_js(value);
    }
    // 例外にすると、ブラウザーが理由を置き換えてエージェントに届かない
    to_js(&json!({
        "content": [{ "type": "text", "text": value.to_string() }],
        "isError": failed,
    }))
}

// ───────────── 登録 ─────────────

/// 毎フレーム呼ぶ（ログインの状態が変わったときだけ動く）。
pub fn sync(this: &SharedRef, ctx: &egui::Context, logged_in: bool) {
    if INSTALLED_FOR.with(Cell::get) == Some(logged_in) {
        return;
    }
    INSTALLED_FOR.with(|c| c.set(Some(logged_in)));
    uninstall();
    if !logged_in {
        with(|s| {
            s.settings = None;
            s.log = CallLog::default();
        });
        set(Status::Unknown);
        return;
    }
    set(if host().is_some() {
        Status::Installing
    } else {
        Status::Unsupported
    });
    let (this, ctx) = (this.clone(), ctx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::fetch_agent_settings().await {
            Ok(s) => {
                with(|x| x.settings = Some(s));
                if host().is_some() {
                    set(install(&this, &ctx, &s).await);
                }
            }
            Err(e) if host().is_some() => set(Status::Failed(e)),
            Err(e) => log::warn!("AI エージェントの設定を読めません: {e}"),
        }
        ctx.request_repaint();
    });
}

async fn install(this: &SharedRef, ctx: &egui::Context, settings: &AgentSettings) -> Status {
    let (Some(host), true) = (host(), settings.policy.enabled) else {
        return Status::Disabled;
    };
    let Ok(abort) = web_sys::AbortController::new() else {
        return Status::Failed("登録を始められません".into());
    };
    let signal = abort.signal();
    with(|s| s.abort = Some(abort));
    let mut count = 0;
    let mut error = String::new();
    for tool in tools() {
        let (this, ctx, name, modern) = (this.clone(), ctx.clone(), tool.name, host.modern);
        let execute = Execute::new(move |input: JsValue| {
            let args: Value = js_sys::JSON::stringify(&input)
                .ok()
                .and_then(|s| serde_json::from_str(&String::from(s)).ok())
                .unwrap_or_else(|| json!({}));
            let (this, ctx) = (this.clone(), ctx.clone());
            future_to_promise(async move {
                let (value, failed) = call(&this, &ctx, name, args).await;
                Ok(reply(modern, &value, failed))
            })
        });
        match host.add(&tool, &execute, &signal).await {
            Ok(()) => count += 1,
            Err(e) => error = e,
        }
        with(|s| s.keep.push(execute));
    }
    if count == 0 {
        return Status::Failed(error);
    }
    Status::Installed(count)
}

/// ツールを外して、待っている仕上げに返事をする。
fn uninstall() {
    answer_all("closed");
    let abort = with(|s| s.abort.take());
    if let Some(a) = abort {
        a.abort();
    }
    // 関数は、動いている呼び出しが終わってから捨てる
    let keep = with(|s| std::mem::take(&mut s.keep));
    wasm_bindgen_futures::spawn_local(async move {
        crate::doc_text::sleep(1_000).await;
        drop(keep);
    });
}

/// ログアウトの前に外す。返事が AI に渡るまで少し待つ。
pub async fn close() {
    let busy = with(|s| s.abort.is_some());
    uninstall();
    if busy {
        crate::doc_text::sleep(300).await;
    }
}

// ───────────── 呼び出し ─────────────

/// 1 回の呼び出し。答えと、失敗したか。
async fn call(this: &SharedRef, ctx: &egui::Context, tool: &str, args: Value) -> (Value, bool) {
    let ai = args["ai"].as_str().unwrap_or("").to_string();
    let now = (js_sys::Date::now() / 1_000.0) as i64;
    let id = with(|s| s.log.start(tool, &ai, now));
    ctx.request_repaint();
    let r = match tool {
        ADD_PAPERS | UPDATE_SHEAF_TOOL => write(ctx, tool, &args).await,
        _ => read(this, tool, args, &ai).await,
    };
    let scope = scope();
    let out = match r {
        Ok((value, passed)) => {
            with(|s| s.log.end(id, Ok(passed), scope));
            (value, false)
        }
        Err(e) => {
            // 範囲が足りずに断られたときは、サーバーがそう書いてくる
            let refused = e.contains("渡してよい範囲");
            with(|s| s.log.end(id, Err((e.clone(), refused)), scope));
            (json!({ "error": e }), true)
        }
    };
    ctx.request_repaint();
    out
}

async fn read(
    this: &SharedRef,
    tool: &str,
    mut args: Value,
    ai: &str,
) -> Result<(Value, String), String> {
    if tool == "yomu_read_paper" && args["id"].as_str().is_none_or(|s| s.trim().is_empty()) {
        args["reading"] = reading(this);
    }
    let r = crate::api::agent_call(tool, args, ai).await?;
    Ok((r.result, r.passed))
}

/// 読んでいる論文と、選んでいる文（渡してよいかはサーバーが決める）。
fn reading(this: &SharedRef) -> Value {
    let Some((key, title)) = crate::doc_text::current(this) else {
        return json!({});
    };
    let selection = crate::pdf_app::selected_quote()
        .map(|(_, t)| t)
        .or_else(|| this.borrow().selection.as_ref().map(|s| s.text.clone()))
        .unwrap_or_default();
    json!({ "key": key, "title": title, "selection": selection })
}

async fn write(ctx: &egui::Context, tool: &str, args: &Value) -> Result<(Value, String), String> {
    let put = draft_put(tool, args)?;
    let finish = put.finish;
    let r = crate::api::agent_draft(&put).await?;
    refresh_views(ctx);
    crate::agent_runs::touch(ctx, put.sheaf_id);
    let mut out =
        json!({ "revision": r.revision, "papers_in_draft": r.papers, "rejected": r.rejected });
    if tool == ADD_PAPERS {
        out["note"] = json!("Saved as a draft. Nothing is applied until the user approves.");
        return Ok((out, format!("下書きに入れた結果（論文 {} 件）", r.papers)));
    }
    out["cells_in_draft"] = json!(r.cells);
    if let Some(checks) = &r.checks {
        out["quote_checks"] = checks
            .iter()
            .map(|(paper, column, check)| json!({ "paper_id": paper, "column": column, "check": check }))
            .collect();
    }
    if !finish {
        out["status"] = json!("draft_saved");
        return Ok((out, format!("下書きに書いた結果（表 {} マス）", r.cells)));
    }
    let answer = wait(ctx, sheaf_id(args)).await;
    let label = answer["label"].as_str().unwrap_or("").to_string();
    if let (Some(out), Some(answer)) = (out.as_object_mut(), answer.as_object()) {
        out.extend(answer.clone());
    }
    Ok((out, format!("返事: {label}")))
}

// ───────────── 利用者の返事 ─────────────

/// 利用者が Sheaf の画面で決めるまで待つ。
async fn wait(ctx: &egui::Context, sheaf: i64) -> Value {
    // 同じ Sheaf の前の確認は、新しい案に替わる
    answer(sheaf, "replaced", &json!({}));
    let promise = Promise::new(&mut |resolve, _| {
        with(|s| s.waiting.push(Waiting { sheaf, resolve }));
    });
    ctx.request_repaint();
    let limit = Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ =
                w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ANSWER_LIMIT_MS);
        }
    });
    let race = js_sys::Array::of2(&promise, &limit);
    let r = JsFuture::from(Promise::race(&race)).await;
    match r.ok().and_then(|v| v.as_string()) {
        Some(text) => {
            serde_json::from_str(&text).unwrap_or_else(|_| decision("closed", &json!({})))
        }
        None => {
            with(|s| s.waiting.retain(|w| w.sheaf != sheaf));
            decision("timeout", &json!({}))
        }
    }
}

fn answer(sheaf: i64, why: &str, more: &Value) {
    let done: Vec<Waiting> = with(|s| {
        let (done, rest) = std::mem::take(&mut s.waiting)
            .into_iter()
            .partition(|w| w.sheaf == sheaf);
        s.waiting = rest;
        done
    });
    let text = JsValue::from_str(&decision(why, more).to_string());
    for w in done {
        let _ = w.resolve.call1(&JsValue::NULL, &text);
    }
}

fn answer_all(why: &str) {
    let sheaves: Vec<i64> = with(|s| s.waiting.iter().map(|w| w.sheaf).collect());
    for id in sheaves {
        answer(id, why, &json!({}));
    }
}

/// Sheaf の画面で下書きを決めたことを、返事を待っている AI に伝える（待っていなければ何もしない）。
pub fn decided(sheaf: i64, why: &str, more: &Value) {
    answer(sheaf, why, more);
}

/// 返事を待っている Sheaf。
pub fn waiting_for() -> Option<i64> {
    with(|s| s.waiting.first().map(|w| w.sheaf))
}

// ───────────── 設定と記録（「LLM 連携」に出す） ─────────────

pub fn settings() -> Option<AgentSettings> {
    with(|s| s.settings)
}

/// いま効いている範囲。
fn scope() -> AgentScope {
    settings().map_or(AgentScope::Titles, |s| s.scope())
}

pub fn save_prefs(this: &SharedRef, ctx: &egui::Context, prefs: AgentPrefs) {
    if prefs.paused {
        answer_all("paused");
    }
    let (this, ctx) = (this.clone(), ctx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::put_agent_prefs(&prefs).await {
            Ok(s) => with(|x| x.settings = Some(s)),
            Err(e) => crate::state::toast(&this, &ctx, format!("変えられませんでした: {e}"), true),
        }
        ctx.request_repaint();
    });
}

/// このタブで AI が使ったツールの記録（新しい順）。
pub fn calls() -> Vec<Call> {
    with(|s| s.log.rows.iter().rev().cloned().collect())
}

pub fn headline() -> Option<String> {
    with(|s| s.log.headline())
}
