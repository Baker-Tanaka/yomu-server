-- Sheaf の中身（知りたいこと・結論・未解決の点・比較表の JSON）と、AI の下書き・共有
ALTER TABLE sheaves ADD COLUMN body TEXT NOT NULL DEFAULT '{}';
-- 中身を変えるたびに 1 増える（古い画面からの上書きを断る）
ALTER TABLE sheaves ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
-- AI エージェントに任せるか（既定はオフ）
ALTER TABLE sheaves ADD COLUMN ai INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sheaves ADD COLUMN shared INTEGER NOT NULL DEFAULT 0;

-- 共有の範囲（空なら全員）
CREATE TABLE IF NOT EXISTS sheaf_groups (
    sheaf_id INTEGER NOT NULL,
    group_id INTEGER NOT NULL,
    PRIMARY KEY (sheaf_id, group_id)
);

-- AI の下書き（反映するまでの一時保存。1 つの Sheaf に 1 つ）
CREATE TABLE IF NOT EXISTS sheaf_drafts (
    sheaf_id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    -- 書くたびに 1 増える（見ている間に変わった下書きを反映しない）
    seq INTEGER NOT NULL DEFAULT 1,
    json TEXT NOT NULL
);

-- 反映の履歴は、調査の記録に Sheaf と前後の中身を付けて残す
ALTER TABLE researches ADD COLUMN sheaf_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE researches ADD COLUMN before_json TEXT NOT NULL DEFAULT '';
ALTER TABLE researches ADD COLUMN after_json TEXT NOT NULL DEFAULT '';
-- この回で Sheaf に紐づけた論文の鍵（JSON の配列）
ALTER TABLE researches ADD COLUMN linked TEXT NOT NULL DEFAULT '[]';
CREATE INDEX IF NOT EXISTS researches_sheaf ON researches (sheaf_id);

-- Sheaf ごとの新着
ALTER TABLE watches ADD COLUMN sheaf_id INTEGER NOT NULL DEFAULT 0;
