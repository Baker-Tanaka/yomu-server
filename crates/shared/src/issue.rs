//! Issue の発行（GitHub・GitLab）。送り先は管理者が設定し、Issue は各利用者が登録した自分のアカウントで作る。

use serde::{Deserialize, Serialize};

/// GitHub の API（宛先は固定）
pub const GITHUB_API: &str = "https://api.github.com";
/// GitHub の画面の URL（表示用）
pub const GITHUB_WEB: &str = "https://github.com";
/// GitLab の既定のサーバー
pub const GITLAB_DEFAULT_URL: &str = "https://gitlab.com";
/// 登録できるトークンの長さの上限
pub const MAX_ISSUE_TOKEN_CHARS: usize = 512;
/// リポジトリのパスの長さの上限
pub const MAX_REPO_CHARS: usize = 255;
/// GitLab の URL の長さの上限
pub const MAX_GITLAB_URL_CHARS: usize = 200;

/// Issue 管理のサービス。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum IssueProvider {
    Github,
    Gitlab,
}

impl IssueProvider {
    pub const ALL: [Self; 2] = [Self::Github, Self::Gitlab];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "github" => Some(Self::Github),
            "gitlab" => Some(Self::Gitlab),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitlab => "GitLab",
        }
    }
}

/// Issue の送り先（管理者が設定する）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueTracker {
    pub provider: IssueProvider,
    /// GitHub は "owner/name"、GitLab は "group/subgroup/project"
    pub repo: String,
    /// GitLab のサーバー（https のオリジン）。GitHub のときも、前に設定した GitLab の URL を残す
    pub gitlab_url: String,
}

impl IssueTracker {
    /// 送り先のサービスの画面の URL（オリジン）
    pub fn host_url(&self) -> &str {
        match self.provider {
            IssueProvider::Github => GITHUB_WEB,
            IssueProvider::Gitlab => &self.gitlab_url,
        }
    }

    /// リポジトリの画面の URL
    pub fn repo_url(&self) -> String {
        format!("{}/{}", self.host_url(), self.repo)
    }
}

/// `GET /api/issue-tracker` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueTrackerResponse {
    /// 未設定なら None（Issue は作れない）
    pub tracker: Option<IssueTracker>,
    /// GitLab のサーバー（未設定なら gitlab.com）。アカウントの登録先
    pub gitlab_url: String,
    /// 送り先ではなく、このサーバーの DB に保存する設定か（#80）
    #[serde(default)]
    pub store_db: bool,
}

/// 登録した自分のアカウント（トークンは返さない）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueAccount {
    pub provider: IssueProvider,
    /// 登録したサービスの URL（GitLab は登録したときのサーバー）
    pub host_url: String,
    /// サービスでのユーザー名
    pub login: String,
    pub created_at: i64,
}

/// `GET /api/issue-accounts` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueAccountsResponse {
    pub accounts: Vec<IssueAccount>,
    /// サーバーにトークンを暗号化する鍵（ISSUE_TOKEN_KEY）があるか。無ければ登録できない
    pub can_register: bool,
}

/// `PUT /api/issue-accounts` の body。サーバーがトークンでサービスに問い合わせ、ユーザー名を確かめてから保存する。
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueAccountPut {
    pub provider: IssueProvider,
    pub token: String,
}

impl std::fmt::Debug for IssueAccountPut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssueAccountPut")
            .field("provider", &self.provider)
            .field("token", &"***")
            .finish()
    }
}

/// リポジトリのパスを確かめて整える（前後の空白と "/" を落とす）。
/// GitHub は "owner/name" の 2 段、GitLab は 2 段以上（グループ・サブグループ・プロジェクト）。
pub fn normalize_repo(provider: IssueProvider, repo: &str) -> Result<String, String> {
    let repo = repo.trim().trim_matches('/');
    if repo.is_empty() {
        return Err("リポジトリを入れてください（例: owner/name）".into());
    }
    if repo.chars().count() > MAX_REPO_CHARS {
        return Err("リポジトリのパスが長すぎます".into());
    }
    let parts: Vec<&str> = repo.split('/').collect();
    let depth_ok = match provider {
        IssueProvider::Github => parts.len() == 2,
        IssueProvider::Gitlab => parts.len() >= 2,
    };
    if !depth_ok {
        return Err(match provider {
            IssueProvider::Github => "GitHub のリポジトリは owner/name の形で入れてください".into(),
            IssueProvider::Gitlab => {
                "GitLab のプロジェクトは group/project（サブグループも可）の形で入れてください"
                    .into()
            }
        });
    }
    let segment_ok = |p: &&str| {
        !p.is_empty()
            && !p.starts_with('.')
            && *p != "-"
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !parts.iter().all(segment_ok) {
        return Err("リポジトリのパスに使えない文字があります（英数字と - _ . だけ）".into());
    }
    if repo.ends_with(".git") {
        return Err("リポジトリのパスの末尾の .git は外してください".into());
    }
    Ok(repo.to_string())
}

/// GitLab のサーバーの URL を確かめて、オリジン（https://host[:port]）にする。
/// トークンを送る先なので、https で、利用者名・パス・クエリの無いものだけ。ループバック・内部向けのアドレスは断る。
pub fn normalize_gitlab_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim().trim_end_matches('/');
    if raw.is_empty() {
        return Ok(GITLAB_DEFAULT_URL.into());
    }
    if raw.chars().count() > MAX_GITLAB_URL_CHARS {
        return Err("GitLab の URL が長すぎます".into());
    }
    let rest = raw
        .strip_prefix("https://")
        .ok_or("GitLab の URL は https:// で始めてください")?;
    if rest.contains(['/', '?', '#', '@', '\\']) {
        return Err(
            "GitLab の URL はサーバーのアドレスだけを入れてください（例: https://gitlab.example.com）"
                .into(),
        );
    }
    let host = host_of(rest).to_ascii_lowercase();
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
        && host.contains('.')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-']);
    if !host_ok || is_internal_host(&host) {
        return Err("GitLab のサーバーとして使えないアドレスです".into());
    }
    Ok(format!("https://{}", rest.to_ascii_lowercase()))
}

/// "host" か "host:port" のホスト部分。
fn host_of(authority: &str) -> &str {
    match authority.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => authority,
    }
}

/// 名前で書いたサーバーとして使えないものか。
/// - IP をそのまま書いたもの（`127.1`・`0x7f.0.0.1`・`2130706433.0` のような書き方も。最後のラベルが数字か 0x… なら IP とみなす。
///   本物のトップレベルドメインは数字にならない）
/// - localhost・.local・.internal・tailnet の名前（.ts.net）
///
/// 名前を引いた先が内部のアドレスかは、つなぐときにサーバーが確かめる（[`is_internal_ip`]）。
fn is_internal_host(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or(host);
    let ip_like = last.chars().all(|c| c.is_ascii_digit()) || last.starts_with("0x");
    ip_like
        || host == "localhost"
        || [".localhost", ".local", ".internal", ".ts.net", ".home.arpa"]
            .iter()
            .any(|s| host.ends_with(s))
}

/// 外（インターネット）のサーバーとしてつないではいけないアドレスか（ループバック・内部向け・リンクローカル・
/// CGNAT（tailnet）・文書用・マルチキャストなど）。トークンを送る前に、名前を引いた結果をこれで確かめる。
pub fn is_internal_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && (18..20).contains(&b))
                || (a == 192 && b == 0 && c == 0)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_internal_ip(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || (first == 0x2001 && v6.segments()[1] == 0x0db8)
                || (first == 0x0064 && v6.segments()[1] == 0xff9b)
        }
    }
}

/// 登録するトークンの形を確かめる（空白・制御文字の無い ASCII）。
pub fn validate_token(token: &str) -> Result<&str, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("トークンを入れてください".into());
    }
    if token.len() > MAX_ISSUE_TOKEN_CHARS || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("トークンの形が正しくありません".into());
    }
    Ok(token)
}

/// 作るトークンの名前（GitHub は 40 文字まで）と説明、有効期限（日）
const TOKEN_NAME: &str = "paper-reader";
const TOKEN_DESCRIPTION: &str = "論文リーダーから不具合・要望の Issue を作る";
const TOKEN_EXPIRES_DAYS: u32 = 90;

/// URL の引数の値にする（英数字と - . _ ~ 以外は %XX）。
pub fn encode_query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// トークンを作るページの URL。必要な権限・名前・説明をあらかじめ埋めておく。
/// - GitHub: fine-grained token。Issues の書き込みだけ。送り先が GitHub なら、そのリポジトリの持ち主を選んでおく
/// - GitLab: 設定したサーバーの personal access token。api スコープ
pub fn token_create_url(
    provider: IssueProvider,
    gitlab_url: &str,
    tracker: Option<&IssueTracker>,
) -> String {
    let name = encode_query_value(TOKEN_NAME);
    let description = encode_query_value(TOKEN_DESCRIPTION);
    match provider {
        IssueProvider::Github => {
            let mut url = format!(
                "{GITHUB_WEB}/settings/personal-access-tokens/new?name={name}&description={description}\
                 &expires_in={TOKEN_EXPIRES_DAYS}&issues=write"
            );
            if let Some(owner) = tracker
                .filter(|t| t.provider == IssueProvider::Github)
                .and_then(|t| t.repo.split('/').next())
                .filter(|o| !o.is_empty())
            {
                url.push_str(&format!("&target_name={}", encode_query_value(owner)));
            }
            url
        }
        IssueProvider::Gitlab => format!(
            "{}/-/user_settings/personal_access_tokens?name={name}&description={description}&scopes=api",
            gitlab_url.trim_end_matches('/')
        ),
    }
}

/// 報告から作った Issue（`POST /api/feedback` の応答）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueCreated {
    /// GitLab はプロジェクト内の番号（iid）
    pub number: u32,
    /// 送り先のサービスの Issue の画面
    pub url: String,
}

/// Issue の一覧で絞る状態。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum IssueStateFilter {
    #[default]
    Open,
    Closed,
}

impl IssueStateFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "未解決",
            Self::Closed => "解決済み",
        }
    }
}

/// Issue の一覧の 1 行。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueSummary {
    /// GitLab はプロジェクト内の番号（iid）
    pub number: u32,
    pub title: String,
    /// open か
    pub open: bool,
    /// Issue の画面の URL（送り先のリポジトリのものだけ）
    pub url: String,
    /// 作った人のユーザー名
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub comments: u32,
    /// 作った日時（ISO 8601。サービスの返したまま）
    #[serde(default)]
    pub created_at: String,
}

/// `GET /api/issues?state=&page=` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueListResponse {
    /// 送り先（未設定なら None で、items は空）
    pub tracker: Option<IssueTracker>,
    pub items: Vec<IssueSummary>,
    /// 次のページがあるか
    pub has_next: bool,
    /// 自分のトークンで取得したか（false なら認証なし。非公開のリポジトリは見られない）
    pub authenticated: bool,
}

/// このサーバーの DB に保存した Issue（#80）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredIssue {
    pub id: i64,
    pub title: String,
    /// Issue の本文（書いたときの状況を含む Markdown）
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// 書いた利用者の名前
    pub author: String,
    pub created_at: i64,
    /// 自分が書いたか（消せる）
    #[serde(default)]
    pub mine: bool,
}

/// `GET /api/stored-issues` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredIssuesResponse {
    pub items: Vec<StoredIssue>,
    /// DB に保存する設定か
    pub store_db: bool,
}

/// `DELETE /api/stored-issues` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredIssueQuery {
    pub id: i64,
}

/// Issue の一覧の 1 ページの件数
pub const ISSUE_PAGE_SIZE: u32 = 30;
/// Issue の一覧でたどれるページの上限
pub const MAX_ISSUE_PAGE: u32 = 100;

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker(provider: IssueProvider, repo: &str) -> IssueTracker {
        IssueTracker {
            provider,
            repo: repo.into(),
            gitlab_url: "https://gitlab.example.com".into(),
        }
    }

    #[test]
    fn github_token_page_is_prefilled_for_the_tracker_owner() {
        let t = tracker(IssueProvider::Github, "Baker-Tanaka/yomu-server");
        let url = token_create_url(IssueProvider::Github, GITLAB_DEFAULT_URL, Some(&t));
        assert!(
            url.starts_with("https://github.com/settings/personal-access-tokens/new?"),
            "{url}"
        );
        assert!(url.contains("name=paper-reader"), "{url}");
        assert!(url.contains("&issues=write"), "{url}");
        assert!(url.contains("&expires_in=90"), "{url}");
        assert!(url.contains("&target_name=Baker-Tanaka"), "{url}");
        // 説明は URL に使える形にする（日本語・空白をそのまま入れない）
        assert!(url.is_ascii() && !url.contains(' '), "{url}");
    }

    #[test]
    fn github_token_page_without_tracker_has_no_owner() {
        let url = token_create_url(IssueProvider::Github, GITLAB_DEFAULT_URL, None);
        assert!(!url.contains("target_name"), "{url}");
        // 送り先が GitLab のときも、GitHub の持ち主は入れない
        let t = tracker(IssueProvider::Gitlab, "group/proj");
        let url = token_create_url(IssueProvider::Github, GITLAB_DEFAULT_URL, Some(&t));
        assert!(!url.contains("target_name"), "{url}");
    }

    #[test]
    fn gitlab_token_page_uses_the_configured_server() {
        let url = token_create_url(IssueProvider::Gitlab, "https://gitlab.example.com", None);
        assert!(
            url.starts_with(
                "https://gitlab.example.com/-/user_settings/personal_access_tokens?name=paper-reader&"
            ),
            "{url}"
        );
        assert!(url.ends_with("&scopes=api"), "{url}");
        assert!(url.is_ascii() && !url.contains(' '), "{url}");
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode_query_value("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(encode_query_value("paper-reader_1.0~"), "paper-reader_1.0~");
    }

    #[test]
    fn repo_paths() {
        let gh = IssueProvider::Github;
        let gl = IssueProvider::Gitlab;
        assert_eq!(normalize_repo(gh, " /owner/name/ ").unwrap(), "owner/name");
        assert!(normalize_repo(gh, "owner").is_err());
        assert!(normalize_repo(gh, "a/b/c").is_err());
        assert_eq!(
            normalize_repo(gl, "group/sub/proj").unwrap(),
            "group/sub/proj"
        );
        for bad in [
            "", "a//b", "a/..", "a/b?x", "a/b c", "a/.git", "../b", "a/b.git", "g/-/p",
        ] {
            assert!(normalize_repo(gl, bad).is_err(), "{bad}");
        }
        assert!(normalize_repo(gl, &format!("a/{}", "b".repeat(300))).is_err());
    }

    #[test]
    fn gitlab_urls() {
        assert_eq!(normalize_gitlab_url("").unwrap(), GITLAB_DEFAULT_URL);
        assert_eq!(
            normalize_gitlab_url(" https://GitLab.Example.com/ ").unwrap(),
            "https://gitlab.example.com"
        );
        assert_eq!(
            normalize_gitlab_url("https://git.example.com:8443").unwrap(),
            "https://git.example.com:8443"
        );
        for bad in [
            "http://gitlab.com",
            "gitlab.com",
            "https://gitlab.com/api",
            "https://user@gitlab.com",
            "https://gitlab.com?x=1",
            "https://localhost",
            "https://127.0.0.1",
            "https://10.0.0.5",
            "https://192.168.1.2:443",
            "https://100.100.1.1",
            "https://nas.local",
            "https://intranet",
            "https://-bad.com",
            // IP の別の書き方
            "https://127.1",
            "https://0x7f.0.0.1",
            "https://0177.0.0.1",
            "https://2130706433.0",
            "https://8.8.8.8",
            "https://[::1]",
            // 内部の名前
            "https://mac.tail1234.ts.net",
            "https://git.corp.internal",
        ] {
            assert!(normalize_gitlab_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn internal_ips() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.0.1",
            "169.254.169.254",
            "100.100.100.100",
            "0.0.0.0",
            "198.18.0.1",
            "192.0.0.8",
            "192.0.2.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
        ] {
            assert!(is_internal_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["140.82.112.6", "172.65.251.78", "2606:4700::1"] {
            assert!(!is_internal_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn tokens() {
        assert_eq!(validate_token(" ghp_abc ").unwrap(), "ghp_abc");
        assert!(validate_token("").is_err());
        assert!(validate_token("a b").is_err());
        assert!(validate_token("トークン").is_err());
        assert!(validate_token(&"x".repeat(MAX_ISSUE_TOKEN_CHARS + 1)).is_err());
    }

    #[test]
    fn token_is_hidden_in_debug() {
        let put = IssueAccountPut {
            provider: IssueProvider::Github,
            token: "ghp_secret".into(),
        };
        assert!(!format!("{put:?}").contains("ghp_secret"));
    }

    #[test]
    fn tracker_urls() {
        let t = IssueTracker {
            provider: IssueProvider::Gitlab,
            repo: "g/p".into(),
            gitlab_url: "https://gitlab.example.com".into(),
        };
        assert_eq!(t.repo_url(), "https://gitlab.example.com/g/p");
        let gh = IssueTracker {
            provider: IssueProvider::Github,
            ..t
        };
        assert_eq!(gh.repo_url(), "https://github.com/g/p");
        assert_eq!(
            serde_json::to_string(&IssueProvider::Gitlab).unwrap(),
            "\"gitlab\""
        );
    }
}
