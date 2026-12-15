//! 生成 AI が調べた論文の取り込み（#97）。
//!
//! - 入口は 2 つ: Claude Code などが連携トークンで `POST /api/import` に JSON を送る形と、生成 AI に作らせた
//!   JSON（か、`manifest.json` と PDF をまとめた ZIP）を画面から取り込む形
//! - どちらも同じ形（[`ImportManifest`]）。論文は arXiv などの ID でマイライブラリに、PDF は自分の PDF に入れ、タグとメモも付ける
//! - 取り込んだものには「どの AI が、どんな調べもので入れたか」（[`PaperOrigin`]）を残す。タグとは別に持ち、
//!   タグの編集では消えない
//! - 生成 AI に形を守らせるためのプロンプト（[`import_prompt`]・[`claude_code_prompt`]）は画面に出す

use serde::{Deserialize, Serialize};

/// 1 回に取り込める論文の数
pub const MAX_IMPORT_PAPERS: usize = 100;
/// AI の名前と、調べものの説明の長さの上限（文字数）
pub const MAX_AI_NAME_CHARS: usize = 40;
pub const MAX_PURPOSE_CHARS: usize = 100;
/// ZIP の中の取り込みの説明のファイル名
pub const MANIFEST_NAME: &str = "manifest.json";
/// PDF のファイル名の長さの上限
pub const MAX_PDF_NAME_CHARS: usize = 200;
/// 連携トークンの数の上限（1 人あたり）
pub const MAX_IMPORT_TOKENS: usize = 5;
/// 連携トークンの頭（見分けやすく、ログなどに紛れたときに気づけるように）
pub const IMPORT_TOKEN_PREFIX: &str = "yomu_";
/// Claude Code に渡すトークンの環境変数の名前（プロンプトにトークンそのものは書かない）
pub const TOKEN_ENV: &str = "YOMU_IMPORT_TOKEN";

/// 取り込む中身。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportManifest {
    /// 調べた AI（例: "Claude Code"、"ChatGPT"）
    pub ai: String,
    /// 何の調べものか（例: "3D プリンターの技術調査"）
    pub purpose: String,
    #[serde(default)]
    pub papers: Vec<ImportPaper>,
}

/// 取り込む論文 1 件。`id` か `pdf` のどちらかが要る（両方あれば `id`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportPaper {
    /// arXiv の ID か URL（bioRxiv などこのアプリで開ける論文の ID も可）
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// メモ（Markdown。この論文を選んだ理由・要点など）
    #[serde(default)]
    pub note: String,
    /// ZIP の中の PDF のファイル名（`id` が無い論文）
    #[serde(default)]
    pub pdf: String,
}

/// 取り込み先。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportTarget {
    /// マイライブラリの論文（版なしの ID）
    Paper(String),
    /// ZIP の中の PDF（ファイル名）
    Pdf(String),
}

/// 確かめて整えた論文 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPaper {
    pub target: ImportTarget,
    pub title: String,
    pub authors: Vec<String>,
    pub tags: Vec<String>,
    pub note: String,
}

/// 確かめて整えた取り込み。論文ごとに、取り込めるものか、取り込めない理由（題名と理由）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedManifest {
    pub ai: String,
    pub purpose: String,
    pub papers: Vec<Result<CheckedPaper, (String, String)>>,
}

/// 取り込んだ経緯（消えないタグ）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaperOrigin {
    pub ai: String,
    pub purpose: String,
    pub imported_at: i64,
}

/// `POST /api/import` の応答の 1 件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportItemResult {
    pub title: String,
    pub ok: bool,
    /// 取り込んだ先（論文の ID か `pdf:<共有キー>`）か、取り込めなかった理由
    pub message: String,
}

/// `POST /api/import` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportResult {
    pub imported: u32,
    pub items: Vec<ImportItemResult>,
}

/// 連携トークン（中身は作ったときにだけ返す）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTokenInfo {
    pub id: i64,
    pub label: String,
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: Option<i64>,
}

/// `POST /api/import-tokens` の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTokenPut {
    pub label: String,
}

/// `POST /api/import-tokens` の応答（トークンはこのときだけ見せる）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTokenCreated {
    pub info: ImportTokenInfo,
    pub token: String,
}

/// 取り込みを確かめて整える。全体がおかしければ Err、論文ごとの誤りは `papers` の中に入れる。
pub fn check_manifest(m: &ImportManifest) -> Result<CheckedManifest, String> {
    let ai = one_line(&m.ai, MAX_AI_NAME_CHARS, "AI の名前（ai）")?;
    let purpose = one_line(&m.purpose, MAX_PURPOSE_CHARS, "調べものの説明（purpose）")?;
    if m.papers.is_empty() {
        return Err("論文（papers）がありません".into());
    }
    if m.papers.len() > MAX_IMPORT_PAPERS {
        return Err(format!(
            "論文は 1 回に {MAX_IMPORT_PAPERS} 件までです（{} 件ありました）",
            m.papers.len()
        ));
    }
    Ok(CheckedManifest {
        ai,
        purpose,
        papers: m
            .papers
            .iter()
            .map(|p| check_paper(p).map_err(|e| (crate::normalize_whitespace(&p.title), e)))
            .collect(),
    })
}

/// 1 行の文字（空・長すぎ・制御文字は Err）。
fn one_line(s: &str, max: usize, what: &str) -> Result<String, String> {
    if s.chars().any(char::is_control) {
        return Err(format!("{what}に使えない文字があります"));
    }
    let s = crate::normalize_whitespace(s);
    if s.is_empty() {
        return Err(format!("{what}がありません"));
    }
    if s.chars().count() > max {
        return Err(format!("{what}は {max} 文字までです"));
    }
    Ok(s)
}

fn check_paper(p: &ImportPaper) -> Result<CheckedPaper, String> {
    let packet = crate::paper_packet::PaperPacket {
        id: String::new(),
        title: p.title.clone(),
        authors: p.authors.clone(),
        tags: p.tags.clone(),
        note: p.note.clone(),
    };
    let target = if !p.id.trim().is_empty() {
        ImportTarget::Paper(crate::paper_packet::openable_id(&p.id).ok_or_else(|| {
            format!(
                "論文の ID が読めません（{}。arXiv の ID か URL にしてください）",
                p.id.trim()
            )
        })?)
    } else if !p.pdf.trim().is_empty() {
        let name = p.pdf.trim();
        if !valid_pdf_name(name) {
            return Err(format!("PDF のファイル名が使えません（{name}）"));
        }
        ImportTarget::Pdf(name.to_string())
    } else {
        return Err("id（arXiv の ID）か pdf（ZIP の中のファイル名）が要ります".into());
    };
    // 題名・著者・タグ・メモは QR で運ぶ論文と同じ決まりで確かめる（ID は上で確かめた）
    let checked = crate::paper_packet::validate_paper_packet(&crate::paper_packet::PaperPacket {
        id: "2301.00001".into(),
        ..packet
    })?;
    Ok(CheckedPaper {
        target,
        title: checked.title,
        authors: checked.authors,
        tags: checked.tags,
        note: checked.note,
    })
}

/// ZIP の中の PDF として受け付けるファイル名か（フォルダを含まない `.pdf`）。
pub fn valid_pdf_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let stem_ok = lower.strip_suffix(".pdf").is_some_and(|s| !s.is_empty());
    stem_ok
        && name.chars().count() <= MAX_PDF_NAME_CHARS
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && !name.chars().any(char::is_control)
}

/// 生成 AI に渡すプロンプト（形を守らせる）。`ai` と `purpose` は画面で入れたもの。
pub fn import_prompt(ai: &str, purpose: &str) -> String {
    format!(
        r#"あなたは研究の調べものを手伝うアシスタントです。次のテーマについて関係する論文を調べ、結果を下の形の JSON だけで出してください。

テーマ: {purpose}

守ること:
- 出力は JSON 1 つだけ（前後に説明や ``` を付けない）。キーの名前と形を変えない
- "ai" は "{ai}"、"purpose" は "{purpose}" のまま
- 論文は arXiv にあるものを優先し、"id" に arXiv の ID（例: "2301.00001"）を入れる。実在を確かめられない論文は入れない
- arXiv に無い論文は "id" を空にし、PDF を添えるときだけ "pdf" にそのファイル名（例: "paper-1.pdf"）を入れる。
  そのときは JSON を "{MANIFEST_NAME}" という名前で保存し、PDF と一緒に 1 つの ZIP にまとめる
- "tags" は短い分類（10 個まで・1 つ 30 文字まで）、"note" はこの論文を選んだ理由と要点（日本語、Markdown 可、4,000 文字まで）
- 論文は {MAX_IMPORT_PAPERS} 件まで

{{
  "ai": "{ai}",
  "purpose": "{purpose}",
  "papers": [
    {{
      "id": "2301.00001",
      "title": "論文の題名（英語のまま）",
      "authors": ["著者 1", "著者 2"],
      "tags": ["分類 1", "分類 2"],
      "note": "選んだ理由と要点",
      "pdf": ""
    }}
  ]
}}"#
    )
}

/// Claude Code に渡すプロンプト。`origin` はこのサーバーの URL。トークンは環境変数（[`TOKEN_ENV`]）から読ませる。
pub fn claude_code_prompt(origin: &str, purpose: &str) -> String {
    let origin = origin.trim_end_matches('/');
    format!(
        r#"次のテーマについて関係する論文を調べ、見つけた論文を Yomu（論文リーダー）に登録してください。

テーマ: {purpose}

登録のしかた:
1. 論文ごとに arXiv の ID・題名・著者・短いタグ（10 個まで）・選んだ理由と要点のメモ（日本語、Markdown 可）をまとめる。
   実在を確かめられない論文は入れない
2. 次の形の JSON を papers.json に書く（"ai" は "Claude Code"、"purpose" はテーマのまま。論文は {MAX_IMPORT_PAPERS} 件まで）
   {{"ai": "Claude Code", "purpose": "{purpose}", "papers": [{{"id": "2301.00001", "title": "...", "authors": ["..."], "tags": ["..."], "note": "..."}}]}}
3. 次のコマンドで送る（トークンは環境変数 {TOKEN_ENV} にある。中身を表示したりファイルに書いたりしない）
   curl -sS -X POST "{origin}/api/import" -H "Authorization: Bearer ${TOKEN_ENV}" -H "Content-Type: application/json" --data-binary @papers.json
4. 返ってきた JSON の items で、取り込めなかった論文と理由を報告する"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(papers: Vec<ImportPaper>) -> ImportManifest {
        ImportManifest {
            ai: " Claude Code ".into(),
            purpose: "3D プリンターの技術調査".into(),
            papers,
        }
    }

    fn paper(id: &str, title: &str) -> ImportPaper {
        ImportPaper {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn manifest_is_trimmed_and_papers_are_normalized() {
        let m = manifest(vec![
            ImportPaper {
                authors: vec![" A. Author ".into(), "".into()],
                tags: vec!["#3DP".into(), "3dp".into(), "材料".into()],
                note: "要点\r\n- 速い".into(),
                ..paper("https://arxiv.org/abs/2301.00001v3", " Fast Printing ")
            },
            ImportPaper {
                pdf: "scan.PDF".into(),
                ..paper("", "Scanned paper")
            },
        ]);
        let c = check_manifest(&m).unwrap();
        assert_eq!(c.ai, "Claude Code");
        assert_eq!(c.purpose, "3D プリンターの技術調査");
        let first = c.papers[0].clone().unwrap();
        assert_eq!(first.target, ImportTarget::Paper("2301.00001".into()));
        assert_eq!(first.title, "Fast Printing");
        assert_eq!(first.authors, vec!["A. Author"]);
        assert_eq!(first.tags, vec!["3DP", "材料"]);
        assert_eq!(first.note, "要点\n- 速い");
        assert_eq!(
            c.papers[1].clone().unwrap().target,
            ImportTarget::Pdf("scan.PDF".into())
        );
    }

    #[test]
    fn bad_papers_are_reported_one_by_one() {
        let m = manifest(vec![
            paper("not an id", "A"),
            paper("", "No id or pdf"),
            paper("2301.00001", " "),
            ImportPaper {
                pdf: "../etc/passwd.pdf".into(),
                ..paper("", "Escapes")
            },
            ImportPaper {
                tags: vec!["x".repeat(100)],
                ..paper("2301.00002", "Long tag")
            },
            paper("biorxiv-2024.01.15.575123v1", "bioRxiv"),
        ]);
        let c = check_manifest(&m).unwrap();
        let errors: Vec<bool> = c.papers.iter().map(Result::is_err).collect();
        assert_eq!(errors, vec![true, true, true, true, true, false]);
        let (title, reason) = c.papers[0].clone().unwrap_err();
        assert_eq!(title, "A");
        assert!(!reason.is_empty());
    }

    #[test]
    fn manifest_level_errors() {
        assert!(check_manifest(&manifest(vec![])).is_err());
        let mut m = manifest(vec![paper("2301.00001", "A")]);
        m.ai = " ".into();
        assert!(check_manifest(&m).is_err());
        m.ai = "x".repeat(MAX_AI_NAME_CHARS + 1);
        assert!(check_manifest(&m).is_err());
        let mut m = manifest(vec![paper("2301.00001", "A")]);
        m.purpose = "a\u{0}b".into();
        assert!(check_manifest(&m).is_err());
        let many = manifest(vec![paper("2301.00001", "A"); MAX_IMPORT_PAPERS + 1]);
        assert!(check_manifest(&many).is_err());
    }

    #[test]
    fn pdf_names_must_be_plain_files() {
        assert!(valid_pdf_name("paper-1.pdf"));
        assert!(valid_pdf_name("論文 2.PDF"));
        for bad in [
            "",
            "a.txt",
            "dir/a.pdf",
            "..\\a.pdf",
            "../a.pdf",
            ".pdf",
            "a\u{0}.pdf",
        ] {
            assert!(!valid_pdf_name(bad), "{bad:?}");
        }
        assert!(!valid_pdf_name(&format!(
            "{}.pdf",
            "a".repeat(MAX_PDF_NAME_CHARS)
        )));
    }

    #[test]
    fn manifest_json_uses_simple_keys() {
        let m: ImportManifest = serde_json::from_str(
            r#"{"ai":"ChatGPT","purpose":"p","papers":[{"id":"2301.00001","title":"T"}]}"#,
        )
        .unwrap();
        assert_eq!(m.papers[0].title, "T");
        assert!(m.papers[0].tags.is_empty());
    }

    #[test]
    fn prompts_spell_out_the_format_and_never_the_token() {
        let p = import_prompt("ChatGPT", "3D プリンターの技術調査");
        for needle in [
            "\"ai\": \"ChatGPT\"",
            "3D プリンターの技術調査",
            MANIFEST_NAME,
            "\"papers\"",
            "\"tags\"",
            "\"note\"",
            "\"pdf\"",
        ] {
            assert!(p.contains(needle), "{needle} が無い:\n{p}");
        }
        let c = claude_code_prompt("https://mac.example.ts.net", "材料の調査");
        for needle in [
            "https://mac.example.ts.net/api/import",
            TOKEN_ENV,
            "Claude Code",
            "材料の調査",
            "Authorization: Bearer",
        ] {
            assert!(c.contains(needle), "{needle} が無い:\n{c}");
        }
        assert!(!c.contains(IMPORT_TOKEN_PREFIX), "トークンの中身を書かない");
    }
}
