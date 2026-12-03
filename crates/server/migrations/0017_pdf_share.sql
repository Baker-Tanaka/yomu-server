-- PDF の共有リンク（共有キー = 中身の SHA-256）で、ほかの利用者の PDF を探すため
CREATE INDEX IF NOT EXISTS pdf_docs_sha256 ON pdf_docs (sha256);
