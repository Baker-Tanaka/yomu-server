-- 操作の記録（監査）。利用者を消しても残す（名前も控える）。選択した文字や解説の中身は入れない
CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    user_name TEXT NOT NULL,
    action TEXT NOT NULL,
    target TEXT NOT NULL DEFAULT '',
    status INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_log_at ON audit_log (at);

-- 情報の区分（1 公開情報・2 社内・3 社外秘・4 極秘）。鍵はタグ・メモと同じ
CREATE TABLE IF NOT EXISTS paper_secrecy (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    level INTEGER NOT NULL CHECK (level BETWEEN 1 AND 4),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key)
);
CREATE INDEX IF NOT EXISTS paper_secrecy_key ON paper_secrecy (item_key);

-- 共有の期限と、題名だけの共有。グループごとの決まり
ALTER TABLE shares ADD COLUMN expires_at INTEGER;
ALTER TABLE shares ADD COLUMN meta_only INTEGER NOT NULL DEFAULT 0;
ALTER TABLE groups ADD COLUMN meta_only INTEGER NOT NULL DEFAULT 0;
ALTER TABLE groups ADD COLUMN max_days INTEGER NOT NULL DEFAULT 0;
-- 期限つきの共有で受け取った PDF は、期限が過ぎると中身を開けない（行・付箋・メモは残る）
ALTER TABLE pdf_docs ADD COLUMN expires_at INTEGER;

-- 共有したものを開いた人（人数を数えるため。1 人 1 行）
CREATE TABLE IF NOT EXISTS share_viewers (
    share_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    first_at INTEGER NOT NULL,
    PRIMARY KEY (share_id, user_id)
);
