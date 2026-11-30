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

/// `POST /api/pdfs/{id}` — 題名を変える
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PdfRename {
    pub title: String,
}

/// 表示中の論文の ID が PDF なら、その番号。
pub fn pdf_id_of(paper_id: &str) -> Option<i64> {
    paper_id
        .strip_prefix(PDF_PAPER_PREFIX)
        .and_then(|n| n.parse().ok())
        .filter(|n: &i64| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        };
        assert_eq!(item.paper_id(), "pdf-3");
        assert_eq!(pdf_id_of(&item.paper_id()), Some(3));
        assert_eq!(item.file_url(), "/api/pdfs/3/file");
    }
}
