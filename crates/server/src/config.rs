//! 環境変数（.env 可）から読む設定。

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// 論文の取得を許可するホストの既定（arXiv・bioRxiv・medRxiv（api.biorxiv.org で版を引く）・ChemRxiv）
pub const DEFAULT_ALLOWED_HOSTS: &str = "arxiv.org,www.arxiv.org,biorxiv.org,www.biorxiv.org,\
medrxiv.org,www.medrxiv.org,api.biorxiv.org,chemrxiv.org,www.chemrxiv.org";

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: SocketAddr,
    pub llm_base_url: String,
    pub llm_model: String,
    /// thinking を行うモデルで推論を無効にする（`reasoning_effort: "none"` を付ける）
    pub llm_disable_thinking: bool,
    pub database_url: String,
    pub static_dir: PathBuf,
    /// 実験モード（端末の LLM）用の WebLLM とモデル（scripts/fetch_webllm.py が置く。/webllm/ で配信）
    pub webllm_dir: PathBuf,
    pub allowed_hosts: Vec<String>,
    /// 文法タグのマスター
    pub grammar_tags_path: PathBuf,
    /// フィードバックを Issue にするリポジトリ（owner/name）。未設定なら送信せずに保存だけする
    pub github_repo: Option<String>,
    /// Issue を作る GitHub のトークン（Fine-grained token、そのリポジトリの Issues: Read and write だけ）
    pub github_token: Option<Secret>,
    /// 単語帳（検索回数・カタカナの読み・辞書に無い語の訳）に残す語数の上限
    pub word_store_max: i64,
    /// 知識（RAG）の埋め込みモデル（LLM_BASE_URL の /embeddings で使う）。空なら知識は使わない
    pub embed_model: String,
    /// 解説に知識を添える、類似度（コサイン）の下限
    pub embed_min_score: f32,
    /// チャットの Web 検索に使う ollama.com の API キー。未設定なら Web 検索は使わない
    pub ollama_api_key: Option<Secret>,
    /// アプリから Claude Code で Issue を実装する機能のトークン。未設定ならこの機能は使えない。tailnet の利用者と Mac 上からの要求には要らず、それ以外の端末は x-dev-token で送る
    pub dev_runner_token: Option<Secret>,
    /// Claude Code が作業する、このリポジトリの clone（launchd のジョブは ~/Desktop を読めないため専用に置く）
    pub dev_repo_dir: PathBuf,
    /// claude コマンド（PATH から探す。/opt/homebrew/bin などは足してから探す）
    pub claude_bin: String,
    /// 1 回の実行の費用の上限（API 料金換算のドル。claude --max-budget-usd）
    pub dev_max_budget_usd: f64,
    /// PDF.js（scripts/fetch_pdfjs.py が置く。/pdfjs/ で配信）
    pub pdfjs_dir: PathBuf,
    /// アップロードできる PDF 1 つの上限（バイト）
    pub pdf_max_bytes: u64,
    /// 保存する PDF の合計の上限（バイト。全員の合計）
    pub pdf_store_max_bytes: u64,
    /// 全分野の論文検索（OpenAlex: api.openalex.org）を使うか。外への通信を増やしたくなければ false
    pub openalex_search: bool,
}

/// ログなどに出してはいけない値。Debug では伏せ字になる。
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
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
            llm_base_url: get("LLM_BASE_URL", "http://127.0.0.1:11434/v1"),
            llm_model: get("LLM_MODEL", "gemma4:e4b-it-qat"),
            llm_disable_thinking: parse_bool(&get("LLM_DISABLE_THINKING", "true")),
            database_url: get("DATABASE_URL", "sqlite://data/app.db"),
            static_dir: get("STATIC_DIR", "crates/web/dist").into(),
            webllm_dir: get("WEBLLM_DIR", "data/webllm").into(),
            allowed_hosts: parse_hosts(&get("ALLOWED_HOSTS", DEFAULT_ALLOWED_HOSTS)),
            grammar_tags_path: get("GRAMMAR_TAGS_PATH", "data/grammar_tags.yaml").into(),
            github_repo: parse_repo(&get("GITHUB_REPO", ""))?,
            github_token: secret(&get("GITHUB_TOKEN", "")),
            word_store_max: parse_word_store_max(&get("WORD_STORE_MAX", "20000"))?,
            embed_model: get("EMBED_MODEL", "embeddinggemma").trim().to_string(),
            embed_min_score: parse_min_score(&get("EMBED_MIN_SCORE", "0.33"))?,
            ollama_api_key: secret(&get("OLLAMA_API_KEY", "")),
            dev_runner_token: secret(&get("DEV_RUNNER_TOKEN", "")),
            dev_repo_dir: get("DEV_REPO_DIR", "data/dev-repo").into(),
            claude_bin: get("CLAUDE_BIN", "claude"),
            dev_max_budget_usd: parse_budget(&get("DEV_MAX_BUDGET_USD", "20"))?,
            pdfjs_dir: get("PDFJS_DIR", "data/pdfjs").into(),
            pdf_max_bytes: parse_mb("PDF_MAX_MB", &get("PDF_MAX_MB", "50"), 1..=500)?,
            pdf_store_max_bytes: parse_mb(
                "PDF_STORE_MAX_MB",
                &get("PDF_STORE_MAX_MB", "2048"),
                10..=1_000_000,
            )?,
            openalex_search: parse_bool(&get("OPENALEX_SEARCH", "true")),
        })
    }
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

/// 1 回の実行の費用の上限（0.5 〜 500 ドル）。
fn parse_budget(s: &str) -> Result<f64> {
    let v: f64 = s
        .trim()
        .parse()
        .with_context(|| format!("DEV_MAX_BUDGET_USD はドルの数で指定してください: {s}"))?;
    anyhow::ensure!(
        (0.5..=500.0).contains(&v),
        "DEV_MAX_BUDGET_USD は 0.5 〜 500 の範囲で指定してください: {v}"
    );
    Ok(v)
}

/// `owner/name` の形か確かめる（空なら未設定）。
fn parse_repo(s: &str) -> Result<Option<String>> {
    let s = s.trim().trim_end_matches(".git");
    if s.is_empty() {
        return Ok(None);
    }
    let ok_part = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    match s.split_once('/') {
        Some((owner, name)) if ok_part(owner) && ok_part(name) => Ok(Some(s.to_string())),
        _ => anyhow::bail!(
            "GITHUB_REPO は owner/name の形で指定してください（例: octocat/hello）: {s}"
        ),
    }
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
    fn budget() {
        assert_eq!(super::parse_budget(" 20 ").unwrap(), 20.0);
        for bad in ["", "x", "0", "1000"] {
            assert!(super::parse_budget(bad).is_err(), "{bad}");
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
    fn repo() {
        assert_eq!(super::parse_repo("").unwrap(), None);
        assert_eq!(
            super::parse_repo(" Baker-Tanaka/yomu-server.git ")
                .unwrap()
                .as_deref(),
            Some("Baker-Tanaka/yomu-server")
        );
        for bad in [
            "noslash",
            "a/b/c",
            "a/..",
            "a /b",
            "https://github.com/a/b",
            "a/b?x",
        ] {
            assert!(super::parse_repo(bad).is_err(), "{bad}");
        }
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
    }
}
