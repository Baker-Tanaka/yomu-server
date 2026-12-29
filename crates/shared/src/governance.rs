//! 社内で使うときの決まり: 情報の区分・共有のしかた・操作の記録の型と、その判定（画面とサーバーで同じものを使う）。

use serde::{Deserialize, Serialize};

// ───────────── 情報の区分 ─────────────

/// 論文・PDF（とそのメモ）の情報の区分。後ろほど厳しい。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Secrecy {
    /// 公開されている情報
    Public,
    /// 社内なら誰でも見てよい
    Internal,
    /// 社外秘: 選んだグループの中だけで共有できる
    Confidential,
    /// 極秘: 共有できない
    Secret,
}

impl Secrecy {
    pub const ALL: [Self; 4] = [
        Self::Public,
        Self::Internal,
        Self::Confidential,
        Self::Secret,
    ];

    /// DB に入れる数（大きいほど厳しい）
    pub fn level(self) -> i64 {
        match self {
            Self::Public => 1,
            Self::Internal => 2,
            Self::Confidential => 3,
            Self::Secret => 4,
        }
    }

    pub fn from_level(n: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.level() == n)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Public => "公開情報",
            Self::Internal => "社内",
            Self::Confidential => "社外秘",
            Self::Secret => "極秘",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Public => "共有に制限はありません",
            Self::Internal => "このサーバーにログインできる人に共有できます",
            Self::Confidential => {
                "選んだグループだけに共有できます。リンクだけの共有と Web 検索は使えません"
            }
            Self::Secret => "共有できません。Web 検索も使えません",
        }
    }
}

/// この区分のものを、この範囲で共有してよいか（だめなら理由）。
/// `listed` は一覧に並べる公開（false はリンクだけの共有）、`has_groups` は見せるグループを選んだか。
pub fn check_share(level: Option<Secrecy>, listed: bool, has_groups: bool) -> Result<(), String> {
    match level {
        Some(Secrecy::Secret) => Err("区分が「極秘」のものは共有できません".into()),
        Some(Secrecy::Confidential) if !(listed && has_groups) => {
            Err("区分が「社外秘」のものは、グループを選んで公開するときだけ共有できます".into())
        }
        _ => Ok(()),
    }
}

/// メモを共有（ログインしている全員が読める）してよいか。
pub fn check_note_share(level: Option<Secrecy>) -> Result<(), String> {
    match level {
        Some(l) if l >= Secrecy::Confidential => Err(format!(
            "区分が「{}」のもののメモは共有できません",
            l.label()
        )),
        _ => Ok(()),
    }
}

/// 社外のサービスに送る処理（Web 検索など）に使ってよいか。
pub fn check_outbound(level: Option<Secrecy>) -> Result<(), String> {
    match level {
        Some(l) if l >= Secrecy::Confidential => Err(format!(
            "区分が「{}」の文書では、社外に送る機能は使えません",
            l.label()
        )),
        _ => Ok(()),
    }
}

/// `GET /api/secrecy?key=`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecrecyQuery {
    pub key: String,
}

/// `PUT /api/secrecy` の body。`level` が無ければ区分を外す。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecrecyPut {
    pub key: String,
    pub level: Option<Secrecy>,
}

/// 区分の応答。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecrecyState {
    pub key: String,
    /// 自分が付けた区分
    pub mine: Option<Secrecy>,
    /// 効いている区分（同じ PDF を持つ人の中でいちばん厳しいもの。論文は自分のもの）
    pub effective: Option<Secrecy>,
    /// 区分を変えたことで取り消した自分の公開の数
    #[serde(default)]
    pub revoked: u64,
}

// ───────────── 共有のしかた ─────────────

/// 共有の期限（日）の上限
pub const MAX_SHARE_DAYS: i64 = 366;

/// 共有の範囲（全員・グループ）ごとの決まり。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharePolicy {
    /// 題名・ひとことだけを見せ、PDF の中身は渡さない
    #[serde(default)]
    pub meta_only: bool,
    /// PDF の共有の期限（日）の上限。0 なら決めない
    #[serde(default)]
    pub max_days: i64,
}

impl SharePolicy {
    /// 範囲の外の日数を直す。
    pub fn normalized(self) -> Self {
        Self {
            max_days: self.max_days.clamp(0, MAX_SHARE_DAYS),
            ..self
        }
    }

    /// 2 つの範囲に同時に見せるときの決まり（厳しいほう）。
    pub fn stricter(self, other: Self) -> Self {
        let max_days = match (self.max_days, other.max_days) {
            (0, d) | (d, 0) => d,
            (a, b) => a.min(b),
        };
        Self {
            meta_only: self.meta_only || other.meta_only,
            max_days,
        }
    }

    /// 公開する人が選んだ日数（None は期限なし）を、決まりに合わせる。
    pub fn days(self, wanted: Option<i64>) -> Option<i64> {
        let wanted = wanted.map(|d| d.clamp(1, MAX_SHARE_DAYS));
        match (wanted, self.max_days) {
            (w, 0) => w,
            (Some(w), max) => Some(w.min(max)),
            (None, max) => Some(max),
        }
    }
}

// ───────────── 操作の記録 ─────────────

/// 記録を残す日数の既定・範囲
pub const DEFAULT_AUDIT_DAYS: i64 = 365;
pub const MIN_AUDIT_DAYS: i64 = 30;
pub const MAX_AUDIT_DAYS: i64 = 3650;
/// 1 回に返す件数
pub const AUDIT_PAGE: usize = 100;

/// 記録する操作（DB に入れる名前と、画面の言葉）。
pub const AUDIT_ACTIONS: &[(&str, &str)] = &[
    ("login", "ログイン"),
    ("login_failed", "ログインの失敗"),
    ("logout", "ログアウト"),
    ("open", "開く"),
    ("fetch", "PDF の取得"),
    ("upload", "アップロード・取り込み"),
    ("export", "書き出し"),
    ("share", "共有"),
    ("unshare", "共有の取り消し"),
    ("edit", "変更"),
    ("delete", "削除"),
    ("external", "社外のサービスの利用"),
    ("agent", "AI エージェント"),
    ("admin", "管理者の操作"),
];

pub fn audit_label(action: &str) -> &str {
    AUDIT_ACTIONS
        .iter()
        .find(|(k, _)| *k == action)
        .map_or(action, |(_, l)| l)
}

/// API の要求が、記録する操作かどうか。`path` は `/api` より後ろ。
/// 選択した文字や解説の中身は記録しない（読み方まで見張る道具にしないため）。
pub fn audit_action(method: &str, path: &str) -> Option<&'static str> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let action = match (method, parts.as_slice()) {
        ("POST", ["auth", "login"]) => "login",
        ("POST", ["auth", "logout"]) => "logout",
        ("POST", ["auth", "password"]) => "edit",
        ("GET", ["paper"]) => "open",
        // 画面で開くたびに来る。中身の取得（ブラウザーに残っていれば来ない）とは分けて残す
        ("POST", ["pdfs", _, "open"]) => "open",
        ("GET", ["pdfs", _, "file"]) => "fetch",
        ("POST", ["pdfs"] | ["import"] | ["import", "references"] | ["doi", "import"]) => "upload",
        ("POST", ["pdfs", "shared", _]) => "upload",
        ("DELETE", ["pdfs", _] | ["lineage", _] | ["papers"]) => "delete",
        ("POST", ["papers", "delete"]) => "delete",
        ("PUT", ["shares"]) => "share",
        ("DELETE", ["shares"]) => "unshare",
        ("PUT", ["secrecy"] | ["notes"]) => "edit",
        ("POST", ["agent", ..] | ["sheaves", _, "runs"]) => "agent",
        ("PUT", ["agent", "settings"]) => "edit",
        ("PUT" | "DELETE", ["agent", "copilot"]) => "edit",
        ("PUT", ["agent", "policy"]) => "admin",
        ("DELETE", ["agent", "research", _]) => "delete",
        ("GET", ["export", ..]) => "export",
        ("GET", ["audit", "csv"]) => "export",
        ("POST", ["feedback"] | ["issues", "import"]) => "external",
        // 抄読会のコメントとリンク集は、管理ではなくふだんの書き込み
        ("POST" | "DELETE", ["groups", _, "comments" | "links", ..]) => "edit",
        ("POST" | "PUT", ["watches"] | ["watches", _]) => "edit",
        ("POST" | "PUT" | "DELETE", ["users" | "groups", ..]) => "admin",
        ("PUT", ["backup"] | ["issue-tracker"] | ["audit"] | ["share-policy"]) => "admin",
        ("POST", ["backup", "run"] | ["auth", "setup"]) => "admin",
        _ => return None,
    };
    Some(action)
}

/// 操作の記録 1 件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: i64,
    pub at: i64,
    pub user: String,
    pub action: String,
    /// 対象（論文の URL・題名・PDF の番号など）
    pub target: String,
    /// HTTP の状態（400 以上は断った・失敗した操作）
    pub status: i64,
}

/// `GET /api/audit` のクエリ。空・0 はしぼり込まない。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditQuery {
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub action: String,
    /// 対象に含まれる文字
    #[serde(default)]
    pub q: String,
    /// この番号より前（続きを読む）
    #[serde(default)]
    pub before: i64,
}

/// 記録の設定。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditSettings {
    pub keep_days: i64,
}

impl Default for AuditSettings {
    fn default() -> Self {
        Self {
            keep_days: DEFAULT_AUDIT_DAYS,
        }
    }
}

impl AuditSettings {
    pub fn normalized(self) -> Self {
        Self {
            keep_days: self.keep_days.clamp(MIN_AUDIT_DAYS, MAX_AUDIT_DAYS),
        }
    }
}

/// `GET /api/audit` の応答（新しい順）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditResponse {
    pub items: Vec<AuditEntry>,
    pub settings: AuditSettings,
    /// 続きがあるか
    pub more: bool,
}

/// CSV の 1 マス。表計算ソフトが式として実行しないよう、`= + - @` などで始まる文字の前に `'` を付ける。
pub fn csv_field(s: &str) -> String {
    let guarded = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    format!("\"{}\"", guarded.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stricter_levels_limit_sharing() {
        assert!(check_share(None, false, false).is_ok());
        assert!(check_share(Some(Secrecy::Internal), true, false).is_ok());
        assert!(check_share(Some(Secrecy::Confidential), true, true).is_ok());
        assert!(check_share(Some(Secrecy::Confidential), true, false).is_err());
        // リンクだけの共有は、受け取る人を選べない
        assert!(check_share(Some(Secrecy::Confidential), false, true).is_err());
        assert!(check_share(Some(Secrecy::Secret), true, true).is_err());
        assert!(check_note_share(Some(Secrecy::Internal)).is_ok());
        assert!(check_note_share(Some(Secrecy::Confidential)).is_err());
        assert!(check_outbound(Some(Secrecy::Secret)).is_err());
        assert!(check_outbound(None).is_ok());
    }

    #[test]
    fn levels_round_trip_and_are_ordered() {
        for s in Secrecy::ALL {
            assert_eq!(Secrecy::from_level(s.level()), Some(s));
        }
        assert_eq!(Secrecy::from_level(0), None);
        assert!(Secrecy::Secret > Secrecy::Confidential);
    }

    #[test]
    fn policy_combines_to_the_stricter_one() {
        let a = SharePolicy {
            meta_only: false,
            max_days: 30,
        };
        let b = SharePolicy {
            meta_only: true,
            max_days: 0,
        };
        assert_eq!(
            a.stricter(b),
            SharePolicy {
                meta_only: true,
                max_days: 30
            }
        );
        assert_eq!(a.days(None), Some(30));
        assert_eq!(a.days(Some(90)), Some(30));
        assert_eq!(a.days(Some(7)), Some(7));
        assert_eq!(b.days(None), None);
        assert_eq!(b.days(Some(0)), Some(1));
    }

    #[test]
    fn audits_operations_but_not_reading_details() {
        assert_eq!(audit_action("GET", "/paper"), Some("open"));
        assert_eq!(audit_action("GET", "/pdfs/3/file"), Some("fetch"));
        assert_eq!(audit_action("DELETE", "/pdfs/3"), Some("delete"));
        assert_eq!(audit_action("PUT", "/shares"), Some("share"));
        assert_eq!(audit_action("DELETE", "/groups/1/members"), Some("admin"));
        assert_eq!(audit_action("POST", "/agent/call"), Some("agent"));
        // Copilot に任せると社外に送るので、必ず残す
        assert_eq!(audit_action("POST", "/sheaves/3/runs"), Some("agent"));
        assert_eq!(audit_action("PUT", "/agent/copilot"), Some("edit"));
        assert_eq!(audit_action("DELETE", "/agent/copilot"), Some("edit"));
        assert_eq!(audit_action("GET", "/sheaves/3/runs"), None);
        assert_eq!(audit_action("PUT", "/agent/policy"), Some("admin"));
        assert_eq!(audit_action("POST", "/explain"), None);
        assert_eq!(audit_action("GET", "/history"), None);
        assert_eq!(audit_action("GET", "/groups"), None);
        // 使う名前はすべて一覧にある
        assert_eq!(audit_label("open"), "開く");
        assert_eq!(audit_label("unknown"), "unknown");
    }

    #[test]
    fn csv_quotes_and_blocks_formulas() {
        assert_eq!(csv_field("a\"b,c"), "\"a\"\"b,c\"");
        assert_eq!(csv_field("=HYPERLINK(1)"), "\"'=HYPERLINK(1)\"");
    }
}
