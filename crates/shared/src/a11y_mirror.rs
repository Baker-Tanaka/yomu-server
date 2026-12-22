//! 読み上げソフト用に、egui の画面（canvas）の部品を DOM の部品へ写すときの決まり。
//!
//! egui が出す部品の木（AccessKit）から、読み上げるもの・押せるものだけを、画面の順に取り出す。
//! DOM を作るのは web の a11y.rs。

/// 部品の画面の枠（canvas の左上から。CSS px。左・上・幅・高さ）
pub type Rect = [f64; 4];

/// egui の部品 1 つ（AccessKit の木から写したもの）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub id: String,
    /// AccessKit の役割（`Button`・`Label` など）
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub description: Option<String>,
    pub placeholder: Option<String>,
    pub rect: Option<Rect>,
    pub disabled: bool,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub clickable: bool,
}

/// DOM に作る部品の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Button,
    CheckBox,
    TextInput,
}

/// DOM に作る部品 1 つ。
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    pub rect: Rect,
    pub disabled: bool,
    pub checked: Option<bool>,
    /// 選ばれているか（タブ・サイドバーの行）
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
}

/// 部品の木から、DOM に作るものを画面の順に取り出す。
///
/// - 名前の無い押せる部品（カードなど）は、枠の中の文字を名前にする
/// - 部品の名前と同じ文字が枠の中にあれば、二度読まないように外す
pub fn build(nodes: &[Node]) -> Vec<Item> {
    let mut used = vec![false; nodes.len()];
    let mut items: Vec<Option<Item>> = nodes
        .iter()
        .map(|n| Some((kind_of(n)?, n.rect?)))
        .zip(nodes)
        .map(|(found, n)| {
            let (kind, rect) = found?;
            Some(Item {
                id: n.id.clone(),
                kind,
                label: own_label(n, kind),
                rect,
                disabled: n.disabled,
                checked: n.checked,
                selected: n.selected,
                expanded: n.expanded,
            })
        })
        .collect();
    for i in 0..nodes.len() {
        let Some((kind, rect, own)) = items[i]
            .as_ref()
            .map(|it| (it.kind, it.rect, it.label.clone()))
        else {
            continue;
        };
        if kind == Kind::Text {
            continue;
        }
        let mut inside: Vec<String> = Vec::new();
        for (j, item) in items.iter().enumerate() {
            let Some(text) = item
                .as_ref()
                .filter(|t| j != i && t.kind == Kind::Text && contains(rect, t.rect))
            else {
                continue;
            };
            if own.is_empty() || own.contains(text.label.as_str()) {
                used[j] = true;
                if own.is_empty() && !text.label.is_empty() {
                    inside.push(text.label.clone());
                }
            }
        }
        if own.is_empty()
            && let Some(item) = items[i].as_mut()
        {
            item.label = if inside.is_empty() {
                text_of(nodes[i].description.as_deref()).to_string()
            } else {
                inside.join(" ")
            };
        }
    }
    items
        .into_iter()
        .zip(used)
        .filter_map(|(item, used)| item.filter(|it| !used && !it.label.is_empty()))
        .collect()
}

fn text_of(s: Option<&str>) -> &str {
    s.unwrap_or_default().trim()
}

fn kind_of(n: &Node) -> Option<Kind> {
    match n.role.as_str() {
        "TextInput" | "MultilineTextInput" => Some(Kind::TextInput),
        "CheckBox" | "Switch" | "RadioButton" => Some(Kind::CheckBox),
        "Button" | "Link" | "ComboBox" => Some(Kind::Button),
        // 文字を選べるラベルは egui では「押せる」と出るので、押せるかどうかでは決めない
        "Label" => Some(Kind::Text),
        // 画面の全体・スクロールの領域など、名前の無い入れ物は押せても出さない
        _ if n.clickable && !n.name.trim().is_empty() => Some(Kind::Button),
        _ => None,
    }
}

fn own_label(n: &Node, kind: Kind) -> String {
    let name = n.name.trim();
    if kind != Kind::TextInput {
        // 押せる文字（役割だけボタンにしたもの）は、文字が値に入っている
        return if name.is_empty() {
            text_of(n.value.as_deref()).to_string()
        } else {
            name.to_string()
        };
    }
    let name = [name, text_of(n.placeholder.as_deref()), "入力欄"]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    match text_of(n.value.as_deref()) {
        "" => name.to_string(),
        value => format!("{name}: {value}"),
    }
}

/// `inner` の真ん中が `outer` の中にあるか。
fn contains(outer: Rect, inner: Rect) -> bool {
    let (x, y) = (inner[0] + inner[2] / 2.0, inner[1] + inner[3] / 2.0);
    (outer[0]..=outer[0] + outer[2]).contains(&x) && (outer[1]..=outer[1] + outer[3]).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, role: &str, name: &str, rect: Rect) -> Node {
        Node {
            id: id.into(),
            role: role.into(),
            name: name.into(),
            rect: Some(rect),
            clickable: role == "Button",
            ..Node::default()
        }
    }

    fn labels(items: &[Item]) -> Vec<(Kind, &str)> {
        items.iter().map(|i| (i.kind, i.label.as_str())).collect()
    }

    #[test]
    fn keeps_text_and_controls_in_order_and_skips_containers() {
        let items = build(&[
            node("1", "Window", "", [0.0, 0.0, 400.0, 400.0]),
            node("2", "Label", "辞書", [0.0, 0.0, 40.0, 16.0]),
            node("3", "Button", "解説する", [0.0, 20.0, 80.0, 32.0]),
            node("4", "Label", "  ", [0.0, 60.0, 40.0, 16.0]),
        ]);
        assert_eq!(
            labels(&items),
            [(Kind::Text, "辞書"), (Kind::Button, "解説する")]
        );
    }

    #[test]
    fn an_unnamed_card_takes_the_text_inside_it_and_the_text_is_not_read_twice() {
        let items = build(&[
            node("1", "Button", "", [0.0, 0.0, 300.0, 60.0]),
            node("2", "Label", "OmniVLA", [10.0, 8.0, 200.0, 16.0]),
            node("3", "Label", "12/22", [10.0, 30.0, 60.0, 14.0]),
            node("4", "Label", "外の文字", [10.0, 80.0, 60.0, 14.0]),
        ]);
        assert_eq!(
            labels(&items),
            [(Kind::Button, "OmniVLA 12/22"), (Kind::Text, "外の文字")]
        );
    }

    #[test]
    fn text_repeating_the_name_of_its_control_is_dropped_but_extra_text_stays() {
        let mut switch = node("1", "CheckBox", "英語", [0.0, 0.0, 300.0, 50.0]);
        switch.checked = Some(true);
        let items = build(&[
            switch,
            node("2", "Label", "英語", [6.0, 6.0, 60.0, 16.0]),
            node(
                "3",
                "Label",
                "和訳と文法を出します",
                [6.0, 26.0, 200.0, 14.0],
            ),
        ]);
        assert_eq!(
            labels(&items),
            [
                (Kind::CheckBox, "英語"),
                (Kind::Text, "和訳と文法を出します")
            ]
        );
        assert_eq!(items[0].checked, Some(true));
    }

    #[test]
    fn unnamed_controls_fall_back_to_their_description_or_are_skipped() {
        let mut described = node("1", "Button", "", [0.0, 0.0, 30.0, 30.0]);
        described.description = Some("閉じる".into());
        let items = build(&[described, node("2", "Button", "", [40.0, 0.0, 30.0, 30.0])]);
        assert_eq!(labels(&items), [(Kind::Button, "閉じる")]);
    }

    #[test]
    fn text_inputs_say_what_they_are_for_and_what_they_hold() {
        let mut field = node("1", "TextInput", "", [0.0, 0.0, 200.0, 32.0]);
        field.placeholder = Some("メモを書く".into());
        field.value = Some("読んだ".into());
        let mut multi = node("2", "MultilineTextInput", "メモ", [0.0, 40.0, 200.0, 90.0]);
        multi.value = Some(String::new());
        assert_eq!(
            labels(&build(&[field, multi])),
            [
                (Kind::TextInput, "メモを書く: 読んだ"),
                (Kind::TextInput, "メモ")
            ]
        );
    }

    #[test]
    fn selectable_text_stays_text_even_though_egui_calls_it_clickable() {
        let mut text = node("1", "Label", "単語 → 辞書の訳", [0.0, 0.0, 200.0, 16.0]);
        text.clickable = true;
        assert_eq!(labels(&build(&[text])), [(Kind::Text, "単語 → 辞書の訳")]);
    }

    #[test]
    fn a_title_marked_as_a_button_is_named_by_its_text() {
        let mut title = node("1", "Button", "", [0.0, 0.0, 200.0, 16.0]);
        title.value = Some("論文の題名".into());
        assert_eq!(labels(&build(&[title])), [(Kind::Button, "論文の題名")]);
    }

    #[test]
    fn nodes_without_a_place_are_skipped() {
        let mut hidden = node("2", "Button", "見えない", [0.0; 4]);
        hidden.rect = None;
        assert!(build(&[hidden]).is_empty());
    }
}
