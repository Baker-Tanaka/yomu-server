// エージェント・ライブの「Sheaf の盤面」を描く。計算は sheaf_board.js。見た目と動きは agent_live.css の .sb-…
// - 点線 = 下書き、実線 = 反映ずみ、赤 = 未確認の値
// - 見えていない間の変化は、次に見えたときにまとめて動かす（最後に見せた盤面との差で決める）
// - 論文の題名・値は AI やほかの人が書いた文字なので、textContent と title 属性にだけ入れる
import { PARTS, diffBoard } from "/sheaf_board.js";

/** 1 枚ごとの時間差と、その合計の上限（ミリ秒） */
const STAGGER_MS = 45;
const MAX_DELAY_MS = 1_100;
/** 動きが終わって、動かない姿に描き直すまで */
const SETTLE_MS = 1_900;

function h(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  return n;
}

export function createBoard() {
  const root = h("section", "sb");
  root.setAttribute("role", "img");
  root.hidden = true;
  let latest = null;
  let shown = null;
  let timer = 0;

  /** 1 枚。`moves` に入っていれば、その動きの印を付ける。 */
  function tile(cls, id, board, moves, label) {
    const t = board.tiles.get(id);
    const n = h("span", `sb-tile ${cls}`, label);
    if (!t) {
      n.classList.add("sb-empty");
      return n;
    }
    n.classList.add(`sb-${t.state}`);
    if (t.warn) n.classList.add("sb-warn");
    n.title = t.value.length > 200 ? `${t.value.slice(0, 200)}…` : t.value;
    const move = moves.gone.has(id) ? "sb-gone" : moves.fresh.has(id) ? (moves.had(id) ? "sb-flip" : "sb-pop") : moves.settled.has(id) ? "sb-settle" : "";
    if (move) {
      n.classList.add(move);
      n.style.setProperty("--d", `${Math.min(moves.next * STAGGER_MS, MAX_DELAY_MS)}ms`);
      moves.next += 1;
    }
    return n;
  }

  function draw(board, moves, ghost) {
    const head = h("div", "sb-head");
    head.append(h("strong", "", board.name), h("span", "sb-status", board.status));
    if (board.drafting) head.append(h("span", "sb-rev", `案 ${board.revision}`));
    const parts = h("div", "sb-parts");
    // 消えるものは、前の盤面の札として描いて薄れさせる
    const from = (id) => (moves.gone.has(id) ? ghost : board);
    for (const [key, label] of PARTS) parts.append(tile("sb-part", `part:${key}`, from(`part:${key}`), moves, label));
    const grid = h("div", "sb-grid");
    const rows = [...(ghost ? ghost.rows.filter((r) => moves.gone.has(`paper:${r.key}`)) : []), ...board.rows];
    for (const r of rows) {
      const line = h("div", "sb-row");
      const paper = `paper:${r.key}`;
      line.append(tile("sb-paper", paper, from(paper), moves, r.title));
      for (const c of board.columns) {
        const id = `cell:${r.key}|${c}`;
        const cell = tile("sb-cell", id, from(id), moves);
        cell.title = cell.title ? `${c}: ${cell.title}` : c;
        line.append(cell);
      }
      grid.append(line);
    }
    const note = [board.more ? `ほかに論文 ${board.more} 件` : "", "点線は下書き・実線は反映ずみ・赤は未確認"].filter(Boolean).join("。");
    root.replaceChildren(head, parts, grid, h("p", "sb-note", note));
    root.classList.toggle("sb-drafting", board.drafting);
    root.setAttribute("aria-label", `Sheaf「${board.name}」: ${board.status}。下書きの変更 ${board.changed} 件`);
  }

  /** 見えているときに呼ぶ。変わった所があれば動かす。 */
  function play() {
    if (!latest || shown === latest) return;
    const ghost = shown && shown.id === latest.id ? shown : null;
    // 前からあった札の書き換えは裏返し、無かった札は飛び出させる
    const moves = { ...diffBoard(shown, latest), next: 0, had: (id) => Boolean(ghost && ghost.tiles.has(id)) };
    shown = latest;
    draw(latest, moves, ghost);
    root.classList.toggle("sb-applied", moves.settled.size > 0);
    clearTimeout(timer);
    // 動き終わったら、動きの印の無い姿にする（場所を移したときに、もう一度動かないように）
    timer = setTimeout(() => {
      root.classList.remove("sb-applied");
      if (shown) draw(shown, { fresh: new Set(), settled: new Set(), gone: new Set(), next: 0 }, null);
    }, SETTLE_MS);
  }

  return {
    root,
    /** 新しい盤面を受け取る。`visible` なら、すぐ動かす。変わった所があれば true。 */
    update(board, visible) {
      const d = diffBoard(latest, board);
      latest = board;
      root.hidden = false;
      if (visible) play();
      return d.fresh.size + d.settled.size + d.gone.size > 0;
    },
    play,
    reset() {
      clearTimeout(timer);
      latest = null;
      shown = null;
      root.hidden = true;
      root.replaceChildren();
    },
  };
}
