#!/bin/sh
# Runs scripts/container-start.sh in a Debian container with stand-in programs and checks
# that each part runs as its own user, sees only its own keys, and can't read another
# part's environment or key files.   sh scripts/test-container-start.sh   (needs Docker)
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
ctx="$(mktemp -d)"
tag=predicant-start-test
trap 'docker rm -f "$tag" "$tag-rereg" >/dev/null 2>&1 || true; rm -rf "$ctx"' EXIT INT TERM

stub='#!/bin/sh
exec sleep 100000'
# `predicant wallet address` (the seeder's address, worked out at start) answers; anything else sleeps.
printf '%s\n' '#!/bin/sh' 'case "$*" in *"wallet address"*) echo SeederAddr111111111111111111111111111111111; exit 0 ;; esac' 'exec sleep 100000' > "$ctx/predicant"
# `predicant-gateway logpipe <name>` copies its input on; anything else stands in for the gateway.
printf '%s\n' '#!/bin/sh' 'if [ "${1:-}" = logpipe ]; then exec cat; fi' 'exec sleep 100000' > "$ctx/predicant-gateway"
printf '%s\n' '#!/bin/sh' 'if [ "${1:-}" = --address ]; then echo "0xW1 /w/0"; echo "0xW2 /w/1"; exit 0; fi' 'exec sleep 100000' > "$ctx/predicant-witness"
# WARP stand-ins. wgcf registers numbered devices (a "fail-register <n>" line in
# /tmp/fake-warp/rules makes the n-th registration fail as Cloudflare's API would) and writes a
# profile holding a stand-in key. wireproxy passes traffic only for a "good <endpoint> <device>"
# rule; otherwise its SOCKS5 proxy refuses every connection and it reports no handshake, as when
# the real handshake never completes.
cat > "$ctx/wgcf" <<'EOF'
#!/bin/sh
r=/tmp/fake-warp
case "$1" in
register)
  [ -e wgcf-account.toml ] && { echo "existing account detected"; exit 1; }
  n=$(( $(cat "$r/count" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$r/count"
  if grep -qx "fail-register $n" "$r/rules" 2>/dev/null; then echo "Error: 429 Too Many Requests"; exit 1; fi
  echo "device = $n" > wgcf-account.toml; echo "Successfully created Cloudflare Warp account" ;;
generate)
  n=$(sed -n 's/^device = //p' wgcf-account.toml)
  printf '[Interface]\nPrivateKey = WARPKEY-SECRET-%s\nAddress = 172.16.0.2/32\nMTU = 1280\n\n[Peer]\nPublicKey = bmXOC+F1FxEMF9dyiK2H5/1SUtzH0JuVo51h2wPfgyo=\nAllowedIPs = 0.0.0.0/0\nEndpoint = engage.cloudflareclient.com:2408\n' "$n" > wgcf-profile.conf ;;
esac
EOF
cat > "$ctx/wireproxy" <<'EOF'
#!/usr/bin/perl
use strict; use warnings; use IO::Socket::INET; use IO::Select;
my %a = @ARGV; my $conf = $a{'-c'}; my $info = $a{'-i'};
my $read = sub { open(my $f, '<', $_[0]) or die "read $_[0]"; local $/; my $t = <$f>; close $f; $t };
my $c = $read->($conf);
my ($wg) = $c =~ /^WGConfig = (.*)$/m; my ($bind) = $c =~ /^BindAddress = (.*)$/m;
my $p = $read->($wg);
my ($ep) = $p =~ /^Endpoint = (.*)$/m; my ($dev) = $p =~ /WARPKEY-SECRET-(\d+)/;
my $rules = -e '/tmp/fake-warp/rules' ? $read->('/tmp/fake-warp/rules') : '';
my $good = $rules =~ /^good \Q$ep\E $dev$/m;
open(my $t, '>>', '/tmp/fake-warp/tries'); print $t "$dev $ep\n"; close $t;
$| = 1;
print "DEBUG: wireproxy stand-in up, endpoint $ep\n";
my $s = IO::Socket::INET->new(LocalAddr => $bind, Listen => 5, ReuseAddr => 1) or die "bind $bind: $!";
my $i = IO::Socket::INET->new(LocalAddr => $info, Listen => 5, ReuseAddr => 1) or die "bind $info: $!";
my $sel = IO::Select->new($s, $i);
while (1) {
  for my $l ($sel->can_read) {
    my $k = $l->accept or next; my $b;
    if ($l == $s) {
      sysread($k, $b, 3); syswrite($k, "\x05\x00"); sysread($k, $b, 10);
      syswrite($k, ($good ? "\x05\x00" : "\x05\x04") . "\x00\x01" . "\x00" x 6);
      print "DEBUG: peer(bmXO-fgyo) - Handshake did not complete after 5 seconds, retrying (try 2)\n" unless $good;
    } else {
      sysread($k, $b, 1024);
      syswrite($k, "HTTP/1.0 200 OK\r\n\r\nprivate_key=REDACTED\nlast_handshake_time_sec=" . ($good ? time : 0) . "\nlast_handshake_time_nsec=0\n");
    }
    close $k;
  }
}
EOF
printf '%s\n' '#!/bin/sh' 'if [ "${3:-}" = addresses ]; then echo "SwarmTreasury1111111111111111111111111111111  # swarm treasury"; exit 0; fi' 'exec sleep 100000' > "$ctx/node"
cp "$root/scripts/container-start.sh" "$ctx/start.sh"
cp "$root/scripts/warp-supervisor.sh" "$ctx/warp-supervisor.sh"
printf '%s\n' 'E2eRunWallet111111111111111111111111111111111  # e2e live/0' > "$ctx/e2e-known-keys.txt"
cat > "$ctx/Dockerfile" <<'EOF'
FROM debian:bookworm-slim
COPY predicant predicant-witness predicant-gateway wgcf wireproxy node /usr/local/bin/
COPY start.sh warp-supervisor.sh /app/
COPY e2e-known-keys.txt /app/e2e-known-keys.txt
# WARP: the third endpoint works with the first device.
RUN chmod +x /usr/local/bin/* /app/start.sh /app/warp-supervisor.sh && touch /app/swarm.cjs \
 && mkdir -m 1777 /tmp/fake-warp && echo "good 162.159.193.1:2408 1" > /tmp/fake-warp/rules \
 && for u in gateway witness keeper mm swarm seeder; do useradd --create-home --shell /usr/sbin/nologin "$u"; done
CMD ["/app/start.sh"]
EOF
docker build -q -t "$tag" "$ctx" >/dev/null
docker run -d --name "$tag" \
  -e PREDICANT_WITNESS_KEYS=WITNESS-SECRET -e SWARM_SEED=SWARM-SECRET -e KEEPER_KEYPAIR=KEEPER-SECRET \
  -e MM_KEYPAIR=MM-SECRET -e FAUCET_KEYPAIR=FAUCET-SECRET -e PREDICANT_BADGE_ATTESTER_KEYPAIR=ATTESTER-SECRET -e ANTHROPIC_API_KEY=GATEWAY-SECRET -e PYTH_API_KEY=PYTH-SECRET \
  -e MONGODB_URI=MONGO-SECRET -e PREDICANT_RPC=http://rpc.example -e WARP_ENABLE=1 \
  -e WARP_CHECK_SECS=1 -e WARP_TRY_SECS=1 -e WARP_FAIL_SECS=2 -e WARP_BACKOFF="0 1" \
  -e PREDICANT_SEEDER=1 -e PREDICANT_SEEDER_MAX_PER_DAY=4 \
  -e PREDICANT_KEEPER_SPONSORS=Sponsor1 -e PREDICANT_MM_CREATORS=Creator1 "$tag" >/dev/null
sleep 3

# One line per part: read as that part's own user (Docker gives root no ptrace, and a
# process may read /proc/<pid>/environ only of its own user's processes). `env -i` keeps
# the inspecting shell's own environment (docker exec passes the container's) out of it.
for u in gateway witness keeper mm swarm seeder; do
  docker exec -u "$u" "$tag" env -i sh -c '
    me=$(id -u)
    for d in /proc/[0-9]*; do
      uid=$(awk "/^Uid:/{print \$2}" "$d/status" 2>/dev/null) || continue
      [ "$uid" = "$me" ] || continue
      case "$(tr "\0" " " < "$d/cmdline" 2>/dev/null)" in "sleep 100000 ") ;; *) continue ;; esac
      echo "$(id -un): $(tr "\0" "\n" < "$d/environ" | grep -o "[A-Z]*-SECRET" | sort | tr "\n" " ")"
      break
    done'
done > "$ctx/procs"

fail=0
expect() { # expect <user> <exact secrets>
  got="$(grep "^$1:" "$ctx/procs" | head -1 | cut -d: -f2- | sed "s/^ //;s/ *$//")"
  if [ "$got" = "$2" ]; then echo "ok   $1 sees only: ${2:-nothing}"; else echo "FAIL $1 sees: '$got' (wanted '$2')"; fail=1; fi
}
expect gateway "GATEWAY-SECRET MONGO-SECRET"
expect witness "WITNESS-SECRET"
expect keeper "PYTH-SECRET"
expect mm ""
expect swarm "SWARM-SECRET"
expect seeder ""

# As the keeper (or the swarm), try to read the witness's environment and every key folder.
for spy in keeper swarm seeder; do
  leaked=$(docker exec -u "$spy" "$tag" env -i sh -c '
    for d in /proc/[0-9]*; do cat "$d/environ" 2>/dev/null; done | tr "\0" "\n" | grep -o "[A-Z]*-SECRET" | sort -u | tr "\n" " "
    for f in /tmp/tmp.*/*.json; do cat "$f" 2>/dev/null; done' || true)
  # What it may read is its own: the swarm's seed (its environment), the keeper's Hermes key
  # (its environment) and key file, the seeder's copy of the keeper's key.
  case "$spy" in swarm) mine="SWARM-SECRET " ;; seeder) mine="KEEPER-SECRET " ;; *) mine="PYTH-SECRET KEEPER-SECRET " ;; esac
  if [ "$leaked" = "$mine" ] || [ "$leaked" = "$(echo "$mine" | sed 's/ $//')" ]; then echo "ok   $spy can read no other part's secrets"; else echo "FAIL $spy can read: $leaked"; fail=1; fi
done

# The keeper's key file is its own; the gateway gets the faucet key file.
docker exec -u keeper "$tag" sh -c 'cat /tmp/tmp.*/keeper.json 2>/dev/null' | grep -q KEEPER-SECRET && echo "ok   keeper reads its own key" || { echo "FAIL keeper can't read its key"; fail=1; }
docker exec -u seeder "$tag" sh -c 'cat /tmp/tmp.*/seeder.json 2>/dev/null' | grep -q KEEPER-SECRET && echo "ok   the seeder reads its copy of the keeper's key" || { echo "FAIL seeder can't read its key"; fail=1; }
docker exec -u gateway "$tag" sh -c 'cat /tmp/tmp.*/known-seeder.txt 2>/dev/null' | grep -q SeederAddr && echo "ok   gateway counts the seeder as ours" || { echo "FAIL seeder not in known keys"; fail=1; }
docker exec -u gateway "$tag" sh -c 'cat /tmp/tmp.*/known-seeder.txt 2>/dev/null' | grep -q SwarmTreasury && echo "ok   ...beside the swarm's addresses" || { echo "FAIL swarm addresses dropped from known keys"; fail=1; }
docker exec -u gateway "$tag" sh -c 'cat /tmp/tmp.*/faucet.json 2>/dev/null' | grep -q FAUCET-SECRET && echo "ok   gateway reads the faucet key" || { echo "FAIL gateway can't read the faucet key"; fail=1; }
docker exec -u gateway "$tag" sh -c 'cat /tmp/tmp.*/badge-attester.json 2>/dev/null' | grep -q ATTESTER-SECRET && echo "ok   gateway reads the badge attester key" || { echo "FAIL gateway can't read the badge attester key"; fail=1; }
docker exec -u gateway "$tag" sh -c 'cat /tmp/tmp.*/known-keys.txt 2>/dev/null' | grep -q SwarmTreasury && echo "ok   gateway gets the swarm's addresses" || { echo "FAIL known keys missing"; fail=1; }
docker exec -u gateway "$tag" sh -c 'cat /tmp/tmp.*/known-keys.txt 2>/dev/null' | grep -q E2eRunWallet && echo "ok   gateway gets the e2e tests' addresses" || { echo "FAIL e2e known keys missing"; fail=1; }
# WARP: wireproxy runs as the witness user, and the witness is told to use it.
docker exec -u witness "$tag" env -i sh -c 'for d in /proc/[0-9]*; do case "$(tr "\0" " " 2>/dev/null < $d/cmdline)" in *"wireproxy -c "*) awk "/^Uid:/{print \$2}" $d/status;; esac; done' | sort -u | grep -qx "$(docker exec "$tag" id -u witness)" \
  && echo "ok   wireproxy runs as the witness" || { echo "FAIL wireproxy isn't running as the witness"; fail=1; }
docker exec -u witness "$tag" env -i sh -c 'for d in /proc/[0-9]*; do tr "\0" "\n" 2>/dev/null < $d/environ; done' | grep -q "PREDICANT_WITNESS_FALLBACK_PROXY=socks5://127.0.0.1:40000" \
  && echo "ok   the witness gets the WARP fallback route" || { echo "FAIL the witness has no fallback route"; fail=1; }
# Settings each part needs, and only that part.
envof() { # envof <user>: the environment of <user>'s stand-in process
  docker exec -u "$1" "$tag" env -i sh -c 'me=$(id -u); for d in /proc/[0-9]*; do
    [ "$(awk "/^Uid:/{print \$2}" $d/status 2>/dev/null)" = "$me" ] || continue
    [ "$(tr "\0" " " < $d/cmdline 2>/dev/null)" = "sleep 100000 " ] && { tr "\0" "\n" < $d/environ; break; }; done' 2>/dev/null
}
has() { # has <user> <VAR=value> <description>
  if envof "$1" | grep -qx "$2"; then echo "ok   $3"; else echo "FAIL $3"; fail=1; fi
}
lacks() { # lacks <user> <VAR> <description>
  if envof "$1" | grep -q "^$2="; then echo "FAIL $3"; fail=1; else echo "ok   $3"; fi
}
has keeper "PREDICANT_WITNESS_URLS=0xW1=http://127.0.0.1:8790/w/0,0xW2=http://127.0.0.1:8790/w/1" "the keeper gets the local witness URLs"
has keeper "PREDICANT_KEEPER_SPONSORS=Sponsor1,SeederAddr111111111111111111111111111111111" "the keeper gets its sponsors, and the seeder's markets"
has mm "PREDICANT_MM_CREATORS=Creator1,SeederAddr111111111111111111111111111111111" "the market maker gets its creators, and the seeder"
has seeder "PREDICANT_WITNESS_URLS=0xW1=http://127.0.0.1:8790/w/0,0xW2=http://127.0.0.1:8790/w/1" "the seeder asks the local witnesses"
has seeder "PREDICANT_SEEDER_MAX_PER_DAY=4" "the seeder gets its settings"
lacks seeder PYTH_API_KEY "the seeder gets no Hermes key"
lacks mm PREDICANT_WITNESS_URLS "the market maker gets no witness URLs"
has gateway "PREDICANT_CLIENT_IP_HEADER=fly-client-ip" "the gateway reads the client address from Fly's header"
has gateway "PREDICANT_TEST_KEYS_FILE=/app/e2e-known-keys.txt" "the gateway knows the live tests' wallets (their markets are test markets)"
has gateway "PREDICANT_CONTEXT_PROXY=socks5://127.0.0.1:40000" "the gateway reaches blocked context sources through WARP"
lacks keeper PREDICANT_CONTEXT_PROXY "only the gateway gets the context proxy"
# Logs: every part's output goes through a logpipe run as the gateway, into a folder only
# the gateway can read. Events: each part's file is its own, writable by the gateway's group.
pipes=$(docker exec "$tag" sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " < $d/cmdline 2>/dev/null)" = "cat " ] && awk "/^Uid:/{print \$2}" $d/status; done | sort -u')
npipes=$(docker exec "$tag" sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " < $d/cmdline 2>/dev/null)" = "cat " ] && echo x; done' | wc -l)
[ "$pipes" = "$(docker exec "$tag" id -u gateway)" ] && [ "$npipes" -ge 5 ] \
  && echo "ok   every part's output goes through a logpipe run as the gateway" || { echo "FAIL logpipes: $npipes, uids '$pipes'"; fail=1; }
[ "$(docker exec "$tag" stat -c '%U %a' /run/predicant-logs)" = "gateway 700" ] && echo "ok   only the gateway reads the logs folder" || { echo "FAIL logs folder"; fail=1; }
ev=$(docker exec "$tag" sh -c 'cd /run/predicant-health && stat -c "%n %U:%G %a" keeper.events.jsonl market-maker.events.jsonl witness.events.jsonl swarm.events.jsonl seeder.events.jsonl' | tr "\n" ";")
[ "$ev" = "keeper.events.jsonl keeper:gateway 660;market-maker.events.jsonl mm:gateway 660;witness.events.jsonl witness:gateway 660;swarm.events.jsonl swarm:gateway 660;seeder.events.jsonl seeder:gateway 660;" ] \
  && echo "ok   each part's events file is its own and the gateway's group's" || { echo "FAIL events files: $ev"; fail=1; }
# WARP self-healing: the profile's endpoint and the next one fail, the third works.
waitlog() { # waitlog <container> <text> <seconds>
  i=0; while [ "$i" -lt "$3" ]; do docker logs "$1" 2>&1 | grep -qF "$2" && return 0; sleep 1; i=$((i + 1)); done; return 1
}
if waitlog "$tag" "warp: healthy via 162.159.193.1:2408" 60; then echo "ok   WARP: tries the next endpoints and is healthy via the third"
else echo "FAIL WARP never became healthy via the third endpoint:"; docker logs "$tag" 2>&1 | grep "warp:" | tail -8; fail=1; fi
tries=$(docker exec "$tag" cat /tmp/fake-warp/tries | tr "\n" ";")
case "$tries" in "1 engage.cloudflareclient.com:2408;1 162.159.192.1:2408;1 162.159.193.1:2408;") echo "ok   WARP: endpoints tried in order, then it stays" ;;
  *) echo "FAIL WARP endpoints tried: $tries"; fail=1 ;; esac
docker logs "$tag" 2>&1 | grep -q "warp: no handshake for [0-9]* s via engage.cloudflareclient.com:2408 (no handshake yet), trying next endpoint 162.159.192.1:2408" \
  && echo "ok   WARP: says why it moves on" || { echo "FAIL WARP doesn't log the endpoint change"; fail=1; }
docker exec -u gateway "$tag" cat /run/predicant-health/warp.json | grep -q '"name":"warp".*"state":"healthy","endpoint":"162.159.193.1:2408"' \
  && echo "ok   WARP: the gateway reads its status (warp.json)" || { echo "FAIL warp.json"; fail=1; }
docker exec "$tag" cat /run/predicant-health/warp.events.jsonl | grep -q '"kind":"warp_up"' \
  && echo "ok   WARP: state changes go to the event log" || { echo "FAIL WARP events"; fail=1; }
if docker exec -u keeper "$tag" sh -c 'cat /tmp/tmp.*/warp/*/wgcf-profile.conf /tmp/tmp.*/warp/profile.conf 2>/dev/null' | grep -q WARPKEY; then
  echo "FAIL the keeper can read the WARP device's key"; fail=1
else echo "ok   only the witness reads the WARP device's key"; fi

# Registering again: every endpoint fails with the first device, the second registration is
# refused (429), the third device works on the profile's endpoint.
docker run -d --name "$tag-rereg" -e WARP_CHECK_SECS=1 -e WARP_TRY_SECS=1 -e WARP_FAIL_SECS=2 -e WARP_BACKOFF="0 1" --entrypoint sh "$tag" -c '
  printf "good engage.cloudflareclient.com:2408 3\nfail-register 2\n" > /tmp/fake-warp/rules
  mkdir -p /run/predicant-health && touch /run/predicant-health/warp.events.jsonl
  PREDICANT_HEALTH_DIR=/run/predicant-health exec bash /app/warp-supervisor.sh /tmp/warp' >/dev/null
if waitlog "$tag-rereg" "warp: healthy via engage.cloudflareclient.com:2408" 120; then echo "ok   WARP: registers a new device when no endpoint works, and recovers"
else echo "FAIL WARP didn't recover by registering again:"; docker logs "$tag-rereg" 2>&1 | grep "warp:" | tail -8; fail=1; fi
rl=$(docker logs "$tag-rereg" 2>&1)
if echo "$rl" | grep -q "warp: no endpoint worked (7 tried); re-registering in 0 s" \
  && echo "$rl" | grep -q "warp: registering a WARP device failed (status 1): Error: 429 Too Many Requests" \
  && echo "$rl" | grep -q "warp: registered a new WARP device; trying engage.cloudflareclient.com:2408 with it"; then
  echo "ok   WARP: logs each step (every endpoint failed, a refused registration, the new device)"
else echo "FAIL WARP re-registering log:"; echo "$rl" | grep "warp:"; fail=1; fi
st=$(docker exec "$tag-rereg" sh -c 'ls -d /tmp/warp/reg.* | wc -l; cat /run/predicant-health/warp.json' | tr "\n" " ")
case "$st" in "1 "*'"state":"healthy"'*'"registrations":2'*) echo "ok   WARP: the old device's folder is gone; its status counts two registrations" ;;
  *) echo "FAIL WARP after registering again: $st"; fail=1 ;; esac
if { docker logs "$tag" 2>&1; echo "$rl"; docker exec "$tag" cat /run/predicant-health/warp.json /run/predicant-health/warp.events.jsonl; } | grep -q WARPKEY; then
  echo "FAIL a WARP key reached the logs or status"; fail=1
else echo "ok   no WARP key in the logs, status or events"; fi

# No part keeps capabilities or can gain privileges.
caps=$(docker exec "$tag" sh -c 'for d in /proc/[0-9]*; do u=$(awk "/^Uid:/{print \$2}" $d/status 2>/dev/null); [ "${u:-0}" = 0 ] && continue; awk "/^CapEff:|^NoNewPrivs:/{printf \"%s \", \$2}" $d/status; echo; done | sort -u')
[ "$caps" = "0000000000000000 1 " ] && echo "ok   no part has capabilities; none can gain privileges" || { echo "FAIL capabilities/no_new_privs: $caps"; fail=1; }
exit $fail
