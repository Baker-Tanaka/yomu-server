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
  yomu_read_sheaf: "sheaf",
  yomu_find_papers: "library",
  yomu_read_paper: "reading",
  yomu_ask: "ask",
  yomu_add_papers: "sheaf",
  yomu_update_sheaf: "sheaf",
};

/** 題名だけの範囲では使えないツールと、要る範囲（shared の agent::AGENT_TOOLS と同じ。テストで確かめる） */
const NEEDS = {
  yomu_ask: "summaries",
};
/** 範囲（後ろほど広い）と名前 */
export const SCOPES = [["titles", "題名だけ"], ["summaries", "要点まで"], ["excerpts", "本文の抜粋まで"]];
export const scopeRank = (v) => SCOPES.findIndex(([name]) => name === v);
export const scopeLabel = (v) => (SCOPES.find(([name]) => name === v) || ["", ""])[1];

/** 利用者の返事（または返事が無かった理由）→ AI への返事。断られたのでなければ、断られたと言わない。 */
const ANSWERS = {
  applied: ["反映しました", "利用者が下書きを反映しました"],
  revise: ["直しを頼みました", "利用者が直しを頼んでいます。feedback のとおりに下書きを直し、もう一度 finish: true で渡してください"],
  later: ["あとで確かめます", "利用者はあとで確かめます。下書きは保存してあります。いまは終わりにしてください"],
  discarded: ["下書きを捨てました", "利用者が下書きを捨てました。もう一度頼まれるまで、書かないでください"],
};
const NO_ANSWER = {
  paused: ["一時停止しました", "利用者が AI エージェントを一時停止しました"],
  timeout: ["時間切れです", "15 分のあいだ返事がありませんでした"],
  closed: ["確認を閉じました", "利用者がログアウトしたか、画面を開き直しました"],
  busy: ["確認が混んでいます", "確認を待っているものが多すぎます。前の返事が来てから、もう一度頼んでください"],
};
export function decision(why, more = {}) {
  if (!ANSWERS[why]) {
    const reason = NO_ANSWER[why] ? why : "closed";
    const [label, message] = NO_ANSWER[reason];
    return { decision: "no_answer", reason, label, message: `${message}。下書きは残っています` };
  }
  const [label, message] = ANSWERS[why];
  const out = { decision: why, label, message };
  if (why === "applied") return { ...out, papers_added: more.papers || 0, left_out: more.left_out || 0, failed: more.failed || [] };
  if (why === "revise") return { ...out, feedback: more.feedback || "" };
  return out;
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

const WRITES = new Set(["yomu_add_papers", "yomu_update_sheaf"]);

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
        done: 0, total: 0, steps: [], passed: "", result: "", error: "", ms: 0, count: 0, needs: "", scope: "", widened: "", outcome: "",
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
        outcome: ev.outcome || "",
        scope: ev.scope || "",
        needs: ev.refused && scopeRank(ev.scope) < scopeRank(NEEDS[r.tool]) ? NEEDS[r.tool] : "",
      }));
      return next === state ? state : { ...next, lastAt: ev.at };
    }
    case "widened":
      return patch(state, ev.id, () => ({ needs: "", widened: `範囲を「${ev.label}」に変えました。AI にもう一度頼んでください` }));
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
  if (r.outcome) return ["done", r.outcome];
  if (r.state === "cancelled") return ["done", `${r.label}: 取りやめました`];
  if (!ng) return ["done", `${r.label}: 終わりました`];
  if (!ok) return ["error", `${r.label}: ${ng} 件とも入りませんでした`];
  return ["partial", `${ok} 件を入れ、${ng} 件は入りませんでした`];
}

/** いま出すもの（カプセルの文字・割合・色の種類）。 */
export function view(state, now) {
  const last = state.log[state.log.length - 1];
  const find = (s) => state.log.findLast((r) => r.state === s);
  const make = (phase, headline, ratio = null, ai = state.ai) => ({ visible: true, phase, headline, ratio, ai });
  // 確認は 1 つずつ出すので、先に来たものを知らせる
  const approval = state.log.find((r) => r.state === "approval");
  if (approval) return make("approval", `${approval.label}: 確かめてください`, null, approval.ai);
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
