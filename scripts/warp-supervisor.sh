#!/bin/bash
# Keeps the WARP route working: the local SOCKS5 proxy (wireproxy on 127.0.0.1:40000) that the
# witnesses and the gateway's context fetcher use for sites that refuse this server's address.
#
#   warp-supervisor.sh <dir>                     run (as the witness user; <dir> is private to it)
#   warp-supervisor.sh probe <socks> <ip:port>   exit 0 if a TCP connection passes through <socks>
#
# Every WARP_CHECK_SECS it opens a TCP connection through the proxy to WARP_PROBE_TARGET (the
# proxy answers only once the connection went through the tunnel). When nothing has passed for
# WARP_FAIL_SECS it starts wireproxy again with the next endpoint in WARP_ENDPOINTS ("profile"
# is the one wgcf wrote). When every endpoint has failed it registers a new WARP device, waiting
# WARP_BACKOFF seconds before each new registration (the last value repeats; a working tunnel
# resets it), so Cloudflare's registration API isn't hammered.
#
# It says what it does on its output ("warp: ..."; the start script pipes it into the wireproxy
# log), writes $PREDICANT_HEALTH_DIR/warp.json every check (the gateway's /v1/health/detail) and
# appends state changes to warp.events.jsonl. The device's keys stay in <dir>; nothing here
# prints them.
set -u
umask 077

SELF="$0"

# probe <socks host:port> <ipv4:port>: a SOCKS5 CONNECT; the proxy replies success only after
# it reached the target. Bash's /dev/tcp, so no extra tools are needed.
probe() {
  local sh=${1%:*} sp=${1##*:} th=${2%:*} tp=${2##*:} a b c d r
  exec 3<>"/dev/tcp/$sh/$sp" || return 1
  printf '\005\001\000' >&3
  r=$(head -c 2 <&3 | od -An -tx1 | tr -d ' \n')
  [ "$r" = 0500 ] || return 1
  IFS=. read -r a b c d <<<"$th"
  # shellcheck disable=SC2059 # the format is the request's bytes, built here
  printf "$(printf '\\%03o' 5 1 0 1 "$a" "$b" "$c" "$d" $((tp >> 8)) $((tp & 255)))" >&3
  r=$(head -c 2 <&3 | od -An -tx1 | tr -d ' \n')
  exec 3<&-
  [ "$r" = 0500 ]
}
if [ "${1:-}" = probe ]; then
  probe "$2" "$3"
  exit
fi

DIR="${1:?usage: warp-supervisor.sh <dir>}"
SOCKS="${WARP_SOCKS:-127.0.0.1:40000}"
INFO="${WARP_INFO:-127.0.0.1:40001}"
TARGET="${WARP_PROBE_TARGET:-1.1.1.1:443}"
CHECK_SECS="${WARP_CHECK_SECS:-60}"
TRY_SECS="${WARP_TRY_SECS:-15}"
FAIL_SECS="${WARP_FAIL_SECS:-180}"
PROBE_TIMEOUT="${WARP_PROBE_TIMEOUT:-15}"
# Cloudflare's WARP WireGuard ingress: UDP 2408, with 500, 1701 and 4500 as fallback ports
# (developers.cloudflare.com/cloudflare-one/connections/connect-devices/warp/deployment/firewall/);
# engage.cloudflareclient.com, the profile's endpoint, is 162.159.192.1 and 2606:4700:d0::a29f:c001.
read -r -a ENDPOINTS <<<"${WARP_ENDPOINTS:-profile 162.159.192.1:2408 162.159.193.1:2408 162.159.192.1:500 162.159.192.1:4500 162.159.192.1:1701 [2606:4700:d0::a29f:c001]:2408}"
read -r -a BACKOFF <<<"${WARP_BACKOFF:-0 300 600 1800}"
HD="${PREDICANT_HEALTH_DIR:-}"

now() { date +%s; }
log() { echo "warp: $*"; }
json_str() { printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g' | tr -d '\000-\037')"; }
num() { if [ -n "$1" ]; then printf '%s' "$1"; else printf null; fi; }

STARTED=$(now)
STATE=starting      # starting, healthy, failing, waiting (to register again), unregistered
SINCE=$STARTED      # when the tunnel last stopped working (or this started)
LAST_OK=
LAST_ERR=
LAST_ERR_TS=
LAST_HS=
REGS=0              # devices registered by this supervisor
CYCLES=0            # registrations since the tunnel last worked (picks the backoff)
NEXT_REG=           # when the next registration may happen
IDX=0               # the endpoint in use
TRIED=0             # endpoints tried since the tunnel last worked
WP_PID=
BAD_SINCE=          # when the current endpoint began failing

event() { # event <kind> <level> <msg>
  local f="$HD/warp.events.jsonl"
  [ -n "$HD" ] && [ -w "$f" ] || return 0
  printf '{"ts":%s,"kind":"%s","level":"%s","msg":%s}\n' "$(now)" "$1" "$2" "$(json_str "$3")" >> "$f" 2>/dev/null || true
}
problem() { LAST_ERR="$1"; LAST_ERR_TS=$(now); }

endpoint() { # the endpoint in use, as it goes into the profile
  local e="${ENDPOINTS[$IDX]}"
  if [ "$e" = profile ]; then
    e=$(sed -n 's/^[[:space:]]*Endpoint[[:space:]]*=[[:space:]]*//p' "$DIR/current/wgcf-profile.conf" 2>/dev/null | head -1 | tr -d '\r')
  fi
  printf '%s' "${e:-unknown}"
}

report() {
  [ -n "$HD" ] && [ -d "$HD" ] || return 0
  local t="$HD/.warp.json.tmp"
  printf '{"name":"warp","pubkey":null,"started_ts":%s,"updated_ts":%s,"last_ok_ts":%s,"last_error_ts":%s,"last_error":%s,"rpc":[],"ops":{"state":"%s","endpoint":%s,"since_ts":%s,"last_handshake_ts":%s,"endpoints_tried":%s,"endpoints":%s,"registrations":%s,"next_registration_ts":%s,"socks":"%s"}}\n' \
    "$STARTED" "$(now)" "$(num "$LAST_OK")" "$(num "$LAST_ERR_TS")" "$(if [ -n "$LAST_ERR" ]; then json_str "$LAST_ERR"; else printf null; fi)" \
    "$STATE" "$(json_str "$(endpoint)")" "$SINCE" "$(num "$LAST_HS")" "$TRIED" "${#ENDPOINTS[@]}" "$REGS" "$(num "$NEXT_REG")" "$SOCKS" > "$t" 2>/dev/null \
    && chmod 644 "$t" && mv -f "$t" "$HD/warp.json"
}

# The latest handshake (unix seconds, 0 for never) from wireproxy's /metrics (keys redacted there).
handshake() {
  local m
  m=$(timeout 5 bash -c 'exec 3<>"/dev/tcp/${1%:*}/${1##*:}" && printf "GET /metrics HTTP/1.0\r\n\r\n" >&3 && cat <&3' _ "$INFO" 2>/dev/null) || return 0
  LAST_HS=$(printf '%s\n' "$m" | tr -d '\r' | sed -n 's/^last_handshake_time_sec=//p' | sort -n | tail -1)
  if [ "$LAST_HS" = 0 ]; then LAST_HS=; fi
}
hs_text() {
  if [ -n "$LAST_HS" ]; then echo "last handshake $(($(now) - LAST_HS)) s ago"; else echo "no handshake yet"; fi
}

# register: a new WARP device in a fresh folder, which becomes $DIR/current.
register() {
  local new out rc why old
  new=$(mktemp -d "$DIR/reg.XXXXXX") || return 1
  out=$(cd "$new" && wgcf register --accept-tos 2>&1 && wgcf generate 2>&1)
  rc=$?
  if [ "$rc" -ne 0 ] || [ ! -s "$new/wgcf-profile.conf" ]; then
    # Only an error line, cut short, with anything key-like masked.
    why=$(printf '%s\n' "$out" | grep -iE 'error|fail|too many|429|denied|refused|timeout|unreachable' | tail -1 \
      | sed -E 's/[A-Za-z0-9+\/=_-]{32,}/***/g' | cut -c1-200)
    rm -rf "$new"
    problem "registering a WARP device failed (status $rc)${why:+: $why}"
    log "$LAST_ERR"
    event warp_register_failed error "$LAST_ERR"
    return 1
  fi
  old=$(readlink "$DIR/current" 2>/dev/null || true)
  ln -sfn "$(basename "$new")" "$DIR/current"
  if [ -n "$old" ] && [ "$old" != "$(basename "$new")" ]; then rm -rf "${DIR:?}/$old"; fi
  REGS=$((REGS + 1))
  return 0
}

stop_proxy() {
  if [ -n "$WP_PID" ]; then
    kill "$WP_PID" 2>/dev/null
    wait "$WP_PID" 2>/dev/null
    WP_PID=
  fi
}

start_proxy() { # wireproxy on a copy of the profile with the endpoint in use
  local ep
  stop_proxy
  ep=$(endpoint)
  awk -v ep="$ep" '/^[[:space:]]*Endpoint[[:space:]]*=/ { print "Endpoint = " ep; next } { print }' \
    "$DIR/current/wgcf-profile.conf" > "$DIR/profile.conf" || return 1
  printf 'WGConfig = %s\n\n[Socks5]\nBindAddress = %s\n' "$DIR/profile.conf" "$SOCKS" > "$DIR/wireproxy.conf"
  wireproxy -c "$DIR/wireproxy.conf" -i "$INFO" 2>&1 &
  WP_PID=$!
  echo "$WP_PID" > "$DIR/wireproxy.pid"
  LAST_HS=
}
switch_to() { # switch_to <endpoint index>: start over with that endpoint
  IDX=$1
  start_proxy
  BAD_SINCE=$(now)
}
nap() { sleep "$1" & wait $!; } # a TERM ends the wait at once

# A working tunnel through the proxy? Starts wireproxy again if it exited.
healthy() {
  if [ -z "$WP_PID" ] || ! kill -0 "$WP_PID" 2>/dev/null; then
    local code=0
    if [ -n "$WP_PID" ]; then wait "$WP_PID" 2>/dev/null; code=$?; fi
    problem "wireproxy exited (status $code)"
    log "$LAST_ERR; starting it again with $(endpoint)"
    WP_PID=
    start_proxy
    return 1
  fi
  timeout "$PROBE_TIMEOUT" bash "$SELF" probe "$SOCKS" "$TARGET" 2>/dev/null
}

trap 'stop_proxy; exit 0' TERM INT HUP

mkdir -p "$DIR"
# A wireproxy left from an earlier run of this script (it was restarted) would hold the port.
if [ -s "$DIR/wireproxy.pid" ]; then
  old=$(cat "$DIR/wireproxy.pid")
  if tr '\0' ' ' < "/proc/$old/cmdline" 2>/dev/null | grep -q wireproxy; then kill "$old" 2>/dev/null && sleep 1; fi
  rm -f "$DIR/wireproxy.pid"
fi
if [ ! -s "$DIR/current/wgcf-profile.conf" ]; then
  log "registering a WARP device"
  until register; do
    STATE=unregistered
    wait_s=${BACKOFF[$((CYCLES < ${#BACKOFF[@]} ? CYCLES : ${#BACKOFF[@]} - 1))]}
    CYCLES=$((CYCLES + 1))
    [ "$wait_s" -gt 0 ] || wait_s=60
    NEXT_REG=$(($(now) + wait_s))
    log "trying to register again in $wait_s s"
    report
    nap "$wait_s"
  done
  NEXT_REG=
fi
log "starting wireproxy on $SOCKS via $(endpoint)"
switch_to 0
STATE=failing
report

while true; do
  if [ "$STATE" = healthy ]; then nap "$CHECK_SECS"; else nap "$TRY_SECS"; fi
  if healthy; then
    LAST_OK=$(now)
    if [ "$STATE" != healthy ]; then
      handshake
      log "healthy via $(endpoint) ($(hs_text))"
      event warp_up info "WARP route working via $(endpoint)"
      STATE=healthy
      TRIED=0
      CYCLES=0
      NEXT_REG=
    elif [ -z "$LAST_HS" ] || [ $(($(now) - LAST_HS)) -gt 150 ]; then
      handshake
    fi
    BAD_SINCE=
    report
    continue
  fi

  t=$(now)
  [ -n "$BAD_SINCE" ] || BAD_SINCE=$t
  handshake
  if [ "$STATE" = healthy ]; then
    STATE=failing
    SINCE=$t
    problem "no traffic through the tunnel via $(endpoint) ($(hs_text))"
    log "$LAST_ERR; checking again every $TRY_SECS s"
    event warp_down warn "WARP route stopped passing traffic via $(endpoint)"
  fi

  if [ "$STATE" = waiting ]; then
    # Every endpoint failed: the current one keeps running (it may recover) until the next
    # registration is due.
    if [ "$t" -ge "$NEXT_REG" ]; then
      log "re-registering: a new WARP device"
      event warp_register warn "re-registering a new WARP device after every endpoint failed"
      if register; then
        IDX=0
        TRIED=0
        STATE=failing
        NEXT_REG=
        log "registered a new WARP device; trying $(endpoint) with it"
        switch_to 0
      else
        wait_s=${BACKOFF[$((CYCLES < ${#BACKOFF[@]} ? CYCLES : ${#BACKOFF[@]} - 1))]}
        CYCLES=$((CYCLES + 1))
        [ "$wait_s" -gt 0 ] || wait_s=60
        NEXT_REG=$((t + wait_s))
        log "keeping the old device; registering again in $wait_s s"
      fi
    fi
    report
    continue
  fi

  if [ $((t - BAD_SINCE)) -ge "$FAIL_SECS" ]; then
    TRIED=$((TRIED + 1))
    was=$(endpoint)
    problem "no traffic through the tunnel for $((t - BAD_SINCE)) s via $was ($(hs_text))"
    if [ "$TRIED" -lt "${#ENDPOINTS[@]}" ]; then
      IDX=$(((IDX + 1) % ${#ENDPOINTS[@]}))
      if [ -n "$LAST_HS" ]; then what="no traffic"; else what="no handshake"; fi
      log "$what for $((t - BAD_SINCE)) s via $was ($(hs_text)), trying next endpoint $(endpoint)"
      event warp_endpoint warn "WARP: nothing through $was for $((t - BAD_SINCE)) s; trying $(endpoint)"
      switch_to "$IDX"
    else
      wait_s=${BACKOFF[$((CYCLES < ${#BACKOFF[@]} ? CYCLES : ${#BACKOFF[@]} - 1))]}
      CYCLES=$((CYCLES + 1))
      NEXT_REG=$((t + wait_s))
      STATE=waiting
      IDX=0
      log "no endpoint worked (${#ENDPOINTS[@]} tried); re-registering in $wait_s s, meanwhile trying $(endpoint) again"
      switch_to 0
      if [ "$wait_s" -le 0 ]; then continue; fi
    fi
  fi
  report
done
