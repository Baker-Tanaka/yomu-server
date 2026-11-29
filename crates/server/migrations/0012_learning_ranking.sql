-- 学習ランキング: 辞書を引いた記録（いつ・どの語）と、ランキングを数え始める時刻。
-- word_notes.lookup_count は累計だけなので、「リセットした日から」を数えるために 1 回ずつ残す（新しい 10 万件まで）
CREATE TABLE IF NOT EXISTS word_lookups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    word TEXT NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS word_lookups_at ON word_lookups (at);

-- 1 行だけ。since は UNIX 秒（0 ならこれまでの全部）
CREATE TABLE IF NOT EXISTS ranking_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    since INTEGER NOT NULL
);
