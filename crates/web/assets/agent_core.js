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
        done: 0, total: 0, steps: [], passed: "", result: "", error: "", ms: 0, count: 0,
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
      }));
      return next === state ? state : { ...next, lastAt: ev.at };
    }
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

/** いま出すもの（カプセルの文字・割合・色の種類）。 */
export function view(state, now) {
  const last = state.log[state.log.length - 1];
  const find = (s) => state.log.findLast((r) => r.state === s);
  const make = (phase, headline, ratio = null) => ({ visible: true, phase, headline, ratio });
  const approval = find("approval");
  if (approval) return make("approval", `${approval.label}: 確認してください`);
  // 書き込みと読み取りが重なっていたら、書き込みを見せる
  const running = state.log.findLast((r) => r.state === "running" && r.write) || find("running");
  if (running) {
    const count = running.total > 0 ? ` ${running.done}/${running.total}` : "";
    return make(running.write ? "writing" : "reading", `${running.label}${count}`, running.total > 0 ? running.done / running.total : null);
  }
  if (state.paused) return make("paused", "一時停止中");
  const error = last && last.state === "error" && !last.seen ? last : null;
  if (!last) return { visible: false, phase: "idle", headline: "", ratio: null };
  const idle = now - state.lastAt;
  // 失敗は、詳細を開いて見るまで出しておく
  if (error) return make("error", `${error.label}: うまくいきませんでした`);
  if (idle > LINGER_MS) return { visible: false, phase: "idle", headline: "", ratio: null };
  if (idle < DONE_MS) {
    return make("done", last.state === "cancelled" ? `${last.label}: 取りやめました` : `${last.label}: 終わりました`, 1);
  }
  return make("waiting", "次の指示を待っています");
}
