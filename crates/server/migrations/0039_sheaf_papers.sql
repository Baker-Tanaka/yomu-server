-- Sheaf に紐づけた論文・PDF・ネット記事（自分だけのもの。題名などは紐づけたときの写しで、マイライブラリから外しても残る）
CREATE TABLE IF NOT EXISTS sheaf_papers (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sheaf_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    -- 版なしの論文 ID・`pdf:<共有キー>`・ネット記事の鍵（タグと同じ）
    item_key TEXT NOT NULL,
    title TEXT NOT NULL,
    -- 著者の JSON 配列
    authors TEXT NOT NULL DEFAULT '[]',
    -- ネット記事の URL（論文なら空）
    url TEXT NOT NULL DEFAULT '',
    added_at INTEGER NOT NULL,
    UNIQUE (sheaf_id, item_key)
);
CREATE INDEX IF NOT EXISTS sheaf_papers_user ON sheaf_papers (user_id, sheaf_id);
