# findings の書き方（/pentest の全担当が守る）

1 件を 1 ファイルにして `security/out/findings/<id>.md` に **Write** で書く（Bash のヒアドキュメントでは書かない。フックが中身の URL を通信とみなすことがある）。
`security/out/` は git 管理外。公開リポジトリなので、結果をリポジトリの他の場所に書かない。

```markdown
---
id: AUTHZ-003
title: 一般の利用者が他人の PDF の題名を変えられる
severity: high
category: authz
location: POST /api/pdfs/{id}（crates/server/src/pdfs.rs:212）
status: unverified
---

## 概要
何が起きるか、誰が誰に対して何をできるか（1〜3 文）。

## 再現手順
security/target.sh start 済みの 127.0.0.1:18080 に対して、そのまま貼って動くコマンド（curl か python3）。
利用者は security/out/target/accounts.json の admin・alice・bob（パスワードは手順の中でファイルから読む。値をここに書かない）。

## 期待と実際
- 期待: 404
- 実際: 200 で題名が変わった（応答の抜粋）

## 影響
## 直し方
## 根拠
担当（sec-authz など）・見たコード・試した入力。
```

- frontmatter の項目は **id・title・severity・category・location・status の 6 つだけ**（順番もこのとおり）
- `id`: 担当ごとの接頭辞 + 3 桁の通し番号（`RECON-` は使わない）
  - sec-authz → `AUTHZ-`、sec-input → `INPUT-`、sec-scanner → `SCAN-`、sec-llm → `LLM-`、sec-code-review → `CODE-`
  - 既にあるファイルの番号と重ねない（`ls security/out/findings/` で確かめる）
- `severity`: `critical` / `high` / `medium` / `low` / `info`
  - critical: 未ログインで他人のデータ・秘密・サーバーを取れる／壊せる
  - high: ログインした一般の利用者が他人のデータや管理者の操作に届く、外部からの SSRF・XSS が成り立つ
  - medium: 条件つきで成り立つ、DoS、防御の層が 1 つ欠けている
  - low / info: 実害が小さい・ほぼ無い、強化の提案
- `category`: `authz` / `session` / `input` / `ssrf` / `xss` / `path` / `upload` / `dos` / `llm` / `supply-chain` / `secrets` / `config` / `code`
- `location`: API（メソッドとパス）か、`ファイル:行`。両方あれば両方
- `status`: 書いた担当は必ず `unverified`。`confirmed` / `false-positive` / `needs-human` を付けるのは sec-verifier だけ
- 再現できないもの（コードを読んだだけ）は、再現手順に「コードを読んだだけ。試すなら …」と書く。推測で severity を上げない
- 秘密の値（パスワード・Cookie・トークン）は findings に書かない
- 本番（127.0.0.1:8080・~/Library/Application Support/paper-reader・.env・本番の DB）では試さない。範囲の外の操作はフックが止める
