//! アカウント（ログイン・利用者の管理）の API の型。

use serde::{Deserialize, Serialize};

/// 利用者名の最大の長さ（文字数）
pub const MAX_USER_NAME_CHARS: usize = 32;
/// パスワードの最小の長さ（文字数）
pub const MIN_PASSWORD_CHARS: usize = 8;
/// パスワードの最大の長さ（文字数）
pub const MAX_PASSWORD_CHARS: usize = 128;

/// ログインしている利用者。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: i64,
    pub name: String,
    /// 管理者か（利用者の管理・アプリから実装・フィードバックの送信ができる）
    pub admin: bool,
}

/// `GET /api/auth/me`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    /// ログインしていなければ `None`
    pub user: Option<UserInfo>,
    /// まだ利用者が 1 人もいない（最初の管理者を作る画面を出す）
    #[serde(default)]
    pub setup_required: bool,
}

/// `POST /api/auth/login` と `POST /api/auth/setup`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginRequest {
    pub name: String,
    pub password: String,
}

/// `POST /api/auth/password` — 自分のパスワードを変える
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current: String,
    pub new: String,
}

/// 利用者の一覧の 1 件（管理者だけが見る）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserListItem {
    pub id: i64,
    pub name: String,
    pub admin: bool,
    pub created_at: i64,
}

/// `GET /api/users`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserListResponse {
    pub users: Vec<UserListItem>,
    /// アカウントを作る前から貯まっていて、まだ誰にも引き継いでいないデータがあるか
    #[serde(default)]
    pub legacy_data: bool,
}

/// `POST /api/users` — 利用者を追加する
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewUserRequest {
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub admin: bool,
    /// アカウントを作る前のデータ（単語帳・付箋など）をこの利用者に引き継ぐ
    #[serde(default)]
    pub inherit_legacy: bool,
}

/// `POST /api/users/{id}` — パスワードの再設定・権限の変更（指定したものだけ変える）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateUserRequest {
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub admin: Option<bool>,
}

/// 利用者名として使えるか（英数字と `._-`、1〜32 文字）。使えなければ理由を返す。
pub fn validate_user_name(name: &str) -> Result<(), String> {
    let n = name.chars().count();
    if n == 0 {
        return Err("利用者名を入れてください".into());
    }
    if n > MAX_USER_NAME_CHARS {
        return Err(format!(
            "利用者名は {MAX_USER_NAME_CHARS} 文字までにしてください"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err("利用者名は半角の英数字と . _ - だけで書いてください".into());
    }
    Ok(())
}

/// パスワードとして使えるか。使えなければ理由を返す。
pub fn validate_password(password: &str) -> Result<(), String> {
    let n = password.chars().count();
    if n < MIN_PASSWORD_CHARS {
        return Err(format!(
            "パスワードは {MIN_PASSWORD_CHARS} 文字以上にしてください"
        ));
    }
    if n > MAX_PASSWORD_CHARS {
        return Err(format!(
            "パスワードは {MAX_PASSWORD_CHARS} 文字までにしてください"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(validate_user_name("tanaka").is_ok());
        assert!(validate_user_name("a.b_c-1").is_ok());
        assert!(validate_user_name("").is_err());
        assert!(validate_user_name("田中").is_err());
        assert!(validate_user_name("a b").is_err());
        assert!(validate_user_name(&"a".repeat(33)).is_err());
    }

    #[test]
    fn passwords() {
        assert!(validate_password("12345678").is_ok());
        assert!(validate_password("1234567").is_err());
        assert!(validate_password(&"x".repeat(129)).is_err());
        assert!(validate_password("パスワードです。長め").is_ok());
    }
}
