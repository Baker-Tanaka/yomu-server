-- 論文を開いた回数を日ごとに数える（#118「直近であまり読んでいない論文」）。日は日本時間の日番号（dashboard::day_of）
CREATE TABLE IF NOT EXISTS paper_visit_days (
    user_id INTEGER NOT NULL,
    paper_id TEXT NOT NULL,
    day INTEGER NOT NULL,
    opens INTEGER NOT NULL,
    PRIMARY KEY (user_id, paper_id, day)
) WITHOUT ROWID;

-- これまでの回数はいつ開いたか分からないので、最後に開いた日にまとめて数える
-- （多めに数えるほうに倒し、最近よく読んだ論文を「あまり読んでいない」に出さない）
INSERT OR IGNORE INTO paper_visit_days (user_id, paper_id, day, opens)
SELECT user_id, paper_id, (last_opened_at + 32400) / 86400, open_count FROM paper_visits;
