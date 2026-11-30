-- 複数の利用者（アカウント）。password_hash は "pbkdf2-sha256$<回数>$<salt の hex>$<hash の hex>"
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT NOT NULL,
    is_admin INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

-- ログインのセッション。token_hash は Cookie に入れたトークンの sha256（hex）。トークンそのものは保存しない
CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY NOT NULL,
    user_id INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS sessions_user ON sessions (user_id);

-- 個人のデータに user_id を付ける。アカウントを作る前のデータは 0（まだ誰のものでもない）にしておき、
-- 管理者が利用者を作るときに「引き継ぐ」を選ぶと、その利用者の id に付け替える。
-- 主キー・一意制約に user_id を含めるため、テーブルを作り直す。

-- 単語帳
CREATE TABLE word_notes_new (
    user_id INTEGER NOT NULL DEFAULT 0,
    word TEXT NOT NULL,
    kana TEXT,
    kana_source TEXT,
    meanings TEXT,
    meanings_source TEXT,
    lookup_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_looked_at INTEGER NOT NULL,
    ai_checked_at INTEGER,
    PRIMARY KEY (user_id, word)
) WITHOUT ROWID;
INSERT INTO word_notes_new (user_id, word, kana, kana_source, meanings, meanings_source, lookup_count,
    created_at, last_looked_at, ai_checked_at)
SELECT 0, word, kana, kana_source, meanings, meanings_source, lookup_count, created_at, last_looked_at,
    ai_checked_at FROM word_notes;
DROP TABLE word_notes;
ALTER TABLE word_notes_new RENAME TO word_notes;
CREATE INDEX IF NOT EXISTS word_notes_rank ON word_notes (user_id, lookup_count, last_looked_at);
CREATE INDEX IF NOT EXISTS word_notes_recent ON word_notes (user_id, last_looked_at DESC);

-- 付箋
CREATE TABLE paper_bookmarks_new (
    user_id INTEGER NOT NULL DEFAULT 0,
    paper_id TEXT NOT NULL,
    block INTEGER NOT NULL,
    snippet TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    char_offset INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, paper_id)
) WITHOUT ROWID;
INSERT INTO paper_bookmarks_new (user_id, paper_id, block, snippet, updated_at, char_offset)
SELECT 0, paper_id, block, snippet, updated_at, char_offset FROM paper_bookmarks;
DROP TABLE paper_bookmarks;
ALTER TABLE paper_bookmarks_new RENAME TO paper_bookmarks;

-- 後で読む
CREATE TABLE read_later_new (
    user_id INTEGER NOT NULL DEFAULT 0,
    paper_id TEXT NOT NULL,
    title TEXT NOT NULL,
    authors TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (user_id, paper_id)
) WITHOUT ROWID;
INSERT INTO read_later_new (user_id, paper_id, title, authors, added_at, seq)
SELECT 0, paper_id, title, authors, added_at, seq FROM read_later;
DROP TABLE read_later;
ALTER TABLE read_later_new RENAME TO read_later;

-- 見た論文
CREATE TABLE paper_visits_new (
    user_id INTEGER NOT NULL DEFAULT 0,
    paper_id TEXT NOT NULL,
    title TEXT NOT NULL,
    source_url TEXT NOT NULL,
    first_opened_at INTEGER NOT NULL,
    last_opened_at INTEGER NOT NULL,
    open_count INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (user_id, paper_id)
) WITHOUT ROWID;
INSERT INTO paper_visits_new (user_id, paper_id, title, source_url, first_opened_at, last_opened_at, open_count)
SELECT 0, paper_id, title, source_url, first_opened_at, last_opened_at, open_count FROM paper_visits;
DROP TABLE paper_visits;
ALTER TABLE paper_visits_new RENAME TO paper_visits;
CREATE INDEX IF NOT EXISTS paper_visits_last ON paper_visits (user_id, last_opened_at DESC);

-- 履歴（調べた単語・解説した文）
CREATE TABLE history_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL DEFAULT 0,
    paper_id TEXT NOT NULL,
    paper_title TEXT NOT NULL,
    mode TEXT NOT NULL,
    text TEXT NOT NULL,
    context TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    UNIQUE (user_id, paper_id, mode, text)
);
INSERT INTO history_new (id, user_id, paper_id, paper_title, mode, text, context, updated_at, tags)
SELECT id, 0, paper_id, paper_title, mode, text, context, updated_at, tags FROM history;
DROP TABLE history;
ALTER TABLE history_new RENAME TO history;
CREATE INDEX IF NOT EXISTS history_updated ON history (user_id, updated_at DESC);

-- 辞書を引いた記録（学習ランキング）
ALTER TABLE word_lookups ADD COLUMN user_id INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS word_lookups_user_at ON word_lookups (user_id, at);

-- ランキングを数え始める時刻（利用者ごとに 1 行）
CREATE TABLE ranking_state_new (
    user_id INTEGER PRIMARY KEY NOT NULL,
    since INTEGER NOT NULL
);
INSERT INTO ranking_state_new (user_id, since) SELECT 0, since FROM ranking_state;
DROP TABLE ranking_state;
ALTER TABLE ranking_state_new RENAME TO ranking_state;

-- 知識（RAG）
ALTER TABLE knowledge ADD COLUMN user_id INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS knowledge_user ON knowledge (user_id);
