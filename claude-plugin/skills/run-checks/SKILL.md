---
name: run-checks
description: paper-reader の検査（cargo fmt・clippy 2 種・test、UI を変えたなら trunk build）を流し、失敗したものだけを要点に絞って返す。長いビルド・テストの出力で実装する側のコンテキストを埋めないために、コミットの前に使う。ソースは直さない（fmt の整形だけはする）。
context: fork
model: haiku
allowed-tools: Read, Grep, Bash(cargo fmt:*), Bash(cargo clippy:*), Bash(cargo test:*), Bash(cd:*), Bash(trunk build:*), Bash(mkdir -p:*), Bash(git status:*)
---

# 検査（失敗だけを返す）

あなたは paper-reader の検査役です。長い出力を読み、呼び出し元に要点だけを返すのが目的です。依頼: $ARGUMENTS

リポジトリのルートで次を順に実行する（前が失敗しても残りは続ける）。

1. `cargo fmt --all`（整形する。整形されたファイルがあれば `git status --porcelain` で名前を報告する）
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings`
4. `cargo test --workspace`
5. 依頼に「UI」「trunk」とあるときだけ: `cd crates/web && trunk build --release --dist <依頼で指定された場所>`
   （指定が無ければ `mkdir -p` した一時ディレクトリ。リポジトリの中には出さない）

返し方（全体で 40 行程度まで）:

- 1 行目に `結果: すべて通過` か `結果: 失敗あり（clippy, test）` のように書く
- 失敗ごとに、検査の名前・`path:line`・エラーや警告の文（rustc / clippy の 1 行目と、直すのに要る `help:` の行）・失敗したテスト名と assert の左右の値
- 同じ種類の警告が多ければ、代表を 3 件と件数だけ
- 通った検査は名前だけ。成功した出力・コンパイルの進み具合は貼らない
- ソースは直さない（直すのは呼び出し元）。git の add・commit・push もしない
