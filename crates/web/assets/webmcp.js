// WebMCP（ブラウザーの AI エージェント向けのツール。#111）。
// ブラウザーが WebMCP を持つときだけ（呼び方の違いは webmcp_host.js が吸収する）、webmcp.rs が import() して install() を呼ぶ。
// - ツールはこのタブのログイン（Cookie）で /api/agent/* を呼ぶ。渡してよい範囲・一時停止・情報の区分はサーバーが確かめる
// - AI が書くのは Sheaf の下書きだけ。仕上げ（finish）のときに、画面の中の確認（agent_live.js）で利用者の返事を待つ
//   （反映する・直しを頼む・あとで・捨てる）。直しを頼むと、その指示が AI に返る
// - 名前は shared の agent::AGENT_TOOLS と同じ（テストで確かめる）。増やす前に、今あるツールの項目で足りないかを考える
import { decision } from "/agent_core.js";
import * as live from "/agent_live.js";
import { findHost } from "/webmcp_host.js";

let hooks = {};
let nextId = 1;
let pending = new AbortController();

function reply(value) {
  return { content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value) }] };
}

/** 動いているものを止める。`why`（paused・closed）は、返事を待っている AI への返事になる。 */
function stopAll(why) {
  const e = new DOMException(decision(why).message, "AbortError");
  e.why = why;
  pending.abort(e);
  pending = new AbortController();
}

async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    credentials: "same-origin",
    signal: pending.signal,
    headers: body === undefined ? {} : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const raw = await res.text();
  let data = raw;
  try {
    data = raw ? JSON.parse(raw) : null;
  } catch (_) {
    // JSON でなければ文字のまま
  }
  if (!res.ok) {
    const e = new Error(data && data.error ? data.error : `HTTP ${res.status}`);
    e.refused = res.status === 403;
    throw e;
  }
  return data;
}

const str = (v) => (typeof v === "string" ? v : v === undefined || v === null ? "" : String(v));
const list = (v) => (Array.isArray(v) ? v : []);
const int = (v) => (Number.isInteger(Number(v)) ? Number(v) : 0);

/** 動きを画面に出しながら run() を実行する。run は { value, passed, ... } を返す。 */
async function track(tool, label, args, run) {
  const id = nextId++;
  const ai = str(args && args.ai);
  live.emit({ type: "start", id, tool, label, ai, detail: str(args && (args.query || args.question || args.summary)), at: Date.now() });
  try {
    const out = await run(id, ai);
    live.emit({
      type: "end", id, ok: true, at: Date.now(), cancelled: out.cancelled, passed: out.passed, outcome: out.outcome,
      result: typeof out.value === "string" ? out.value : JSON.stringify(out.value, null, 2),
    });
    return reply(out.value);
  } catch (e) {
    const message = e && e.message ? e.message : String(e);
    live.emit({ type: "end", id, ok: false, error: message, refused: Boolean(e && e.refused), at: Date.now() });
    // 例外にすると、ブラウザーが理由を「Tool execution failed.」に置き換えてエージェントに届かない
    return { ...reply({ error: message }), isError: true };
  }
}

/** サーバーが答えを作るツール。 */
const ask = (tool, label, extra) => (args = {}) =>
  track(tool, label, args, async (_, ai) => {
    const more = extra ? extra(args) : args;
    const r = await api("POST", "/api/agent/call", { tool, args: more, ai });
    return { value: r.result, passed: r.passed };
  });

function changed() {
  window.dispatchEvent(new CustomEvent("yomu-webmcp-changed"));
}

/** 下書きに書き、画面の Sheaf も読み直させる。 */
async function writeDraft(args, draft, finish) {
  const sheaf_id = int(args.sheaf_id);
  if (!sheaf_id) throw new Error("sheaf_id がありません。yomu_read_sheaf で調べてください");
  const r = await api("POST", "/api/agent/draft", { sheaf_id, finish, draft: { ...draft, ai: str(args.ai), summary: str(args.summary) } });
  changed();
  live.refreshSheaf(sheaf_id);
  return r;
}

const checks = (r) => (r.checks ? { quote_checks: r.checks.map(([paper_id, column, check]) => ({ paper_id, column, check })) } : {});

function addPapers(args) {
  return track("yomu_add_papers", "論文を下書きに入れる", args, async (id) => {
    const papers = list(args.papers);
    const skipped = list(args.skipped);
    if (!papers.length && !skipped.length) throw new Error("papers か skipped を入れてください");
    if (papers.length > 100) throw new Error("papers は 1 回に 100 件までです");
    const r = await writeDraft(
      args,
      {
        papers: papers.map((p) => ({
          paper: { id: str(p.id), title: str(p.title), authors: list(p.authors).map(str), tags: list(p.tags).map(str), note: str(p.note), pdf: "" },
          reason: str(p.reason),
        })),
        skipped: skipped.map((p) => ({ id: str(p.id), title: str(p.title), reason: str(p.reason) })),
      },
      false,
    );
    // 動きの表示: 入った論文の数だけ点を足す（断られたものは、理由を AI にも画面にも出す）
    const total = papers.length;
    papers.forEach((p, i) => {
      const bad = r.rejected.find((x) => x.startsWith(`${str(p.id).trim()}:`));
      live.emit({ type: "step", id, done: i + 1, total, title: str(p.title) || str(p.id), ok: !bad, message: bad || "" });
    });
    return {
      passed: `下書きに入れた結果（論文 ${r.papers} 件）`,
      value: { revision: r.revision, papers_in_draft: r.papers, rejected: r.rejected, note: "Saved as a draft. Nothing is applied until the user approves." },
    };
  });
}

function updateSheaf(args) {
  return track("yomu_update_sheaf", "下書きを書く", args, async (id, ai) => {
    const has = (k) => args[k] !== undefined && args[k] !== null;
    const l = args.lineage;
    const r = await writeDraft(
      args,
      {
        question: has("question") ? str(args.question) : null,
        conclusion: has("conclusion") ? str(args.conclusion) : null,
        open_points: has("open_points") ? list(args.open_points).map(str) : null,
        columns: list(args.columns).map((c) => (typeof c === "string" ? { name: c, hint: "" } : { name: str(c.name), hint: str(c.hint) })),
        cells: list(args.cells).map((c) => ({ paper: str(c.paper_id), column: str(c.column), value: str(c.value), quote: str(c.quote) })),
        lineage: l
          ? {
              title: str(l.title),
              lanes: list(l.lanes).map((x) => ({ id: str(x.id), name: str(x.name) })),
              papers: list(l.papers).map((x) => ({ id: str(x.id), short: str(x.short), lane: str(x.lane), mark: str(x.mark), summary: str(x.summary) })),
              links: list(l.links).map((x) => ({ from: str(x.from), to: str(x.to), type: str(x.type), note: str(x.note) })),
            }
          : null,
      },
      args.finish === true,
    );
    const saved = { revision: r.revision, papers_in_draft: r.papers, cells_in_draft: r.cells, rejected: r.rejected, ...checks(r) };
    if (args.finish !== true) return { passed: `下書きに書いた結果（表 ${r.cells} マス）`, value: { ...saved, status: "draft_saved" } };
    live.emit({ type: "approval", id, count: 1 });
    const choice = await live.review({ ai, sheaf: int(args.sheaf_id), draft: r, summary: str(args.summary) }, pending.signal);
    live.emit({ type: "approved", id, count: 1 });
    if (choice.why === "applied" || choice.why === "discarded") changed();
    live.refreshSheaf(int(args.sheaf_id));
    const d = decision(choice.why, choice);
    return { value: { ...saved, ...d }, passed: `返事: ${d.label}`, outcome: d.label, cancelled: choice.why !== "applied" && choice.why !== "revise" };
  });
}

const S = (description) => ({ type: "string", description });
const A = (properties, required = [], description) => ({ type: "array", description, items: { type: "object", properties, required } });
const AI = S("Your name (e.g. Claude). Shown to the user.");
const obj = (properties, required = []) => ({ type: "object", properties: { ...properties, ai: AI }, required });
const SHEAF = { type: "integer", description: "Sheaf id from yomu_read_sheaf." };
const ID = S("arXiv id or URL");

function tools() {
  const read = { readOnlyHint: true };
  const write = { readOnlyHint: false };
  return [
    {
      name: "yomu_read_sheaf", annotations: read, inputSchema: obj({ sheaf_id: { ...SHEAF, description: "Omit to list the Sheaves open to you." } }),
      description: "A Sheaf is one research theme: question, conclusion, open points, comparison table, papers, graphs. Returns also last_applied_at, new_candidates, skipped_before, fixed Japanese terms (glossary), and draft.revision_request (what the user wants changed). Call this first.",
      execute: (args = {}) => {
        // 読んだ Sheaf を、利用者の画面の盤面にも出す
        live.refreshSheaf(int(args.sheaf_id));
        return ask("yomu_read_sheaf", "Sheaf を読む")(args);
      },
    },
    {
      name: "yomu_find_papers", annotations: read,
      inputSchema: obj({
        query: S("Words in title, author, tag or id of the user's papers. Empty returns the newest."),
        papers: A({ id: ID, title: S("Title") }, [], "Instead of query: up to 100 candidates to check."), sheaf_id: SHEAF,
      }),
      description: "Search the user's library, or check candidates before recommending them: status is 'owned', 'skipped_before' (with reason and skipped_by) or 'new'.",
      execute: ask("yomu_find_papers", "論文を探す"),
    },
    {
      name: "yomu_read_paper", annotations: read,
      inputSchema: obj({ id: S("Paper id. Omit for the paper the user is reading now, with the selected text."), query: S("What to look for in the full text. Returns the closest passages.") }),
      description: "Key points of one paper, and passages of its text near the query, if the user allows. Works for the user's PDFs too.",
      execute: ask("yomu_read_paper", "論文を読む", (args) => (str(args.id).trim() ? args : { ...args, reading: hooks.reading ? JSON.parse(hooks.reading()) : {} })),
    },
    {
      name: "yomu_ask", annotations: read, inputSchema: obj({ question: S("One question, in Japanese or English."), sheaf_id: SHEAF }, ["question"]),
      description: "Ask a question over the user's own papers and reports. A local model answers with sources. Takes about 10-30 seconds.",
      execute: ask("yomu_ask", "手元の文書に質問"),
    },
    {
      name: "yomu_add_papers", annotations: write,
      inputSchema: obj(
        {
          sheaf_id: SHEAF,
          papers: A({
            id: ID, title: S("Title as published"), authors: { type: "array", items: { type: "string" } }, tags: { type: "array", items: { type: "string" }, description: "Up to 10 short labels." },
            note: S("Japanese Markdown: key points."), reason: S("One Japanese sentence: why it matters for the question."),
          }, ["id", "title"]),
          skipped: A({ id: ID, title: S("Title"), reason: S("Why not (Japanese)") }, [], "Papers you decided against. Also removes a paper from the draft."),
        },
        ["ai", "sheaf_id"],
      ),
      description: "Put researched papers into the Sheaf's draft. Nothing is applied until the user approves the draft.",
      execute: (args = {}) => addPapers(args),
    },
    {
      name: "yomu_update_sheaf", annotations: write,
      inputSchema: obj(
        {
          sheaf_id: SHEAF, summary: S("One or two Japanese sentences: what you did."),
          question: S("Only if the user asked to change it."), conclusion: S("Japanese Markdown: the answer so far, with paper ids as evidence."),
          open_points: { type: "array", items: { type: "string" }, description: "What is still unknown. Replaces the list." },
          columns: A({ name: S("Up to 30 characters"), hint: S("What to write, with unit") }, ["name"], "Table columns to add."),
          cells: A({ paper_id: ID, column: S("Column name"), value: S("Value with unit. Empty withdraws the cell."), quote: S("Verbatim sentence from the paper that shows the value. Yomu checks it against the text.") }, ["paper_id", "column", "value"], "Table cells. Papers must be in the Sheaf or its draft."),
          lineage: {
            type: "object", description: "Optional lineage chart (系統図).",
            properties: {
              title: S("Title"), lanes: A({ id: S("a-z0-9_"), name: S("Japanese name") }, ["id", "name"], "Method families (rows)."),
              papers: A({ id: ID, short: S("Short name, e.g. ViNT"), lane: S("Lane id"), mark: S("Optional short Japanese label that fits the theme, e.g. 量産ずみ or 試作. Use the same few words across papers; omit if unverified."), summary: S("One Japanese sentence") }, ["id"]),
              links: A({ from: S("Paper id (earlier)"), to: S("Paper id (later)"), type: S("direct, inferred or reuse"), note: S("Why") }, ["from", "to"]),
            },
          },
          finish: { type: "boolean", description: "True when all work is ready. The call then waits (minutes) for the user." },
        },
        ["ai", "sheaf_id"],
      ),
      description: "Write the draft of a Sheaf. Send only what changes. With finish: true it returns the user's decision: 'applied', 'revise' (fix as in feedback, then finish again), 'later', 'discarded', or why no answer came.",
      execute: (args = {}) => updateSheaf(args),
    },
  ];
}

let controller = null;

/// ツールを登録する。登録した数を返す（WebMCP が無い・管理者が切っていれば 0）。もう一度呼ぶと前の登録を外して登録し直す。
/// `h`: { reading(): 読んでいる論文の JSON, openSheaf(番号): Sheaf の画面を開く }
export async function install(h) {
  hooks = h || {};
  uninstall();
  const settings = await api("GET", "/api/agent/settings");
  live.mount({
    settings,
    save: (prefs) => api("PUT", "/api/agent/settings", prefs),
    stop: () => stopAll("paused"),
    // 盤面に出す本当の状態（AI には返さない）
    sheaf: async (id) => {
      const get = (path) => fetch(path, { credentials: "same-origin" }).then((r) => (r.ok ? r.json() : null));
      const [all, detail] = await Promise.all([get("/api/sheaves"), get(`/api/sheaves/${id}`)]);
      const info = all && all.sheaves.find((s) => s.id === id && s.mine);
      return info && detail ? { info, detail } : null;
    },
    openSheaf: (id) => hooks.openSheaf && hooks.openSheaf(id || 0),
    // 画面からの操作。AI を止めたとき（pending）に巻き込まれないよう、別に送る
    act: async (method, path, body) => {
      const res = await fetch(path, {
        method, credentials: "same-origin", headers: body ? { "Content-Type": "application/json" } : {}, body: body ? JSON.stringify(body) : undefined,
      });
      const data = await res.json().catch(() => null);
      if (!res.ok) throw Object.assign(new Error(data && data.error ? data.error : `HTTP ${res.status}`), { status: res.status });
      changed();
      return data;
    },
  });
  const host = findHost(window);
  if (!settings.policy.enabled || !host) return 0;
  controller = new AbortController();
  let count = 0;
  for (const tool of tools()) {
    try {
      // 新しい版は Promise を返し、signal で外せる。古い版は同期で、unregisterTool で外す
      await host.register(tool, controller.signal);
      count += 1;
    } catch (e) {
      console.warn("WebMCP: registerTool failed", tool.name, e);
    }
  }
  return count;
}

/// Sheaf の画面で下書きを決めた（返事を待っている AI に伝える）。`d`: { sheaf, why, feedback, papers, … } の JSON
export function decided(json) {
  live.decided(JSON.parse(json));
}

/// 動きの見本を見せる（何も送らない・保存しない）。
export function demo() {
  live.demo();
}

/// 登録を外す（ログアウトしたとき）。動いているものも止める。
export function uninstall() {
  stopAll("closed");
  live.unmount();
  const mc = context();
  if (controller) {
    controller.abort();
    controller = null;
  }
  if (mc && typeof mc.unregisterTool === "function") {
    for (const t of tools()) {
      try {
        mc.unregisterTool(t.name);
      } catch (_) {
        // 登録していなければ何もしない
      }
    }
  }
}
