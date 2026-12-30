use std::collections::HashSet;

use super::*;

fn cell(paper: &str, column: &str, value: &str) -> SheafCell {
    SheafCell {
        paper: paper.into(),
        column: column.into(),
        value: value.into(),
        by_ai: true,
        ..Default::default()
    }
}

fn col(name: &str) -> SheafColumn {
    SheafColumn {
        name: name.into(),
        hint: String::new(),
    }
}

fn paper(id: &str) -> DraftPaper {
    DraftPaper {
        paper: ImportPaper {
            id: id.into(),
            title: format!("T {id}"),
            ..Default::default()
        },
        reason: "r".into(),
    }
}

fn set(v: &[&str]) -> HashSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn body() -> SheafBody {
    SheafBody {
        question: "問い".into(),
        conclusion: "前の結論".into(),
        columns: vec![col("値")],
        cells: vec![cell("a", "値", "1")],
        ..Default::default()
    }
}

fn draft() -> SheafDraft {
    SheafDraft {
        ai: "Claude".into(),
        conclusion: Some("新しい結論".into()),
        columns: vec![col("値"), col("温度")],
        cells: vec![
            cell("a", "値", "2"),
            cell("b", "値", "3"),
            cell("b", "温度", "25"),
        ],
        papers: vec![paper("b")],
        ..Default::default()
    }
}

#[test]
fn the_draft_changes_only_what_it_mentions_and_what_is_picked() {
    let now = body();
    let all = apply(&now, &draft(), &set(&[]), &set(&["a", "b"]));
    assert_eq!(all.question, "問い");
    assert_eq!(all.conclusion, "新しい結論");
    assert_eq!(all.columns.len(), 2);
    assert_eq!(all.cell("a", "値").unwrap().value, "2");
    assert_eq!(all.cells.len(), 3);
    // 選ばなかったものは変えない。選ばなかった論文のマスも入れない
    let skip = set(&["conclusion", "paper:b", "cell:a|値"]);
    let some = apply(&now, &draft(), &skip, &set(&["a"]));
    assert_eq!(some.conclusion, "前の結論");
    assert_eq!(some.cells, now.cells);
}

#[test]
fn changes_list_before_and_after() {
    let c = changes(&body(), &draft());
    let of = |id: &str| c.iter().find(|x| x.id == id);
    assert_eq!(of("conclusion").unwrap().before, "前の結論");
    assert_eq!(of("cell:a|値").unwrap().after, "2");
    assert!(of("paper:b").is_some() && of("question").is_none());
    // 同じ値なら変更に数えない
    let same = SheafDraft {
        conclusion: Some("前の結論".into()),
        cells: vec![cell("a", "値", "1")],
        ..Default::default()
    };
    assert!(changes(&body(), &same).is_empty());
}

#[test]
fn what_the_user_touched_is_not_overwritten_by_default() {
    let mut base = body();
    // 前に AI の下書きを反映した結論
    base.ai_written = vec!["conclusion".into()];
    // 確かめたマスと、下書きのあとに直した結論
    let mut now = base.clone();
    now.conclusion = "自分で直した".into();
    now.cells[0].confirmed = true;
    let c = conflicts(&now, &base, &draft());
    assert!(c.contains(&"conclusion".to_string()) && c.contains(&"cell:a|値".to_string()));
    assert_eq!(c.len(), 2);
    assert!(conflicts(&base, &base, &draft()).is_empty());
    // 自分で書いたマスも守る
    let mut mine = base.clone();
    mine.cells[0].by_ai = false;
    assert_eq!(conflicts(&mine, &mine, &draft()), ["cell:a|値"]);
}

#[test]
fn undo_restores_one_round_and_keeps_later_edits() {
    let before = body();
    let after = apply(&before, &draft(), &set(&[]), &set(&["a", "b"]));
    assert_eq!(revert(&before, &after, &after), (before.clone(), 0));
    // 反映のあとに利用者が直した所は残る
    let mut now = after.clone();
    now.conclusion = "あとで直した".into();
    let i = now.cells.iter().position(|c| c.is("b", "温度")).unwrap();
    now.cells[i].value = "30".into();
    let (got, kept) = revert(&before, &after, &now);
    assert_eq!(kept, 2);
    assert_eq!(got.conclusion, "あとで直した");
    assert_eq!(got.cell("a", "値").unwrap().value, "1");
    assert!(got.cell("b", "値").is_none());
    assert_eq!(got.cell("b", "温度").unwrap().value, "30");
    // マスが残っている列は消さない
    assert_eq!(got.columns.len(), 2);
}

#[test]
fn a_revision_starts_only_after_a_request_and_can_go_back() {
    let mut s = DraftState {
        revision: 1,
        ready: true,
        ..Default::default()
    };
    s.draft.summary = "案 1".into();
    s.begin_edit(10);
    assert_eq!((s.revision, s.history.len(), s.ready), (1, 0, false));
    s.request = "単位をそろえて".into();
    s.begin_edit(20);
    assert_eq!((s.revision, s.request.as_str()), (2, ""));
    assert_eq!(s.history[0].request, "単位をそろえて");
    s.draft.summary = "案 2".into();
    assert!(!s.restore(9, 30));
    assert!(s.restore(1, 30));
    assert_eq!(s.draft.summary, "案 1");
    // 戻す前の案も残り、番号は重ならない
    assert!(s.history.iter().any(|h| h.draft.summary == "案 2"));
    assert_eq!(s.revision, 3);
    for _ in 0..30 {
        s.request = "x".into();
        s.begin_edit(40);
    }
    assert_eq!(s.history.len(), MAX_REVISIONS);
}

#[test]
fn quotes_are_checked_against_the_text() {
    let t = [
        "The conductivity was 9.4 mS/cm at 25 °C, meas-",
        "ured by impedance.",
    ];
    let ok = "conductivity  was 9.4 mS/cm at 25 °C, measured by impedance";
    assert_eq!(check_quote("9.4 mS/cm", ok, &t), QuoteCheck::Matched);
    assert_eq!(check_quote("94 mS/cm", ok, &t), QuoteCheck::NumbersDiffer);
    assert_eq!(
        check_quote("9.4", "conductivity was 9.4 mS/cm at 80 °C", &t),
        QuoteCheck::Missing
    );
    // 短すぎる引用は、どこにでも当たるので認めない
    assert_eq!(check_quote("9.4", "was 9.4", &t), QuoteCheck::Missing);
    assert_eq!(check_quote("9.4", " ", &t), QuoteCheck::NoQuote);
    assert_eq!(check_quote("9.4", ok, &[]), QuoteCheck::NoText);
    let ja = ["伝導度は、９．４ mS/cm であった。"];
    assert_eq!(
        check_quote("9.4 mS/cm", "伝導度は、9.4mS/cmであった", &ja),
        QuoteCheck::Matched
    );
}

#[test]
fn bodies_are_cleaned_and_limited() {
    let mut b = body();
    b.open_points = vec![" a ".into(), String::new()];
    b.columns.push(col(" 値 "));
    b.cells.push(cell("a", "無い列", "x"));
    b.cells.push(cell("a", "値", "あとのもの"));
    let c = clean_body(&b).unwrap();
    assert_eq!(c.open_points, ["a"]);
    assert_eq!((c.columns.len(), c.cells.len()), (1, 1));
    // 同じマスが 2 つあれば、あとのもの
    assert_eq!(c.cells[0].value, "あとのもの");
    b.question = "あ".repeat(MAX_QUESTION + 1);
    assert!(clean_body(&b).is_err());
    let mut wide = body();
    wide.columns = (0..=MAX_COLUMNS).map(|i| col(&format!("c{i}"))).collect();
    assert!(clean_body(&wide).is_err());
}

#[test]
fn confidential_papers_leave_no_trace_for_others() {
    let mut b = body();
    b.open_points = vec!["社外秘の値を確かめる".into()];
    b.cells.push(cell("secret", "値", "31.7"));
    let p = public_body(&b, &set(&["secret"]), true);
    assert_eq!(p.cells.len(), 1);
    assert!(p.conclusion.is_empty() && p.open_points.is_empty());
    assert_eq!(p.question, "問い");
    assert_eq!(public_body(&b, &set(&[]), false), b);
}

#[test]
fn the_table_and_report_show_how_sure_each_value_is() {
    let mut b = body();
    b.cells[0].quote = "a | b".into();
    b.cells.push(SheafCell {
        confirmed: true,
        ..cell("b", "値", "=1+1")
    });
    b.open_points = vec!["量産の条件".into()];
    let papers = [
        ("a".to_string(), "題 | A".to_string()),
        ("b".into(), "題,B".into()),
    ];
    let csv = table_csv(&b, &papers);
    assert!(csv.starts_with('\u{feff}'));
    // 式として動かないようにし、確かさの列を付ける
    assert!(csv.contains("'=1+1") && csv.contains("\"題,B\"") && csv.contains("確認済み"));
    let md = report(
        "電解質",
        "2026-12-28",
        &b,
        &papers,
        &[("C".into(), "古い".into())],
        &[],
    );
    assert!(md.starts_with("# 電解質\n"));
    for s in [
        "問い",
        "前の結論",
        "量産の条件",
        "題 \\| A",
        "根拠なし",
        "確認済み",
        "| C | 古い |",
    ] {
        assert!(md.contains(s), "{s}\n{md}");
    }
    assert!(md.contains("未確認の値が 1 件"), "{md}");
}

#[test]
fn column_sets_fit_the_limits() {
    for (_, cols) in COLUMN_SETS {
        assert!(cols.len() <= MAX_COLUMNS);
        for (n, h) in *cols {
            assert!(n.chars().count() <= MAX_COLUMN_CHARS && h.chars().count() <= MAX_HINT_CHARS);
        }
    }
}

#[test]
fn what_the_user_wrote_is_not_overwritten_by_default() {
    // 下書きより前に利用者が書いた結論・未解決の点・問いは、AI の反映だと分かるもの以外は守る
    let mut now = body();
    now.open_points = vec!["自分で書いた点".into()];
    let mut d = draft();
    d.question = Some("別の問い".into());
    d.open_points = Some(vec!["AI の点".into()]);
    let found = conflicts(&now, &now, &d);
    for id in ["question", "conclusion", "open_points"] {
        assert!(found.contains(&id.to_string()), "{id}: {found:?}");
    }
    // 前に AI の下書きを反映した所は、次もそのまま反映してよい
    now.ai_written = vec!["conclusion".into()];
    assert!(!conflicts(&now, &now, &d).contains(&"conclusion".to_string()));
    // 空の所は、守るものが無い
    let empty = SheafBody::default();
    assert!(conflicts(&empty, &empty, &d).is_empty());
}

#[test]
fn applying_marks_and_reverting_restores_who_wrote_it() {
    let before = body();
    let after = apply(&before, &draft(), &set(&[]), &set(&["a", "b"]));
    assert_eq!(after.ai_written, vec!["conclusion".to_string()]);
    let (back, _) = revert(&before, &after, &after);
    assert!(back.ai_written.is_empty());
}

#[test]
fn an_owner_export_says_which_papers_are_confidential() {
    let papers = [("a".to_string(), "A".to_string()), ("b".into(), "B".into())];
    let (marked, notice) = mark_confidential(&papers, &["b".to_string()]);
    assert_eq!(marked[0].1, "A");
    assert_eq!(marked[1].1, "【社外秘】B");
    assert!(notice.unwrap().contains("社外秘"));
    assert!(mark_confidential(&papers, &[]).1.is_none());
    let md = report("x", "d", &body(), &marked, &[], &["注意の文"]);
    assert!(md.contains("注意の文"), "{md}");
}

#[test]
fn numbers_written_with_different_units_match() {
    for (value, quote) in [
        ("450 万", "we use 4.5 million sentence pairs"),
        ("3.6億", "about 360 million words in total"),
        ("12k", "a corpus of 12,000 sentences"),
    ] {
        assert_eq!(
            check_quote(value, quote, &[quote]),
            QuoteCheck::Matched,
            "{value}"
        );
    }
    assert_eq!(
        check_quote(
            "450 万",
            "we use 4.6 million pairs",
            &["we use 4.6 million pairs"]
        ),
        QuoteCheck::NumbersDiffer
    );
}

#[test]
fn a_wrong_quote_is_shown_even_when_the_user_wrote_it() {
    let mut c = cell("a", "値", "1");
    c.by_ai = false;
    assert_eq!(c.mark(), "自分で記入");
    c.quote = "q".into();
    c.check = QuoteCheck::Missing;
    assert_eq!(c.mark(), "自分で記入・引用が原文に無い");
    assert!(c.quote_problem() && !c.unverified());
    c.check = QuoteCheck::Matched;
    assert!(!c.quote_problem());
}
