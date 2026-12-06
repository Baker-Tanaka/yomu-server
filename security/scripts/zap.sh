#!/bin/bash
# OWASP ZAP（Docker の ghcr.io/zaproxy/zaproxy:stable）で security/zap/plan.yaml を流す。
# 先に security/target.sh start と smoke.py（利用者を作る）、recon の OpenAPI（security/out/recon/openapi.yaml）が要る。
# 無ければ security/scripts/openapi_from_routes.py の骨組みを使う。結果は security/out/zap/。
#
# 使い方: bash security/scripts/zap.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/security/out/zap"
TARGET_LOCAL="http://127.0.0.1:18080"
TARGET_DOCKER="http://host.docker.internal:18080"
mkdir -p "$OUT"

command -v docker >/dev/null 2>&1 || { echo "zap.sh: docker がありません（Docker Desktop / Rancher Desktop / OrbStack を入れる）"; exit 3; }
docker info >/dev/null 2>&1 || { echo "zap.sh: docker のデーモンが動いていません"; exit 3; }
curl -s -o /dev/null --max-time 3 "$TARGET_LOCAL/api/health" || { echo "zap.sh: 標的が動いていません（security/target.sh start）"; exit 3; }

if [ -f "$ROOT/security/out/recon/openapi.yaml" ]; then
  cp "$ROOT/security/out/recon/openapi.yaml" "$OUT/openapi.yaml"
else
  python3 "$ROOT/security/scripts/openapi_from_routes.py" >"$OUT/openapi.yaml"
  echo "zap.sh: recon の OpenAPI が無いので、ルートから作った骨組みを使います"
fi

# 一般の利用者（alice）でログインしたセッション
cookie="$(python3 - "$ROOT" <<'PY'
import json, sys, urllib.request
root = sys.argv[1]
acc = json.load(open(f"{root}/security/out/target/accounts.json"))
req = urllib.request.Request("http://127.0.0.1:18080/api/auth/login", method="POST",
                             data=json.dumps({"name": "alice", "password": acc["alice"]["password"]}).encode(),
                             headers={"Content-Type": "application/json"})
with urllib.request.urlopen(req, timeout=10) as r:
    for k, v in r.getheaders():
        if k.lower() == "set-cookie" and v.startswith("pr_session="):
            print(v.split(";")[0])
PY
)"
[ -n "$cookie" ] || { echo "zap.sh: alice でログインできません（先に smoke.py で利用者を作る）"; exit 3; }

docker run --rm \
  --add-host host.docker.internal:host-gateway \
  -v "$ROOT/security/zap:/zap/plan:ro" \
  -v "$OUT:/zap/wrk:rw" \
  -e ZAP_TARGET="$TARGET_DOCKER" \
  -e ZAP_AUTH_HEADER="Cookie" \
  -e ZAP_AUTH_HEADER_VALUE="$cookie" \
  -e ZAP_AUTH_HEADER_SITE="host.docker.internal" \
  ghcr.io/zaproxy/zaproxy:stable zap.sh -cmd -autorun /zap/plan/plan.yaml
echo "ZAP の結果: $OUT/zap-report.md"
