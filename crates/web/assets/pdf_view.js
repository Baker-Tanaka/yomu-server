// アップロードした PDF を #paper に描く（PDF.js）。
//
// - PDF.js は Mac のサーバーが /pdfjs/ で配信する（scripts/fetch_pdfjs.py）。端末から外部へはアクセスしない
// - PDF を開くまで、このファイルも PDF.js も読み込まない（wasm から import() で読む）
// - ページは画面に近づいたものから描く。各ページに文字のレイヤー（透明な文字）を重ね、
//   いつもの論文と同じように語・文を選べるようにする（選んだ文字は dom.rs の選択の監視が拾う）

const PDFJS = "/pdfjs/build/pdf.min.mjs";
const WORKER = "/pdfjs/build/pdf.worker.min.mjs";
const CSS = "/pdfjs/web/pdf_viewer.css";

let lib = null;
let current = null; // { doc, observer, token }
let openSeq = 0;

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
  paper.replaceChildren(root);
  const width = Math.max(200, paper.clientWidth - 32);
  const first = await doc.getPage(1);
  const base = first.getViewport({ scale: 1 });
  const scale = width / base.width;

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

  const rendered = new Set();
  const render = async (div) => {
    const n = Number(div.dataset.page);
    if (rendered.has(n)) return;
    rendered.add(n);
    const page = await doc.getPage(n);
    if (seq !== openSeq) return;
    const viewport = page.getViewport({ scale });
    div.style.width = `${viewport.width}px`;
    div.style.height = `${viewport.height}px`;
    div.style.setProperty("--scale-factor", String(scale));
    div.style.setProperty("--total-scale-factor", String(scale));
    div.style.setProperty("--user-unit", "1");
    const ratio = Math.min(window.devicePixelRatio || 1, 2);
    const canvas = document.createElement("canvas");
    canvas.width = Math.floor(viewport.width * ratio);
    canvas.height = Math.floor(viewport.height * ratio);
    canvas.style.width = `${viewport.width}px`;
    canvas.style.height = `${viewport.height}px`;
    const text = document.createElement("div");
    text.className = "textLayer";
    div.replaceChildren(canvas, text);
    await page.render({
      canvasContext: canvas.getContext("2d"),
      viewport,
      transform: ratio !== 1 ? [ratio, 0, 0, ratio, 0, 0] : null,
    }).promise;
    if (seq !== openSeq) return;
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
  pages.forEach((p) => observer.observe(p));
  current = { doc, observer };
  paper.scrollTop = 0;
  return doc.numPages;
}

/** PDF ファイルを選んでアップロードする。選ばなければ null、成功なら PdfItem（JSON）。 */
export function pickAndUpload() {
  return new Promise((resolve, reject) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "application/pdf,.pdf";
    input.style.display = "none";
    document.body.appendChild(input);
    input.addEventListener("change", async () => {
      const file = input.files && input.files[0];
      input.remove();
      if (!file) return resolve(null);
      try {
        const resp = await fetch(`/api/pdfs?name=${encodeURIComponent(file.name)}`, {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/pdf" },
          body: file,
        });
        const body = await resp.json().catch(() => ({}));
        if (!resp.ok) {
          return reject(
            new Error(
              body.error ||
                (resp.status === 413
                  ? "PDF が大きすぎます"
                  : `アップロードできません（HTTP ${resp.status}）`),
            ),
          );
        }
        resolve(body);
      } catch (e) {
        reject(new Error(`アップロードできません（${e.message || e}）`));
      }
    });
    input.addEventListener("cancel", () => {
      input.remove();
      resolve(null);
    });
    input.click();
  });
}
