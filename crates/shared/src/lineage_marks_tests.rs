use super::*;
use crate::lineage::{LineageChart, LineagePaper, validate};

fn mark(id: &str, name: &str, color: &str) -> Mark {
    Mark {
        id: id.into(),
        name: name.into(),
        color: color.into(),
        shape: MarkShape::Circle,
    }
}

fn paper(id: &str, mark: &str) -> LineagePaper {
    LineagePaper {
        id: id.into(),
        title: id.into(),
        mark: mark.into(),
        ..Default::default()
    }
}

fn chart(marks: Vec<Mark>, papers: Vec<LineagePaper>) -> LineageChart {
    LineageChart {
        title: "T".into(),
        marks,
        papers,
        ..Default::default()
    }
}

#[test]
fn colors_are_six_hex_digits_only() {
    assert_eq!(parse_color("#2E8b57"), Some((0x2e, 0x8b, 0x57)));
    for bad in ["", "2e8b57", "#2e8b5", "red", "#2e8b57\"/>", "#ああ"] {
        assert_eq!(parse_color(bad), None, "{bad}");
    }
    assert_eq!(hex((0x2e, 0x8b, 0x57)), "#2e8b57");
}

#[test]
fn a_chart_keeps_the_words_and_colors_the_user_chose() {
    let c = validate(chart(
        vec![
            mark("mass", " 量産ずみ ", "#AA3355"),
            mark("lab", "試作", ""),
        ],
        vec![paper("a", "mass"), paper("b", "lab"), paper("c", "")],
    ))
    .unwrap();
    assert_eq!(c.marks[0].name, "量産ずみ");
    assert_eq!(c.marks[0].color, "#aa3355");
    // 色を書かなければ、順に割り当てる
    assert!(parse_color(&c.marks[1].color).is_some());
    // 印の無い論文は、無いまま（「未確認」などを勝手に付けない）
    assert_eq!(c.papers[2].mark, "");
    assert_eq!(mark_of(&c, &c.papers[0]).unwrap().name, "量産ずみ");
    assert!(mark_of(&c, &c.papers[2]).is_none());
}

#[test]
fn marks_from_the_old_evidence_words_are_carried_over() {
    let c = validate(chart(
        vec![],
        vec![paper("a", "real"), paper("b", "sim"), paper("c", "unknown")],
    ))
    .unwrap();
    let names: Vec<&str> = c.marks.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["実機で動作確認", "シミュ・オフラインのみ"]);
    assert_eq!(c.papers[2].mark, "");
    // 宣言していない印も、その言葉のまま足す
    let c = validate(chart(vec![], vec![paper("a", "量産")])).unwrap();
    assert_eq!(
        (c.marks[0].id.as_str(), c.marks[0].name.as_str()),
        ("量産", "量産")
    );
}

#[test]
fn broken_marks_are_explained() {
    let e = validate(chart(
        vec![
            mark("a", "", "#112233"),
            mark("b", "B", "赤"),
            mark("b", "B2", ""),
        ],
        vec![paper("p", "")],
    ))
    .unwrap_err()
    .join("\n");
    for s in ["印の言葉", "色「赤」", "「b」が重なって"] {
        assert!(e.contains(s), "{s}: {e}");
    }
    let many = (0..=MAX_MARKS)
        .map(|i| mark(&format!("m{i}"), "x", ""))
        .collect();
    assert!(validate(chart(many, vec![paper("p", "")])).is_err());
}

#[test]
fn removing_a_mark_leaves_the_papers() {
    let c = validate(chart(
        vec![mark("a", "A", ""), mark("b", "B", "")],
        vec![paper("p", "a"), paper("q", "b")],
    ))
    .unwrap();
    let c = without_mark(&c, "a");
    assert_eq!(c.marks.len(), 1);
    assert_eq!(
        (c.papers[0].mark.as_str(), c.papers[1].mark.as_str()),
        ("", "b")
    );
    // 新しい印の ID は、前のものと重ならない
    let id = new_mark_id(&c);
    assert!(c.marks.iter().all(|m| m.id != id) && !id.is_empty());
}

#[test]
fn everything_chosen_survives_writing_and_the_svg_shows_it() {
    use crate::lineage::*;
    let mut c = chart(
        vec![mark("mass", "量産 <1>", "#aa3355")],
        vec![paper("a", "mass")],
    );
    c.marks[0].shape = MarkShape::Square;
    c.lanes = vec![Lane {
        id: "l".into(),
        name: "L".into(),
        color: "#123456".into(),
    }];
    c.papers[0].lane = "l".into();
    c.link_names.inferred = "たぶん".into();
    let c = validate(c).unwrap();
    let xml = crate::lineage_gen::to_xml(&c);
    for s in [
        "<mark id=\"mass\" name=\"量産 &lt;1&gt;\" color=\"#aa3355\" shape=\"square\"/>",
        "color=\"#123456\"",
        "inferred=\"たぶん\"",
        "mark=\"mass\"",
    ] {
        assert!(xml.contains(s), "{s}\n{xml}");
    }
    let lay = layout(&c, &[true], &LayoutOptions::default());
    let svg = to_svg(&c, &lay, &[], &Highlight::default(), false);
    assert!(svg.contains("#aa3355") && svg.contains("#123456") && svg.contains("量産 &lt;1&gt;"));
    assert_eq!(lane_color(&c, 0), (0x12, 0x34, 0x56));
    assert_eq!(link_name(&c, LinkKind::Inferred), "たぶん");
    assert_eq!(link_name(&c, LinkKind::Direct), LinkKind::Direct.label());
}
