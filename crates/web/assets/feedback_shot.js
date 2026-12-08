// 不具合・要望に添えるスクリーンショット（feedback_shot.rs が import() する。報告を書くときだけ読み込む）。
//
// 画面は 2 つの層でできている: 本文などの DOM と、解説ペインの egui の canvas（WebGL）。
// - egui の側は wasm が eframe のスクリーンショット（RGBA）で渡す
// - DOM の側は、見えている部分だけを複製して SVG の foreignObject に入れ、canvas に描く
//   （画像・PDF のページは data URL にして埋め込む。SVG の画像は外のファイルを読めないため）
// - foreignObject を描けない・canvas が汚染される（古い Safari）ときは、見えている文字と画像を直接描く簡易版にする
// 最後に 2 つを重ね、長辺 MAX_SIDE までに縮めて JPEG にする。

const MAX_SIDE = 1800;
const QUALITY = 0.85;
const FAB_ID = "feedback-fab";
const SVG_NS = "http://www.w3.org/2000/svg";
const XHTML_NS = "http://www.w3.org/1999/xhtml";

function canvas2d(w, h) {
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(w));
  c.height = Math.max(1, Math.round(h));
  return [c, c.getContext("2d")];
}

function visible(rect, vw, vh) {
  return rect.bottom > 0 && rect.top < vh && rect.right > 0 && rect.left < vw && rect.width > 0 && rect.height > 0;
}

function toBlob(canvas, type, quality) {
  return new Promise((resolve, reject) =>
    canvas.toBlob((b) => (b ? resolve(b) : reject(new Error("画像にできません"))), type, quality),
  );
}

function loadImage(src) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("画像を読めません"));
    img.src = src;
  });
}

// 同じオリジンの画像・canvas を data URL にする（読めなければ null）
function dataUrlOf(el) {
  try {
    if (el instanceof HTMLCanvasElement) return el.toDataURL("image/png");
    if (el instanceof HTMLImageElement && el.complete && el.naturalWidth > 0) {
      const scale = Math.min(1, 1200 / Math.max(el.naturalWidth, el.naturalHeight));
      const [c, g] = canvas2d(el.naturalWidth * scale, el.naturalHeight * scale);
      g.drawImage(el, 0, 0, c.width, c.height);
      return c.toDataURL("image/png");
    }
  } catch (e) {
    // 別のオリジンの画像などで汚染された
  }
  return null;
}

// 本文などの DOM を、見えている範囲だけ複製する（orig と clone を同じ形でたどる）
function pruneClone(orig, clone, vw, vh) {
  // スクロールしている要素は、中身をずらして同じ位置に見せる
  if (orig.scrollTop > 0 || orig.scrollLeft > 0) {
    clone.style.overflow = "hidden";
    for (const child of clone.children) {
      child.style.transform = `translate(${-orig.scrollLeft}px, ${-orig.scrollTop}px)`;
    }
  }
  const oc = orig.children;
  const cc = clone.children;
  for (let i = oc.length - 1; i >= 0; i--) {
    const o = oc[i];
    const c = cc[i];
    if (!c) continue;
    if (o.id === FAB_ID || o.tagName === "SCRIPT" || o.id === "egui_canvas") {
      c.remove();
      continue;
    }
    const rect = o.getBoundingClientRect();
    const style = getComputedStyle(o);
    if (style.display === "none") continue;
    const block = /^(block|flex|grid|table|list-item|flow-root)$/.test(style.display) && style.position === "static";
    if (!visible(rect, vw, vh) && block) {
      // 画面の外の段落は、同じ高さの空の箱にする（レイアウトを保ったまま軽くする）
      const shell = c.cloneNode(false);
      shell.style.boxSizing = "border-box";
      shell.style.height = `${rect.height}px`;
      shell.style.overflow = "hidden";
      c.replaceWith(shell);
      continue;
    }
    if (o instanceof HTMLCanvasElement || o instanceof HTMLImageElement) {
      const url = dataUrlOf(o);
      const img = document.createElement("img");
      img.setAttribute("style", o.getAttribute("style") || "");
      img.className = o.className;
      img.style.width = `${rect.width}px`;
      img.style.height = `${rect.height}px`;
      if (url) img.src = url;
      c.replaceWith(img);
      continue;
    }
    if (o.tagName === "INPUT" || o.tagName === "TEXTAREA") {
      c.setAttribute("value", o.value);
      if (o.tagName === "TEXTAREA") c.textContent = o.value;
    }
    pruneClone(o, c, vw, vh);
  }
}

// 画面の骨組み（本文の列・解説ペインなど）は、今の位置と大きさに固定する。
// SVG の中では dvh やスマホのシートの高さ（JS が決める）が同じに計算されないため
const PINNED = ["top-edge", "layout", "paper-column", "splitter", "explain-pane"];

function pinLayout(clone) {
  for (const id of PINNED) {
    const orig = document.getElementById(id);
    const el = clone.querySelector(`#${id}`);
    if (!orig || !el) continue;
    const r = orig.getBoundingClientRect();
    if (getComputedStyle(orig).display === "none") continue;
    Object.assign(el.style, {
      position: "fixed",
      left: `${r.left}px`,
      top: `${r.top}px`,
      width: `${r.width}px`,
      height: `${r.height}px`,
      margin: "0",
      boxSizing: "border-box",
      transform: "none",
    });
  }
}

function cssText() {
  let out = "";
  for (const sheet of document.styleSheets) {
    try {
      for (const rule of sheet.cssRules) out += rule.cssText + "\n";
    } catch (e) {
      // 別のオリジンのスタイルは読めない
    }
  }
  return out;
}

function customProperties() {
  const cs = getComputedStyle(document.documentElement);
  let out = "";
  for (let i = 0; i < cs.length; i++) {
    const name = cs[i];
    if (name.startsWith("--")) out += `${name}:${cs.getPropertyValue(name)};`;
  }
  return out;
}

async function drawDomWithSvg(g, vw, vh, scale) {
  const body = document.body;
  const clone = body.cloneNode(true);
  pruneClone(body, clone, vw, vh);
  pinLayout(clone);
  clone.setAttribute("xmlns", XHTML_NS);
  clone.setAttribute(
    "style",
    `${body.getAttribute("style") || ""};${customProperties()};margin:0;width:${vw}px;height:${vh}px;overflow:hidden;`,
  );
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("xmlns", SVG_NS);
  svg.setAttribute("width", String(vw));
  svg.setAttribute("height", String(vh));
  const theme = document.documentElement.dataset.theme;
  if (theme) svg.setAttribute("data-theme", theme);
  const style = document.createElementNS(SVG_NS, "style");
  style.textContent = cssText();
  svg.appendChild(style);
  const fo = document.createElementNS(SVG_NS, "foreignObject");
  fo.setAttribute("x", "0");
  fo.setAttribute("y", "0");
  fo.setAttribute("width", "100%");
  fo.setAttribute("height", "100%");
  fo.appendChild(clone);
  svg.appendChild(fo);
  const xml = new XMLSerializer().serializeToString(svg);
  // blob: URL の SVG（foreignObject 入り）は Chrome が canvas を汚染するので、data: URL で読む
  const img = await loadImage(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(xml)}`);
  if (img.decode) await img.decode().catch(() => {});
  // 別の canvas に描いて、汚染されていないか確かめてから重ねる（汚染された canvas は元に戻せない）
  const [tmp, tg] = canvas2d(vw * scale, vh * scale);
  // Safari は SVG の中の画像を 1 回目に描かないことがあるので、少し待ってから描き直す
  tg.drawImage(img, 0, 0, tmp.width, tmp.height);
  await new Promise((r) => setTimeout(r, 60));
  tg.drawImage(img, 0, 0, tmp.width, tmp.height);
  // 汚染されていれば、ここで例外になる（呼び出し側で簡易版に切り替える）
  tg.getImageData(0, 0, 1, 1);
  g.drawImage(tmp, 0, 0);
}

// 簡易版: 見えている文字（語ごとの位置）と画像・canvas だけを直接描く
function drawDomFallback(g, vw, vh, scale) {
  g.save();
  g.scale(scale, scale);
  const root = document.getElementById("paper-column") || document.body;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  let node;
  while ((node = walker.nextNode())) {
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node;
      if (el.id === FAB_ID) continue;
      if (el instanceof HTMLImageElement || el instanceof HTMLCanvasElement) {
        const r = el.getBoundingClientRect();
        if (!visible(r, vw, vh)) continue;
        // 別のオリジンの画像は canvas を汚染するので描かない
        const src = el instanceof HTMLImageElement ? el.currentSrc || el.src : location.href;
        if (!src.startsWith(location.origin) && !src.startsWith("data:")) continue;
        try {
          g.drawImage(el, r.left, r.top, r.width, r.height);
        } catch (e) {
          // 描けない画像は飛ばす
        }
      }
      continue;
    }
    const text = node.textContent;
    if (!text || !text.trim()) continue;
    const parent = node.parentElement;
    if (!parent) continue;
    const pr = parent.getBoundingClientRect();
    if (!visible(pr, vw, vh)) continue;
    const cs = getComputedStyle(parent);
    if (cs.visibility === "hidden" || cs.color === "transparent" || Number(cs.opacity) === 0) continue;
    g.font = `${cs.fontStyle} ${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
    g.fillStyle = cs.color;
    g.textBaseline = "bottom";
    const re = /\S+/g;
    let m;
    while ((m = re.exec(text))) {
      range.setStart(node, m.index);
      range.setEnd(node, m.index + m[0].length);
      const r = range.getBoundingClientRect();
      if (!visible(r, vw, vh)) continue;
      g.fillText(m[0], r.left, r.bottom, r.width + 2);
    }
  }
  g.restore();
}

/**
 * 画面全体を撮る。rgba は egui の canvas の画素（幅 ew・高さ eh、物理ピクセル）。
 * 返すのは { blob（JPEG）, width, height, rgba（縮めたあとの画素。画面で見せる用）, mode（"svg" | "text"） }
 */
export async function compose(rgba, ew, eh, forceText = false) {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const eguiCanvas = document.getElementById("egui_canvas");
  const er = eguiCanvas ? eguiCanvas.getBoundingClientRect() : null;
  // egui の画素の細かさに合わせ、長辺 MAX_SIDE までに縮める
  const native = er && er.width > 0 ? ew / er.width : window.devicePixelRatio || 1;
  const scale = Math.min(native, MAX_SIDE / Math.max(vw, vh));
  const [out, g] = canvas2d(vw * scale, vh * scale);
  const bg = getComputedStyle(document.body).backgroundColor;
  g.fillStyle = bg && bg !== "rgba(0, 0, 0, 0)" ? bg : "#fffdf9";
  g.fillRect(0, 0, out.width, out.height);

  let mode = "svg";
  try {
    if (forceText) throw new Error("簡易版を試す");
    await drawDomWithSvg(g, vw, vh, scale);
  } catch (e) {
    mode = "text";
    g.fillStyle = bg && bg !== "rgba(0, 0, 0, 0)" ? bg : "#fffdf9";
    g.fillRect(0, 0, out.width, out.height);
    drawDomFallback(g, vw, vh, scale);
  }

  if (er && er.width > 0 && er.height > 0 && rgba && ew > 0 && eh > 0) {
    const [ec, eg] = canvas2d(ew, eh);
    eg.putImageData(new ImageData(new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, ew * eh * 4), ew, eh), 0, 0);
    g.drawImage(ec, er.left * scale, er.top * scale, er.width * scale, er.height * scale);
  }

  const blob = await toBlob(out, "image/jpeg", QUALITY);
  const pixels = g.getImageData(0, 0, out.width, out.height).data;
  return { blob, width: out.width, height: out.height, rgba: new Uint8Array(pixels.buffer), mode };
}

/** 保存したスクリーンショットを読み、画面で見せる画素にする。{ width, height, rgba } */
export async function decode(url) {
  const resp = await fetch(url, { credentials: "same-origin" });
  if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
  const blob = await resp.blob();
  const objectUrl = URL.createObjectURL(blob);
  try {
    const img = await loadImage(objectUrl);
    const scale = Math.min(1, MAX_SIDE / Math.max(img.naturalWidth, img.naturalHeight));
    const [c, g] = canvas2d(img.naturalWidth * scale, img.naturalHeight * scale);
    g.drawImage(img, 0, 0, c.width, c.height);
    const pixels = g.getImageData(0, 0, c.width, c.height).data;
    return { width: c.width, height: c.height, rgba: new Uint8Array(pixels.buffer) };
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
}

/** 画像を別のタブで開く（スマホでは拡大して見られる）。 */
export function openBlob(blob) {
  const url = URL.createObjectURL(blob);
  window.open(url, "_blank", "noopener");
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

// ───────────── 浮かぶボタン（ドラッグで動かせる。位置は覚えておく） ─────────────

const POS_KEY = "paper-reader.feedback-fab";

/** ボタンに操作を付ける。押されたら onTap() を呼ぶ（ドラッグしたときは呼ばない）。 */
export function installFab(onTap) {
  const fab = document.getElementById(FAB_ID);
  if (!fab || fab.dataset.ready) return;
  fab.dataset.ready = "1";
  const clamp = (x, y) => {
    const r = fab.getBoundingClientRect();
    return [
      Math.min(Math.max(4, x), window.innerWidth - r.width - 4),
      Math.min(Math.max(4, y), window.innerHeight - r.height - 4),
    ];
  };
  const place = (x, y) => {
    const [cx, cy] = clamp(x, y);
    fab.style.left = `${cx}px`;
    fab.style.top = `${cy}px`;
    fab.style.right = "auto";
    fab.style.bottom = "auto";
  };
  try {
    const saved = JSON.parse(localStorage.getItem(POS_KEY) || "null");
    if (saved && Number.isFinite(saved.x) && Number.isFinite(saved.y)) {
      requestAnimationFrame(() => place(saved.x * window.innerWidth, saved.y * window.innerHeight));
    }
  } catch (e) {
    // 保存した位置が読めなければ既定の位置
  }
  let start = null;
  fab.addEventListener("pointerdown", (e) => {
    const r = fab.getBoundingClientRect();
    start = { id: e.pointerId, x: e.clientX, y: e.clientY, left: r.left, top: r.top, moved: false };
    fab.setPointerCapture(e.pointerId);
    e.preventDefault();
  });
  fab.addEventListener("pointermove", (e) => {
    if (!start || e.pointerId !== start.id) return;
    const dx = e.clientX - start.x;
    const dy = e.clientY - start.y;
    if (!start.moved && Math.hypot(dx, dy) < 8) return;
    start.moved = true;
    fab.classList.add("dragging");
    place(start.left + dx, start.top + dy);
  });
  const end = (e) => {
    if (!start || e.pointerId !== start.id) return;
    const moved = start.moved;
    start = null;
    fab.classList.remove("dragging");
    if (moved) {
      const r = fab.getBoundingClientRect();
      try {
        localStorage.setItem(POS_KEY, JSON.stringify({ x: r.left / window.innerWidth, y: r.top / window.innerHeight }));
      } catch (err) {
        // 保存できなくても動かせる
      }
    } else if (e.type === "pointerup") {
      onTap();
    }
  };
  fab.addEventListener("pointerup", end);
  fab.addEventListener("pointercancel", end);
  // キーボードでも押せる
  fab.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onTap();
    }
  });
  window.addEventListener("resize", () => {
    if (fab.style.left) {
      const r = fab.getBoundingClientRect();
      place(r.left, r.top);
    }
  });
}
