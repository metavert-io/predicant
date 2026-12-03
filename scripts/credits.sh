#!/bin/sh
# RPC credit budget: measure what a running gateway's processes spend and project the month.
#   scripts/credits.sh [BASE_URL]
# Waits until the gateway has been up CREDITS_SETTLE_SECS (default 900: a restart's reindex is a
# burst that isn't the steady rate), then counts the credits spent over CREDITS_WINDOW_SECS
# (default 3600) from /v1/health/detail (two reads, no RPC calls of their own). Reports credits
# an hour and a month, adds the other apps on the same RPC account (OTHER_MONTHLY_CREDITS,
# default 1.3M: Murmuration), and compares with the plan (PLAN_MONTHLY_CREDITS, default the
# plan the gateway reports, else 10M). Warns above CREDITS_WARN_PCT (default 70) of the plan.
# Information only: it exits 0 whatever it finds, unless the gateway can't be read.
set -eu
BASE="${1:-https://predicant.metavert.io}"
BASE="${BASE%/}"
SETTLE="${CREDITS_SETTLE_SECS:-900}"
WINDOW="${CREDITS_WINDOW_SECS:-3600}"
OTHER="${OTHER_MONTHLY_CREDITS:-1300000}"
WARN="${CREDITS_WARN_PCT:-70}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

snap() {
  for _ in 1 2 3 4 5; do curl -sf -m 30 "$BASE/v1/health/detail" -o "$1" && return 0; sleep 10; done
  echo "credits: can't read $BASE/v1/health/detail" >&2; exit 1
}

snap "$TMP/a.json"
up=$(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(max([d["now"]-p["started_ts"] for p in d.get("processes",[]) if p.get("started_ts")] or [0]))' "$TMP/a.json")
if [ "$up" -lt "$SETTLE" ]; then
  echo "credits: gateway up ${up}s; waiting $((SETTLE - up))s for the restart burst to pass"
  sleep $((SETTLE - up)); snap "$TMP/a.json"
fi
echo "credits: measuring for ${WINDOW}s"
sleep "$WINDOW"
snap "$TMP/b.json"
python3 -I - "$TMP/a.json" "$TMP/b.json" "$OTHER" "${PLAN_MONTHLY_CREDITS:-}" "$WARN" <<'PY'
import json, sys
a, b = json.load(open(sys.argv[1])), json.load(open(sys.argv[2]))
other, plan_arg, warn = int(sys.argv[3]), sys.argv[4], float(sys.argv[5])
def per(d):
    out = {}
    for p in d["rpc"]["by_process"]:
        for m in p.get("by_method", []):
            out[(p["name"], m["method"])] = m["credits"]
    return out
pa, pb = per(a), per(b)
dt = b["now"] - a["now"]
rows = sorted(((pb[k] - pa.get(k, 0), k) for k in pb if pb[k] > pa.get(k, 0)), reverse=True)
spent = sum(r[0] for r in rows)
hour = spent * 3600 / dt
month = spent * 30 * 86400 / dt
plan = int(plan_arg) if plan_arg else int(b["rpc"].get("plan", {}).get("credits_month") or 10_000_000)
total = month + other
pct = 100 * total / plan
print(f"credits: {spent:,} in {dt}s -> {hour:,.0f}/h -> {month:,.0f}/month for this deployment")
print(f"credits: with other apps ({other:,}/month): {total:,.0f} of {plan:,} ({pct:.0f}% of the plan)")
for cr, (proc, meth) in rows[:8]:
    print(f"  {proc:12} {meth:28} {cr:,}")
if pct > warn:
    print(f"credits: WARN above {warn:.0f}% of the plan")
PY
