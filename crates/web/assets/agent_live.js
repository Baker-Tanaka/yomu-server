// エージェント・ライブ: AI エージェント（WebMCP）が Yomu で何をしているかを見せる。
// 小（カプセル）→ 中（カード）→ 大（詳細。右から開き、論文は左に見えたまま）の 3 段階。
// - 状態の計算は agent_core.js。ここは描くだけ。動きは、本当に起きた通信のときだけ出す
// - エージェントが渡した文字は信用しない。必ず textContent で入れる（innerHTML に入れない）
// - 動くものが無いときは描画を止める。OS の「動きを減らす」では粒を流さない
import { SCOPES, initial, placeDock, reduce, scopeLabel, scopeRank, view } from "/agent_core.js";
import { boardOf } from "/sheaf_board.js";
import { createBoard } from "/sheaf_board_view.js";

const POS_KEY = "paper-reader.agent-live";
const SVG = "http://www.w3.org/2000/svg";
const APPROVAL_LIMIT_MS = 15 * 60_000;
/** 順番を待てる確認の数 */
const MAX_WAITING = 5;
/** 確認を出してから押せるようにするまで（前の確認の 2 度押しで、次を承認しないように） */
const ARM_MS = 700;
const MAX_REQUEST_CHARS = 2000;
/** 小さな表示を置いていないときの場所（左端・下端からの px） */
// 左下の帯と一覧の下の「設定」を隠さない位置
const HOME = [264, 18];
const MAX_STARS = 28;
/** 図の点（x, y）と名前。library・sheaf などは agent_core.js の行き先 */
const NODES = {
  agent: [52, 92, "AI"], yomu: [178, 92, "Yomu"],
  library: [318, 34, "ライブラリ"], sheaf: [330, 78, "Sheaf の下書き"], ask: [330, 122, "この Mac の LLM"], reading: [318, 164, "読んでいる論文"],
};

let state = initial();
let env = null;
let el = null;
let size = "small";
let asking = null;
/** 返事を待っている確認（Sheaf の番号と、終わらせる関数） */
let open = [];
/** 順番を待っている確認（出す関数） */
let waiting = [];
/** 小さな表示の場所（左端・下端からの割合。null なら既定） */
let spot = null;
let demoing = false;
let ticker = 0;
let demoTimers = [];
/** 盤面を読みに行った回数（遅れて届いた古い応答を捨てる） */
let boardAsk = 0;

const phone = () => window.matchMedia("(max-width: 800px)").matches;
const calm = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function h(tag, cls, text, attrs) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  for (const [k, v] of Object.entries(attrs || {})) n.setAttribute(k, v);
  return n;
}

function s(tag, attrs, text) {
  const n = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  if (text !== undefined) n.textContent = text;
  return n;
}

function button(cls, text, label, on) {
  const b = h("button", cls, text, { type: "button" });
  if (label) {
    b.title = label;
    // 読み上げ・音声操作の名前は、見える文字を含める
    b.setAttribute("aria-label", /[\p{L}]/u.test(text || "") ? `${text}: ${label}` : label);
  }
  b.addEventListener("click", on);
  return b;
}

// ───────────── 組み立て ─────────────

function build() {
  if (!document.getElementById("agent-live-css")) {
    document.head.append(h("link", "", undefined, { id: "agent-live-css", rel: "stylesheet", href: "/agent_live.css" }));
  }
  const root = h("section", "", undefined, { id: "agent-live", lang: "ja", "aria-label": "AI エージェントの動き" });
  root.hidden = true;

  const ring = s("svg", { viewBox: "0 0 24 24", class: "al-ring", "aria-hidden": "true" });
  const arc = s("circle", { cx: 12, cy: 12, r: 9, class: "al-arc", pathLength: 100 });
  ring.append(s("circle", { cx: 12, cy: 12, r: 9, class: "al-track" }), arc, s("circle", { cx: 12, cy: 12, r: 3.4, class: "al-core" }));

  const pill = h("div", "al-pill");
  const who = h("span", "al-who");
  const headline = h("span", "al-headline", "", { role: "status", "aria-live": "polite" });
  const open = button("al-main", undefined, "", () => setSize(size === "small" ? "mid" : "small"));
  open.append(ring, who, headline);
  pill.append(open, button("al-icon", "⤢", "詳細を開く", () => setSize(size === "large" ? "small" : "large")));

  const card = h("div", "al-card");
  const recent = h("ul", "al-recent");
  const actions = h("div", "al-actions");
  card.append(recent, actions);
  const approval = h("div", "al-confirm");
  approval.hidden = true;
  const dock = h("div", "al-dock");
  dock.append(approval, card, pill);

  const drawer = h("aside", "al-drawer", undefined, { "aria-label": "AI エージェントの詳細" });
  root.append(dock, drawer);
  document.body.append(root);
  el = { root, dock, pill, open, arc, who, headline, card, recent, actions, approval, drawer, flow: null, log: null };
  el.board = createBoard();
  buildDrawer();
  drag(pill);
  restore();
  root.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || size === "small") return;
    e.stopPropagation();
    setSize("small");
    el.open.focus();
  });
}

function buildDrawer() {
  const head = h("header", "al-head");
  head.append(h("strong", "", "エージェント・ライブ"), h("span", "al-grow"));
  el.pause = button("al-btn", "", "", togglePause);
  head.append(el.pause, button("al-icon", "✕", "閉じる（Esc）", () => setSize("small")));

  el.banner = h("p", "al-banner", "見本の動きです。何も送信・保存していません");
  el.banner.hidden = true;

  const svg = s("svg", { viewBox: "0 0 400 196", class: "al-flow", role: "img", "aria-label": "AI と Yomu のあいだの流れ" });
  const defs = s("defs", {});
  const glow = s("filter", { id: "al-glow", x: "-150%", y: "-150%", width: "400%", height: "400%" });
  const merge = s("feMerge", {});
  merge.append(s("feMergeNode", { in: "b" }), s("feMergeNode", { in: "SourceGraphic" }));
  glow.append(s("feGaussianBlur", { stdDeviation: 3, result: "b" }), merge);
  defs.append(glow);
  const [ax, ay] = NODES.agent;
  const [yx, yy] = NODES.yomu;
  const edges = { agent: s("path", { d: `M${ax} ${ay} L${yx} ${yy}`, class: "al-edge" }) };
  for (const k of ["library", "sheaf", "ask", "reading"]) {
    const [x, y] = NODES[k];
    edges[k] = s("path", { d: `M${yx} ${yy} C${yx + 60} ${yy} ${x - 70} ${y} ${x} ${y}`, class: "al-edge" });
  }
  const stars = s("g", { class: "al-stars" });
  const particles = s("g", { filter: "url(#al-glow)" });
  const nodes = s("g", {});
  const dots = {};
  for (const [k, [x, y, name]] of Object.entries(NODES)) {
    const g = s("g", { class: `al-node al-node-${k}` });
    const big = k === "agent" || k === "yomu";
    g.append(s("circle", { cx: x, cy: y, r: big ? 17 : 7, class: "al-halo" }), s("circle", { cx: x, cy: y, r: big ? 17 : 7, class: "al-dot" }));
    g.append(big ? s("text", { x, y: y + 4, class: "al-name-in" }, name) : s("text", { x, y: y + 20, class: "al-name" }, name));
    nodes.append(g);
    dots[k] = g;
  }
  svg.append(defs, ...Object.values(edges), stars, particles, nodes);
  el.flow = { edges, particles, stars, dots };

  const scope = h("fieldset", "al-scope");
  scope.append(h("legend", "", "AI に渡してよい範囲"));
  el.scopes = SCOPES.map(([value, label]) => {
    const l = h("label");
    const input = h("input", "", undefined, { type: "radio", name: "al-scope", value });
    input.addEventListener("change", () => save({ ...env.settings.prefs, scope: value }));
    l.append(input, h("span", "", label));
    scope.append(l);
    return input;
  });
  el.note = h("p", "al-note", "社外秘・極秘のものは、どの範囲でも渡しません");
  scope.append(el.note);

  el.log = h("ol", "al-log");
  const foot = h("footer", "al-foot");
  foot.append(
    button("al-btn", "Sheaf を開く", "下書きと、反映の履歴を見ます", () => {
      setSize("small");
      env.openSheaf(0);
    }),
    button("al-btn", "表示を消す", "この一覧だけを消します（操作の記録は残ります）", () => emit({ type: "clear" })),
  );
  el.boardSlot = h("div", "al-slot");
  el.drawer.append(head, el.banner, svg, el.boardSlot, scope, h("h3", "al-h", "動きの記録（このタブだけ）"), el.log, foot);
}

// ───────────── 大きさ・位置 ─────────────

function setSize(next) {
  size = next;
  if (next === "large") state = reduce(state, { type: "seen" });
  render();
  if (next === "large") el.drawer.querySelector(".al-icon").focus({ preventScroll: true });
}

function drag(handle) {
  let from = null;
  let dragged = false;
  handle.addEventListener("click", (e) => dragged && e.stopPropagation(), true);
  handle.addEventListener("pointerdown", (e) => {
    const r = handle.getBoundingClientRect();
    from = { id: e.pointerId, x: e.clientX, y: e.clientY, left: r.left, bottom: innerHeight - r.bottom, moved: false };
  });
  window.addEventListener("pointermove", (e) => {
    if (!from || e.pointerId !== from.id || phone()) return;
    const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
    if (!from.moved && Math.hypot(dx, dy) < 6) return;
    from.moved = true;
    spot = [(from.left + dx) / innerWidth, (from.bottom - dy) / innerHeight];
    layout();
  });
  const up = (e) => {
    if (!from || e.pointerId !== from.id) return;
    const { moved } = from;
    from = null;
    if (!moved) return;
    // 動かしたあとの離しは、押したことにしない
    dragged = true;
    setTimeout(() => (dragged = false), 60);
    const r = handle.getBoundingClientRect();
    spot = [r.left / innerWidth, (innerHeight - r.bottom) / innerHeight];
    try {
      localStorage.setItem(POS_KEY, JSON.stringify(spot));
    } catch (_) {
      // 覚えられなくても動かせる
    }
  };
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", up);
}

function restore() {
  spot = null;
  try {
    const [x, y] = JSON.parse(localStorage.getItem(POS_KEY) || "null") || [];
    if (Number.isFinite(x) && Number.isFinite(y)) spot = [x, y];
  } catch (_) {
    // 読めなければ既定の位置
  }
}

/** 小さな表示とパネルの場所を決める（計算は agent_core.js）。表示の文字・画面の大きさが変わるたびに呼ぶ。 */
function layout() {
  if (!el || el.root.hidden) return;
  const { dock, pill, card, approval } = el;
  const panels = [card, approval];
  if (phone()) {
    // スマホは上の帯（CSS）
    dock.removeAttribute("style");
    dock.classList.remove("al-down");
    for (const n of panels) n.removeAttribute("style");
    return;
  }
  const [left, bottom] = spot ? [spot[0] * innerWidth, spot[1] * innerHeight] : HOME;
  const at = placeDock({
    left, bottom, pillW: pill.offsetWidth, pillH: pill.offsetHeight, panelW: Math.min(400, innerWidth - 32), vw: innerWidth, vh: innerHeight,
  });
  dock.classList.toggle("al-down", at.down);
  dock.style.left = `${at.left}px`;
  dock.style.bottom = at.down ? "auto" : `${at.bottom}px`;
  dock.style.top = at.down ? `${innerHeight - at.bottom - pill.offsetHeight}px` : "auto";
  for (const n of panels) {
    n.style.marginLeft = `${at.shift}px`;
    n.style.maxHeight = `${at.maxH}px`;
  }
}

// ───────────── 描画 ─────────────

function render() {
  if (!el) return;
  const now = Date.now();
  const v = view(state, now);
  el.root.hidden = !v.visible && size === "small" && !asking;
  el.root.dataset.phase = v.phase;
  el.root.dataset.size = size;
  el.who.textContent = v.ai || state.ai;
  el.headline.textContent = v.headline || "待っています";
  el.arc.classList.toggle("al-spin", v.ratio === null && (v.phase === "reading" || v.phase === "writing"));
  el.arc.style.strokeDasharray = v.ratio === null ? "28 72" : `${Math.max(2, v.ratio * 100)} 100`;
  el.open.setAttribute("aria-expanded", String(size !== "small"));
  el.approval.hidden = !asking;
  const queue = el.approval.querySelector(".al-queue");
  if (queue) queue.textContent = waiting.length ? `このあとに、確認が ${waiting.length} 件待っています` : "";
  el.card.hidden = size !== "mid" || Boolean(asking);
  el.drawer.inert = size !== "large";
  const { paused } = state;
  el.pause.textContent = paused ? "▶ 再開" : "⏸ 一時停止";
  el.pause.title = paused ? "AI エージェントがまた使えるようにします" : "動いているものを止め、AI エージェントの呼び出しを断ります";
  // スマホの帯の分だけ、下の画面を下げる（「戻る」などを覆わない）
  document.body.classList.toggle("agent-strip", !el.root.hidden);
  // 盤面は 1 つだけ。見えている所に置き、見えたときに、たまっていた変化を動かす
  const home = size === "large" ? el.boardSlot : el.card;
  if (el.board.root.parentElement !== home) home.prepend(el.board.root);
  if (boardVisible()) el.board.play();
  if (size === "mid") renderCard();
  if (size === "large") renderLog();
  for (const [k, g] of Object.entries(el.flow.dots)) {
    g.classList.toggle("al-busy", state.log.some((r) => r.state === "running" && (r.dest === k || k === "yomu")));
  }
  layout();
  clearInterval(ticker);
  // 時間がたつと変わる表示（終わりました → 指示待ち → 隠す）があるあいだだけ見直す
  if (v.visible && !["reading", "writing", "approval", "paused", "error"].includes(v.phase)) ticker = setInterval(render, 1_000);
}

/** 行の色の種類（承認待ちは wait） */
const rowClass = (r) => `al-${r.state === "approval" ? "wait" : r.widened ? "cancelled" : r.state}`;
const STATES = { running: "動作中", approval: "承認待ち", done: "完了", error: "失敗", cancelled: "取りやめ" };

function renderCard() {
  el.recent.replaceChildren(
    ...state.log.slice(-3).reverse().map((r) => {
      const li = h("li", `al-row ${rowClass(r)}`);
      li.append(h("span", "al-dot2"), h("span", "al-row-name", r.label), h("span", "al-row-note", r.widened || r.error || r.passed || STATES[r.state]));
      return li;
    }),
  );
  const short = state.log.at(-1);
  el.actions.replaceChildren(...(short ? widenButton(short) : []), button("al-btn", state.paused ? "▶ 再開" : "⏸ 一時停止", "", togglePause));
}

/** 範囲が足りずに断ったとき、その場で広げるボタン（管理者の上限を超えるなら出さない）。 */
function widenButton(r) {
  const { policy } = env.settings;
  if (!r.needs || !policy.enabled || scopeRank(r.needs) > scopeRank(policy.max_scope)) return [];
  const label = scopeLabel(r.needs);
  return [
    button("al-btn", `範囲を「${label}」に変える`, "このあと AI に渡してよいものを広げます。社外秘・極秘のものは渡しません", async (e) => {
      if (e.isTrusted && (await save({ ...env.settings.prefs, scope: r.needs }))) emit({ type: "widened", id: r.id, label });
    }),
  ];
}

/** 開いている行を保ったまま、変わった行だけを作り直す。 */
function renderLog() {
  const rows = state.log.slice().reverse();
  const old = new Map([...el.log.children].map((n) => [n.dataset.id, n]));
  el.log.replaceChildren(
    ...rows.map((r) => {
      const stamp = `${r.state}/${r.done}/${r.outcome}/${r.passed}/${r.needs}/${r.widened}`;
      const prev = old.get(String(r.id));
      if (prev && prev.dataset.stamp === stamp) return prev;
      const li = logRow(r);
      li.dataset.id = r.id;
      li.dataset.stamp = stamp;
      if (prev && prev.querySelector("details").open) li.querySelector("details").open = true;
      return li;
    }),
  );
  if (!rows.length) el.log.append(h("li", "al-empty", "まだ動きはありません"));
}

function logRow(r) {
  const li = h("li", `al-item ${rowClass(r)}`);
  const d = h("details");
  const sum = h("summary");
  sum.append(
    h("span", "al-dot2"), h("time", "", new Date(r.at).toLocaleTimeString("ja-JP")), h("b", "", r.label),
    h("span", "al-row-note", r.detail), h("span", "al-ms", r.state === "running" && r.total ? `${r.done}/${r.total}` : r.state === "done" ? (r.ms < 100 ? "0.1 秒未満" : `${(r.ms / 1000).toFixed(1)} 秒`) : STATES[r.state]),
  );
  d.append(sum);
  if (r.error) d.append(h("p", "al-err", r.error), ...widenButton(r));
  if (r.widened) d.append(h("p", "al-passed", r.widened));
  if (r.steps.length) {
    const ul = h("ul", "al-steps");
    for (const st of r.steps) ul.append(h("li", st.ok ? "al-ok" : "al-ng", st.ok ? st.title : `${st.title} — ${st.message}`));
    d.append(ul);
  }
  if (r.passed) d.append(h("p", "al-passed", `AI に渡したもの: ${r.passed}`));
  if (r.result) d.append(h("pre", "", r.result.length > 6_000 ? `${r.result.slice(0, 6_000)}\n…` : r.result));
  li.append(d);
  return li;
}

// ───────────── 流れる粒 ─────────────

let moving = [];
let frame = 0;

/** `route`（線の名前と向き）に沿って粒を流し、着いたら done を呼ぶ。 */
function fly(route, cls, done) {
  if (size !== "large" || calm() || document.hidden) {
    for (const [k] of route) flash(k);
    if (done) done();
    return;
  }
  const dot = s("circle", { r: 3.6, class: `al-particle ${cls}` });
  el.flow.particles.append(dot);
  moving.push({ dot, route: route.slice(), t0: performance.now(), done });
  if (!frame) frame = requestAnimationFrame(step);
}

function flash(k) {
  const e = el.flow.edges[k];
  e.classList.add("al-lit");
  setTimeout(() => e.classList.remove("al-lit"), 700);
}

function step(now) {
  const LEG_MS = 420;
  moving = moving.filter((m) => {
    let t = (now - m.t0) / LEG_MS;
    if (t >= 1) {
      m.route.shift();
      m.t0 = now;
      t = 0;
    }
    if (!m.route.length) {
      m.dot.remove();
      if (m.done) m.done();
      return false;
    }
    const [k, forward] = m.route[0];
    const path = el.flow.edges[k];
    const ease = t * t * (3 - 2 * t);
    const p = path.getPointAtLength(path.getTotalLength() * (forward ? ease : 1 - ease));
    m.dot.setAttribute("cx", p.x);
    m.dot.setAttribute("cy", p.y);
    return true;
  });
  frame = moving.length ? requestAnimationFrame(step) : 0;
}

/** 取り込んだ論文を、行き先のまわりの点として足す。 */
function star(dest) {
  const [x, y] = NODES[dest];
  const n = el.flow.stars.childElementCount;
  if (n >= MAX_STARS) el.flow.stars.firstChild.remove();
  const a = n * 2.399963;
  const r = 13 + Math.sqrt(n % MAX_STARS) * 4.2;
  el.flow.stars.append(s("circle", { cx: x + Math.cos(a) * r * 1.25, cy: y + Math.sin(a) * r * 0.8, r: 1.9, class: "al-star" }));
}

/** 盤面が見えているか（確認を出している間、カードは隠れている）。 */
const boardVisible = () => size === "large" || (size === "mid" && !asking);

/** Sheaf の本当の状態を読み、盤面に出す（利用者の画面だけに出す。AI には渡らない）。 */
export async function refreshSheaf(id) {
  if (!el || !id || demoing) return;
  boardAsk += 1;
  const ask = boardAsk;
  try {
    const got = await env.sheaf(id);
    if (el && got && ask === boardAsk && !demoing) showBoard(boardOf(got.info, got.detail));
  } catch (_) {
    // 盤面は飾りなので、読めなくても作業は止めない
  }
}

function showBoard(board) {
  if (!el.board.update(board, boardVisible())) return;
  // 小さい表示のままでも、Sheaf が変わったことが分かるように、輪と図の点を 1 度だけ弾ませる
  for (const n of [el.pill, el.flow.dots.sheaf]) {
    n.classList.remove("al-bump");
    void n.getBoundingClientRect();
    n.classList.add("al-bump");
  }
}

/** 起きたことを受け取る。 */
export function emit(ev) {
  if (!el || (demoing && !ev.demo)) {
    if (demoing) endDemo();
    if (!el) return;
  }
  if (ev.type === "end" && env && !ev.demo) ev = { ...ev, scope: currentScope() };
  state = reduce(state, ev);
  const row = state.log.find((r) => r.id === ev.id);
  if (row && ev.type === "start") fly([["agent", true], [row.dest, true]], "al-out");
  if (row && ev.type === "end") fly([[row.dest, false], ["agent", false]], ev.ok ? "al-back" : "al-bad");
  if (row && ev.type === "step" && ev.ok) fly([[row.dest, true]], "al-write", () => star(row.dest));
  render();
}

// ───────────── 確認（ページを止めない） ─────────────

/**
 * 仕上がった下書きを知らせ、利用者の返事を待つ。{ why: "applied" | "revise" | "later" | "discarded" | 返事が無い理由, … } を返す。
 * 中身は Sheaf の画面で見られる。そちらで決めたとき（[decided]）も、ここの確認は閉じる。
 * 確認は 1 つずつ出す。先の確認が済むまで、次は順番を待つ（先のものを黙って閉じない）。
 */
export function review(spec, signal) {
  if (!el) return Promise.resolve({ why: "closed" });
  // 同じ Sheaf の前の確認は、新しい案で置き換える
  decided({ sheaf: spec.sheaf, why: "later" });
  if (waiting.length >= MAX_WAITING) return Promise.resolve({ why: "busy" });
  return new Promise((resolve) => {
    let timer = 0;
    let shownAt = 0;
    let over = false;
    const stop = () => finish({ why: (signal.reason && signal.reason.why) || "closed" });
    function finish(r) {
      if (over) return;
      over = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", stop);
      open = open.filter((o) => o.finish !== finish);
      waiting = waiting.filter((w) => w !== show);
      if (asking === finish) {
        asking = null;
        if (el) el.approval.replaceChildren();
        const next = waiting.shift();
        if (next) next();
      }
      resolve(r);
      render();
    }
    function show() {
      asking = finish;
      shownAt = Date.now();
      timer = setTimeout(() => finish({ why: "timeout" }), APPROVAL_LIMIT_MS);
      el.approval.replaceChildren(box);
      el.approval.scrollTop = 0;
    }
    if (signal?.aborted) {
      stop();
      return;
    }
    signal?.addEventListener("abort", stop);

    const d = spec.draft;
    // 名前は、いつも見える所に置く。長すぎるものは切る（一覧やボタンを押し出させない）
    const cut = (t, n) => (t.length > n ? `${t.slice(0, n)}…` : t);
    const box = h("div", "al-ask", undefined, { role: "group", "aria-label": "AI の下書きの確認" });
    box.append(h("strong", "", `${cut(spec.ai || "AI エージェント", 40)} が「${cut(d.name, 60)}」の下書きを仕上げました`));
    box.append(h("p", "al-row-note", `案 ${d.revision}・まだ反映していません`));
    const ul = h("ul", "al-pick al-facts");
    const fact = (text, warn) => ul.append(h("li", warn ? "al-warn" : "", text));
    if (spec.summary) fact(cut(spec.summary, 200));
    if (d.papers) fact(`論文 ${d.papers} 件`);
    if (d.cells) fact(`比較表 ${d.cells} マス`);
    if (d.changed.length) fact(`${d.changed.join("・")}を書き換え`);
    if (d.unverified) fact(`原文と一致しない・根拠の無い値が ${d.unverified} 件`, true);
    if (d.conflicts) fact(`あなたが直した所と重なる変更が ${d.conflicts} 件（このまま反映すると、あなたのほうを残します）`, true);
    box.append(ul);

    const say = h("p", "al-err");
    const buttons = [];
    let sending = false;
    /** 押されたら通信し、できたら返事を返す。スクリプトからの押したふりと、2 度押しは受け付けない。 */
    const act = (run) => async (e) => {
      if (!e.isTrusted || sending || Date.now() - shownAt <= ARM_MS) return;
      sending = true;
      for (const b of buttons) b.disabled = true;
      say.textContent = "";
      try {
        finish(await run());
      } catch (err) {
        say.textContent = err.message;
        if (err.status === 409) {
          // この確認の内容は古い。Sheaf の画面の新しい案で決めてもらう
          apply.hidden = true;
          say.textContent = `${err.message}。「中身を見る」で確かめてください`;
          env.openSheaf(spec.sheaf);
        }
      }
      sending = false;
      for (const b of buttons) b.disabled = false;
    };
    const path = `/api/sheaves/${spec.sheaf}/draft`;
    const text = h("textarea", "al-why", undefined, { rows: 3, maxlength: MAX_REQUEST_CHARS, placeholder: "例: 単位を mS/cm にそろえて。2020 年より前の論文は外して", "aria-label": "どう直すか" });
    text.hidden = true;
    const revise = button("al-btn", "直しを頼む", "どう直すかを書いて、AI に返します", (e) => {
      if (text.hidden) {
        text.hidden = false;
        revise.textContent = "この内容で頼む";
        text.focus();
        layout();
        return;
      }
      const request = text.value.trim();
      if (!request) {
        say.textContent = "どう直すかを書いてください";
        return;
      }
      act(async () => {
        await env.act("POST", `${path}/revise`, { request });
        return { why: "revise", feedback: request };
      })(e);
    });
    const apply = button("al-btn al-primary", "反映する", "マイライブラリと Sheaf に入れます。あとで 1 回分ずつ元に戻せます", act(async () => {
      const r = await env.act("POST", `${path}/apply`, { skip: null, seq: d.seq });
      return { why: "applied", papers: r.papers, left_out: r.skipped, failed: r.failed };
    }));
    const later = button("al-btn", "あとで", "下書きを残して閉じます。Sheaf の画面でいつでも反映できます", act(async () => ({ why: "later" })));
    const see = button("al-btn", "中身を見る", "Sheaf の画面で、変わる所を 1 つずつ確かめて選べます", () => {
      // Sheaf の画面で選べるので、重ならないように小さくする
      box.classList.add("al-mini");
      env.openSheaf(spec.sheaf);
      layout();
    });
    const back = button("al-btn al-back", "ここで決める", "この確認を元の大きさに戻します", () => {
      box.classList.remove("al-mini");
      layout();
    });
    buttons.push(revise, apply, later);
    box.append(h("p", "al-row-note al-queue"), text, say);
    const row = h("div", "al-actions");
    row.append(see, later, revise, apply, back);
    box.append(row);
    open.push({ sheaf: spec.sheaf, finish });
    if (asking) waiting.push(show);
    else show();
    render();
  });
}

/** Sheaf の画面で決めた。返事を待っている確認があれば、それを AI に返す。 */
export function decided(d) {
  for (const o of open.filter((x) => x.sheaf === d.sheaf)) o.finish(d);
  if (d.why !== "later") refreshSheaf(d.sheaf);
}

// ───────────── 設定・つなぐ・外す ─────────────

/** いま効いている範囲（自分の設定と、管理者の上限の狭いほう）。 */
function currentScope() {
  const { prefs, policy } = env.settings;
  return scopeRank(prefs.scope) < scopeRank(policy.max_scope) ? prefs.scope : policy.max_scope;
}

/** 設定を保存する。できたら true。 */
async function save(prefs) {
  let ok = true;
  try {
    env.settings = await env.save(prefs);
    el.note.textContent = "社外秘・極秘のものは、どの範囲でも渡しません";
  } catch (e) {
    ok = false;
    el.note.textContent = `変えられませんでした: ${e.message}`;
  }
  if (el) sync();
  return ok;
}

function sync() {
  const { prefs, policy } = env.settings;
  for (const i of el.scopes) {
    i.checked = i.value === prefs.scope;
    i.disabled = scopeRank(i.value) > scopeRank(policy.max_scope);
    i.parentElement.title = i.disabled ? "管理者が、ここまでは渡せないように決めています" : "";
  }
  state = reduce(state, { type: "paused", on: prefs.paused });
  render();
}

function togglePause() {
  const paused = !env.settings.prefs.paused;
  if (paused) env.stop();
  save({ ...env.settings.prefs, paused });
}

export function mount(e) {
  env = e;
  if (!el) {
    build();
    window.addEventListener("resize", layout);
  }
  sync();
}

export function unmount() {
  endDemo();
  waiting = [];
  for (const o of open.slice()) o.finish({ why: "closed" });
  window.removeEventListener("resize", layout);
  document.body.classList.remove("agent-strip");
  clearInterval(ticker);
  cancelAnimationFrame(frame);
  frame = 0;
  moving = [];
  state = initial();
  size = "small";
  if (el) el.root.remove();
  el = null;
}

function endDemo() {
  demoTimers.forEach(clearTimeout);
  demoTimers = [];
  if (!demoing) return;
  demoing = false;
  state = reduce(initial(), { type: "paused", on: Boolean(env && env.settings.prefs.paused) });
  if (el) {
    el.banner.hidden = true;
    el.flow.stars.replaceChildren();
    el.board.reset();
    render();
  }
}

/** 動きの見本。通信はしない。 */
export function demo() {
  if (!el) return;
  endDemo();
  demoing = true;
  state = initial();
  el.board.reset();
  el.banner.hidden = false;
  el.banner.textContent = "見本の動きです。何も送信・保存していません";
  setSize("large");
  const at = (ms, ev) => demoTimers.push(setTimeout(() => emit({ ...ev, demo: true, at: Date.now() }), ms));
  const begin = (ms, id, tool, label, detail) => at(ms, { type: "start", id, tool, label, ai: "見本の AI", detail });
  begin(300, -1, "yomu_read_sheaf", "Sheaf を読む", "固体電解質の動向");
  at(1_300, { type: "end", id: -1, ok: true, passed: "「固体電解質の動向」の問いと論文 4 件" });
  begin(1_900, -2, "yomu_find_papers", "論文を探す", "8 件の候補");
  at(2_900, { type: "end", id: -2, ok: true, passed: "持っている 2 件・前に見送った 1 件・新しい 5 件" });
  begin(3_500, -3, "yomu_ask", "手元の文書に質問", "イオン伝導度がいちばん高いのは？");
  at(5_500, { type: "end", id: -3, ok: true, passed: "答えと根拠 — 2 件: 見本 A、見本 B" });
  begin(6_100, -4, "yomu_add_papers", "論文を下書きに入れる", "見つけた 5 件");
  for (let i = 1; i <= 5; i += 1) at(6_600 + i * 400, { type: "step", id: -4, done: i, total: 5, title: `見本の論文 ${i}`, ok: true });
  at(9_400, { type: "end", id: -4, ok: true, passed: "下書きに入れた結果（論文 5 件）" });
  begin(9_900, -5, "yomu_update_sheaf", "下書きを書く", "比較表と結論");
  at(11_200, { type: "end", id: -5, ok: true, passed: "下書きに書いた結果（表 12 マス）" });
  begin(13_600, -6, "yomu_update_sheaf", "下書きを書く", "直しの依頼: 単位をそろえて");
  at(14_800, { type: "end", id: -6, ok: true, outcome: "反映しました", passed: "返事: 反映しました" });
  for (const [ms, board] of demoBoards()) demoTimers.push(setTimeout(() => showBoard(board), ms));
  demoTimers.push(setTimeout(() => (el.banner.textContent = "見本はここまでです。何も送信・保存していません"), 17_800));
}

/** 見本の盤面: 前からあるもの → 論文が入る → 表と結論 → 直した案 → 反映。 */
function demoBoards() {
  const papers = (from, to) => Array.from({ length: to - from }, (_, i) => ({ key: `m${from + i}`, title: `見本の論文 ${from + i}` }));
  const columns = ["材料", "伝導度", "条件"].map((name) => ({ name, hint: "" }));
  const cells = (unit) =>
    papers(1, 5).flatMap((p, i) => columns.map((c) => ({ paper: p.key, column: c.name, value: `${c.name} ${i}${c.name === "伝導度" ? unit : ""}`, by_ai: true, confirmed: false, check: i === 3 && c.name === "条件" ? "no_text" : "matched" })));
  const old = papers(6, 9);
  const empty = { question: "室温で伝導度がいちばん高い材料は？", conclusion: "", open_points: [], columns: [], cells: [] };
  const added = papers(1, 6).map((p) => ({ paper: { id: p.key, title: p.title } }));
  const info = (list, items = []) => ({ id: -1, name: "固体電解質の動向", papers: list, items });
  const draft = (revision, more, flags = {}) => ({ revision, request: "", ready: false, draft: { columns: [], cells: [], papers: added, ...more }, ...flags });
  const written = { columns, conclusion: "硫化物系が有望", open_points: ["量産の条件"], lineage: { title: "系譜" } };
  const done = { ...empty, ...written, cells: cells(" mS/cm") };
  return [
    [1_300, boardOf(info(old), { body: empty, draft: null })],
    [7_200, boardOf(info(old), { body: empty, draft: draft(1, {}) })],
    [11_200, boardOf(info(old), { body: empty, draft: draft(1, { ...written, cells: cells("") }, { ready: true }) })],
    [13_600, boardOf(info(old), { body: empty, draft: draft(2, { ...written, cells: cells(" mS/cm") }, { ready: true }) })],
    [15_600, boardOf(info([...papers(1, 6), ...old], [{ kind: "lineage", title: "系譜" }]), { body: done, draft: null })],
  ];
}
