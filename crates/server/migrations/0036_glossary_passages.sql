-- 用語集。group_id = 0 は書いた本人だけ、ほかはそのグループのメンバーに効く
CREATE TABLE IF NOT EXISTS glossary_terms (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id INTEGER NOT NULL,
    group_id INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL COLLATE NOCASE,
    target TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS glossary_own ON glossary_terms (owner_id, source) WHERE group_id = 0;
CREATE UNIQUE INDEX IF NOT EXISTS glossary_group ON glossary_terms (group_id, source) WHERE group_id <> 0;

-- 本文を場所つきの段落に分けたもの（利用者ごと）。要点カード・ライブラリへの質問・対訳に使う
CREATE TABLE IF NOT EXISTS doc_passages (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    seq INTEGER NOT NULL,
    -- HTML は段落の番号（0 から）、PDF はページ（1 から）
    loc INTEGER NOT NULL,
    text TEXT NOT NULL,
    -- 正規化した埋め込みを 1 次元 1 バイトに丸めたもの（まだなら NULL）
    embedding BLOB,
    embed_model TEXT NOT NULL DEFAULT '',
    translation TEXT NOT NULL DEFAULT '',
    -- 訳したときのモデルと用語集（変わったら訳し直す）
    translation_key TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (user_id, item_key, seq)
);
CREATE TABLE IF NOT EXISTS doc_titles (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    title TEXT NOT NULL,
    -- 段落の中身のハッシュ（同じなら取り込み直さない）
    hash TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key)
);

-- 要点カード（項目ごと）
CREATE TABLE IF NOT EXISTS paper_cards (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    field TEXT NOT NULL,
    json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key, field)
);

-- 抄読会: グループの中で、論文の場所に付けるコメント。parent_id は返信先（0 なら始まり）
CREATE TABLE IF NOT EXISTS group_comments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    title TEXT NOT NULL,
    loc INTEGER NOT NULL,
    quote TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL,
    parent_id INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS group_comments_item ON group_comments (group_id, item_key);

-- 新着のお知らせ: 週に 1 回、言葉で arXiv の新しい論文を探す
CREATE TABLE IF NOT EXISTS watches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    -- 検索の言葉（JSON の配列）
    queries TEXT NOT NULL,
    -- Teams の Webhook の URL（暗号化。空なら画面だけで知らせる）
    webhook TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    checked_at INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS watch_items (
    watch_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    paper_id TEXT NOT NULL,
    -- SearchItem の JSON
    json TEXT NOT NULL,
    found_at INTEGER NOT NULL,
    seen INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (watch_id, paper_id)
);
