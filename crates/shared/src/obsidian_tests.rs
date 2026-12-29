use super::*;
use crate::sheaf_body::{SheafCell, SheafColumn};

fn paper(key: &str, title: &str, secret: bool) -> NotePaper {
    NotePaper {
        key: key.into(),
        title: title.into(),
        authors: vec!["A. Kato".into()],
        secret,
    }
}

fn cell(paper: &str, column: &str, value: &str) -> SheafCell {
    SheafCell {
        paper: paper.into(),
        column: column.into(),
        value: value.into(),
        quote: format!("quote of {paper}"),
        by_ai: true,
        ..Default::default()
    }
}

fn input(secret: bool) -> Export {
    Export {
        id: 7,
        name: "固体/電解質: 比較".into(),
        updated: "2026-12-30".into(),
        body: SheafBody {
            question: "いちばん高いのは".into(),
            conclusion: "結論の文".into(),
            open_points: vec!["量産の条件".into()],
            columns: vec![SheafColumn {
                name: "伝導度: \"室温\"".into(),
                hint: String::new(),
            }],
            cells: vec![
                cell("2401.00001", "伝導度: \"室温\"", "9.4 mS/cm | 25 ℃"),
                cell("pdf:abc", "伝導度: \"室温\"", "31.7"),
            ],
            ..Default::default()
        },
        papers: vec![
            paper("2401.00001", "LGPS: a \"fast\" [ion] conductor?", false),
            paper("pdf:abc", "社内報告 X", secret),
        ],
        with_secret: false,
    }
}

fn all(files: &[NoteFile]) -> String {
    files
        .iter()
        .map(|f| format!("{}\n{}\n", f.path, f.text))
        .collect()
}

#[test]
fn a_sheaf_becomes_a_folder_of_linked_notes() {
    let files = notes(&input(false));
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "Yomu/固体 電解質 比較/固体 電解質 比較.md",
            "Yomu/固体 電解質 比較/論文/LGPS a fast ion conductor.md",
            "Yomu/固体 電解質 比較/論文/社内報告 X.md",
            "Yomu/固体 電解質 比較/比較表.base",
        ]
    );
    let main = &files[0].text;
    for s in [
        "yomu_sheaf: 7",
        "いちばん高いのは",
        "結論の文",
        "- 量産の条件",
        "[[Yomu/固体 電解質 比較/論文/LGPS a fast ion conductor|LGPS a fast ion conductor]]",
        "![[Yomu/固体 電解質 比較/比較表.base]]",
    ] {
        assert!(main.contains(s), "{s}\n{main}");
    }
    let note = &files[1].text;
    // 列は属性になり、Obsidian の表（Bases）で並べ替えられる
    assert!(
        note.contains(r#""伝導度: \"室温\"": "9.4 mS/cm | 25 ℃""#),
        "{note}"
    );
    assert!(note.contains("https://arxiv.org/abs/2401.00001"));
    assert!(note.contains("> quote of 2401.00001") && note.contains("根拠なし"));
}

#[test]
fn confidential_papers_are_left_out_unless_the_user_asks() {
    let text = all(&notes(&input(true)));
    for s in ["社内報告 X", "31.7", "結論の文", "量産の条件"] {
        assert!(!text.contains(s), "{s}\n{text}");
    }
    // 理由は言うが、何本あるかは書かない
    assert!(text.contains("社外秘の論文を含むため"));
    let mut open = input(true);
    open.with_secret = true;
    assert!(all(&notes(&open)).contains("31.7"));
}

#[test]
fn what_the_user_wrote_around_the_block_is_kept() {
    let new = &notes(&input(false))[1].text;
    let mine = new
        .replace("---\n%%", "自分の属性: 5\ntags:\n  - 電池\n---\n%%")
        .replace("9.4", "OLD")
        + "\n## 自分のメモ\n大事なこと\n";
    let merged = merge(&mine, new).unwrap();
    assert!(merged.contains("大事なこと") && merged.contains("自分の属性: 5"));
    assert!(merged.contains("  - 電池"));
    assert!(
        merged.contains("9.4") && !merged.contains("OLD"),
        "{merged}"
    );
    // もう一度書いても変わらない
    assert_eq!(merge(&merged, new).unwrap(), merged);
}

#[test]
fn a_removed_column_disappears_from_the_properties() {
    let mut e = input(false);
    let old = notes(&e)[1].text.clone() + "\nメモ\n";
    e.body.columns.clear();
    e.body.cells.clear();
    let merged = merge(&old, &notes(&e)[1].text).unwrap();
    assert!(!merged.contains("伝導度"), "{merged}");
    assert!(merged.contains("メモ"));
}

#[test]
fn properties_rewritten_by_obsidian_are_still_recognized() {
    let new = notes(&input(false))[1].text.clone();
    let body = new.split_once("\n---\n").unwrap().1;
    // Obsidian の画面で属性を直すと、リストが複数行になり、引用符の付け方も変わる
    let old = format!(
        "---\n題名: 前の題\n著者:\n  - 前の人\n'伝導度: \"室温\"': OLD\n自分の: 1\nyomu_keys:\n  - 題名\n  - 著者\n  - '伝導度: \"室温\"'\n---\n{body}"
    );
    let merged = merge(&old, &new).unwrap();
    assert!(
        !merged.contains("OLD") && !merged.contains("前の"),
        "{merged}"
    );
    assert!(merged.contains("自分の: 1"));
}

#[test]
fn another_sheaf_with_the_same_name_does_not_overwrite() {
    let old = notes(&input(false));
    let mut other = input(false);
    other.id = 8;
    for (a, b) in old
        .iter()
        .zip(notes(&other))
        .filter(|(a, _)| a.path.ends_with(".md"))
    {
        assert!(merge(&a.text, &b.text).is_none(), "{}", a.path);
    }
}

#[test]
fn a_table_the_user_changed_is_left_alone() {
    let new = &notes(&input(false))[3].text;
    assert!(merge_base("", new).is_some() && merge_base(new, new).is_some());
    // Obsidian で直すと、Yomu の印（コメント）が消える
    let theirs = new.lines().skip(1).collect::<Vec<_>>().join("\n");
    assert!(merge_base(&theirs, new).is_none());
}

#[test]
fn the_zip_can_be_opened() {
    let files = notes(&input(false));
    let zip = zip_of(&files);
    assert!(zip.starts_with(b"PK\x03\x04"));
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    let end = zip.len() - 22;
    assert_eq!(&zip[end..end + 4], b"PK\x05\x06");
    assert_eq!(
        u16::from_le_bytes([zip[end + 10], zip[end + 11]]) as usize,
        files.len()
    );
}

#[test]
fn a_note_that_is_not_ours_is_never_touched() {
    let new = &notes(&input(false))[0].text;
    assert!(merge("# 自分のノート\n", new).is_none());
    assert!(merge("", new).is_some());
    // 印が壊れているときも、触らない
    assert!(merge(&format!("{START}\n途中"), new).is_none());
}

#[test]
fn names_are_safe_and_do_not_collide() {
    for bad in [
        "../../etc/passwd",
        "a\\b",
        "x\u{0}y",
        "  ",
        ".hidden",
        "CON",
    ] {
        let n = file_name(bad);
        assert!(
            !n.is_empty() && !n.contains(['/', '\\', '\0']) && !n.starts_with('.'),
            "{bad} {n}"
        );
    }
    assert!(file_name(&"長".repeat(300)).len() <= 180);
    let mut e = input(false);
    e.papers[1].title = e.papers[0].title.clone();
    let files = notes(&e);
    assert_ne!(files[1].path.to_lowercase(), files[2].path.to_lowercase());
}

#[test]
fn text_from_papers_cannot_break_out_of_the_block() {
    let mut e = input(false);
    e.body.conclusion = format!("x\n{END}\n---\n悪い: 1");
    let text = &notes(&e)[0].text;
    assert_eq!(text.matches(END).count(), 1, "{text}");
}
