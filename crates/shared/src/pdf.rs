//! アップロードした PDF の API の型。

use serde::{Deserialize, Serialize};

/// PDF の題名の最大の長さ（文字数）
pub const MAX_PDF_TITLE_CHARS: usize = 200;

/// 表示中の論文が PDF のときの ID の頭（`pdf-<番号>`）
pub const PDF_PAPER_PREFIX: &str = "pdf-";

/// 1 件の PDF（中身は含まない）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfItem {
    pub id: i64,
    pub title: String,
    pub filename: String,
    /// バイト数
    pub size: i64,
    pub created_at: i64,
    #[serde(default)]
    pub last_opened_at: Option<i64>,
    /// 共有リンクのキー（中身の SHA-256 の 16 進 64 桁）。リンクを知っていて、このサーバーにログインできる人が開ける
    #[serde(default)]
    pub share_key: String,
    /// 期限つきの共有で受け取ったものの期限（UNIX 秒）。過ぎると中身を開けない
    #[serde(default)]
    pub expires_at: Option<i64>,
}

impl PdfItem {
    /// 表示中の論文の ID（履歴などに使う）
    pub fn paper_id(&self) -> String {
        format!("{PDF_PAPER_PREFIX}{}", self.id)
    }

    /// 中身を取る URL
    pub fn file_url(&self) -> String {
        format!("/api/pdfs/{}/file", self.id)
    }
}

/// `GET /api/pdfs`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfListResponse {
    /// 新しい順
    pub items: Vec<PdfItem>,
    /// 全員の PDF の合計（バイト）
    pub used_bytes: i64,
    /// 合計の上限（PDF_STORE_MAX_MB）
    pub store_max_bytes: i64,
    /// 1 つの上限（PDF_MAX_MB）
    pub file_max_bytes: i64,
}

/// `POST /api/pdfs/{id}/open` の応答（開いたことを見た論文に残し、付箋を返す）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfOpenResponse {
    #[serde(default)]
    pub bookmark: Option<crate::Bookmark>,
}

/// `POST /api/pdfs/{id}` — 題名を変える
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PdfRename {
    pub title: String,
}

/// 共有リンクのキー（SHA-256 の 16 進 64 桁、小文字）として正しいか。
pub fn is_share_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// 表示中の論文の ID が PDF なら、その番号。
pub fn pdf_id_of(paper_id: &str) -> Option<i64> {
    paper_id
        .strip_prefix(PDF_PAPER_PREFIX)
        .and_then(|n| n.parse().ok())
        .filter(|n: &i64| *n > 0)
}

/// 一覧に出す論文の出どころ（PDF なら「PDF」、ほかは「arXiv:<ID>」）。
pub fn paper_label(paper_id: &str) -> String {
    if pdf_id_of(paper_id).is_some() {
        "PDF".to_string()
    } else {
        format!("arXiv:{paper_id}")
    }
}

/// 組版を保った翻訳の様子。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LayoutJobState {
    #[default]
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayoutJob {
    pub title: String,
    pub state: LayoutJobState,
    /// LLM に問い合わせた回数（進んでいることを見せる）
    pub calls: u32,
    #[serde(default)]
    pub message: String,
}

/// `GET /api/layout-translate` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayoutStatus {
    /// サーバーで使えるか（BABELDOC_BIN）
    pub available: bool,
    pub job: Option<LayoutJob>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_pdfs_as_pdf_and_others_by_id() {
        assert_eq!(paper_label("pdf-4"), "PDF");
        assert_eq!(paper_label("2406.01152"), "arXiv:2406.01152");
        // pdf- で始まっても番号でなければ論文 ID として出す
        assert_eq!(paper_label("pdf-x"), "arXiv:pdf-x");
    }

    #[test]
    fn pdf_ids() {
        assert_eq!(pdf_id_of("pdf-12"), Some(12));
        assert_eq!(pdf_id_of("pdf-0"), None);
        assert_eq!(pdf_id_of("pdf-x"), None);
        assert_eq!(pdf_id_of("2509.19480"), None);
        let item = PdfItem {
            id: 3,
            title: "t".into(),
            filename: "t.pdf".into(),
            size: 1,
            created_at: 0,
            last_opened_at: None,
            share_key: String::new(),
            expires_at: None,
        };
        assert_eq!(item.paper_id(), "pdf-3");
        assert_eq!(pdf_id_of(&item.paper_id()), Some(3));
        assert_eq!(item.file_url(), "/api/pdfs/3/file");
    }

    #[test]
    fn share_keys() {
        assert!(is_share_key(&"0a".repeat(32)));
        assert!(!is_share_key(&"0A".repeat(32)));
        assert!(!is_share_key(&"0a".repeat(31)));
        assert!(!is_share_key(&format!("{}g", "0".repeat(63))));
        assert!(!is_share_key(""));
    }
}
