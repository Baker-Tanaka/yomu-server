//! 共有リンク・引用・QR と、共有公開の要求。

use eframe::egui;

use super::paper::{begin_open, fail_open, open_pdf_at};
use super::{PaperStatus, Shared, SharedRef, open_paper, toast};
use crate::dom;

/// 共有リンクで開いた論文があれば開く（ログインしてから 1 度だけ）。
pub fn open_pending_share(this: &SharedRef, ctx: &egui::Context) {
    let pdf = this.borrow_mut().pending_pdf_share.take();
    if let Some(target) = pdf {
        dom::clear_share_link();
        open_shared_pdf(this, ctx, target);
        return;
    }
    let Some(target) = this.borrow_mut().pending_share.take() else {
        return;
    };
    dom::clear_share_link();
    this.borrow_mut().share_jump = target.position;
    open_paper(this, ctx, target.paper_url);
}

/// PDF の共有リンクを開く（サーバーが自分の PDF に加えてから描く）。
pub fn open_shared_pdf(
    this: &SharedRef,
    ctx: &egui::Context,
    target: paper_reader_shared::share::PdfShareTarget,
) {
    let opening = begin_open(this, false);
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::import_shared_pdf(&target.key).await;
        if result.is_ok() {
            crate::pdf_view::mark_list_stale();
        }
        if !opening.is_current(&this.borrow()) {
            return;
        }
        match result {
            Ok(item) => {
                open_pdf_at(&this, &ctx, opening, item, target.page, None, target.quote);
            }
            Err(e) => {
                fail_open(&mut this.borrow_mut(), e);
                ctx.request_repaint();
            }
        }
    });
}

/// 共有するもの
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareKind {
    /// 読んでいる位置（選択中の段落、無ければ画面のいちばん上の段落）をこのアプリで開くリンク
    Position,
    /// 論文をこのアプリで開くリンク
    Paper,
    /// 元の論文の URL（arXiv など。アプリの外でも開ける）
    Source,
}

/// 表示中の論文のリンクをクリップボードに入れる（ボタンを押した処理の中で呼ぶ）。
pub fn copy_share_link(this: &SharedRef, ctx: &egui::Context, kind: ShareKind) {
    use paper_reader_shared::share::{SharePosition, ShareTarget, share_query, snippet_hash};
    let pdf_share = this.borrow().current_pdf_share();
    if let Some(share) = pdf_share {
        copy_pdf_share_link(this, ctx, kind, share);
        return;
    }
    let source_url = match &this.borrow().paper {
        PaperStatus::Loaded { source_url, .. } => source_url.clone(),
        _ => return,
    };
    let text = match kind {
        ShareKind::Source => Some(source_url),
        ShareKind::Paper | ShareKind::Position => {
            let position = if kind == ShareKind::Position {
                let use_selection = this.borrow().selection.is_some();
                match dom::reading_line(use_selection) {
                    Some(line) => Some(SharePosition {
                        block: line.block,
                        hash: snippet_hash(&dom::snippet_key(&line.snippet)),
                        quote: String::new(),
                    }),
                    None => {
                        this.borrow_mut().share_message =
                            Some((false, "リンクにする行が見つかりません".into()));
                        return;
                    }
                }
            } else {
                None
            };
            dom::origin().map(|origin| {
                format!(
                    "{origin}/{}",
                    share_query(&ShareTarget {
                        paper_url: source_url,
                        position,
                    })
                )
            })
        }
    };
    let Some(text) = text else {
        this.borrow_mut().share_message = Some((false, "リンクを作れません".into()));
        return;
    };
    copy_to_clipboard(this, ctx, text);
}

/// 表示中の PDF のリンクをクリップボードに入れる。論文の URL から開いた PDF（ChemRxiv など）は、論文のリンクにする。
fn copy_pdf_share_link(
    this: &SharedRef,
    ctx: &egui::Context,
    kind: ShareKind,
    (_, key, paper_url): (i64, String, Option<String>),
) {
    use paper_reader_shared::share::{PdfShareTarget, ShareTarget, pdf_share_query, share_query};
    let page = if kind == ShareKind::Position {
        match crate::pdf_app::current_page() {
            Some(p) => Some(p),
            None => {
                this.borrow_mut().share_message =
                    Some((false, "リンクにするページが見つかりません".into()));
                return;
            }
        }
    } else {
        None
    };
    let text = match (kind, paper_url) {
        (ShareKind::Source, Some(url)) => Some(url),
        (ShareKind::Source, None) => None,
        // 論文の PDF は、ページの位置が要らなければ論文のリンクにする（受け取った人は論文として開ける）
        (ShareKind::Paper, Some(url)) => dom::origin().map(|origin| {
            format!(
                "{origin}/{}",
                share_query(&ShareTarget {
                    paper_url: url,
                    position: None,
                })
            )
        }),
        _ if paper_reader_shared::pdf::is_share_key(&key) => {
            register_pdf_link(this, ctx, &key);
            dom::origin().map(|origin| {
                format!(
                    "{origin}/{}",
                    pdf_share_query(&PdfShareTarget {
                        key,
                        page,
                        quote: String::new(),
                    })
                )
            })
        }
        _ => None,
    };
    let Some(text) = text else {
        this.borrow_mut().share_message = Some((false, "リンクを作れません".into()));
        return;
    };
    copy_to_clipboard(this, ctx, text);
}

/// 選んだ文字を、その位置を開くリンクと一緒に引用の形でクリップボードに入れる（#93）。
/// HTML は選んだ段落、PDF は選んだページへのリンクに選んだ文字を入れ、開いた人の画面でその文字に印を付ける。
/// ボタンを押した処理の中で呼ぶ。
pub fn copy_quote(
    this: &SharedRef,
    ctx: &egui::Context,
    quote: &str,
    format: paper_reader_shared::share::CiteFormat,
) {
    use paper_reader_shared::share::{
        PdfShareTarget, SharePosition, ShareTarget, citation, link_quote, pdf_share_query,
        share_query, snippet_hash,
    };
    let quote = quote.trim();
    if quote.is_empty() {
        toast(this, ctx, "引用する文字を選んでください", true);
        return;
    }
    let Some(origin) = dom::origin() else {
        toast(this, ctx, "リンクを作れません", true);
        return;
    };
    let title = match &this.borrow().paper {
        PaperStatus::Loaded { title, .. } => title.clone(),
        _ => return,
    };
    let pdf_share = this.borrow().current_pdf_share();
    let link = if let Some((_, key, _)) = pdf_share {
        if !paper_reader_shared::pdf::is_share_key(&key) {
            toast(this, ctx, "この PDF はリンクにできません", true);
            return;
        }
        let page = crate::pdf_app::selected_quote()
            .map(|(page, _)| page)
            .or_else(crate::pdf_app::current_page);
        register_pdf_link(this, ctx, &key);
        format!(
            "{origin}/{}",
            pdf_share_query(&PdfShareTarget {
                key,
                page,
                quote: link_quote(quote),
            })
        )
    } else {
        let source_url = match &this.borrow().paper {
            PaperStatus::Loaded { source_url, .. } => source_url.clone(),
            _ => return,
        };
        let Some(line) = dom::reading_line(true) else {
            toast(this, ctx, "選んだ所の段落が見つかりません", true);
            return;
        };
        format!(
            "{origin}/{}",
            share_query(&ShareTarget {
                paper_url: source_url,
                position: Some(SharePosition {
                    block: line.block,
                    hash: snippet_hash(&dom::snippet_key(&line.snippet)),
                    quote: link_quote(quote),
                }),
            })
        )
    };
    let text = citation(format, quote, &title, &link);
    let Some(promise) = dom::write_clipboard(&text) else {
        toast(
            this,
            ctx,
            "この接続ではクリップボードを使えません（HTTPS で開いてください）",
            true,
        );
        return;
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
            toast(&this, &ctx, "引用とリンクをコピーしました", false);
        } else {
            toast(&this, &ctx, "コピーできません", true);
        }
    });
}

/// 表示中の論文を QR にして見せる（#96）。論文の ID・題名・著者と、自分のタグ・メモを運ぶ。
pub fn show_paper_qr(this: &SharedRef, ctx: &egui::Context) {
    use paper_reader_shared::paper_packet::{PaperPacket, encode_paper};
    let (id, title) = match &this.borrow().paper {
        PaperStatus::Loaded { id, title, .. } => (id.clone(), title.clone()),
        _ => return,
    };
    let key = paper_reader_shared::library::arxiv_base_id(&id)
        .unwrap_or(&id)
        .to_string();
    let packet = PaperPacket {
        id: key.clone(),
        title: title.clone(),
        authors: crate::mylib_view::cached_authors(&key),
        tags: crate::mylib_view::cached_tags(&key),
        note: crate::note_view::cached_mine(&key).unwrap_or_default(),
    };
    let result = encode_paper(&packet, paper_reader_shared::issue_qr::QR_CHUNK_CHARS)
        .and_then(|chunks| crate::paper_qr::open(&chunks, &title));
    if let Err(e) = result {
        toast(this, ctx, format!("QR にできません: {e}"), true);
    }
}

/// 共有リンク（QR で読んだものなど）の論文を開く。位置があればそこへ移る。
pub fn open_share_target(
    this: &SharedRef,
    ctx: &egui::Context,
    target: paper_reader_shared::share::ShareTarget,
) {
    this.borrow_mut().share_jump = target.position;
    open_paper(this, ctx, target.paper_url);
}

/// PDF のリンクを受け取った人が開けるよう、リンクだけの共有として記録する（一覧には出さない）。
fn register_pdf_link(this: &SharedRef, ctx: &egui::Context, key: &str) {
    let req = paper_reader_shared::publish::SharePut {
        kind: paper_reader_shared::publish::PublishKind::Pdf,
        ref_id: key.to_string(),
        title: String::new(),
        authors: vec![],
        note: String::new(),
        listed: false,
        groups: vec![],
        days: None,
        meta_only: false,
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::put_share(&req).await {
            toast(&this, &ctx, format!("リンクを共有できません: {e}"), true);
        }
    });
}

/// 論文ライブラリのツリーを Markdown でクリップボードに入れる。
pub fn copy_library_tree(this: &SharedRef, ctx: &egui::Context) {
    let text = paper_reader_shared::share::tree_markdown(&this.borrow().library.nodes);
    if text.is_empty() {
        this.borrow_mut().share_message =
            Some((false, "論文グラフに保存した論文がありません".into()));
        return;
    }
    copy_to_clipboard(this, ctx, text);
}

pub(crate) fn copy_to_clipboard(this: &SharedRef, ctx: &egui::Context, text: String) {
    this.borrow_mut().share_message = None;
    let Some(promise) = dom::write_clipboard(&text) else {
        this.borrow_mut().share_message = Some((
            false,
            "この接続ではクリップボードを使えません（HTTPS で開いてください）".into(),
        ));
        return;
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let ok = wasm_bindgen_futures::JsFuture::from(promise).await.is_ok();
        this.borrow_mut().share_message = Some(if ok {
            (true, "\u{E182} コピーしました".into())
        } else {
            (false, "コピーできません".into())
        });
        ctx.request_repaint();
    });
}

/// 表示中の論文・PDF を全員に公開する要求（開けない形なら None）。
pub fn publish_request(s: &Shared) -> Option<paper_reader_shared::publish::SharePut> {
    use paper_reader_shared::publish::{PublishKind, SharePut};
    let (id, title) = s.paper_ref()?;
    if let Some((_, key, paper_url)) = s.current_pdf_share() {
        // 論文のサイトから取ってきた PDF は、論文として公開する（受け取った人もサイトの論文として開ける）
        let paper_id = paper_url
            .as_deref()
            .and_then(paper_id_from_url)
            .filter(|i| paper_reader_shared::is_openable_paper_id(i));
        return Some(match paper_id {
            Some(pid) => SharePut {
                kind: PublishKind::Paper,
                ref_id: pid,
                title,
                authors: vec![],
                note: String::new(),
                listed: true,
                groups: vec![],
                days: None,
                meta_only: false,
            },
            None => SharePut {
                kind: PublishKind::Pdf,
                ref_id: key,
                title,
                authors: vec![],
                note: String::new(),
                listed: true,
                groups: vec![],
                days: None,
                meta_only: false,
            },
        });
    }
    if paper_reader_shared::pdf::pdf_id_of(&id).is_some() {
        return None;
    }
    Some(SharePut {
        kind: PublishKind::Paper,
        ref_id: id,
        title,
        authors: vec![],
        note: String::new(),
        listed: true,
        groups: vec![],
        days: None,
        meta_only: false,
    })
}

/// 論文のページの URL から、この画面の論文 ID（arXiv・bioRxiv・medRxiv・ChemRxiv）。
fn paper_id_from_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let host = host.trim_start_matches("www.");
    match host {
        "arxiv.org" => path
            .strip_prefix("abs/")
            .or_else(|| path.strip_prefix("pdf/"))
            .map(|id| id.trim_end_matches(".pdf").to_string()),
        "biorxiv.org" | "medrxiv.org" => {
            // content/10.1101/2024.01.15.575123v2.full.pdf → 2024.01.15.575123
            let rest = path.strip_prefix("content/10.1101/")?;
            let suffix: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let suffix = suffix.trim_end_matches('.');
            let prefix = if host == "biorxiv.org" {
                paper_reader_shared::BIORXIV_ID_PREFIX
            } else {
                paper_reader_shared::MEDRXIV_ID_PREFIX
            };
            (!suffix.is_empty()).then(|| format!("{prefix}{suffix}"))
        }
        "chemrxiv.org" => path
            .strip_prefix("engage/chemrxiv/article-details/")
            .map(|id| format!("{}{id}", paper_reader_shared::CHEMRXIV_ID_PREFIX)),
        _ => None,
    }
}
