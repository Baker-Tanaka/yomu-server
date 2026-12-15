//! 論文を QR で別の Yomu サーバーへ運ぶ（#96）。Issue の QR（`issue_qr`、#80）と同じ運び方で、頭だけを変える。
//!
//! - 運ぶもの: 論文の ID（arXiv など、どのサーバーでも開けるもの）・題名・著者と、送る人のタグ・メモ
//! - 1 枚の QR の文字列は `YOMUP1:<ID 8 桁>:<番号>/<枚数>:<中身>`。メモが長ければ何枚かに分ける
//! - 読み取る側は [`PaperAssembler`] に読めた文字列を入れ、そろったら確かめてから [`PaperPacket`] を返す。
//!   受け取った側は、自分のマイライブラリにタグ・メモと一緒に登録するか、開くだけにするかを選ぶ

use serde::{Deserialize, Serialize};

use crate::issue_qr::{RawAssembler, ScanEvent, encode_bytes};

/// 論文の QR の文字列の頭
pub const PAPER_QR_PREFIX: &str = "YOMUP1";
/// 題名・著者の上限
pub const MAX_PAPER_TITLE_CHARS: usize = 300;
pub const MAX_PAPER_AUTHORS: usize = 20;
pub const MAX_AUTHOR_CHARS: usize = 100;

/// 運ぶ論文。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaperPacket {
    /// 論文の ID（版なし。arXiv・bioRxiv・medRxiv・ChemRxiv）
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    /// 送る人のタグ
    #[serde(default)]
    pub tags: Vec<String>,
    /// 送る人のメモ（Markdown）
    #[serde(default)]
    pub note: String,
}

/// 運ぶ論文を確かめて整える（ID・題名・著者の数と長さ・タグ・メモ）。
pub fn validate_paper_packet(p: &PaperPacket) -> Result<PaperPacket, String> {
    let id =
        openable_id(&p.id).ok_or("論文の ID が読めません（arXiv などの論文だけを運べます）")?;
    let title = crate::normalize_whitespace(&p.title);
    if title.is_empty() {
        return Err("論文の題名がありません".into());
    }
    if title.chars().count() > MAX_PAPER_TITLE_CHARS {
        return Err(format!("題名は {MAX_PAPER_TITLE_CHARS} 文字までです"));
    }
    let authors: Vec<String> = p
        .authors
        .iter()
        .map(|a| crate::normalize_whitespace(a))
        .filter(|a| !a.is_empty())
        .collect();
    if authors.len() > MAX_PAPER_AUTHORS
        || authors.iter().any(|a| a.chars().count() > MAX_AUTHOR_CHARS)
    {
        return Err(format!(
            "著者は {MAX_PAPER_AUTHORS} 人まで・1 人 {MAX_AUTHOR_CHARS} 文字までです"
        ));
    }
    let tags = crate::mylib::normalize_tags(&p.tags)?;
    let note = crate::note::normalize_note(&p.note)?;
    Ok(PaperPacket {
        id,
        title,
        authors,
        tags,
        note,
    })
}

/// このアプリで開ける論文の版なしの ID（arXiv の ID・URL か、bioRxiv などの ID）。
pub fn openable_id(input: &str) -> Option<String> {
    let input = input.trim();
    if let Some(id) = crate::library::arxiv_id_in_input(input) {
        return Some(id);
    }
    crate::is_openable_paper_id(input).then(|| input.to_string())
}

/// 論文を QR の文字列に小分けにする。
pub fn encode_paper(p: &PaperPacket, chunk_chars: usize) -> Result<Vec<String>, String> {
    let p = validate_paper_packet(p)?;
    let json = serde_json::to_vec(&p).map_err(|e| e.to_string())?;
    encode_bytes(PAPER_QR_PREFIX, &json, chunk_chars)
}

/// 読めた QR を集めて論文に組み立てる。
#[derive(Debug)]
pub struct PaperAssembler {
    raw: RawAssembler,
}

impl Default for PaperAssembler {
    fn default() -> Self {
        Self {
            raw: RawAssembler::new(PAPER_QR_PREFIX),
        }
    }
}

impl PaperAssembler {
    /// 読めた文字列を 1 つ入れる。
    pub fn push(&mut self, text: &str) -> ScanEvent<PaperPacket> {
        match self.raw.push(text) {
            ScanEvent::Complete((id, bytes)) => {
                let packet = serde_json::from_slice::<PaperPacket>(&bytes)
                    .map_err(|_| "QR の中身を読めませんでした".to_string())
                    .and_then(|p| validate_paper_packet(&p));
                match packet {
                    Ok(p) => {
                        self.raw.mark_done(id);
                        ScanEvent::Complete(p)
                    }
                    Err(e) => ScanEvent::Corrupt(e),
                }
            }
            ScanEvent::NotOurs => ScanEvent::NotOurs,
            ScanEvent::Duplicate { have, total } => ScanEvent::Duplicate { have, total },
            ScanEvent::Progress { have, total } => ScanEvent::Progress { have, total },
            ScanEvent::AlreadyImported => ScanEvent::AlreadyImported,
            ScanEvent::Corrupt(e) => ScanEvent::Corrupt(e),
        }
    }

    /// 読みかけを捨てる。
    pub fn reset_partial(&mut self) {
        self.raw.reset_partial();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue_qr::QR_CHUNK_CHARS;

    fn packet() -> PaperPacket {
        PaperPacket {
            id: "1706.03762".into(),
            title: "Attention Is All You Need".into(),
            authors: vec!["A. Vaswani".into(), "N. Shazeer".into()],
            tags: vec!["transformer".into(), "#NLP".into()],
            note: "## 要点\n- 自己注意だけで翻訳する".into(),
        }
    }

    #[test]
    fn paper_round_trips_through_qr_chunks() {
        let p = PaperPacket {
            note: "長いメモ。".repeat(200),
            ..packet()
        };
        let chunks = encode_paper(&p, QR_CHUNK_CHARS).unwrap();
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.starts_with("YOMUP1:")));
        let mut a = PaperAssembler::default();
        let mut last = ScanEvent::NotOurs;
        for c in chunks.iter().rev() {
            last = a.push(c);
        }
        let ScanEvent::Complete(got) = last else {
            panic!("{last:?}");
        };
        // タグは整えて（# を落として）運ぶ
        assert_eq!(got.tags, vec!["transformer", "NLP"]);
        assert_eq!(got.note, p.note);
        // 同じ論文の QR をもう一度読んでも取り込まない
        assert_eq!(a.push(&chunks[0]), ScanEvent::AlreadyImported);
    }

    #[test]
    fn issue_codes_are_not_papers_and_vice_versa() {
        let paper = encode_paper(&packet(), QR_CHUNK_CHARS).unwrap();
        let mut issues = crate::issue_qr::Assembler::default();
        assert_eq!(issues.push(&paper[0]), ScanEvent::NotOurs);
        let mut papers = PaperAssembler::default();
        assert_eq!(papers.push("YOMU1:0000abcd:0/1:aGk"), ScanEvent::NotOurs);
        assert_eq!(
            papers.push("https://arxiv.org/abs/1706.03762"),
            ScanEvent::NotOurs
        );
    }

    #[test]
    fn packets_are_checked() {
        assert!(validate_paper_packet(&packet()).is_ok());
        // 版つき・URL の ID は版なしの ID にそろえる
        let v = validate_paper_packet(&PaperPacket {
            id: "https://arxiv.org/abs/1706.03762v7".into(),
            ..packet()
        })
        .unwrap();
        assert_eq!(v.id, "1706.03762");
        for bad in [
            PaperPacket {
                id: "pdf-3".into(),
                ..packet()
            },
            PaperPacket {
                id: "https://example.com/x".into(),
                ..packet()
            },
            PaperPacket {
                title: " ".into(),
                ..packet()
            },
            PaperPacket {
                title: "x".repeat(MAX_PAPER_TITLE_CHARS + 1),
                ..packet()
            },
            PaperPacket {
                authors: vec!["a".into(); MAX_PAPER_AUTHORS + 1],
                ..packet()
            },
            PaperPacket {
                note: "a\u{202e}b".into(),
                ..packet()
            },
            PaperPacket {
                tags: vec!["x".repeat(100)],
                ..packet()
            },
        ] {
            assert!(validate_paper_packet(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_tampered_paper_is_corrupt() {
        let chunks = encode_paper(&packet(), QR_CHUNK_CHARS).unwrap();
        assert_eq!(chunks.len(), 1);
        let (head, data) = chunks[0].rsplit_once(':').unwrap();
        // 真ん中の 1 文字を変える（最後の文字は使わないビットだけのことがある）
        let mid = data.len() / 2;
        let swap = if &data[mid..=mid] == "A" { "B" } else { "A" };
        let forged = format!("{head}:{}{swap}{}", &data[..mid], &data[mid + 1..]);
        let mut a = PaperAssembler::default();
        assert!(matches!(a.push(&forged), ScanEvent::Corrupt(_)));
    }
}
