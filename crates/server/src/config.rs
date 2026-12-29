//! 環境変数（.env 可）から読む設定。

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// 論文の取得を許可するホストの既定（arXiv・bioRxiv・medRxiv（api.biorxiv.org で版を引く）・ChemRxiv）
pub const DEFAULT_ALLOWED_HOSTS: &str = "arxiv.org,www.arxiv.org,biorxiv.org,www.biorxiv.org,\
medrxiv.org,www.medrxiv.org,api.biorxiv.org,chemrxiv.org,www.chemrxiv.org";

/// 削除した Issue 自動実装（アプリから Claude Code を動かす機能）の設定。残っていても使わない
const LEGACY_DEV_KEYS: &[&str] = &[
    "DEV_RUNNER_ENABLED",
    "DEV_RUNNER_TOKEN",
    "DEV_REPO_DIR",
    "CLAUDE_BIN",
    "DEV_MAX_BUDGET_USD",
    "GITHUB_REPO",
    "GITHUB_TOKEN",
];

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: SocketAddr,
    /// 受け付ける Host（DNS リバインディング対策）。`*.example.com` はそのサブドメイン、`*` はすべて。ほかの Host は 421
    pub server_hostnames: Vec<String>,
    pub llm_base_url: String,
    pub llm_model: String,
    /// 図・表の画像を読ませるモデル（VISION_MODEL。未設定なら LLM_MODEL）
    pub vision_model: String,
    /// thinking を行うモデルで推論を無効にする（`reasoning_effort: "none"` を付ける）
    pub llm_disable_thinking: bool,
    pub database_url: String,
    pub static_dir: PathBuf,
    /// 実験モード（端末の LLM）用の WebLLM とモデル（scripts/fetch_webllm.py が置く。/webllm/ で配信）
    pub webllm_dir: PathBuf,
    pub allowed_hosts: Vec<String>,
    /// 文法タグのマスター
    pub grammar_tags_path: PathBuf,
    /// 不具合・要望（フィードバック）をサーバーの DB に保存する機能。false なら /api/feedback* は 404
    pub feedback_enabled: bool,
    /// 単語帳（検索回数・カタカナの読み・辞書に無い語の訳）に残す語数の上限
    pub word_store_max: i64,
    /// 知識（RAG）の埋め込みモデル（LLM_BASE_URL の /embeddings で使う）。空なら知識は使わない
    pub embed_model: String,
    /// 解説に知識を添える、類似度（コサイン）の下限
    pub embed_min_score: f32,
    /// チャットの Web 検索に使う ollama.com の API キー。未設定なら Web 検索は使わない
    pub ollama_api_key: Option<Secret>,
    /// 利用者が登録した GitHub・GitLab のトークンを DB に暗号化して置くための鍵（32 バイトの 16 進）。未設定なら登録できない
    pub issue_token_key: Option<Secret>,
    /// 以前の Issue 自動実装の設定（DEV_RUNNER_ENABLED など）が残っているか（起動時に知らせるだけ）
    pub legacy_dev_settings: Vec<String>,
    /// アップロードできる PDF 1 つの上限（バイト）
    pub pdf_max_bytes: u64,
    /// 保存する PDF の合計の上限（バイト。全員の合計）
    pub pdf_store_max_bytes: u64,
    /// 全分野の論文検索（OpenAlex: api.openalex.org）を使うか。外への通信を増やしたくなければ false
    pub openalex_search: bool,
    /// J-STAGE の検索（営利目的で使うなら JST への申請が要る。既定は使わない）
    pub jstage_search: bool,
    /// CiNii Research の検索のアプリケーション ID（未設定なら使わない）
    pub cinii_appid: Option<Secret>,
    /// 組版を保った PDF の翻訳に使う BabelDOC のコマンドの場所（未設定なら使わない）
    pub babeldoc_bin: Option<PathBuf>,
    /// Copilot CLI（空なら使わない。#127）
    pub copilot_bin: Option<PathBuf>,
    /// Unpaywall（無料で読める版を探す）に名乗るメールアドレス（未設定なら使わない）
    pub unpaywall_email: Option<String>,
    /// バックアップ（#103）の置き場所
    pub backup_dir: PathBuf,
}

/// ログなどに出してはいけない値。Debug では伏せ字になる。
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: String) -> Self {
        Self(s)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let get = |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.into());
        Ok(Self {
            bind_addr: get("BIND_ADDR", "127.0.0.1:8080")
                .parse()
                .context("BIND_ADDR を解釈できません")?,
            server_hostnames: {
                let v = crate::request_guard::parse_hostnames(&get(
                    "SERVER_HOSTNAMES",
                    crate::request_guard::DEFAULT_SERVER_HOSTNAMES,
                ));
                anyhow::ensure!(
                    !v.is_empty(),
                    "SERVER_HOSTNAMES が空です（例: localhost,127.0.0.1,[::1],*.ts.net）"
                );
                v
            },
            llm_base_url: get("LLM_BASE_URL", "http://127.0.0.1:11434/v1"),
            llm_model: get("LLM_MODEL", "gemma4:e4b-it-qat"),
            vision_model: Some(get("VISION_MODEL", "").trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| get("LLM_MODEL", "gemma4:e4b-it-qat")),
            llm_disable_thinking: parse_bool(&get("LLM_DISABLE_THINKING", "true")),
            database_url: get("DATABASE_URL", "sqlite://data/app.db"),
            static_dir: get("STATIC_DIR", "crates/web/dist").into(),
            webllm_dir: get("WEBLLM_DIR", "data/webllm").into(),
            allowed_hosts: parse_hosts(&get("ALLOWED_HOSTS", DEFAULT_ALLOWED_HOSTS)),
            grammar_tags_path: get("GRAMMAR_TAGS_PATH", "data/grammar_tags.yaml").into(),
            feedback_enabled: parse_opt_in(&get("FEEDBACK_ENABLED", "false")),
            word_store_max: parse_word_store_max(&get("WORD_STORE_MAX", "20000"))?,
            embed_model: get("EMBED_MODEL", "embeddinggemma").trim().to_string(),
            embed_min_score: parse_min_score(&get("EMBED_MIN_SCORE", "0.33"))?,
            ollama_api_key: secret(&get("OLLAMA_API_KEY", "")),
            issue_token_key: secret(&get("ISSUE_TOKEN_KEY", "")),
            legacy_dev_settings: LEGACY_DEV_KEYS
                .iter()
                .filter(|k| std::env::var_os(k).is_some())
                .map(|k| (*k).to_string())
                .collect(),
            pdf_max_bytes: parse_mb("PDF_MAX_MB", &get("PDF_MAX_MB", "50"), 1..=500)?,
            pdf_store_max_bytes: parse_mb(
                "PDF_STORE_MAX_MB",
                &get("PDF_STORE_MAX_MB", "2048"),
                10..=1_000_000,
            )?,
            openalex_search: parse_bool(&get("OPENALEX_SEARCH", "true")),
            jstage_search: parse_opt_in(&get("JSTAGE_SEARCH", "false")),
            cinii_appid: secret(&get("CINII_APPID", "")),
            babeldoc_bin: Some(get("BABELDOC_BIN", "").trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            copilot_bin: Some(get("COPILOT_BIN", "").trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            unpaywall_email: Some(get("UNPAYWALL_EMAIL", "").trim().to_string())
                .filter(|s| s.contains('@')),
            backup_dir: crate::backup::backup_dir(
                &get("DATABASE_URL", "sqlite://data/app.db"),
                Some(&get("BACKUP_DIR", "")),
            ),
        })
    }
}

impl Config {
    /// 起動時に知らせる、もう使わない設定。
    pub fn legacy_warnings(&self) -> Vec<String> {
        legacy_warning(&self.legacy_dev_settings)
            .into_iter()
            .collect()
    }
}

fn legacy_warning(keys: &[String]) -> Option<String> {
    (!keys.is_empty()).then(|| {
        format!(
            "{} はもう使いません（アプリから Claude Code で Issue を実装する機能は削除しました）。\
             Issue の送り先はWebアプリのアドミンが ⚙ で、各自のアカウントは設定の「不具合・要望」で登録します。.env から消してください",
            keys.join("・")
        )
    })
}

/// MB 単位の大きさ（範囲内の整数）をバイトにする。
fn parse_mb(key: &str, s: &str, range: std::ops::RangeInclusive<u64>) -> Result<u64> {
    let n: u64 = s
        .trim()
        .parse()
        .with_context(|| format!("{key} は MB の数（整数）で指定してください: {s}"))?;
    anyhow::ensure!(
        range.contains(&n),
        "{key} は {} 〜 {} の範囲で指定してください: {n}",
        range.start(),
        range.end()
    );
    Ok(n * 1024 * 1024)
}

/// 空なら未設定。
fn secret(s: &str) -> Option<Secret> {
    Some(s.trim())
        .filter(|t| !t.is_empty())
        .map(|t| Secret(t.into()))
}

/// 単語帳の上限（100 〜 1,000,000 語）。
fn parse_word_store_max(s: &str) -> Result<i64> {
    let n: i64 = s
        .trim()
        .parse()
        .with_context(|| format!("WORD_STORE_MAX は語数（整数）で指定してください: {s}"))?;
    anyhow::ensure!(
        (100..=1_000_000).contains(&n),
        "WORD_STORE_MAX は 100 〜 1000000 の範囲で指定してください: {n}"
    );
    Ok(n)
}

/// 類似度の下限（0 〜 1）。
fn parse_min_score(s: &str) -> Result<f32> {
    let v: f32 = s
        .trim()
        .parse()
        .with_context(|| format!("EMBED_MIN_SCORE は 0 〜 1 の数で指定してください: {s}"))?;
    anyhow::ensure!(
        (0.0..=1.0).contains(&v),
        "EMBED_MIN_SCORE は 0 〜 1 の範囲で指定してください: {v}"
    );
    Ok(v)
}

/// 既定でオフの機能を有効にするか。はっきり true・1・yes・on と書いたときだけ有効（書き間違いで有効にならない）。
fn parse_opt_in(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn parse_bool(s: &str) -> bool {
    !matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

fn parse_hosts(s: &str) -> Vec<String> {
    s.split(',')
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn warns_about_removed_dev_settings() {
        assert!(super::legacy_warning(&[]).is_none());
        let w =
            super::legacy_warning(&["GITHUB_TOKEN".into(), "DEV_RUNNER_ENABLED".into()]).unwrap();
        assert!(w.contains("GITHUB_TOKEN・DEV_RUNNER_ENABLED"));
    }

    #[test]
    fn megabytes() {
        assert_eq!(super::parse_mb("K", " 50 ", 1..=500).unwrap(), 50 << 20);
        for bad in ["", "x", "0", "501", "-1", "1.5"] {
            assert!(super::parse_mb("K", bad, 1..=500).is_err(), "{bad}");
        }
    }

    #[test]
    fn min_score() {
        assert_eq!(super::parse_min_score(" 0.4 ").unwrap(), 0.4);
        for bad in ["", "x", "-0.1", "1.5"] {
            assert!(super::parse_min_score(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hosts() {
        assert_eq!(
            super::parse_hosts(" arxiv.org, WWW.arxiv.org ,,"),
            vec!["arxiv.org", "www.arxiv.org"]
        );
    }

    #[test]
    fn secret_is_hidden() {
        let s = super::Secret("ghp_x".into());
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(s.expose(), "ghp_x");
    }

    #[test]
    fn word_store_max() {
        assert_eq!(super::parse_word_store_max(" 20000 ").unwrap(), 20_000);
        assert!(super::parse_word_store_max("10").is_err());
        assert!(super::parse_word_store_max("abc").is_err());
    }

    #[test]
    fn bools() {
        assert!(super::parse_bool("true"));
        assert!(super::parse_bool("1"));
        assert!(!super::parse_bool(" False "));
        assert!(!super::parse_bool("off"));
        assert!(super::parse_opt_in(" TRUE "));
        assert!(super::parse_opt_in("on"));
        for off in ["", "false", "0", "ture", "enabled"] {
            assert!(!super::parse_opt_in(off), "{off}");
        }
    }
}
