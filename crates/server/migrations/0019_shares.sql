-- 共有公開。利用者が「公開」した論文（kind = 'paper'、ref_id は版なしの論文 ID）と PDF（kind = 'pdf'、ref_id は中身の SHA-256）。
-- listed = 1 はログインしている全員の「共有された論文」に並ぶ。0 は共有リンクを渡した相手だけが開ける（一覧には出さない）。
-- 取り消すと revoked_at を入れる（行は消さない。誰がいつ公開・取り消したかを残す）。取り消した PDF は新しく取り込めない。
-- すでに取り込んだ人の手元の PDF・見た論文は消さない（業務のデータを消さないため）
CREATE TABLE IF NOT EXISTS shares (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('paper', 'pdf')),
    ref_id TEXT NOT NULL,
    title TEXT NOT NULL,
    authors TEXT NOT NULL DEFAULT '[]',
    note TEXT NOT NULL DEFAULT '',
    listed INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    revoked_at INTEGER,
    revoked_by INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS shares_active ON shares (owner_id, kind, ref_id) WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS shares_ref ON shares (kind, ref_id) WHERE revoked_at IS NULL;
CREATE INDEX IF NOT EXISTS shares_listed ON shares (created_at DESC) WHERE revoked_at IS NULL AND listed = 1;

-- これまでの PDF の共有リンク（中身の SHA-256 を知っていれば開けた）を引き続き開けるよう、
-- アップロードした PDF をリンクだけの共有（listed = 0）として登録しておく
INSERT OR IGNORE INTO shares (owner_id, kind, ref_id, title, listed, created_at)
    SELECT user_id, 'pdf', sha256, title, 0, created_at FROM pdf_docs WHERE fetched = 0;
