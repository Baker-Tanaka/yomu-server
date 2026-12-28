// エージェント・ライブ: AI エージェント（WebMCP）が Yomu で何をしているかを見せる。
// 小（カプセル）→ 中（カード）→ 大（詳細。右から開き、論文は左に見えたまま）の 3 段階。
// - 状態の計算は agent_core.js。ここは描くだけ。動きは、本当に起きた通信のときだけ出す
// - エージェントが渡した文字は信用しない。必ず textContent で入れる（innerHTML に入れない）
// - 動くものが無いときは描画を止める。OS の「動きを減らす」では粒を流さない
import { initial, reduce, view } from "/agent_core.js";

const POS_KEY = "paper-reader.agent-live";
const SVG = "http://www.w3.org/2000/svg";
const SCOPES = [["titles", "題名だけ"], ["summaries", "要点まで"], ["excerpts", "本文の抜粋まで"]];
const APPROVAL_LIMIT_MS = 15 * 60_000;
const MAX_STARS = 28;
/** 図の点（x, y）と名前 */
const NODES = {
  agent: [52, 92, "AI"], yomu: [178, 92, "Yomu"],
  library: [318, 34, "ライブラリ"], graph: [330, 78, "論文グラフ"], ask: [330, 122, "この Mac の LLM"], reading: [318, 164, "読んでいる論文"],
};

let state = initial();
let env = null;
let el = null;
let size = "small";
let asking = null;
let demoing = false;
let ticker = 0;
let demoTimers = [];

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
    b.setAttribute("aria-label", label);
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
  const approval = h("div", "al-approval");
  approval.hidden = true;
  const dock = h("div", "al-dock");
  dock.append(approval, card, pill);

  const drawer = h("aside", "al-drawer", undefined, { "aria-label": "AI エージェントの詳細" });
  root.append(dock, drawer);
  document.body.append(root);
  el = { root, dock, pill, open, arc, who, headline, card, recent, actions, approval, drawer, flow: null, log: null };
  buildDrawer();
  drag(pill, dock);
  restore(dock);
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
  for (const k of ["library", "graph", "ask", "reading"]) {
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
    button("al-btn", "調査の記録を開く", "", () => {
      setSize("small");
      env.openResearch();
    }),
    button("al-btn", "表示を消す", "この一覧だけを消します（操作の記録は残ります）", () => emit({ type: "clear" })),
  );
  el.drawer.append(head, el.banner, svg, scope, h("h3", "al-h", "動きの記録（このタブだけ）"), el.log, foot);
}

// ───────────── 大きさ・位置 ─────────────

function setSize(next) {
  size = next;
  if (next === "large") state = reduce(state, { type: "seen" });
  render();
  if (next === "large") el.drawer.querySelector(".al-icon").focus({ preventScroll: true });
}

function drag(handle, box) {
  let from = null;
  let dragged = false;
  handle.addEventListener("click", (e) => dragged && e.stopPropagation(), true);
  handle.addEventListener("pointerdown", (e) => {
    const r = box.getBoundingClientRect();
    from = { id: e.pointerId, x: e.clientX, y: e.clientY, left: r.left, bottom: window.innerHeight - r.bottom, moved: false };
  });
  window.addEventListener("pointermove", (e) => {
    if (!from || e.pointerId !== from.id || matchMedia("(max-width: 760px)").matches) return;
    const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
    if (!from.moved && Math.hypot(dx, dy) < 6) return;
    from.moved = true;
    place(box, from.left + dx, from.bottom - dy);
  });
  const up = (e) => {
    if (!from || e.pointerId !== from.id) return;
    const { moved } = from;
    from = null;
    if (!moved) return;
    // 動かしたあとの離しは、押したことにしない
    dragged = true;
    setTimeout(() => (dragged = false), 60);
    const r = box.getBoundingClientRect();
    try {
      localStorage.setItem(POS_KEY, JSON.stringify([r.left / innerWidth, (innerHeight - r.bottom) / innerHeight]));
    } catch (_) {
      // 覚えられなくても動かせる
    }
  };
  window.addEventListener("pointerup", up);
  window.addEventListener("pointercancel", up);
}

function place(box, left, bottom) {
  const w = el.pill.offsetWidth || 220;
  box.style.left = `${Math.min(Math.max(8, left), Math.max(8, innerWidth - w - 8))}px`;
  box.style.bottom = `${Math.min(Math.max(8, bottom), innerHeight - 60)}px`;
}

function restore(box) {
  try {
    const [x, y] = JSON.parse(localStorage.getItem(POS_KEY) || "null") || [];
    if (Number.isFinite(x) && Number.isFinite(y)) place(box, x * innerWidth, y * innerHeight);
  } catch (_) {
    // 読めなければ既定の位置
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
  el.who.textContent = state.ai;
  el.headline.textContent = v.headline || "待っています";
  el.arc.classList.toggle("al-spin", v.ratio === null && (v.phase === "reading" || v.phase === "writing"));
  el.arc.style.strokeDasharray = v.ratio === null ? "28 72" : `${Math.max(2, v.ratio * 100)} 100`;
  el.open.setAttribute("aria-expanded", String(size !== "small"));
  el.approval.hidden = !asking;
  el.card.hidden = size !== "mid" || Boolean(asking);
  el.drawer.inert = size !== "large";
  const { paused } = state;
  el.pause.textContent = paused ? "▶ 再開" : "⏸ 一時停止";
  el.pause.title = paused ? "AI エージェントがまた使えるようにします" : "動いているものを止め、AI エージェントの呼び出しを断ります";
  if (size === "mid") renderCard();
  if (size === "large") renderLog();
  for (const [k, g] of Object.entries(el.flow.dots)) {
    g.classList.toggle("al-busy", state.log.some((r) => r.state === "running" && (r.dest === k || k === "yomu")));
  }
  clearInterval(ticker);
  // 時間がたつと変わる表示（終わりました → 指示待ち → 隠す）があるあいだだけ見直す
  if (v.visible && !["reading", "writing", "approval", "paused", "error"].includes(v.phase)) ticker = setInterval(render, 1_000);
}

const STATES = { running: "動作中", approval: "承認待ち", done: "完了", error: "失敗", cancelled: "取りやめ" };

function renderCard() {
  el.recent.replaceChildren(
    ...state.log.slice(-3).reverse().map((r) => {
      const li = h("li", `al-row al-${r.state}`);
      li.append(h("span", "al-dot2"), h("span", "al-row-name", r.label), h("span", "al-row-note", r.error || r.passed || STATES[r.state]));
      return li;
    }),
  );
  const last = state.log.findLast((r) => r.undo);
  el.actions.replaceChildren(...(last ? [undoButton(last)] : []), button("al-btn", state.paused ? "▶ 再開" : "⏸ 一時停止", "", togglePause));
}

function undoButton(r) {
  const b = button("al-btn", "取り込みを元に戻す", "この取り込みで増えたものだけを消します", async () => {
    b.disabled = true;
    try {
      const u = await env.undo(r.undo);
      emit({ type: "undone", id: r.id, message: `元に戻しました（${u.removed} 件を外し、${u.kept} 件は残しました）` });
    } catch (e) {
      b.disabled = false;
      b.textContent = e.message;
    }
  });
  return b;
}

/** 開いている行を保ったまま、変わった行だけを作り直す。 */
function renderLog() {
  const rows = state.log.slice().reverse();
  const old = new Map([...el.log.children].map((n) => [n.dataset.id, n]));
  el.log.replaceChildren(
    ...rows.map((r) => {
      const stamp = `${r.state}/${r.done}/${r.undo}/${r.passed}`;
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
  const li = h("li", `al-item al-${r.state}`);
  const d = h("details");
  const sum = h("summary");
  sum.append(
    h("span", "al-dot2"), h("time", "", new Date(r.at).toLocaleTimeString("ja-JP")), h("b", "", r.label),
    h("span", "al-row-note", r.detail), h("span", "al-ms", r.state === "running" && r.total ? `${r.done}/${r.total}` : r.state === "done" ? (r.ms < 100 ? "0.1 秒未満" : `${(r.ms / 1000).toFixed(1)} 秒`) : STATES[r.state]),
  );
  d.append(sum);
  if (r.error) d.append(h("p", "al-err", r.error));
  if (r.steps.length) {
    const ul = h("ul", "al-steps");
    for (const st of r.steps) ul.append(h("li", st.ok ? "al-ok" : "al-ng", st.ok ? st.title : `${st.title} — ${st.message}`));
    d.append(ul);
  }
  if (r.passed) d.append(h("p", "al-passed", `AI に渡したもの: ${r.passed}`));
  if (r.result) d.append(h("pre", "", r.result.length > 6_000 ? `${r.result.slice(0, 6_000)}\n…` : r.result));
  if (r.undo) d.append(undoButton(r));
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

/** 起きたことを受け取る。 */
export function emit(ev) {
  if (!el || (demoing && !ev.demo)) {
    if (demoing) endDemo();
    if (!el) return;
  }
  state = reduce(state, ev);
  const row = state.log.find((r) => r.id === ev.id);
  if (row && ev.type === "start") fly([["agent", true], [row.dest, true]], "al-out");
  if (row && ev.type === "end") fly([[row.dest, false], ["agent", false]], ev.ok ? "al-back" : "al-bad");
  if (row && ev.type === "step" && ev.ok) fly([[row.dest, true]], "al-write", () => star(row.dest));
  render();
}

// ───────────── 確認（ページを止めない） ─────────────

/** 利用者に選んでもらう。{ ok, picked: 選んだ番号, lineage } を返す。signal で止めたら ok: false。 */
export function approve(spec, signal) {
  if (!el) return Promise.resolve({ ok: false });
  if (asking) asking({ ok: false });
  return new Promise((resolve) => {
    const picked = new Set(spec.items.map((_, i) => i).filter((i) => !spec.items[i].owned));
    let lineage = Boolean(spec.lineage);
    const timer = setTimeout(() => finish({ ok: false }), APPROVAL_LIMIT_MS);
    const stop = () => finish({ ok: false });
    function finish(r) {
      if (asking !== finish) return;
      asking = null;
      clearTimeout(timer);
      signal?.removeEventListener("abort", stop);
      el.approval.replaceChildren();
      resolve(r);
      render();
    }
    asking = finish;
    signal?.addEventListener("abort", stop);

    const box = h("div", "al-ask", undefined, { role: "group", "aria-label": "AI エージェントからの確認" });
    const what = spec.kind === "lineage" ? `系統図「${spec.lineage}」を作ろうとしています` : `論文 ${spec.items.length} 件の取り込みを提案しています`;
    box.append(h("strong", "", `${spec.ai || "AI エージェント"} が${what}`));
    if (spec.purpose) box.append(h("p", "al-row-note", spec.purpose));
    const ok = button("al-btn al-primary", "", "", (e) => {
      // スクリプトからの押したふりは受け付けない
      if (e.isTrusted) finish({ ok: true, picked, lineage });
    });
    const label = () => {
      const n = picked.size;
      ok.textContent = spec.kind === "lineage" ? "作る" : n ? `${n} 件を取り込む` : lineage ? "系統図だけを作る" : "選んでください";
      ok.disabled = spec.kind !== "lineage" && !n && !lineage;
    };
    const ul = h("ul", "al-pick");
    spec.items.forEach((p, i) => {
      const l = h("label");
      const c = h("input", "", undefined, { type: "checkbox" });
      c.checked = picked.has(i);
      c.addEventListener("change", () => {
        if (c.checked) picked.add(i);
        else picked.delete(i);
        label();
      });
      const t = h("span");
      t.append(h("b", "", p.title));
      if (p.owned) t.append(h("em", "al-tag", "持っています"));
      if (p.reason) t.append(h("small", "", p.reason.length > 160 ? `${p.reason.slice(0, 160)}…` : p.reason));
      l.append(c, t);
      const li = h("li");
      li.append(l);
      ul.append(li);
    });
    if (spec.items.length) box.append(ul);
    if (spec.lineage && spec.kind !== "lineage") {
      const l = h("label", "al-line");
      const c = h("input", "", undefined, { type: "checkbox" });
      c.checked = true;
      c.addEventListener("change", () => {
        lineage = c.checked;
        label();
      });
      l.append(c, h("span", "", `系統図「${spec.lineage}」も作る`));
      box.append(l);
    }
    if (spec.skipped) box.append(h("p", "al-row-note", `ほかに AI が見送った ${spec.skipped} 件を、理由つきで調査の記録に残します`));
    const row = h("div", "al-actions");
    row.append(button("al-btn", "やめる", "", (e) => e.isTrusted && finish({ ok: false })), ok);
    label();
    box.append(row);
    el.approval.replaceChildren(box);
    render();
  });
}

// ───────────── 設定・つなぐ・外す ─────────────

async function save(prefs) {
  try {
    env.settings = await env.save(prefs);
    el.note.textContent = "社外秘・極秘のものは、どの範囲でも渡しません";
  } catch (e) {
    el.note.textContent = `変えられませんでした: ${e.message}`;
  }
  sync();
}

function sync() {
  const { prefs, policy } = env.settings;
  const order = SCOPES.map(([v]) => v);
  for (const i of el.scopes) {
    i.checked = i.value === prefs.scope;
    i.disabled = order.indexOf(i.value) > order.indexOf(policy.max_scope);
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
  if (!el) build();
  sync();
}

export function unmount() {
  endDemo();
  if (asking) asking({ ok: false });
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
    render();
  }
}

/** 動きの見本。通信はしない。 */
export function demo() {
  if (!el) return;
  endDemo();
  demoing = true;
  state = initial();
  el.banner.hidden = false;
  setSize("large");
  const at = (ms, ev) => demoTimers.push(setTimeout(() => emit({ ...ev, demo: true, at: Date.now() }), ms));
  const begin = (ms, id, tool, label, detail) => at(ms, { type: "start", id, tool, label, ai: "見本の AI", detail });
  begin(300, -1, "yomu_check_papers", "持っているか確かめる", "8 件の候補");
  at(1_500, { type: "end", id: -1, ok: true, passed: "持っている 2 件・前に見送った 1 件・新しい 5 件" });
  begin(2_200, -2, "yomu_ask_library", "ライブラリに質問", "イオン伝導度がいちばん高いのは？");
  at(5_200, { type: "end", id: -2, ok: true, passed: "答えと根拠 — 2 件: 見本 A、見本 B" });
  begin(6_000, -3, "yomu_import_papers", "論文を取り込む", "固体電解質の動向");
  for (let i = 1; i <= 5; i += 1) at(6_600 + i * 450, { type: "step", id: -3, done: i, total: 5, title: `見本の論文 ${i}`, ok: true });
  at(9_600, { type: "end", id: -3, ok: true, passed: "5 件を取り込んだ結果" });
  demoTimers.push(setTimeout(() => (el.banner.textContent = "見本はここまでです。何も送信・保存していません"), 10_200));
}
