-- 利用者ごとの設定（機能のオン・オフと優先順など）。中身は UserSettings の JSON
CREATE TABLE IF NOT EXISTS user_settings (
    user_id INTEGER PRIMARY KEY,
    settings TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
