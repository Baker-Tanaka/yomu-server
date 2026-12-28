//! グループ（#101）: 共有の範囲。メンバーを入れたグループを作り、論文の公開や論文グラフのツリーを、選んだグループのメンバーだけに見せる。
//!
//! - 役割は 3 つ: Web アプリのアドミン（今までの「管理者」。グループを作る・消す・すべてを管理）、
//!   グループの管理者（そのグループのメンバーを入れる・外す・役割を変える・名前を変える）、グループのメンバー
//! - 共有の範囲に何も選ばなければ全員（今までどおり）

use serde::{Deserialize, Serialize};

/// 画面に出す、今までの「管理者」の呼び名（#101）。API の項目名（`admin`）は変えない
pub const WEB_ADMIN_LABEL: &str = "Webアプリのアドミン";
/// グループの管理者の呼び名
pub const GROUP_ADMIN_LABEL: &str = "グループの管理者";
/// グループの名前の長さの上限（文字数）
pub const MAX_GROUP_NAME_CHARS: usize = 30;
/// グループの数の上限
pub const MAX_GROUPS: usize = 100;
/// 1 つのグループのメンバーの数の上限
pub const MAX_GROUP_MEMBERS: usize = 200;
/// 1 回の共有で選べるグループの数の上限
pub const MAX_SHARE_GROUPS: usize = 10;

/// グループの中の役割。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GroupRole {
    Admin,
    Member,
}

impl GroupRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "admin" => Some(Self::Admin),
            "member" => Some(Self::Member),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Admin => GROUP_ADMIN_LABEL,
            Self::Member => "メンバー",
        }
    }
}

/// グループのメンバー 1 人。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupMember {
    pub user_id: i64,
    pub name: String,
    pub role: GroupRole,
    /// Web アプリのアドミンか（表示のため）
    #[serde(default)]
    pub web_admin: bool,
}

/// グループ 1 つ。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupInfo {
    pub id: i64,
    pub name: String,
    pub members: Vec<GroupMember>,
    /// 見ている人のこのグループでの役割（入っていなければ None。Web アプリのアドミンは入っていなくても見られる）
    pub my_role: Option<GroupRole>,
    /// 見ている人がメンバーを管理できるか
    pub can_manage: bool,
    /// このグループに公開するときの決まり
    #[serde(default)]
    pub policy: crate::governance::SharePolicy,
}

/// `GET /api/groups` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupsResponse {
    pub groups: Vec<GroupInfo>,
    /// 見ている人がグループを作れるか（Web アプリのアドミンだけ）
    pub can_create: bool,
    /// 全員に公開するとき・リンクだけの共有の決まり（Web アプリのアドミンが決める）
    #[serde(default)]
    pub everyone: crate::governance::SharePolicy,
}

/// `POST /api/groups` と `POST /api/groups/{id}`（名前を変える）の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupPut {
    pub name: String,
}

/// `PUT /api/groups/{id}/members` の body。入っていなければ加え、入っていれば役割を変える。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberPut {
    pub user_id: i64,
    pub role: GroupRole,
}

/// メンバーに加えられる利用者（名前だけ）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberCandidate {
    pub id: i64,
    pub name: String,
}

/// グループの名前を整える（空・長すぎ・制御文字は Err）。
pub fn normalize_group_name(s: &str) -> Result<String, String> {
    if s.chars().any(char::is_control) {
        return Err("グループの名前に使えない文字があります".into());
    }
    let name = crate::normalize_whitespace(s);
    if name.is_empty() {
        return Err("グループの名前を入れてください".into());
    }
    if name.chars().count() > MAX_GROUP_NAME_CHARS {
        return Err(format!(
            "グループの名前は {MAX_GROUP_NAME_CHARS} 文字までです"
        ));
    }
    Ok(name)
}

/// グループのメンバーを管理できるか（Web アプリのアドミンか、そのグループの管理者）。
pub fn can_manage(web_admin: bool, role: Option<GroupRole>) -> bool {
    web_admin || role == Some(GroupRole::Admin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_names_are_trimmed_and_bounded() {
        assert_eq!(
            normalize_group_name("  材料  研究\u{3000}班 ").unwrap(),
            "材料 研究 班"
        );
        assert!(normalize_group_name("  ").is_err());
        assert!(normalize_group_name("a\u{0}b").is_err());
        assert!(normalize_group_name(&"あ".repeat(MAX_GROUP_NAME_CHARS)).is_ok());
        assert!(normalize_group_name(&"あ".repeat(MAX_GROUP_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn only_web_admins_and_group_admins_manage() {
        assert!(can_manage(true, None));
        assert!(can_manage(false, Some(GroupRole::Admin)));
        assert!(!can_manage(false, Some(GroupRole::Member)));
        assert!(!can_manage(false, None));
    }

    #[test]
    fn roles_round_trip_and_have_labels() {
        for r in [GroupRole::Admin, GroupRole::Member] {
            assert_eq!(GroupRole::parse(r.as_str()), Some(r));
        }
        assert_eq!(GroupRole::parse("owner"), None);
        assert_eq!(GroupRole::Admin.label(), "グループの管理者");
        assert_eq!(WEB_ADMIN_LABEL, "Webアプリのアドミン");
        let json = serde_json::to_string(&MemberPut {
            user_id: 1,
            role: GroupRole::Admin,
        })
        .unwrap();
        assert!(json.contains("\"admin\""));
    }
}
