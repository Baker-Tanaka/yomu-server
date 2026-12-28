//! 共有公開（`/api/shares`）の型。利用者が公開した論文・PDF を、ほかの利用者も一覧から開ける。

use serde::{Deserialize, Serialize};

/// 公開できるものの種類。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum PublishKind {
    /// 論文（arXiv・bioRxiv・medRxiv・ChemRxiv。`ref_id` は版なしの論文 ID）
    Paper,
    /// PDF（`ref_id` は中身の SHA-256 = 共有キー）
    Pdf,
}

impl PublishKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Pdf => "pdf",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "paper" => Some(Self::Paper),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

/// 1 人が同時に公開できる数
pub const MAX_SHARES_PER_USER: i64 = 1_000;
/// ひとことの最大文字数
pub const MAX_SHARE_NOTE_CHARS: usize = 500;

/// `PUT /api/shares` の本文。同じものをもう一度公開したら、題名・ひとことを更新する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharePut {
    pub kind: PublishKind,
    pub ref_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    /// 公開する人のひとこと（なぜ読むとよいか など）
    #[serde(default)]
    pub note: String,
    /// 全員の「共有された論文」に並べる。false は共有リンクを渡した相手だけ（PDF のリンクのコピー）
    #[serde(default = "yes")]
    pub listed: bool,
    /// 見せるグループ（#101）。空なら全員（今までどおり）。公開するとき（`listed`）だけ使い、リンクのコピーでは今の範囲を変えない
    #[serde(default)]
    pub groups: Vec<i64>,
    /// 共有の期限（日。None は期限なし。範囲の決まりのほうが短ければそちら）
    #[serde(default)]
    pub days: Option<i64>,
    /// 題名とひとことだけを見せ、PDF の中身は渡さない
    #[serde(default)]
    pub meta_only: bool,
}

fn yes() -> bool {
    true
}

/// 公開されているもの 1 件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedEntry {
    pub id: i64,
    pub kind: PublishKind,
    pub ref_id: String,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub note: String,
    /// 公開した人の名前
    pub owner: String,
    /// 自分が公開したものか
    pub mine: bool,
    pub listed: bool,
    pub created_at: i64,
    /// 見せているグループの名前（空なら全員。#101）
    #[serde(default)]
    pub groups: Vec<String>,
    /// 見せているグループの番号（`groups` と同じ順。#105・#106）
    #[serde(default)]
    pub group_ids: Vec<i64>,
    /// 期限（UNIX 秒。None は期限なし）
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// 題名とひとことだけの共有（PDF の中身は渡さない）
    #[serde(default)]
    pub meta_only: bool,
    /// 開いた人の数（公開した本人とWebアプリのアドミンにだけ返す）
    #[serde(default)]
    pub viewers: Option<i64>,
}

/// `GET /api/shares` の応答（全員に公開されているもの + 自分のリンクだけの共有。新しい順）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharesResponse {
    pub items: Vec<SharedEntry>,
}

/// `PUT /api/shares` の応答。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharePutResponse {
    pub id: i64,
}

/// `DELETE /api/shares?id=`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareDeleteQuery {
    pub id: i64,
}
