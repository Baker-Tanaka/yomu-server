-- 生成 AI 連携（#97）: Claude Code などが論文を取り込むための連携トークン（ハッシュだけを置く。/api/import だけに使える）
CREATE TABLE IF NOT EXISTS import_tokens (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    label TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
);
CREATE INDEX IF NOT EXISTS import_tokens_user ON import_tokens (user_id);

-- 取り込んだ経緯（消えないタグ）: どの AI が、どんな調べもので入れたか。タグ（paper_tags）とは別に持ち、タグの編集では消えない
CREATE TABLE IF NOT EXISTS paper_origins (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    ai TEXT NOT NULL,
    purpose TEXT NOT NULL,
    imported_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key, ai, purpose)
);
