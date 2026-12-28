// エージェント・ライブ（WebMCP の動きの表示）の状態の計算。DOM には触らない（agent_live.js が描く）。
// 本当に起きたことだけから作る: 割合は終わった件数から出し、エージェントが自分の側で考えている間は「次の指示を待っています」とする。
// テスト: node --test scripts/js_tests/

/** 残す記録の数 */
export const MAX_LOG = 100;
/** 最後の動きから、カプセルを隠すまでの時間（ミリ秒） */
export const LINGER_MS = 45_000;
/** 「終わりました」を出しておく時間 */
const DONE_MS = 3_000;

/** ツール → 図の行き先（agent_live.js の点の名前） */
export const DESTINATIONS = {
  yomu_search_my_library: "library",
  yomu_check_papers: "library",
  yomu_list_trees: "graph",
  yomu_get_tree: "graph",
  yomu_current_reading: "reading",
  yomu_ask_library: "ask",
  yomu_get_card: "ask",
  yomu_get_glossary: "ask",
  yomu_lineage_spec: "graph",
  yomu_import_papers: "library",
  yomu_create_lineage: "graph",
  yomu_draft_comment: "reading",
};

/** 題名だけの範囲では使えないツールと、要る範囲（shared の agent::AGENT_TOOLS と同じ。テストで確かめる） */
const NEEDS = {
  yomu_ask_library: "summaries",
  yomu_get_card: "summaries",
  yomu_get_glossary: "summaries",
};
/** 範囲（後ろほど広い）と名前 */
export const SCOPES = [["titles", "題名だけ"], ["summaries", "要点まで"], ["excerpts", "本文の抜粋まで"]];
export const scopeRank = (v) => SCOPES.findIndex(([name]) => name === v);
export const scopeLabel = (v) => (SCOPES.find(([name]) => name === v) || ["", ""])[1];

/** 確認が済まなかった理由 → AI への返事。断ったのでなければ、断ったと言わない。 */
const CANCELLED = {
  declined: "利用者が断りました",
  paused: "確認の前に、利用者が AI エージェントを一時停止しました。再開してから、もう一度頼めます",
  timeout: "15 分のあいだ返事が無かったので、確認を閉じました。提案が断られたわけではありません",
  closed: "利用者がログアウトしたか、画面を開き直したので、確認を閉じました。提案が断られたわけではありません",
  busy: "確認を待っている提案が多すぎます。前の提案の結果が返ってから、もう一度頼んでください",
};
export function cancelled(why) {
  const reason = CANCELLED[why] ? why : "closed";
  return { cancelled: true, reason, message: CANCELLED[reason] };
}

const EDGE = 8;
/** 小さな表示とパネルのすき間 */
const GAP = 8;
/** 上にこれだけ空いていれば、いつも上に開く */
const ENOUGH = 420;

/**
 * 小さな表示（左端・下端からの距離）を画面の中に収め、パネルを開く向き・横のずらし・高さの上限を決める。
 * パネルが画面の外に出ると、中身を見ないまま承認できてしまうため、どこに置いても全体が見えるようにする。
 */
export function placeDock({ left, bottom, pillW, pillH, panelW, vw, vh }) {
  const clamp = (v, max) => Math.min(Math.max(EDGE, v), Math.max(EDGE, max));
  const x = clamp(left, vw - pillW - EDGE);
  const y = clamp(bottom, vh - pillH - EDGE);
  const above = vh - y - pillH - GAP - EDGE;
  const below = y - GAP - EDGE;
  const down = above < ENOUGH && below > above;
  return { left: x, bottom: y, shift: Math.min(0, Math.max(EDGE, vw - EDGE - panelW) - x), down, maxH: down ? below : above };
}

const WRITES = new Set(["yomu_import_papers", "yomu_create_lineage", "yomu_draft_comment"]);

export function initial() {
  return { log: [], paused: false, lastAt: 0, ai: "" };
}

/** 1 件を書き換えた新しい状態（知らない番号なら元のまま）。 */
function patch(state, id, change) {
  if (!state.log.some((r) => r.id === id)) return state;
  return { ...state, log: state.log.map((r) => (r.id === id ? { ...r, ...change(r) } : r)) };
}

/** 上限を超えたら古い順に消す。動いているものは残す。 */
function trim(log) {
  let extra = log.length - MAX_LOG;
  return extra <= 0 ? log : log.filter((r) => r.state === "running" || r.state === "approval" || extra-- <= 0);
}

export function reduce(state, ev) {
  switch (ev.type) {
    case "start": {
      const row = {
        id: ev.id, tool: ev.tool, label: ev.label, ai: ev.ai || "", detail: ev.detail || "", at: ev.at,
        state: "running", write: WRITES.has(ev.tool), dest: DESTINATIONS[ev.tool] || "library",
        done: 0, total: 0, steps: [], passed: "", result: "", error: "", ms: 0, count: 0, needs: "", scope: "", widened: "",
      };
      return { ...state, ai: ev.ai || state.ai, lastAt: ev.at, log: trim([...state.log, row]) };
    }
    case "approval":
      return patch(state, ev.id, () => ({ state: "approval", count: ev.count }));
    case "approved":
      return patch(state, ev.id, () => ({ state: "running", count: ev.count }));
    case "step":
      return patch(state, ev.id, (r) => ({
        done: ev.done, total: ev.total, steps: [...r.steps, { title: ev.title, ok: ev.ok, message: ev.message || "" }],
      }));
    case "end": {
      const next = patch(state, ev.id, (r) => ({
        state: ev.cancelled ? "cancelled" : ev.ok ? "done" : "error",
        ms: Math.max(0, ev.at - r.at), passed: ev.passed || "", result: ev.result || "", error: ev.error || "",
        undo: ev.undo || 0,
        scope: ev.scope || "",
        needs: ev.refused && scopeRank(ev.scope) < scopeRank(NEEDS[r.tool]) ? NEEDS[r.tool] : "",
      }));
      return next === state ? state : { ...next, lastAt: ev.at };
    }
    case "widened":
      return patch(state, ev.id, () => ({ needs: "", widened: `範囲を「${ev.label}」に変えました。AI にもう一度頼んでください` }));
    case "undone":
      return patch(state, ev.id, () => ({ undo: 0, passed: ev.message }));
    case "seen":
      return { ...state, log: state.log.map((r) => (r.state === "error" ? { ...r, seen: true } : r)) };
    case "paused":
      return { ...state, paused: ev.on };
    case "clear":
      return { ...state, log: state.log.filter((r) => r.state === "running" || r.state === "approval") };
    default:
      return state;
  }
}

/** 終わったものの短い説明。一部が失敗したら、その数も言う。 */
function outcome(r) {
  const ng = r.steps.filter((st) => !st.ok).length;
  const ok = r.steps.length - ng;
  if (r.state === "cancelled") return ["done", `${r.label}: 取りやめました`];
  if (!ng) return ["done", `${r.label}: 終わりました`];
  if (!ok) return ["error", `${r.label}: ${ng} 件とも失敗しました`];
  return ["partial", `${ok} 件を取り込み、${ng} 件は失敗しました`];
}

/** いま出すもの（カプセルの文字・割合・色の種類）。 */
export function view(state, now) {
  const last = state.log[state.log.length - 1];
  const find = (s) => state.log.findLast((r) => r.state === s);
  const make = (phase, headline, ratio = null, ai = state.ai) => ({ visible: true, phase, headline, ratio, ai });
  // 確認は 1 つずつ出すので、先に来たものを知らせる
  const approval = state.log.find((r) => r.state === "approval");
  if (approval) return make("approval", `${approval.label}: 確認してください`, null, approval.ai);
  // 書き込みと読み取りが重なっていたら、書き込みを見せる
  const running = state.log.findLast((r) => r.state === "running" && r.write) || find("running");
  if (running) {
    const count = running.total > 0 ? ` ${running.done}/${running.total}` : "";
    return make(running.write ? "writing" : "reading", `${running.label}${count}`, running.total > 0 ? running.done / running.total : null, running.ai);
  }
  if (state.paused) return make("paused", "一時停止中");
  const error = last && last.state === "error" && !last.seen ? last : null;
  if (!last) return { visible: false, phase: "idle", headline: "", ratio: null };
  const idle = now - state.lastAt;
  // 失敗は、詳細を開いて見るまで出しておく
  if (error && error.widened) return make("waiting", error.widened);
  if (error && error.needs) return make("error", `${error.label}: 範囲が「${scopeLabel(error.scope)}」なので断りました`);
  if (error) return make("error", `${error.label}: うまくいきませんでした`);
  if (idle > LINGER_MS) return { visible: false, phase: "idle", headline: "", ratio: null };
  const [phase, text] = outcome(last);
  if (idle < DONE_MS || phase !== "done") return make(phase, text, 1);
  return make("waiting", "次の指示を待っています");
}
