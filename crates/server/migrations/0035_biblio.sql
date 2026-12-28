-- 書誌（題名・著者・掲載誌・DOI・文書番号など。shared の biblio::Biblio の JSON）。鍵はタグ・メモと同じ
CREATE TABLE IF NOT EXISTS item_biblio (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key)
);
