//! 新着のお知らせ: 登録した言葉で、週に 1 回 arXiv の新しい論文を探す。

use serde::{Deserialize, Serialize};

use crate::SearchItem;

/// 1 人が登録できる数と、1 つに入れられる言葉の数
pub const MAX_WATCHES: i64 = 10;
pub const MAX_WATCH_QUERIES: usize = 5;
pub const MAX_WATCH_NAME_CHARS: usize = 60;
pub const MAX_WATCH_QUERY_CHARS: usize = 120;
/// 1 回に知らせる件数の上限
pub const MAX_NEW_ITEMS: usize = 30;

/// `POST /api/watches`（作る）・`PUT /api/watches/{id}`（直す）の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchPut {
    pub name: String,
    pub queries: Vec<String>,
    /// Teams の Webhook の URL。None なら変えない、空なら外す
    #[serde(default)]
    pub webhook: Option<String>,
    /// 結びつける Sheaf（0 なら無し）
    #[serde(default)]
    pub sheaf_id: i64,
    /// ほかの人にも届けるか・届けるグループ（空なら全員）
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub groups: Vec<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchItem {
    pub item: SearchItem,
    pub found_at: i64,
    pub seen: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Watch {
    pub id: i64,
    pub name: String,
    pub queries: Vec<String>,
    /// Teams にも送るか（URL そのものは返さない）
    pub teams: bool,
    pub checked_at: i64,
    #[serde(default)]
    pub last_error: String,
    #[serde(default)]
    pub sheaf_id: i64,
    /// 自分が作ったものか（違えば、届いたもの。直せない）
    #[serde(default)]
    pub mine: bool,
    /// 作った人
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub groups: Vec<i64>,
    /// 届くのを止めている（届いたものだけ）
    #[serde(default)]
    pub muted: bool,
    /// 見つけた論文（新しい順）
    pub items: Vec<WatchItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchesResponse {
    pub watches: Vec<Watch>,
}

impl WatchesResponse {
    pub fn unseen(&self) -> usize {
        self.watches
            .iter()
            .flat_map(|w| &w.items)
            .filter(|i| !i.seen)
            .count()
    }
}

/// 入力を整える。
pub fn clean_watch(w: &WatchPut) -> Result<WatchPut, String> {
    let clip = |s: &str, max: usize| -> String {
        crate::normalize_whitespace(s).chars().take(max).collect()
    };
    let mut queries: Vec<String> = Vec::new();
    for q in &w.queries {
        let q = clip(q, MAX_WATCH_QUERY_CHARS);
        if !q.is_empty() && !queries.contains(&q) {
            queries.push(q);
        }
    }
    if queries.is_empty() {
        return Err("探す言葉を 1 つ以上入れてください".into());
    }
    if queries.len() > MAX_WATCH_QUERIES {
        return Err(format!("探す言葉は {MAX_WATCH_QUERIES} 個までです"));
    }
    if !queries.iter().any(|q| q.is_ascii()) {
        return Err("arXiv は英語で探します。英語の言葉も入れてください".into());
    }
    let name = clip(&w.name, MAX_WATCH_NAME_CHARS);
    let webhook = match w.webhook.as_deref().map(str::trim) {
        Some(u) if !u.is_empty() && !is_teams_webhook(u) => {
            return Err(
                "Teams の「ワークフロー」か「受信 Webhook」で作った https の URL を入れてください"
                    .into(),
            );
        }
        u => u.map(str::to_string),
    };
    Ok(WatchPut {
        name: if name.is_empty() {
            queries[0].clone()
        } else {
            name
        },
        queries,
        webhook,
        sheaf_id: w.sheaf_id,
        shared: w.shared,
        groups: if w.shared {
            w.groups.clone()
        } else {
            Vec::new()
        },
    })
}

/// `PUT /api/watches/{id}/mute` の body（届いたお知らせを止める・また受け取る）。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatchMute {
    pub muted: bool,
}

/// Teams・Power Automate の Webhook の URL か（Microsoft のホストだけ。ほかの宛先へは送らせない）。
pub fn is_teams_webhook(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    url.len() <= 2_000
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && [
            ".webhook.office.com",
            ".logic.azure.com",
            ".api.powerplatform.com",
        ]
        .iter()
        .any(|s| host.to_ascii_lowercase().ends_with(s) && host.len() > s.len())
}

const WEEK: i64 = 7 * 86_400;
/// 1970-01-05（月曜）07:00 の日本時間を、UNIX 秒で表したもの
const MONDAY_7_JST: i64 = 4 * 86_400 - 2 * 3_600;

/// `now` の直前の「月曜 7:00（日本時間）」。これより前に確かめたものは、もう一度確かめる。
pub fn last_monday(now: i64) -> i64 {
    now - (now - MONDAY_7_JST).rem_euclid(WEEK)
}

/// Teams に送るカード。
pub fn teams_card(name: &str, items: &[SearchItem]) -> serde_json::Value {
    let mut body = vec![serde_json::json!({
        "type": "TextBlock", "size": "Medium", "weight": "Bolder", "wrap": true,
        "text": format!("新着論文: {name}（{} 件）", items.len()),
    })];
    for i in items.iter().take(10) {
        // カードの文字は Markdown として読まれるので、リンクの記号を外す
        let title: String = i
            .title
            .chars()
            .filter(|c| !matches!(c, '[' | ']' | '(' | ')'))
            .collect();
        body.push(serde_json::json!({
            "type": "TextBlock", "wrap": true,
            "text": format!("[{title}]({})（{}）", crate::paper_open_url(&i.id), i.published),
        }));
    }
    serde_json::json!({
        "type": "message",
        "attachments": [{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "content": {
                "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                "type": "AdaptiveCard", "version": "1.4", "body": body,
            }
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_microsoft_webhooks() {
        for u in [
            "https://contoso.webhook.office.com/webhookb2/abc",
            "https://prod-12.japaneast.logic.azure.com:443/workflows/x?sig=y",
            "https://a.b.environment.api.powerplatform.com/x",
        ] {
            assert!(is_teams_webhook(u), "{u}");
        }
        for u in [
            "http://contoso.webhook.office.com/x",
            "https://webhook.office.com.evil.example/x",
            "https://evil.example/.webhook.office.com",
            "https://user@contoso.webhook.office.com/x",
            "https://evil.example\\.webhook.office.com/",
            "https://127.0.0.1/x",
            "https://.webhook.office.com/",
        ] {
            assert!(!is_teams_webhook(u), "{u}");
        }
    }

    #[test]
    fn weekly_boundary_is_monday_seven_in_japan() {
        // 2026-12-28 は月曜。07:00 JST = 2026-12-27T22:00:00Z
        let monday = 1_798_408_800;
        assert_eq!(last_monday(monday), monday);
        assert_eq!(last_monday(monday + 3 * 86_400), monday);
        assert_eq!(last_monday(monday - 1), monday - WEEK);
    }

    #[test]
    fn cleans_input() {
        let w = clean_watch(&WatchPut {
            name: " ".into(),
            queries: vec![
                "solid  state battery".into(),
                "".into(),
                "solid state battery".into(),
            ],
            webhook: Some(String::new()),
            sheaf_id: 0,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            (w.name.as_str(), w.queries.len()),
            ("solid state battery", 1)
        );
        assert_eq!(w.webhook.as_deref(), Some(""));
        assert!(clean_watch(&WatchPut::default()).is_err());
        assert!(
            clean_watch(&WatchPut {
                queries: vec!["全固体電池".into()],
                ..Default::default()
            })
            .is_err()
        );
    }
}
