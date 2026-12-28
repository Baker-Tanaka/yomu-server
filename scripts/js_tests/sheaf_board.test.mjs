// エージェント・ライブの「Sheaf の盤面」の計算（crates/web/assets/sheaf_board.js）のテスト。
// 実行: node --test scripts/js_tests/
import assert from "node:assert/strict";
import test from "node:test";
import { MAX_ROWS, boardOf, diffBoard } from "../../crates/web/assets/sheaf_board.js";

const cell = (paper, column, value, more = {}) => ({ paper, column, value, by_ai: true, confirmed: false, check: "matched", ...more });
const info = { id: 1, name: "電解質", papers: [{ key: "a", title: "A" }], items: [] };
const body = { question: "問い", conclusion: "", open_points: [], columns: [{ name: "値" }], cells: [cell("a", "値", "1")] };
const detail = (draft, more = {}) => ({ id: 1, body: { ...body, ...more }, draft });
const draftOf = (d, more = {}) => ({ revision: 1, request: "", ready: false, draft: { columns: [], cells: [], papers: [], ...d }, ...more });
const tile = (b, id) => b.tiles.get(id);

test("今あるものは実線、下書きは点線、書き換えは別の印にする", () => {
  const b = boardOf(info, detail(draftOf({ conclusion: "結論", columns: [{ name: "温度" }], papers: [{ paper: { id: "b", title: "B" } }], cells: [cell("a", "値", "2"), cell("b", "温度", "25")] })));
  assert.equal(tile(b, "part:question").state, "kept");
  assert.equal(tile(b, "part:conclusion").state, "new");
  assert.equal(tile(b, "part:open_points"), undefined);
  assert.equal(tile(b, "paper:a").state, "kept");
  assert.equal(tile(b, "paper:b").state, "new");
  assert.equal(tile(b, "cell:a|値").state, "edit");
  assert.equal(tile(b, "cell:b|温度").state, "new");
  assert.deepEqual(b.columns, ["値", "温度"]);
  assert.deepEqual(b.rows.map((r) => r.key), ["b", "a"]);
  assert.equal(b.revision, 1);
});

test("値が同じ下書きは、変更に見せない", () => {
  const b = boardOf(info, detail(draftOf({ question: "問い", cells: [cell("a", "値", "1")] })));
  assert.equal(tile(b, "part:question").state, "kept");
  assert.equal(tile(b, "cell:a|値").state, "kept");
});

test("確かめていない値に印を付ける", () => {
  const warn = (more) => tile(boardOf(info, detail(null, { cells: [cell("a", "値", "1", more)] })), "cell:a|値").warn;
  assert.equal(warn({}), false);
  assert.equal(warn({ check: "missing" }), true);
  assert.equal(warn({ check: "missing", confirmed: true }), false);
  assert.equal(warn({ check: "no_quote", by_ai: false }), false);
});

test("増えた・変わった・反映された・消えたを見分ける", () => {
  const before = boardOf(info, detail(null));
  const one = boardOf(info, detail(draftOf({ cells: [cell("a", "値", "2")], papers: [{ paper: { id: "b", title: "B" } }] })));
  const d1 = diffBoard(before, one);
  assert.deepEqual([...d1.fresh].sort(), ["cell:a|値", "paper:b"]);
  assert.equal(d1.settled.size, 0);
  // 直した案: 値が変わったマスだけ
  const two = boardOf(info, detail(draftOf({ cells: [cell("a", "値", "3")], papers: [{ paper: { id: "b", title: "B" } }] }, { revision: 2 })));
  assert.deepEqual([...diffBoard(one, two).fresh], ["cell:a|値"]);
  // 反映: 論文 b は外したので消え、マスは実線になる
  const done = boardOf(info, detail(null, { cells: [cell("a", "値", "3")] }));
  const d3 = diffBoard(two, done);
  assert.deepEqual([...d3.settled], ["cell:a|値"]);
  assert.deepEqual([...d3.gone], ["paper:b"]);
  assert.equal(d3.fresh.size, 0);
});

test("下書きを捨てたら、反映されたようには見せない", () => {
  const one = boardOf(info, detail(draftOf({ conclusion: "結論", cells: [cell("a", "値", "2")] })));
  const d = diffBoard(one, boardOf(info, detail(null)));
  assert.equal(d.settled.size, 0);
  assert.deepEqual([...d.gone], ["part:conclusion"]);
  // 元の値に戻ったマスは、変わったものとして見せる
  assert.deepEqual([...d.fresh], ["cell:a|値"]);
});

test("初めて見る Sheaf では、動かさない", () => {
  const b = boardOf(info, detail(null));
  for (const prev of [null, { ...b, id: 9 }]) {
    const d = diffBoard(prev, b);
    assert.equal(d.fresh.size + d.settled.size + d.gone.size, 0);
  }
  // ただし、下書きは初めてでも見せる
  assert.equal(diffBoard(null, boardOf(info, detail(draftOf({ conclusion: "x" })))).fresh.size, 1);
});

test("行が多いときは、変わった論文を優先して出す", () => {
  const papers = Array.from({ length: 30 }, (_, i) => ({ key: `p${i}`, title: `P${i}` }));
  const b = boardOf({ ...info, papers }, detail(draftOf({ cells: [cell("p29", "値", "1")] }), { cells: [] }));
  assert.equal(b.rows.length, MAX_ROWS);
  assert.ok(b.rows.some((r) => r.key === "p29"));
  assert.equal(b.more, 30 - MAX_ROWS);
});

test("状態の言葉", () => {
  assert.match(boardOf(info, detail(null)).status, /反映ずみ/);
  assert.match(boardOf(info, detail(draftOf({}))).status, /作業中/);
  assert.match(boardOf(info, detail(draftOf({}, { ready: true }))).status, /確認待ち/);
  assert.match(boardOf(info, detail(draftOf({}, { request: "x" }))).status, /直し/);
});
