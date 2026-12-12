// どの画面からも不具合・要望を書ける浮かぶボタン（feedback_fab.rs が import() する。機能が有効なときだけ読み込む）。

const FAB_ID = "feedback-fab";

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
