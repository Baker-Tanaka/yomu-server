-- 本文に重ねる対訳: 指した段落の訳を、中身で引けるように残す（利用者の列は持たない。同じ文を送った人だけが受け取る）
CREATE TABLE block_translations (
    key TEXT PRIMARY KEY,
    translation TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
