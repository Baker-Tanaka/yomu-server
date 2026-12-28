// エージェント・ライブの「Sheaf の盤面」の計算。DOM には触らない（sheaf_board_view.js が描く）。
// サーバーにある本当の状態（中身と下書き）だけから盤面を作り、前に見せた盤面との差から、動かす所を決める。
// テスト: node --test scripts/js_tests/

/** 出す行（論文）と列の数 */
export const MAX_ROWS = 8;
export const MAX_COLUMNS = 10;

/** 札（いつも同じ場所に出す。無いものは空き） */
export const PARTS = [["question", "問い"], ["conclusion", "結論"], ["open_points", "未解決の点"], ["lineage", "系統図"]];

const baseId = (id) => String(id || "").trim().replace(/^https?:\/\/(www\.)?arxiv\.org\/(abs|pdf|html)\//i, "").replace(/\.pdf$/i, "").replace(/v\d+$/, "");
const text = (v) => (Array.isArray(v) ? v.join("\n") : v || "");

/** 人の確かめが要る値か（shared の SheafCell::unverified と同じ）。 */
const unverified = (c) => c.by_ai && !c.confirmed && c.check !== "matched";

/**
 * 盤面。`info` は一覧の 1 件、`detail` は GET /api/sheaves/{id} の応答。
 * tiles: 印（part:…・paper:…・cell:論文|列）→ { state: "kept" | "new" | "edit", value, warn }
 */
export function boardOf(info, detail) {
  const { body } = detail;
  const state = detail.draft;
  const draft = (state && state.draft) || {};
  const tiles = new Map();
  /** 今の値と下書きの値から 1 枚を置く。どちらも空なら置かない。 */
  const put = (id, now, next, warn = false) => {
    if (next && next !== now) tiles.set(id, { state: now ? "edit" : "new", value: next, warn });
    else if (now) tiles.set(id, { state: "kept", value: now, warn });
  };
  const charts = (info.items || []).filter((i) => i.kind === "lineage");
  put("part:question", body.question, draft.question);
  put("part:conclusion", body.conclusion, draft.conclusion);
  put("part:open_points", text(body.open_points), text(draft.open_points));
  put("part:lineage", charts.length ? charts[charts.length - 1].title : "", draft.lineage ? draft.lineage.title || "系統図" : "");

  const owned = new Set(info.papers.map((p) => p.key));
  const added = (draft.papers || []).map((p) => ({ key: baseId(p.paper.id), title: p.paper.title })).filter((p) => !owned.has(p.key));
  const papers = [...added, ...info.papers.map((p) => ({ key: p.key, title: p.title }))];
  for (const p of papers) tiles.set(`paper:${p.key}`, { state: owned.has(p.key) ? "kept" : "new", value: p.title, warn: false });

  const columns = body.columns.map((c) => c.name);
  for (const c of draft.columns || []) if (!columns.includes(c.name)) columns.push(c.name);
  const cells = new Map(body.cells.map((c) => [`cell:${c.paper}|${c.column}`, { now: c }]));
  for (const c of draft.cells || []) {
    const id = `cell:${c.paper}|${c.column}`;
    cells.set(id, { ...cells.get(id), next: c });
  }
  for (const [id, { now, next }] of cells) {
    const changed = next && (!now || next.value !== now.value);
    put(id, now ? now.value : "", next ? next.value : "", unverified(changed ? next : now || next));
  }

  // 変わった論文を先に選び、並び順は元のまま
  const touched = (p) => [...tiles].some(([id, t]) => t.state !== "kept" && (id === `paper:${p.key}` || id.startsWith(`cell:${p.key}|`)));
  const picked = new Set([...papers.filter(touched), ...papers.filter((p) => !touched(p))].slice(0, MAX_ROWS));
  const count = (s) => [...tiles.values()].filter((t) => t.state !== "kept").length * s;
  return {
    id: info.id,
    name: info.name,
    revision: state ? state.revision : 0,
    status: !state ? "反映ずみ" : state.request ? "直しを依頼中" : state.ready ? "確認待ち" : "AI が作業中",
    drafting: Boolean(state),
    tiles,
    columns: columns.slice(0, MAX_COLUMNS),
    rows: papers.filter((p) => picked.has(p)),
    more: papers.length - picked.size,
    changed: count(1),
  };
}

/**
 * 動かす所。fresh: 増えた・変わった、settled: 下書きが反映された、gone: 消えた（捨てた・外した）。
 * 初めて見る Sheaf では、前からあるものは動かさない。
 */
export function diffBoard(prev, next) {
  const out = { fresh: new Set(), settled: new Set(), gone: new Set() };
  const known = prev && prev.id === next.id;
  for (const [id, t] of next.tiles) {
    const old = known ? prev.tiles.get(id) : undefined;
    if (!old) {
      if (known || t.state !== "kept") out.fresh.add(id);
    } else if (old.value !== t.value) {
      out.fresh.add(id);
    } else if (old.state !== "kept" && t.state === "kept") {
      out.settled.add(id);
    }
  }
  if (known) for (const id of prev.tiles.keys()) if (!next.tiles.has(id)) out.gone.add(id);
  return out;
}
