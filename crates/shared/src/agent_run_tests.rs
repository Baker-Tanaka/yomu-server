use super::*;

fn at(ms: u32, event: RunEvent) -> RunEntry {
    RunEntry { at: ms, event }
}

fn paper(key: &str) -> RunEvent {
    RunEvent::Paper {
        key: key.into(),
        title: format!("T {key}"),
    }
}

fn cell(paper: &str, column: &str, value: &str, sure: bool) -> RunEvent {
    RunEvent::Cell {
        paper: paper.into(),
        column: column.into(),
        value: value.into(),
        sure,
    }
}

fn reading(key: &str) -> RunEvent {
    RunEvent::Reading { key: key.into() }
}

fn run() -> Vec<RunEntry> {
    vec![
        at(
            0,
            RunEvent::Plan {
                columns: vec!["伝導度".into(), "温度".into()],
            },
        ),
        at(100, paper("a")),
        at(200, paper("b")),
        at(
            300,
            RunEvent::Skip {
                key: "c".into(),
                title: "T c".into(),
                reason: "条件が違う".into(),
            },
        ),
        at(1_000, reading("a")),
        at(5_000, cell("a", "伝導度", "9.4", true)),
        at(5_100, cell("a", "温度", "25", false)),
        at(9_000, reading("b")),
        at(
            12_000,
            RunEvent::Conclusion {
                text: "A が有力".into(),
            },
        ),
        at(13_000, RunEvent::Ready),
    ]
}

#[test]
fn the_stage_shows_only_what_has_happened_by_then() {
    let s = stage(&run(), 5_050);
    assert_eq!(s.columns, ["伝導度", "温度"]);
    assert_eq!(s.papers.len(), 3);
    assert_eq!(s.papers[0].state, PaperState::Reading);
    assert_eq!(s.papers[1].state, PaperState::Found);
    assert_eq!(s.papers[2].state, PaperState::Skipped);
    assert_eq!(s.cells.len(), 1);
    assert_eq!(
        (s.cells[0].row, s.cells[0].col, s.cells[0].at),
        (0, 0, 5_000)
    );
    assert!(s.conclusion.is_empty() && !s.ended);
}

#[test]
fn at_the_end_everything_is_in_place() {
    let s = stage(&run(), u32::MAX);
    assert_eq!(s.papers[0].state, PaperState::Read);
    assert_eq!(s.cells.len(), 2);
    assert!(!s.cells[1].sure);
    assert_eq!(s.conclusion, "A が有力");
    assert!(s.ended);
}

#[test]
fn a_rewritten_cell_replaces_the_old_one_and_unknown_columns_are_added() {
    let mut r = run();
    r.push(at(14_000, cell("a", "伝導度", "9.5", true)));
    r.push(at(15_000, cell("z", "厚さ", "30", true)));
    let s = stage(&r, u32::MAX);
    let first: Vec<_> = s
        .cells
        .iter()
        .filter(|c| (c.row, c.col) == (0, 0))
        .collect();
    assert_eq!(first.len(), 1);
    assert_eq!((first[0].value.as_str(), first[0].at), ("9.5", 14_000));
    // 知らせなしに書かれた論文と列も、台に出す
    assert_eq!(s.columns.last().unwrap(), "厚さ");
    assert_eq!(s.papers.last().unwrap().key, "z");
}

#[test]
fn stopping_and_failing_say_why() {
    for (e, want) in [
        (RunEvent::Stopped, "止めました"),
        (
            RunEvent::Failed {
                message: "LLM が答えません".into(),
            },
            "LLM が答えません",
        ),
    ] {
        let s = stage(&[at(0, reading("a")), at(10, e)], u32::MAX);
        assert!(s.ended && s.now.contains(want), "{}", s.now);
        // 読んでいる途中のまま光らせない
        assert_ne!(s.papers[0].state, PaperState::Reading);
    }
    let s = stage(&[at(0, RunEvent::Waiting)], 5);
    assert!(s.now.contains("待っています") && !s.ended);
}

#[test]
fn pacing_shortens_the_waits_but_keeps_the_order() {
    let r = paced(&run());
    let times: Vec<u32> = r.iter().map(|e| e.at).collect();
    assert!(
        times
            .windows(2)
            .all(|w| w[0] <= w[1] && w[1] - w[0] <= PACE_GAP_MS)
    );
    assert_eq!(r.len(), run().len());
    // 同時に書かれたものも、順に見える
    assert!(times.windows(2).all(|w| w[1] - w[0] >= PACE_STEP_MS));
}

#[test]
fn an_outside_ai_that_went_quiet_is_not_shown_as_working() {
    let run = |ai: &str| AgentRun {
        ai: ai.into(),
        started_at: 1_000,
        entries: vec![at(10_000, reading("a"))],
        ..Default::default()
    };
    assert!(run("Claude").live(1_020));
    assert!(!run("Claude").live(1_010 + OUTSIDE_QUIET_SECS));
    // サーバーの中の AI は、長く考えていても動いている
    assert!(run(LOCAL_AI).live(9_000) && run(COPILOT_AI).inside());
    let mut done = run(LOCAL_AI);
    done.push(20_000, RunEvent::Ready);
    assert!(!done.live(1_021));
}

#[test]
fn long_words_from_an_ai_are_cut_and_the_log_has_a_limit() {
    let long = RunEvent::Conclusion {
        text: "あ".repeat(10_000),
    };
    let RunEvent::Conclusion { text } = long.clipped() else {
        panic!()
    };
    assert!(text.chars().count() <= MAX_RUN_TEXT + 1);
    let mut run = AgentRun::default();
    for i in 0..(MAX_RUN_ENTRIES as u32 + 10) {
        run.push(i, reading("a"));
    }
    run.push(99_999, RunEvent::Ready);
    // 上限に達しても、終わったことは残る
    assert_eq!(run.entries.len(), MAX_RUN_ENTRIES + 1);
    assert!(stage(&run.entries, u32::MAX).ended);
}

#[test]
fn skipped_papers_leave_the_table_and_keep_their_reason() {
    let s = stage(&run(), u32::MAX);
    // 比べる表に並ぶのは、使う論文だけ
    let lanes: Vec<&str> = s.lanes().map(|(_, p)| p.key.as_str()).collect();
    assert_eq!(lanes, ["a", "b"]);
    let skipped: Vec<(&str, &str)> = s
        .skipped()
        .map(|p| (p.title.as_str(), p.reason.as_str()))
        .collect();
    assert_eq!(skipped, [("T c", "条件が違う")]);
    assert_eq!(s.progress(), (2, 2));
    assert_eq!(stage(&run(), 5_050).progress(), (0, 2));
}

#[test]
fn a_strand_starts_when_a_paper_is_first_read() {
    let s = stage(&run(), 9_500);
    assert_eq!(s.papers[0].read_at, Some(1_000));
    assert_eq!(s.papers[1].read_at, Some(9_000));
    assert_eq!(stage(&run(), 500).papers[0].read_at, None);
    // 読む知らせなしに値だけ来たときも、糸を出す
    let s = stage(&[at(10, paper("a")), at(20, cell("a", "x", "1", true))], 99);
    assert_eq!(s.papers[0].read_at, Some(20));
}

#[test]
fn the_conclusion_is_shown_as_plain_words() {
    let md = "## 今の答え\n\nナビ向けは**基盤モデル**へ移っている。重みは [公開](https://x.example) 済み。\n\n## 動向\n1. 次の話。";
    assert_eq!(
        lead(md),
        "ナビ向けは基盤モデルへ移っている。重みは 公開 済み。"
    );
    // 改行の消えた前の記録でも、記号は出さない
    let old = lead("## 今の答え ナビ向けは**基盤モデル**へ。 ## 動向 1. 次の話");
    assert!(!old.contains(['#', '*']), "{old}");
    // 長ければ文の終わりで切る
    let long = "これは長い文です。".repeat(40);
    let cut = lead(&long);
    assert!(
        cut.chars().count() <= MAX_LEAD_CHARS && cut.ends_with('。'),
        "{cut}"
    );
    assert_eq!(lead(""), "");
    // 記録するときに、改行を残す
    let RunEvent::Conclusion { text } = (RunEvent::Conclusion { text: md.into() }).clipped() else {
        panic!()
    };
    assert!(text.contains("\n"));
}

#[test]
fn writing_about_another_paper_ends_the_reading() {
    let log = [
        at(0, paper("a")),
        at(1, paper("b")),
        at(10, reading("a")),
        at(20, cell("b", "x", "1", true)),
    ];
    assert_eq!(stage(&log, 99).progress(), (2, 2));
    // 読んでいる論文そのものの値なら、まだ読んでいる
    let log = [at(10, reading("a")), at(20, cell("a", "x", "1", true))];
    assert_eq!(stage(&log, 99).papers[0].state, PaperState::Reading);
}

#[test]
fn a_big_batch_is_played_in_a_short_time() {
    // まとめて書かれた 200 マス
    let log: Vec<RunEntry> = (0..200)
        .map(|i| at(5_000, cell("a", &format!("c{i}"), "1", true)))
        .collect();
    let r = paced(&log);
    assert!(
        r.last().unwrap().at <= PACE_TOTAL_MS,
        "{}",
        r.last().unwrap().at
    );
    assert!(r.windows(2).all(|w| w[0].at <= w[1].at));
}

#[test]
fn a_stopped_run_is_not_called_finished() {
    assert!(stage(&[at(0, reading("a")), at(9, RunEvent::Ready)], 99).ready);
    let s = stage(&[at(0, reading("a")), at(9, RunEvent::Stopped)], 99);
    assert!(s.ended && !s.ready);
}

#[test]
fn an_old_notice_from_an_outside_ai_goes_away() {
    let run = |ai: &str| AgentRun {
        ai: ai.into(),
        started_at: 1_000,
        entries: vec![at(10_000, reading("a"))],
        ..Default::default()
    };
    assert!(run("Claude").acting(1_015));
    assert!(!run("Claude").acting(1_010 + NOTICE_QUIET_SECS));
    assert!(run(LOCAL_AI).acting(5_000));
}
