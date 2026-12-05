//! `GET /api/library/citations?paper_id=` — arXiv の論文の参考文献を取り出す（論文ライブラリの引用グラフ）。
//!
//! 本文は `/api/paper` と同じキャッシュを使い、無ければ arXiv の HTML 版を取ってきてキャッシュする
//! （そのあと論文を開くときは取り直さない）。LLM は使わない。見た論文としては記録しない。
//! 参考文献は LaTeXML の `ltx_bibitem` から取り、arXiv ID と題名は書式から確かに分かるものだけを返す。

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use paper_reader_shared::citations::{
    CitationsQuery, CitationsResponse, CitedPaper, MAX_CITATION_TEXT_CHARS, MAX_CITATIONS,
};
use paper_reader_shared::library::arxiv_base_id;
use paper_reader_shared::{cited_arxiv_id, cited_title, normalize_whitespace};
use scraper::{ElementRef, Html, Selector};

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};
use crate::read_later::valid_openable_base_id;

pub async fn get_citations(
    State(state): State<AppState>,
    _user: CurrentUser,
    query: Result<Query<CitationsQuery>, QueryRejection>,
) -> AppResult<Json<CitationsResponse>> {
    let Query(q) =
        query.map_err(|_| AppError::BadRequest("paper_id パラメータを指定してください".into()))?;
    let id = valid_openable_base_id(&q.paper_id)?.to_string();
    if !paper_reader_shared::is_arxiv_id(&id) {
        return Err(AppError::BadRequest(
            "参考文献を取り出せるのは arXiv の論文だけです".into(),
        ));
    }
    let paper = match crate::paper::load_arxiv_paper(&state, &id).await {
        Ok(p) => p,
        Err(AppError::NotFound(_)) => {
            return Err(AppError::NotFound(
                "この論文には HTML 版が無いため、参考文献を取り出せません（本文は PDF で読めます）"
                    .into(),
            ));
        }
        Err(e) => return Err(e),
    };
    let title = paper.title.clone();
    let self_id = id.clone();
    let citations = tokio::task::spawn_blocking(move || extract_citations(&paper.html, &self_id))
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    tracing::info!(paper_id = %id, count = citations.len(), "citations");
    Ok(Json(CitationsResponse {
        paper_id: id,
        title,
        citations,
    }))
}

/// 無害化した本文 HTML から参考文献を取り出す。`self_id`（その論文自身）を指す参考文献の arXiv ID は捨てる。
pub fn extract_citations(html: &str, self_id: &str) -> Vec<CitedPaper> {
    let doc = Html::parse_fragment(html);
    let (Ok(item_sel), Ok(tag_sel), Ok(block_sel), Ok(link_sel)) = (
        Selector::parse(".ltx_bibitem"),
        Selector::parse(".ltx_tag_bibitem"),
        Selector::parse(".ltx_bibblock"),
        Selector::parse("a[href]"),
    ) else {
        return Vec::new();
    };
    let text = |el: ElementRef| normalize_whitespace(&el.text().collect::<String>());
    doc.select(&item_sel)
        .take(MAX_CITATIONS)
        .filter_map(|item| {
            let label = item.select(&tag_sel).next().map(text).unwrap_or_default();
            let mut blocks: Vec<String> = item
                .select(&block_sel)
                .map(text)
                .filter(|b| !b.is_empty())
                .collect();
            if blocks.is_empty() {
                let all = text(item);
                let all = all.strip_prefix(label.as_str()).unwrap_or(&all).trim();
                if all.is_empty() {
                    return None;
                }
                blocks.push(all.to_string());
            }
            // 参考文献の中の arXiv へのリンクか、文字で書かれた arXiv ID
            let linked = item
                .select(&link_sel)
                .filter_map(|a| a.value().attr("href"))
                .filter(|h| h.contains("arxiv.org/"))
                .find_map(cited_arxiv_id);
            let arxiv_id = linked
                .or_else(|| cited_arxiv_id(&blocks.join(" ")))
                .and_then(|id| arxiv_base_id(&id).map(str::to_string))
                .filter(|id| id != self_id);
            Some(CitedPaper {
                label,
                title: cited_title(&blocks),
                arxiv_id,
                text: blocks
                    .join(" ")
                    .chars()
                    .take(MAX_CITATION_TEXT_CHARS)
                    .collect(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r##"
      <p>Body text <a href="#bib.bib1">[1]</a>.</p>
      <section class="ltx_bibliography"><ul class="ltx_biblist">
        <li id="bib.bib1" class="ltx_bibitem"><span class="ltx_tag ltx_tag_bibitem">[1]</span>
          <span class="ltx_bibblock">A. Vaswani, N. Shazeer.</span>
          <span class="ltx_bibblock">Attention is all you need.</span>
          <span class="ltx_bibblock">In NeurIPS, 2017. <a href="https://arxiv.org/abs/1706.03762v7">arXiv</a></span></li>
        <li id="bib.bib2" class="ltx_bibitem"><span class="ltx_tag ltx_tag_bibitem">[2]</span>
          <span class="ltx_bibblock">J. Devlin. “BERT: Pre-training of deep bidirectional transformers,” arXiv:1810.04805, 2018.</span></li>
        <li id="bib.bib3" class="ltx_bibitem"><span class="ltx_tag ltx_tag_bibitem">[3]</span>
          <span class="ltx_bibblock">R. Sutton.</span><span class="ltx_bibblock">Reinforcement Learning: An Introduction.</span>
          <span class="ltx_bibblock">MIT Press, 2018.</span></li>
        <li id="bib.bib4" class="ltx_bibitem"><span class="ltx_tag ltx_tag_bibitem">[4]</span>
          <span class="ltx_bibblock">Ourselves. Earlier version, arXiv:2509.19480.</span></li>
        <li id="bib.bib5" class="ltx_bibitem"></li>
      </ul></section>"##;

    #[test]
    fn extracts_bib_items() {
        let c = extract_citations(HTML, "2509.19480");
        assert_eq!(c.len(), 4);
        assert_eq!(c[0].label, "[1]");
        assert_eq!(c[0].arxiv_id.as_deref(), Some("1706.03762"));
        assert_eq!(c[0].title.as_deref(), Some("Attention is all you need"));
        assert_eq!(c[1].arxiv_id.as_deref(), Some("1810.04805"));
        assert_eq!(
            c[1].title.as_deref(),
            Some("BERT: Pre-training of deep bidirectional transformers")
        );
        assert_eq!(c[2].arxiv_id, None);
        assert_eq!(
            c[2].title.as_deref(),
            Some("Reinforcement Learning: An Introduction")
        );
        assert!(c[2].text.starts_with("R. Sutton. Reinforcement"));
        // 自分自身は arXiv ID を付けない（グラフで自分に戻る線を作らない）
        assert_eq!(c[3].arxiv_id, None);
    }

    #[test]
    fn no_bibliography() {
        assert!(extract_citations("<p>no references</p>", "1").is_empty());
    }
}
