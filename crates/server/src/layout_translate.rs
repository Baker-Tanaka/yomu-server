//! 組版を保った PDF の翻訳（任意。BABELDOC_BIN に BabelDOC のコマンドの場所を設定したときだけ使える）。
//!
//! - BabelDOC（別に入れる外部のソフト。AGPL）を別のプロセスとして動かし、原文と訳を並べた PDF を作って、利用者の PDF に加える
//! - BabelDOC からの LLM への問い合わせは、このサーバーの [`proxy`] を通す。ほかの解説と同じ「同時に 1 件」の枠に入れ、
//!   モデルもサーバーの設定に固定する。入口は動いている仕事の合言葉を知る、この Mac からの要求だけ
//! - 同時に動かすのは 1 つだけ。期限つきで受け取った PDF からは作れない（期限の無い写しができてしまうため）

use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::HeaderMap;
use paper_reader_shared::pdf::{LayoutJob, LayoutJobState, LayoutStatus};
use serde_json::{Value, json};

use crate::AppState;
use crate::auth::{CurrentUser, hex, random_bytes};
use crate::error::{AppError, AppResult, json_body};

/// 1 つの翻訳にかける時間の上限
const JOB_TIMEOUT: Duration = Duration::from_secs(3 * 60 * 60);
const CALL_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_CALL_TOKENS: u64 = 4_000;

struct Running {
    user_id: i64,
    token: String,
    job: LayoutJob,
}

/// いまの（か最後の）仕事。
#[derive(Default)]
pub struct Jobs(Mutex<Option<Running>>);

impl Jobs {
    fn with<R>(&self, f: impl FnOnce(&mut Option<Running>) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// 始める。ほかの仕事が動いていれば Err。
    fn start(&self, user_id: i64, title: &str, token: &str) -> Result<(), String> {
        self.with(|j| {
            if j.as_ref()
                .is_some_and(|r| r.job.state == LayoutJobState::Running)
            {
                return Err(
                    "ほかの PDF を翻訳しています。終わってからもう一度試してください".into(),
                );
            }
            *j = Some(Running {
                user_id,
                token: token.to_string(),
                job: LayoutJob {
                    title: title.to_string(),
                    state: LayoutJobState::Running,
                    calls: 0,
                    message: String::new(),
                },
            });
            Ok(())
        })
    }

    fn finish(&self, result: Result<(), String>) {
        self.with(|j| {
            if let Some(r) = j {
                // 終わった仕事の合言葉では、もう LLM を使えない
                r.token.clear();
                match result {
                    Ok(()) => r.job.state = LayoutJobState::Done,
                    Err(e) => {
                        r.job.state = LayoutJobState::Failed;
                        r.job.message = e;
                    }
                }
            }
        });
    }

    /// 動いている仕事の合言葉か。合っていれば問い合わせの数を 1 つ増やす。
    fn admit(&self, token: &str) -> bool {
        self.with(|j| match j {
            Some(r) if !token.is_empty() && r.token == token => {
                r.job.calls += 1;
                true
            }
            _ => false,
        })
    }

    fn of(&self, user_id: i64) -> Option<LayoutJob> {
        self.with(|j| {
            j.as_ref()
                .filter(|r| r.user_id == user_id)
                .map(|r| r.job.clone())
        })
    }
}

/// `GET /api/layout-translate` — 使えるかと、自分の仕事の様子。
pub async fn get_status(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<LayoutStatus>> {
    Ok(Json(LayoutStatus {
        available: state.config.babeldoc_bin.is_some(),
        job: state.layout_jobs.of(user.id),
    }))
}

/// `POST /api/pdfs/{id}/layout-translate` — 翻訳を始める（終わるのは待たない）。
pub async fn post_start(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<LayoutStatus>> {
    let Some(bin) = state.config.babeldoc_bin.clone() else {
        return Err(AppError::BadRequest(
            "組版を保った翻訳は使えません（Webアプリのアドミンが BABELDOC_BIN を設定すると使えます）"
                .into(),
        ));
    };
    let row: Option<(String, String, Option<i64>, Vec<u8>)> = sqlx::query_as(
        "SELECT d.title, d.sha256, d.expires_at, b.data FROM pdf_docs d JOIN pdf_blobs b ON b.sha256 = d.sha256
         WHERE d.user_id = ? AND d.id = ?",
    )
    .bind(user.id)
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((title, sha, expires, data)) = row else {
        return Err(AppError::NotFound("その PDF はありません".into()));
    };
    if expires.is_some() {
        return Err(AppError::Forbidden(
            "期限つきの共有で受け取った PDF は翻訳して残せません".into(),
        ));
    }
    let token = hex(&random_bytes::<24>()?);
    state
        .layout_jobs
        .start(user.id, &title, &token)
        .map_err(AppError::Conflict)?;
    tracing::info!(id, "layout translation started");
    let job_state = state.clone();
    tokio::spawn(async move {
        let r = run(&job_state, &bin, user.id, &title, &sha, &data, &token).await;
        if let Err(e) = &r {
            tracing::warn!(error = %e, "layout translation failed");
        }
        job_state.layout_jobs.finish(r);
    });
    get_status(State(state), user).await
}

/// 作業用のフォルダ。終わったら（失敗しても）消す。
struct WorkDir(PathBuf);

impl WorkDir {
    fn new(token: &str) -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("yomu-layout-{}", &token[..16]));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(error = %e, "failed to remove the translation work directory");
        }
    }
}

fn args(
    input: &FsPath,
    out: &FsPath,
    base_url: &str,
    model: &str,
    glossary: Option<&FsPath>,
) -> Vec<String> {
    let p = |x: &FsPath| x.display().to_string();
    let mut v: Vec<String> = [
        "--files",
        &p(input),
        "--output",
        &p(out),
        "--lang-in",
        "en",
        "--lang-out",
        "ja",
        "--openai",
        "--openai-model",
        model,
        "--openai-base-url",
        base_url,
        // 合言葉は URL に入っている。鍵は使わないが、空だと BabelDOC が止まる
        "--openai-api-key",
        "local",
        "--qps",
        "2",
        "--pool-max-workers",
        "2",
        "--no-mono",
        "--no-auto-extract-glossary",
        "--watermark-output-mode",
        "no_watermark",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    if let Some(g) = glossary {
        v.extend(["--glossary-files".to_string(), p(g)]);
    }
    v
}

async fn run(
    state: &AppState,
    bin: &FsPath,
    user_id: i64,
    title: &str,
    sha: &str,
    data: &[u8],
    token: &str,
) -> Result<(), String> {
    let fail = |what: &str| {
        let what = what.to_string();
        move |e: std::io::Error| format!("{what}: {e}")
    };
    let work = WorkDir::new(token).map_err(fail("作業用のフォルダを作れません"))?;
    let input = work.0.join("input.pdf");
    let out = work.0.join("out");
    tokio::fs::write(&input, data)
        .await
        .map_err(fail("PDF を書けません"))?;
    tokio::fs::create_dir(&out)
        .await
        .map_err(fail("出力の場所を作れません"))?;
    let glossary = write_glossary(state, user_id, &work.0).await?;
    // 0.0.0.0 などで待ち受けていても、BabelDOC からはこの Mac の中だけでつなぐ
    let mut addr = state.config.bind_addr;
    if addr.ip().is_unspecified() {
        addr.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let base = format!("http://{addr}/api/jobs/llm/{token}");
    let child = tokio::process::Command::new(bin)
        .args(args(
            &input,
            &out,
            &base,
            &state.config.llm_model,
            glossary.as_deref(),
        ))
        .current_dir(&work.0)
        // サーバーの秘密（.env の値）を渡さない
        .env_clear()
        .envs(
            ["PATH", "HOME", "LANG", "TMPDIR"]
                .iter()
                .filter_map(|k| Some((*k, std::env::var_os(k)?))),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(fail("BabelDOC を起動できません"))?;
    let output = tokio::time::timeout(JOB_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "翻訳が時間内に終わりませんでした".to_string())?
        .map_err(fail("BabelDOC が止まりました"))?;
    if !output.status.success() {
        let log = String::from_utf8_lossy(&output.stderr);
        let tail: String = log.lines().rev().take(5).collect::<Vec<_>>().join(" / ");
        tracing::warn!(log = %tail, "babeldoc failed");
        return Err("BabelDOC が失敗しました（サーバーのログに理由があります）".into());
    }
    let pdf = find_pdf(&out).ok_or("翻訳した PDF が出力されませんでした")?;
    let body = tokio::fs::read(&pdf)
        .await
        .map_err(fail("翻訳した PDF を読めません"))?;
    if !crate::pdfs::is_pdf(&body) {
        return Err("翻訳した PDF の中身が正しくありません".into());
    }
    if body.len() as u64 > state.config.pdf_max_bytes {
        return Err("翻訳した PDF が大きすぎます（PDF_MAX_MB を超えました）".into());
    }
    let title = crate::pdfs::clean_title(&format!("{title}（対訳）"));
    let name = format!("{title}.pdf");
    let item = crate::pdfs::store(state, user_id, title, name, body.into(), false)
        .await
        .map_err(|e| e.to_string())?;
    // 元の PDF の情報の区分を引き継ぐ
    let level = crate::secrecy::effective(&state.db, user_id, &format!("pdf:{sha}"))
        .await
        .map_err(|e| e.to_string())?;
    if level.is_some() {
        crate::secrecy::set(
            &state.db,
            user_id,
            &format!("pdf:{}", item.share_key),
            level,
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    tracing::info!(pdf = item.id, "layout translation stored");
    Ok(())
}

/// 自分に効く用語集を、BabelDOC の CSV（source,target）にする。用語が無ければ None。
async fn write_glossary(
    state: &AppState,
    user_id: i64,
    dir: &FsPath,
) -> Result<Option<PathBuf>, String> {
    let terms = crate::glossary::all_for(&state.db, user_id)
        .await
        .map_err(|e| e.to_string())?;
    if terms.is_empty() {
        return Ok(None);
    }
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut csv = String::from("source,target\n");
    for (s, t) in terms {
        csv.push_str(&format!("{},{}\n", quote(&s), quote(&t)));
    }
    let path = dir.join("glossary.csv");
    tokio::fs::write(&path, csv)
        .await
        .map_err(|e| format!("用語集を書けません: {e}"))?;
    Ok(Some(path))
}

/// 出力のフォルダの PDF（対訳のものを優先する）。
fn find_pdf(dir: &FsPath) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "pdf"))
        .collect();
    files.sort_by_key(|p| !p.to_string_lossy().contains("dual"));
    files.into_iter().next()
}

/// `POST /api/jobs/llm/{token}/chat/completions` — BabelDOC からの問い合わせを、LLM の枠に入れて渡す。
pub async fn proxy(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(token): Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> AppResult<Json<Value>> {
    if !crate::grammar_api::is_direct_local(&peer, &headers) || !state.layout_jobs.admit(&token) {
        return Err(AppError::NotFound("API が見つかりません".into()));
    }
    let req = json_body(body)?;
    let cfg = &state.config;
    let out = proxy_body(&req, &cfg.llm_model, cfg.llm_disable_thinking)
        .ok_or_else(|| AppError::BadRequest("messages がありません".into()))?;
    let _permit = state
        .llm_gate
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let url = format!(
        "{}/chat/completions",
        cfg.llm_base_url.trim_end_matches('/')
    );
    let failed = |e: reqwest::Error| AppError::Upstream(format!("LLM に問い合わせできません: {e}"));
    let v: Value = state
        .llm_stream_http
        .post(url)
        .json(&out)
        .timeout(CALL_TIMEOUT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?
        .json()
        .await
        .map_err(failed)?;
    Ok(Json(v))
}

/// LLM に渡す本文。使う項目だけを写し、モデルと長さはこちらで決める。
fn proxy_body(req: &Value, model: &str, disable_thinking: bool) -> Option<Value> {
    let messages = req.get("messages").filter(|m| m.is_array())?;
    let max = req
        .get("max_tokens")
        .or_else(|| req.get("max_completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(MAX_CALL_TOKENS)
        .min(MAX_CALL_TOKENS);
    let mut out = json!({
        "model": model, "messages": messages, "stream": false,
        "temperature": 0.0, "max_tokens": max,
    });
    if let Some(f) = req.get("response_format") {
        out["response_format"] = f.clone();
    }
    if disable_thinking {
        out["reasoning_effort"] = json!("none");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_job_at_a_time_and_tokens_expire() {
        let jobs = Jobs::default();
        assert!(!jobs.admit(""));
        jobs.start(1, "A", "tok").unwrap();
        assert!(jobs.start(2, "B", "tok2").is_err());
        assert!(jobs.admit("tok") && !jobs.admit("other") && !jobs.admit(""));
        assert_eq!(jobs.of(1).unwrap().calls, 1);
        assert!(jobs.of(2).is_none());
        jobs.finish(Err("x".into()));
        // 終わった仕事の合言葉（空になる）では通さない
        assert!(!jobs.admit("tok") && !jobs.admit(""));
        jobs.start(2, "B", "tok2").unwrap();
        assert!(jobs.of(1).is_none());
    }

    #[test]
    fn proxied_requests_cannot_choose_the_model_or_stream() {
        let req = json!({"model": "evil", "stream": true, "messages": [], "max_tokens": 99999, "tools": []});
        let b = proxy_body(&req, "m", true).unwrap();
        assert_eq!(
            (b["model"].as_str(), b["stream"].as_bool()),
            (Some("m"), Some(false))
        );
        assert_eq!(b["max_tokens"], MAX_CALL_TOKENS);
        assert!(b.get("tools").is_none());
        assert!(proxy_body(&json!({}), "m", false).is_none());
    }
}
