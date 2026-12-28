// エージェント・ライブの状態の計算（crates/web/assets/agent_core.js）のテスト。
// 実行: node --test scripts/js_tests/
import assert from "node:assert/strict";
import test from "node:test";
import * as core from "../../crates/web/assets/agent_core.js";
import { DESTINATIONS, LINGER_MS, MAX_LOG, initial, reduce, view } from "../../crates/web/assets/agent_core.js";

const run = (events, from = initial()) => events.reduce(reduce, from);
const start = (id, tool = "yomu_find_papers", at = 0) => ({ type: "start", id, tool, label: "論文を探す", ai: "Claude", at });

test("呼ばれるまでは何も出さない", () => {
  assert.equal(view(initial(), 0).visible, false);
});

test("読み取り中・書き込み中を分けて出す", () => {
  assert.equal(view(run([start(1)]), 10).phase, "reading");
  assert.equal(view(run([start(1, "yomu_add_papers")]), 10).phase, "writing");
  assert.match(view(run([start(1)]), 10).headline, /論文を探す/);
});

test("割合は、実際に終わった件数からだけ出す", () => {
  const s = run([start(1, "yomu_add_papers")]);
  assert.equal(view(s, 1).ratio, null);
  const v = view(run([{ type: "step", id: 1, done: 3, total: 8, title: "A", ok: true }], s), 1);
  assert.equal(v.ratio, 3 / 8);
  assert.match(v.headline, /3\/8/);
});

test("承認待ちは、ほかの動きより優先して知らせる", () => {
  const s = run([start(1, "yomu_add_papers"), { type: "approval", id: 1, count: 4 }, start(2)]);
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
  const s = run([start(1), { type: "end", id: 1, ok: false, error: "だめ", at: 200 }, start(2, "yomu_read_sheaf", 300), { type: "end", id: 2, ok: true, at: 400 }]);
  assert.equal(view(s, 500).phase, "done");
});

test("利用者が断ったのは失敗ではない", () => {
  const s = run([start(1, "yomu_add_papers"), { type: "end", id: 1, ok: true, cancelled: true, at: 5 }]);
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
  assert.equal(DESTINATIONS.yomu_ask, "ask");
  assert.equal(DESTINATIONS.yomu_add_papers, "sheaf");
});

test("確認の順番待ちがあるときは、先の確認を知らせる", () => {
  const s = run([{ ...start(1, "yomu_add_papers"), label: "先", ai: "A" }, { type: "approval", id: 1, count: 1 },
    { ...start(2, "yomu_update_sheaf"), label: "後", ai: "B" }, { type: "approval", id: 2, count: 1 }]);
  assert.match(view(s, 1).headline, /^先/);
  assert.equal(view(s, 1).ai, "A");
});

test("利用者の返事を、そのまま AI に伝える", () => {
  const applied = core.decision("applied", { papers: 3, left_out: 2, failed: ["x: だめ"] });
  assert.equal(applied.decision, "applied");
  assert.deepEqual([applied.papers_added, applied.left_out, applied.failed], [3, 2, ["x: だめ"]]);
  const revise = core.decision("revise", { feedback: "単位をそろえて" });
  assert.equal(revise.decision, "revise");
  assert.equal(revise.feedback, "単位をそろえて");
  assert.equal(core.decision("later").decision, "later");
  assert.match(core.decision("later").message, /下書き/);
  assert.equal(core.decision("discarded").decision, "discarded");
});

test("返事が無かったときは、断られたと言わない", () => {
  for (const why of ["paused", "timeout", "closed", "busy", "知らない理由"]) {
    const v = core.decision(why);
    assert.equal(v.decision, "no_answer", why);
    assert.ok(v.message && v.label);
    assert.match(v.message, /下書きは残っています/, why);
  }
  assert.match(core.decision("paused").message, /一時停止/);
});

test("範囲が足りずに断ったら、理由と、要る範囲を出す", () => {
  const end = { type: "end", id: 1, ok: false, refused: true, scope: "titles", error: "x", at: 2 };
  const s = run([start(1, "yomu_ask"), end]);
  assert.equal(s.log[0].needs, "summaries");
  assert.match(view(s, 3).headline, /題名だけ.*断りました/);
  // 範囲は足りている（一時停止など）なら、範囲のせいにしない
  assert.equal(run([start(1, "yomu_ask"), { ...end, scope: "excerpts" }]).log[0].needs, "");
  assert.equal(run([start(1, "yomu_ask"), { ...end, refused: false }]).log[0].needs, "");
  // 範囲を変えたら、変えたことに置き換える
  const w = run([{ type: "widened", id: 1, label: "要点まで" }], s);
  assert.equal(w.log[0].needs, "");
  assert.match(view(w, 3).headline, /もう一度/);
});

test("一部が失敗したら、終わりましたとだけ言わない", () => {
  const steps = (oks) => oks.map((ok, i) => ({ type: "step", id: 1, done: i + 1, total: oks.length, title: "t", ok }));
  const go = (oks) => run([start(1, "yomu_add_papers"), ...steps(oks), { type: "end", id: 1, ok: true, at: 10 }]);
  assert.match(view(go([true, false, true]), 20).headline, /2 件を入れ、1 件は入りませんでした/);
  assert.equal(view(go([true, false, true]), 20).phase, "partial");
  // 指示待ちに変わっても、失敗があったことは消さない
  assert.match(view(go([true, false]), 10 + 10_000).headline, /入りませんでした/);
  assert.equal(view(go([false]), 20).phase, "error");
  assert.equal(view(go([true, true]), 20).phase, "done");
});

test("パネルは、小さな表示がどこにあっても画面に収まる", () => {
  const box = { pillW: 240, pillH: 40, panelW: 400, vw: 1440, vh: 900 };
  for (const vw of [820, 1440]) for (const vh of [500, 900]) {
    for (let left = -50; left <= vw + 50; left += 70) for (let bottom = -50; bottom <= vh + 50; bottom += 50) {
      const p = core.placeDock({ ...box, vw, vh, left, bottom });
      const x = p.left + p.shift;
      assert.ok(x >= 8 && x + box.panelW <= vw - 8, `x ${x}`);
      const pillTop = vh - p.bottom - box.pillH;
      assert.ok(pillTop >= 8 && p.bottom >= 8);
      const room = p.down ? p.bottom : pillTop;
      assert.ok(p.maxH <= room - 16 && p.maxH >= (vh - box.pillH) / 2 - 20, `h ${p.maxH} / ${room}`);
    }
  }
  // 報告された 2 つの置き場所
  assert.equal(core.placeDock({ ...box, left: 60, bottom: 700 }).down, true);
  assert.equal(core.placeDock({ ...box, left: 1128, bottom: 18 }).shift, -96);
  assert.equal(core.placeDock({ ...box, left: 60, bottom: 18 }).shift, 0);
});

test("確認が済んだら、何に決めたかを出す", () => {
  const end = (outcome, cancelled) => run([start(1, "yomu_update_sheaf"), { type: "end", id: 1, ok: true, cancelled, outcome, at: 5 }]);
  assert.match(view(end("反映しました", false), 6).headline, /反映しました/);
  assert.match(view(end("あとで確かめます", true), 6).headline, /あとで確かめます/);
});
