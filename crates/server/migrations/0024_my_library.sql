-- マイライブラリ（#73）: 共有しなくても自分の一覧に登録する論文と、自分のタグ・タグの説明。すべて利用者ごと。
CREATE TABLE IF NOT EXISTS my_library (
    user_id INTEGER NOT NULL,
    -- 版なしの論文 ID
    paper_id TEXT NOT NULL,
    title TEXT NOT NULL,
    -- 著者の JSON 配列
    authors TEXT NOT NULL DEFAULT '[]',
    added_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, paper_id)
);
CREATE INDEX IF NOT EXISTS my_library_added ON my_library (user_id, added_at DESC);

-- タグ: 論文（版なしの ID）か共有された PDF（pdf:<共有キー>）に付ける
CREATE TABLE IF NOT EXISTS paper_tags (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    tag TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key, tag)
);
CREATE INDEX IF NOT EXISTS paper_tags_tag ON paper_tags (user_id, tag);

-- タグの説明（名前は大文字・小文字を区別しない。tag は小文字にした鍵、name は書いた形）
CREATE TABLE IF NOT EXISTS tag_notes (
    user_id INTEGER NOT NULL,
    tag TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, tag)
);
