// アップロードした PDF を #paper に描く（PDF.js）。
//
// - PDF.js は Mac のサーバーが /pdfjs/ で配信する（scripts/fetch_pdfjs.py）。端末から外部へはアクセスしない
// - PDF を開くまで、このファイルも PDF.js も読み込まない（wasm から import() で読む）
// - ページは画面に近づいたものから描く。各ページに文字のレイヤー（透明な文字）を重ね、
//   いつもの論文と同じように語・文を選べるようにする（選んだ文字は dom.rs の選択の監視が拾う）
// - 上の道具の行で拡大・縮小（幅に合わせた大きさが 100%）と、ページの色（自動・暗く・白）を変えられる。
//   どちらも localStorage に保存し、次に開く PDF にも使う。暗くするのは描いたページを CSS の filter で
//   反転するだけで、描き直さない（paper.css の .pdf-doc[data-dark]）

const PDFJS = "/pdfjs/build/pdf.min.mjs";
const WORKER = "/pdfjs/build/pdf.worker.min.mjs";
const CSS = "/pdfjs/web/pdf_viewer.css";

/** 拡大率の段階（1 = 幅に合わせる） */
const ZOOMS = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2, 2.5, 3];
const DARK_MODES = ["auto", "on", "off"];
const DARK_LABELS = { auto: "◐ 自動", on: "🌙 暗く", off: "☀ 白" };
const DARK_TITLES = {
  auto: "ページの色: アプリの配色に合わせる（押すと「暗く」）",
  on: "ページの色: いつも暗くする（押すと「白」）",
  off: "ページの色: いつも白（押すと「自動」）",
};
// iOS の Safari は大きすぎる canvas を描けないので、1 ページの画素数を抑える
const MAX_CANVAS_PIXELS = 16_000_000;

let lib = null;
let current = null; // { doc, observer }
let openSeq = 0;

function loadSetting(key, fallback, ok) {
  try {
    const v = localStorage.getItem(key);
    if (v !== null && ok(v)) return v;
  } catch (_) {}
  return fallback;
}

function saveSetting(key, value) {
  try {
    localStorage.setItem(key, String(value));
  } catch (_) {}
}

function savedZoom() {
  return Number(loadSetting("pdf-zoom", "1", (v) => ZOOMS.includes(Number(v))));
}

function savedDark() {
  return loadSetting("pdf-dark", "auto", (v) => DARK_MODES.includes(v));
}

async function pdfjs() {
  if (lib) return lib;
  try {
    lib = await import(PDFJS);
  } catch (e) {
    throw new Error(
      "PDF.js がサーバーにありません（Mac で python3 scripts/fetch_pdfjs.py を実行してください）",
    );
  }
  lib.GlobalWorkerOptions.workerSrc = WORKER;
  if (!document.querySelector(`link[href="${CSS}"]`)) {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.href = CSS;
    document.head.appendChild(link);
  }
  return lib;
}

/** 表示中の PDF を閉じる（読み込み中のものも止める）。 */
export function close() {
  openSeq += 1;
  if (current) {
    current.observer.disconnect();
    current.doc.destroy();
    current = null;
  }
}

/**
 * `url` の PDF を #paper の中に描く。ページ数を返す。
 * 失敗したら Error を投げる（メッセージは日本語）。
 */
export async function open(url) {
  close();
  const seq = openSeq;
  const paper = document.getElementById("paper");
  if (!paper) throw new Error("#paper がありません");
  const pdf = await pdfjs();
  const resp = await fetch(url, { credentials: "same-origin" });
  if (!resp.ok) {
    let msg = `PDF を取得できません（HTTP ${resp.status}）`;
    try {
      msg = (await resp.json()).error || msg;
    } catch (_) {}
    throw new Error(msg);
  }
  const data = new Uint8Array(await resp.arrayBuffer());
  const doc = await pdf.getDocument({ data, isEvalSupported: false }).promise;
  if (seq !== openSeq) {
    doc.destroy();
    return 0;
  }

  const root = document.createElement("div");
  root.className = "pdf-doc";
  root.dataset.dark = savedDark();
  const first = await doc.getPage(1);
  if (seq !== openSeq) {
    doc.destroy();
    return 0;
  }
  const base = first.getViewport({ scale: 1 });
  let zoom = savedZoom();
  // 幅に合わせた大きさ（100%）
  const fitScale = () => Math.max(200, paper.clientWidth - 32) / base.width;
  let scale = fitScale() * zoom;

  const bar = toolbar(root);
  paper.replaceChildren(root);

  const pages = [];
  for (let n = 1; n <= doc.numPages; n++) {
    const div = document.createElement("div");
    div.className = "pdf-page";
    div.dataset.page = String(n);
    // 描く前も高さを確保して、スクロールの位置がずれないようにする（1 ページ目の大きさで見積もる）
    div.style.width = `${base.width * scale}px`;
    div.style.height = `${base.height * scale}px`;
    root.appendChild(div);
    pages.push(div);
  }

  // 拡大率を変えるたびに増やす。古い大きさで描いている途中のものは捨てる
  let generation = 0;
  const rendered = new Set();
  const render = async (div) => {
    const n = Number(div.dataset.page);
    if (rendered.has(n)) return;
    rendered.add(n);
    const gen = generation;
    const stale = () => seq !== openSeq || gen !== generation;
    const page = await doc.getPage(n);
    if (stale()) return;
    const s = scale;
    const viewport = page.getViewport({ scale: s });
    div.style.width = `${viewport.width}px`;
    div.style.height = `${viewport.height}px`;
    div.style.setProperty("--scale-factor", String(s));
    div.style.setProperty("--total-scale-factor", String(s));
    div.style.setProperty("--user-unit", "1");
    const ratio = Math.min(
      window.devicePixelRatio || 1,
      2,
      Math.sqrt(MAX_CANVAS_PIXELS / (viewport.width * viewport.height)),
    );
    const canvas = document.createElement("canvas");
    canvas.width = Math.floor(viewport.width * ratio);
    canvas.height = Math.floor(viewport.height * ratio);
    canvas.style.width = `${viewport.width}px`;
    canvas.style.height = `${viewport.height}px`;
    // 描き終わるまでは前の canvas（拡大率を変えたときは引き伸ばしたもの）を見せておく
    await page.render({
      canvasContext: canvas.getContext("2d"),
      viewport,
      transform: ratio !== 1 ? [ratio, 0, 0, ratio, 0, 0] : null,
    }).promise;
    if (stale()) return;
    const text = document.createElement("div");
    text.className = "textLayer";
    div.replaceChildren(canvas, text);
    const layer = new pdf.TextLayer({
      textContentSource: page.streamTextContent(),
      container: text,
      viewport,
    });
    await layer.render();
  };

  const observer = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (e.isIntersecting) {
          render(e.target).catch((err) => console.error("PDF のページを描けません", err));
        }
      }
    },
    { root: paper, rootMargin: "800px 0px" },
  );

  const setZoom = (next) => {
    const nextScale = fitScale() * next;
    if (next === zoom && Math.abs(nextScale - scale) < 1e-6) return;
    // いま見ている位置（縦・横の割合）を保って大きさを変える
    const top = paper.scrollHeight > 0 ? paper.scrollTop / paper.scrollHeight : 0;
    const left = paper.scrollWidth > 0 ? paper.scrollLeft / paper.scrollWidth : 0;
    const ratio = nextScale / scale;
    zoom = next;
    scale = nextScale;
    saveSetting("pdf-zoom", zoom);
    generation += 1;
    rendered.clear();
    for (const div of pages) {
      const w = parseFloat(div.style.width) * ratio;
      const h = parseFloat(div.style.height) * ratio;
      div.style.width = `${w}px`;
      div.style.height = `${h}px`;
      // 文字のレイヤーは CSS の変数で大きさが決まるので、すぐ合わせる
      div.style.setProperty("--scale-factor", String(scale));
      div.style.setProperty("--total-scale-factor", String(scale));
      const canvas = div.querySelector("canvas");
      if (canvas) {
        canvas.style.width = `${w}px`;
        canvas.style.height = `${h}px`;
      }
    }
    paper.scrollTop = top * paper.scrollHeight;
    paper.scrollLeft = left * paper.scrollWidth;
    bar.update(zoom);
    // 見えているページから描き直す（observe し直すと、交わっているものがすぐ通知される）
    observer.disconnect();
    pages.forEach((p) => observer.observe(p));
  };
  bar.onZoom = (dir) => {
    // 0 は「幅に合わせる」（画面の幅が変わったあとも押せば合わせ直す）
    if (dir === 0) return setZoom(1);
    const i = ZOOMS.indexOf(zoom);
    const j = Math.min(ZOOMS.length - 1, Math.max(0, (i < 0 ? ZOOMS.indexOf(1) : i) + dir));
    setZoom(ZOOMS[j]);
  };
  bar.update(zoom);

  pages.forEach((p) => observer.observe(p));
  current = { doc, observer, pages };
  paper.scrollTop = 0;
  paper.scrollLeft = 0;
  return doc.numPages;
}

/** 画面のいちばん上に見えているページの番号（1 から）。PDF を開いていなければ 0。 */
export function currentPage() {
  const paper = document.getElementById("paper");
  if (!current || !paper) return 0;
  const top = paper.getBoundingClientRect().top;
  for (const div of current.pages) {
    // ページの下の端が画面の上の端より下にある、最初のページ
    if (div.getBoundingClientRect().bottom > top + 1) return Number(div.dataset.page);
  }
  return current.pages.length;
}

/** `n` ページ目（1 から）の頭まで移る。範囲の外なら最後か最初のページ。 */
export function scrollToPage(n) {
  const paper = document.getElementById("paper");
  if (!current || !paper || current.pages.length === 0) return;
  const i = Math.min(current.pages.length, Math.max(1, n)) - 1;
  const div = current.pages[i];
  paper.scrollTop += div.getBoundingClientRect().top - paper.getBoundingClientRect().top;
}

/** 拡大・縮小とページの色を変える道具の行を `root` の先頭に置く。 */
function toolbar(root) {
  const bar = document.createElement("div");
  bar.className = "pdf-toolbar";
  const api = { onZoom: () => {}, update: () => {} };
  const button = (label, title, onClick) => {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = label;
    b.title = title;
    b.setAttribute("aria-label", title);
    b.addEventListener("click", onClick);
    bar.appendChild(b);
    return b;
  };
  const out = button("−", "縮小", () => api.onZoom(-1));
  const level = button("100%", "幅に合わせる", () => api.onZoom(0));
  level.className = "pdf-zoom-level";
  const into = button("＋", "拡大", () => api.onZoom(1));
  const dark = button("", "", () => {
    const i = DARK_MODES.indexOf(root.dataset.dark);
    root.dataset.dark = DARK_MODES[(i + 1) % DARK_MODES.length];
    saveSetting("pdf-dark", root.dataset.dark);
    showDark();
  });
  dark.className = "pdf-dark";
  const showDark = () => {
    const mode = root.dataset.dark;
    dark.textContent = DARK_LABELS[mode];
    dark.title = DARK_TITLES[mode];
    dark.setAttribute("aria-label", DARK_TITLES[mode]);
  };
  showDark();
  api.update = (zoom) => {
    level.textContent = `${Math.round(zoom * 100)}%`;
    out.disabled = zoom <= ZOOMS[0];
    into.disabled = zoom >= ZOOMS[ZOOMS.length - 1];
  };
  root.appendChild(bar);
  return api;
}

/** 1 つの PDF をアップロードする。成功なら PdfItem（JSON）、失敗なら Error を投げる。 */
async function uploadOne(file) {
  let resp;
  try {
    resp = await fetch(`/api/pdfs?name=${encodeURIComponent(file.name)}`, {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/pdf" },
      body: file,
    });
  } catch (e) {
    throw new Error(`アップロードできません（${e.message || e}）`);
  }
  const body = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    throw new Error(
      body.error ||
        (resp.status === 413 ? "PDF が大きすぎます" : `アップロードできません（HTTP ${resp.status}）`),
    );
  }
  return body;
}

/**
 * PDF ファイルを選んで（複数可）1 つずつ順にアップロードする。
 * 選ばなければ null、そうでなければ { items: PdfItem[], errors: [{ name, error }] }。
 * onProgress(done, total, name) を、各ファイルを送り始める前に呼ぶ。
 */
export function pickAndUpload(onProgress) {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "application/pdf,.pdf";
    input.multiple = true;
    input.style.display = "none";
    document.body.appendChild(input);
    input.addEventListener("change", async () => {
      const files = Array.from(input.files || []);
      input.remove();
      if (files.length === 0) return resolve(null);
      const items = [];
      const errors = [];
      // サーバーと保存領域に負担をかけないよう、1 つずつ送る
      for (let i = 0; i < files.length; i++) {
        const file = files[i];
        if (typeof onProgress === "function") onProgress(i, files.length, file.name);
        try {
          items.push(await uploadOne(file));
        } catch (e) {
          errors.push({ name: file.name, error: e.message || String(e) });
        }
      }
      resolve({ items, errors });
    });
    input.addEventListener("cancel", () => {
      input.remove();
      resolve(null);
    });
    input.click();
  });
}
