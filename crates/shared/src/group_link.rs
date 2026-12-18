//! 共有グループのリンク集（#107）: Teams のチーム・共有フォルダ・資料の置き場などのリンクを、グループのメンバーで登録して見る。
//!
//! - http・https はブラウザーの新しいタブで開く。共有フォルダ（`\\server\share`・`smb://`・`file://`）と Teams のアプリのリンク
//!   （`msteams:`）は、ブラウザーから開けないことが多いのでコピーだけにする
//! - それ以外（`javascript:`・`data:` など）は登録させない

use serde::{Deserialize, Serialize};

/// 1 つのグループのリンクの数の上限
pub const MAX_GROUP_LINKS: usize = 100;
/// 名前の長さの上限
pub const MAX_LINK_TITLE_CHARS: usize = 60;
/// URL の長さの上限
pub const MAX_LINK_URL_CHARS: usize = 2_000;
/// ひとことの長さの上限
pub const MAX_LINK_NOTE_CHARS: usize = 200;

/// リンク 1 つ。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupLink {
    pub id: i64,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub note: String,
    /// 登録した人の名前
    pub added_by: String,
    /// 見ている人が消せるか（登録した本人・グループの管理者・Web アプリのアドミン）
    pub can_delete: bool,
    pub created_at: i64,
}

/// `GET /api/groups/{id}/links` の応答（新しい順）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupLinksResponse {
    pub links: Vec<GroupLink>,
}

/// `POST /api/groups/{id}/links` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupLinkPut {
    #[serde(default)]
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub note: String,
}

/// リンクの開き方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkOpen {
    /// ブラウザーの新しいタブで開く（http・https）
    Browser,
    /// コピーだけ（共有フォルダ・Teams のアプリのリンク）
    CopyOnly,
}

/// リンクの種類を表す絵文字と名前（一覧の見出し）。
pub fn link_kind(url: &str) -> (&'static str, &'static str) {
    let u = url.to_lowercase();
    if u.starts_with("msteams:")
        || u.contains("teams.microsoft.com")
        || u.contains("teams.live.com")
    {
        ("💬", "Teams")
    } else if u.starts_with("\\\\") || u.starts_with("smb://") || u.starts_with("file://") {
        ("📁", "共有フォルダ")
    } else if u.contains("sharepoint.com")
        || u.contains("onedrive.live.com")
        || u.contains("drive.google.com")
        || u.contains("box.com")
        || u.contains("dropbox.com")
    {
        ("☁", "クラウドのフォルダ")
    } else {
        ("🌐", "Web")
    }
}

/// 開き方（登録できる URL だけを渡すこと）。
pub fn link_open(url: &str) -> LinkOpen {
    let u = url.to_lowercase();
    if u.starts_with("https://") || u.starts_with("http://") {
        LinkOpen::Browser
    } else {
        LinkOpen::CopyOnly
    }
}

/// 登録できる URL か（http・https・smb・file・msteams・UNC パス）。
fn allowed_url(url: &str) -> bool {
    let u = url.to_lowercase();
    let with_rest = |prefix: &str| u.starts_with(prefix) && u.len() > prefix.len();
    with_rest("https://")
        || with_rest("http://")
        || with_rest("smb://")
        || with_rest("file://")
        || with_rest("msteams:")
        || (u.starts_with("\\\\") && u.len() > 3 && !u[2..].starts_with('\\'))
}

/// 登録する前に確かめて整える。名前を書かなければ URL から作る。
pub fn normalize_link(put: &GroupLinkPut) -> Result<GroupLinkPut, String> {
    let url = put.url.trim().to_string();
    if url.is_empty() {
        return Err("URL か共有フォルダの場所を入れてください".into());
    }
    if url.chars().count() > MAX_LINK_URL_CHARS {
        return Err(format!("URL は {MAX_LINK_URL_CHARS} 文字までです"));
    }
    if url.chars().any(|c| c.is_control()) || !allowed_url(&url) {
        return Err(
            "登録できるのは https・http の URL、共有フォルダ（\\\\server\\share・smb://・file://）、Teams（msteams:）です"
                .into(),
        );
    }
    if put.title.chars().any(char::is_control) || put.note.chars().any(char::is_control) {
        return Err("名前・ひとことに使えない文字があります".into());
    }
    let mut title = crate::normalize_whitespace(&put.title);
    if title.is_empty() {
        title = crate::tree_image::clip_title(&url, MAX_LINK_TITLE_CHARS);
    }
    if title.chars().count() > MAX_LINK_TITLE_CHARS {
        return Err(format!("名前は {MAX_LINK_TITLE_CHARS} 文字までです"));
    }
    let note = crate::normalize_whitespace(&put.note);
    if note.chars().count() > MAX_LINK_NOTE_CHARS {
        return Err(format!("ひとことは {MAX_LINK_NOTE_CHARS} 文字までです"));
    }
    Ok(GroupLinkPut { title, url, note })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(title: &str, url: &str) -> GroupLinkPut {
        GroupLinkPut {
            title: title.into(),
            url: url.into(),
            note: String::new(),
        }
    }

    #[test]
    fn web_teams_and_shared_folders_are_accepted() {
        for url in [
            "https://teams.microsoft.com/l/channel/19%3a",
            "http://intranet.example/wiki",
            "\\\\fileserver\\lab\\papers",
            "smb://fileserver/lab",
            "file:///Volumes/lab",
            "msteams://teams.microsoft.com/l/team/x",
        ] {
            assert!(normalize_link(&put("x", url)).is_ok(), "{url}");
        }
    }

    #[test]
    fn dangerous_or_empty_links_are_refused() {
        for url in [
            "",
            "javascript:alert(1)",
            "data:text/html,<b>x</b>",
            "https://",
            "\\\\\\x",
            "ftp://x",
            "https://a\nb",
        ] {
            assert!(normalize_link(&put("x", url)).is_err(), "{url:?}");
        }
        let long = format!("https://a/{}", "x".repeat(MAX_LINK_URL_CHARS));
        assert!(normalize_link(&put("x", &long)).is_err());
        assert!(normalize_link(&put(&"名".repeat(MAX_LINK_TITLE_CHARS + 1), "https://a")).is_err());
    }

    #[test]
    fn titles_are_trimmed_and_default_to_the_url() {
        let ok = normalize_link(&put(
            "  研究室の  Teams ",
            " https://teams.microsoft.com/x ",
        ))
        .unwrap();
        assert_eq!(ok.title, "研究室の Teams");
        assert_eq!(ok.url, "https://teams.microsoft.com/x");
        let ok = normalize_link(&put("", "https://example.com/a")).unwrap();
        assert_eq!(ok.title, "https://example.com/a");
    }

    #[test]
    fn only_web_links_open_in_the_browser() {
        assert_eq!(link_open("https://x"), LinkOpen::Browser);
        assert_eq!(link_open("HTTP://x"), LinkOpen::Browser);
        assert_eq!(link_open("\\\\srv\\share"), LinkOpen::CopyOnly);
        assert_eq!(link_open("msteams:/l/x"), LinkOpen::CopyOnly);
        assert_eq!(link_kind("https://teams.microsoft.com/l").1, "Teams");
        assert_eq!(link_kind("\\\\srv\\share").1, "共有フォルダ");
        assert_eq!(
            link_kind("https://x.sharepoint.com/s").1,
            "クラウドのフォルダ"
        );
        assert_eq!(link_kind("https://example.com").1, "Web");
    }
}
