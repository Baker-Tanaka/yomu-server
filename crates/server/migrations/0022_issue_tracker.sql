-- Issue の送り先（GitHub か GitLab。管理者が設定する。1 行だけ）と、利用者ごとに登録した自分のアカウント。
-- アプリから Claude Code で Issue を実装する機能は削除した。Issue を作るだけにし、各自のアカウントで作る。
CREATE TABLE IF NOT EXISTS issue_tracker (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- 'github' | 'gitlab'。NULL なら送り先は未設定（GitLab の URL だけ覚えている）
    provider TEXT CHECK (provider IN ('github', 'gitlab')),
    repo TEXT NOT NULL DEFAULT '',
    gitlab_url TEXT NOT NULL DEFAULT 'https://gitlab.com',
    updated_at INTEGER NOT NULL
);

-- トークンは ISSUE_TOKEN_KEY で暗号化して置く（ChaCha20-Poly1305。利用者・サービス・サーバーを関連データに入れ、
-- ほかの行へ写しても復号できない）。画面には返さない
CREATE TABLE IF NOT EXISTS issue_accounts (
    user_id INTEGER NOT NULL,
    provider TEXT NOT NULL CHECK (provider IN ('github', 'gitlab')),
    host_url TEXT NOT NULL,
    login TEXT NOT NULL,
    token_nonce BLOB NOT NULL,
    token_cipher BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, provider)
);
