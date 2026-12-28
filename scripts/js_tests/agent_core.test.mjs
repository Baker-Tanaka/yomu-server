// エージェント・ライブの状態の計算（crates/web/assets/agent_core.js）のテスト。
// 実行: node --test scripts/js_tests/
import assert from "node:assert/strict";
import test from "node:test";
import { DESTINATIONS, LINGER_MS, MAX_LOG, initial, reduce, view } from "../../crates/web/assets/agent_core.js";

const run = (events, from = initial()) => events.reduce(reduce, from);
const start = (id, tool = "yomu_search_my_library", at = 0) => ({ type: "start", id, tool, label: "論文を探す", ai: "Claude", at });

test("呼ばれるまでは何も出さない", () => {
  assert.equal(view(initial(), 0).visible, false);
});

test("読み取り中・書き込み中を分けて出す", () => {
  assert.equal(view(run([start(1)]), 10).phase, "reading");
  assert.equal(view(run([start(1, "yomu_import_papers")]), 10).phase, "writing");
  assert.match(view(run([start(1)]), 10).headline, /論文を探す/);
});

test("割合は、実際に終わった件数からだけ出す", () => {
  const s = run([start(1, "yomu_import_papers")]);
  assert.equal(view(s, 1).ratio, null);
  const v = view(run([{ type: "step", id: 1, done: 3, total: 8, title: "A", ok: true }], s), 1);
  assert.equal(v.ratio, 3 / 8);
  assert.match(v.headline, /3\/8/);
});

test("承認待ちは、ほかの動きより優先して知らせる", () => {
  const s = run([start(1, "yomu_import_papers"), { type: "approval", id: 1, count: 4 }, start(2)]);
  assert.equal(view(s, 1).phase, "approval");
  const after = run([{ type: "approved", id: 1, count: 2 }], s);
  assert.equal(view(after, 1).phase, "writing");
});

test("終わったあとは指示待ちになり、しばらくすると隠れる", () => {
  const s = run([start(1), { type: "end", id: 1, ok: true, passed: "2 件", at: 200 }]);
  assert.equal(s.log[0].ms, 200);
  assert.equal(view(s, 300).phase, "done");
  const later = view(s, 200 + 5_000);
  assert.equal(later.phase, "waiting");
  assert.match(later.headline, /次の指示/);
  assert.equal(view(s, 200 + LINGER_MS + 1).visible, false);
});

test("失敗は、見るまで隠さない", () => {
  const s = run([start(1), { type: "end", id: 1, ok: false, error: "だめ", at: 200 }]);
  assert.equal(view(s, 200 + LINGER_MS * 5).phase, "error");
  assert.equal(view(run([{ type: "seen" }], s), 200 + LINGER_MS * 5).visible, false);
});

test("失敗のあとに成功したら、失敗は知らせ続けない", () => {
  const s = run([start(1), { type: "end", id: 1, ok: false, error: "だめ", at: 200 }, start(2, "yomu_get_tree", 300), { type: "end", id: 2, ok: true, at: 400 }]);
  assert.equal(view(s, 500).phase, "done");
});

test("利用者が断ったのは失敗ではない", () => {
  const s = run([start(1, "yomu_import_papers"), { type: "end", id: 1, ok: true, cancelled: true, at: 5 }]);
  assert.equal(s.log[0].state, "cancelled");
  assert.notEqual(view(s, 6).phase, "error");
});

test("一時停止は、動いていなくても出し続ける", () => {
  const s = run([{ type: "paused", on: true }]);
  assert.equal(view(s, 1e9).visible, true);
  assert.equal(view(s, 1e9).phase, "paused");
});

test("記録は上限までで、動いているものは消さない", () => {
  const events = [start(0)];
  for (let i = 1; i <= MAX_LOG + 20; i += 1) events.push(start(i), { type: "end", id: i, ok: true, at: 1 });
  const s = run(events);
  assert.equal(s.log.length, MAX_LOG);
  assert.ok(s.log.some((r) => r.id === 0 && r.state === "running"));
});

test("知らない番号の知らせは無視し、元の状態を書き換えない", () => {
  const a = run([start(1)]);
  const frozen = JSON.stringify(a);
  assert.deepEqual(reduce(a, { type: "end", id: 99, ok: true, at: 1 }).log.length, 1);
  reduce(a, { type: "end", id: 1, ok: true, at: 1 });
  assert.equal(JSON.stringify(a), frozen);
});

test("どのツールにも、図の行き先がある", () => {
  assert.equal(DESTINATIONS.yomu_ask_library, "ask");
  assert.equal(DESTINATIONS.yomu_import_papers, "library");
});
