-- 利用者の Copilot のトークン（#127）。ISSUE_TOKEN_KEY で暗号化して置く
CREATE TABLE copilot_accounts (
    user_id INTEGER PRIMARY KEY,
    nonce BLOB NOT NULL,
    sealed BLOB NOT NULL,
    updated_at INTEGER NOT NULL
);
