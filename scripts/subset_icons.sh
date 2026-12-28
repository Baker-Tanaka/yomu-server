#!/usr/bin/env bash
# アイコンのフォント（Phosphor の Regular）を、画面で使うアイコンだけに絞る。
#
# 使い方: scripts/subset_icons.sh <Phosphor.ttf>
#   Phosphor.ttf は egui-phosphor 0.15.0 クレートの res/Phosphor.ttf（MIT。assets/fonts/Phosphor-NOTICE.txt）
# 出力: crates/web/assets/fonts/Phosphor-subset.ttf（egui）と Phosphor-subset.woff2（DOM）
# アイコンを足すときは、下の ICONS に Phosphor のコードポイントを足して実行し直す。
# 必要なもの: uv（fonttools を uvx で使う）
set -euo pipefail
cd "$(dirname "$0")/.."
src="${1:?Phosphor.ttf の場所を指定してください}"
ICONS=(
  E4D6 E272 E23A E758 E2E2 E67C E10E E6A2 E16C EB58 E198 E288 E34C E68E E39C E3E2 E4C2 E30C
  E46A E478 E3B4 E24A E248 E79E EAF0 E010 E256 E0E6 E2CA E4A6 E1E0 E316 E63A E1A0 EA88 E44A
  E472 E330 E2D8 E2C2 E39A E67E E4E0 E220 E492 E150 E7A0 E5D4 E6C8 E5F4 E2F0 E1D0 E186 EAE0
  E0EA E408 E182 E18C E2CE EAE2 E466 E0CE E8F2 E0F8 E17C E3E8 E750 E4A2
)
unicodes=$(printf 'U+%s,' "${ICONS[@]}")
unicodes=${unicodes%,}
out=crates/web/assets/fonts
uvx --from 'fonttools[woff]==4.55.3' pyftsubset "$src" --unicodes="$unicodes" \
  --output-file="$out/Phosphor-subset.ttf" --no-hinting
uvx --from 'fonttools[woff]==4.55.3' pyftsubset "$src" --unicodes="$unicodes" \
  --flavor=woff2 --output-file="$out/Phosphor-subset.woff2" --no-hinting
echo "${#ICONS[@]} 個のアイコン: $(wc -c < "$out/Phosphor-subset.ttf" | tr -d ' ') バイト（ttf）"
