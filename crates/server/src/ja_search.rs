//! 日本語の文献の検索: J-STAGE（`api.jstage.jst.go.jp`）と CiNii Research（`cir.nii.ac.jp`）。`GET /api/search?source=jstage|cinii`。
//!
//! - どちらも既定では使わない。J-STAGE の WebAPI は営利目的なら JST への申請が要るので、JSTAGE_SEARCH=true は申請のあとに設定する。
//!   CiNii は利用者登録で受け取る CINII_APPID を設定すると使える
//! - 書誌だけを取る。本文の PDF は取りに行かない（大量の取得は禁じられている）。論文のページを新しいタブで開く
//! - 宛先は固定で、入力はクエリの値として渡すだけ。リダイレクトは追わない

use paper_reader_shared::{
    SEARCH_PAGE_SIZE, SearchItem, SearchResponse, SearchSort, normalize_whitespace,
};
use roxmltree::{Document, Node};
use serde_json::Value;
use url::Url;

use crate::AppState;
use crate::error::{AppError, AppResult};

const JSTAGE_URL: &str = "https://api.jstage.jst.go.jp/searchapi/do";
const CINII_URL: &str = "https://cir.nii.ac.jp/opensearch/articles";
const MAX_START: u32 = 1_000;

pub async fn jstage(state: &AppState, q: &str, start: u32) -> AppResult<SearchResponse> {
    if !state.config.jstage_search {
        return Err(AppError::BadRequest(
            "J-STAGE の検索は使えません（Webアプリのアドミンが JSTAGE_SEARCH を設定すると使えます）".into(),
        ));
    }
    let start = start.min(MAX_START);
    let mut url = Url::parse(JSTAGE_URL).map_err(|e| AppError::Internal(e.into()))?;
    url.query_pairs_mut()
        .append_pair("service", "3")
        .append_pair("text", q)
        .append_pair("start", &(start + 1).to_string())
        .append_pair("count", &SEARCH_PAGE_SIZE.to_string());
    let body = crate::openalex::fetch_from(&state.openalex_http, url, "J-STAGE").await?;
    parse_jstage(&String::from_utf8_lossy(&body), start)
        .ok_or_else(|| AppError::Upstream("J-STAGE の検索結果を解釈できません".into()))
}

pub async fn cinii(
    state: &AppState,
    q: &str,
    start: u32,
    sort: SearchSort,
) -> AppResult<SearchResponse> {
    let Some(appid) = &state.config.cinii_appid else {
        return Err(AppError::BadRequest(
            "CiNii の検索は使えません（Webアプリのアドミンが CINII_APPID を設定すると使えます）"
                .into(),
        ));
    };
    let start = start.min(MAX_START);
    let mut url = Url::parse(CINII_URL).map_err(|e| AppError::Internal(e.into()))?;
    url.query_pairs_mut()
        .append_pair("q", q)
        .append_pair("start", &(start + 1).to_string())
        .append_pair("count", &SEARCH_PAGE_SIZE.to_string())
        .append_pair("format", "json")
        // 4 は関連度の高い順、0 は新しい順
        .append_pair(
            "sortorder",
            match sort {
                SearchSort::Relevance => "4",
                SearchSort::Newest => "0",
            },
        )
        .append_pair("appid", appid.expose());
    let body = crate::openalex::fetch_from(&state.openalex_http, url, "CiNii")
        .await
        .map_err(|e| match e {
            // CiNii は、ID が正しくないときも 403 を返す
            AppError::ServiceUnavailable(m) => AppError::ServiceUnavailable(format!(
                "{m}。続くときは、サーバーの CINII_APPID が正しいかをWebアプリのアドミンに確かめてもらってください"
            )),
            e => e,
        })?;
    parse_cinii(&body, start)
        .ok_or_else(|| AppError::Upstream("CiNii の検索結果を解釈できません".into()))
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.tag_name().name() == name)
}

/// `<x><en/><ja>…</ja></x>` の日本語（無ければ英語）の要素。
fn localized<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    let c = child(n, name)?;
    [child(c, "ja"), child(c, "en")]
        .into_iter()
        .flatten()
        .find(|x| {
            x.descendants()
                .any(|d| d.text().is_some_and(|t| !t.trim().is_empty()))
        })
}

fn text_of(n: Option<Node>) -> String {
    n.and_then(|x| x.text())
        .map(normalize_whitespace)
        .unwrap_or_default()
}

fn safe_link(u: &str) -> String {
    if u.starts_with("https://") {
        u.to_string()
    } else {
        String::new()
    }
}

fn parse_jstage(xml: &str, start: u32) -> Option<SearchResponse> {
    let doc = Document::parse(xml).ok()?;
    let root = doc.root_element();
    let total = text_of(child(root, "totalResults")).parse().unwrap_or(0);
    let items = root
        .children()
        .filter(|n| n.tag_name().name() == "entry")
        .filter_map(|e| {
            let title = text_of(localized(e, "article_title"));
            if title.is_empty() {
                return None;
            }
            let authors = localized(e, "author")
                .map(|a| {
                    a.children()
                        .filter(|c| c.tag_name().name() == "name")
                        .map(|c| text_of(Some(c)))
                        .filter(|s| !s.is_empty())
                        .take(30)
                        .collect()
                })
                .unwrap_or_default();
            Some(SearchItem {
                title,
                authors,
                published: text_of(child(e, "pubyear")).chars().take(4).collect(),
                venue: format!("{}（J-STAGE）", text_of(localized(e, "material_title"))),
                link: safe_link(&text_of(localized(e, "article_link"))),
                doi: paper_reader_shared::biblio::clean_doi(&text_of(child(e, "doi")))
                    .unwrap_or_default(),
                ..Default::default()
            })
        })
        .collect();
    Some(SearchResponse {
        total,
        start,
        items,
    })
}

fn parse_cinii(body: &[u8], start: u32) -> Option<SearchResponse> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let total = v.get("opensearch:totalResults").and_then(Value::as_u64)?;
    let items = v
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|i| {
            let text = |k: &str| {
                i.get(k)
                    .and_then(Value::as_str)
                    .map(normalize_whitespace)
                    .unwrap_or_default()
            };
            let title = text("title");
            if title.is_empty() {
                return None;
            }
            let doi = i
                .get("dc:identifier")
                .and_then(Value::as_array)
                .and_then(|a| {
                    a.iter()
                        .find(|x| x.get("@type").and_then(Value::as_str) == Some("cir:DOI"))
                        .and_then(|x| x.get("@value").and_then(Value::as_str))
                })
                .and_then(paper_reader_shared::biblio::clean_doi)
                .unwrap_or_default();
            Some(SearchItem {
                title,
                authors: i
                    .get("dc:creator")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(normalize_whitespace)
                            .take(30)
                            .collect()
                    })
                    .unwrap_or_default(),
                summary: text("description").chars().take(3_000).collect(),
                published: text("prism:publicationDate").chars().take(10).collect(),
                venue: format!("{}（CiNii）", text("prism:publicationName")),
                link: i
                    .pointer("/link/@id")
                    .and_then(Value::as_str)
                    .map(safe_link)
                    .unwrap_or_default(),
                doi,
                ..Default::default()
            })
        })
        .collect();
    Some(SearchResponse {
        total,
        start,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_jstage_entries_in_japanese_first() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom" xmlns:prism="p" xmlns:opensearch="o">
          <opensearch:totalResults>1014</opensearch:totalResults>
          <entry><article_title><en/><ja><![CDATA[全固体電池への応用]]></ja></article_title>
            <article_link><en>https://x/en</en><ja>https://x/ja</ja></article_link>
            <author><en/><ja><name><![CDATA[伊藤 洋行]]></name></ja></author>
            <material_title><en>J</en><ja/></material_title><pubyear>2024</pubyear>
            <prism:doi>10.14888/jjfpss.55.6_258</prism:doi></entry>
          <entry><article_title><en/><ja/></article_title></entry></feed>"#;
        let r = parse_jstage(xml, 0).unwrap();
        assert_eq!((r.total, r.items.len()), (1014, 1));
        let i = &r.items[0];
        assert_eq!(i.title, "全固体電池への応用");
        assert_eq!(i.authors, ["伊藤 洋行"]);
        assert_eq!(i.venue, "J（J-STAGE）");
        assert_eq!(i.link, "https://x/ja");
        assert_eq!(i.doi, "10.14888/jjfpss.55.6_258");
        assert!(i.id.is_empty());
    }

    #[test]
    fn reads_cinii_items() {
        let body = r#"{"opensearch:totalResults":2,"items":[{"title":"全固体電池","link":{"@id":"https://cir.nii.ac.jp/crid/1"},
          "dc:creator":["高田 和典"],"prism:publicationName":"化学装置","prism:publicationDate":"2018-09",
          "dc:identifier":[{"@type":"cir:DOI","@value":"10.1234/abc"}]},{"link":{"@id":"javascript:1"}}]}"#;
        let r = parse_cinii(body.as_bytes(), 0).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].doi, "10.1234/abc");
        assert_eq!(r.items[0].published, "2018-09");
    }
}
