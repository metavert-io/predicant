#!/bin/sh
# Runs scripts/container-start.sh in a Debian container with stand-in programs and checks
# that each part runs as its own user, sees only its own keys, and can't read another
# part's environment or key files.   sh scripts/test-container-start.sh   (needs Docker)
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
ctx="$(mktemp -d)"
tag=predicant-start-test
trap 'docker rm -f "$tag" >/dev/null 2>&1 || true; rm -rf "$ctx"' EXIT INT TERM

stub='#!/bin/sh
exec sleep 100000'
# `predicant wallet address` (the seeder's address, worked out at start) answers; anything else sleeps.
printf '%s\n' '#!/bin/sh' 'case "$*" in *"wallet address"*) echo SeederAddr111111111111111111111111111111111; exit 0 ;; esac' 'exec sleep 100000' > "$ctx/predicant"
# `predicant-gateway logpipe <name>` copies its input on; anything else stands in for the gateway.
printf '%s\n' '#!/bin/sh' 'if [ "${1:-}" = logpipe ]; then exec cat; fi' 'exec sleep 100000' > "$ctx/predicant-gateway"
printf '%s\n' '#!/bin/sh' 'if [ "${1:-}" = --address ]; then echo "0xW1 /w/0"; echo "0xW2 /w/1"; exit 0; fi' 'exec sleep 100000' > "$ctx/predicant-witness"
printf '%s\n' '#!/bin/sh' '[ "$1" = generate ] && touch wgcf-profile.conf' 'exit 0' > "$ctx/wgcf"
printf '%s\n' '#!/bin/sh' 'exec sleep 100001' > "$ctx/wireproxy"
printf '%s\n' '#!/bin/sh' 'if [ "${3:-}" = addresses ]; then echo "SwarmTreasury1111111111111111111111111111111  # swarm treasury"; exit 0; fi' 'exec sleep 100000' > "$ctx/node"
cp "$root/scripts/container-start.sh" "$ctx/start.sh"
printf '%s\n' 'E2eRunWallet111111111111111111111111111111111  # e2e live/0' > "$ctx/e2e-known-keys.txt"
cat > "$ctx/Dockerfile" <<'EOF'
FROM debian:bookworm-slim
COPY predicant predicant-witness predicant-gateway wgcf wireproxy node /usr/local/bin/
COPY start.sh /app/start.sh
COPY e2e-known-keys.txt /app/e2e-known-keys.txt
RUN chmod +x /usr/local/bin/* /app/start.sh && touch /app/swarm.cjs \
 && for u in gateway witness keeper mm swarm seeder; do useradd --create-home --shell /usr/sbin/nologin "$u"; done
CMD ["/app/start.sh"]
EOF
docker build -q -t "$tag" "$ctx" >/dev/null
docker run -d --name "$tag" \
  -e PREDICANT_WITNESS_KEYS=WITNESS-SECRET -e SWARM_SEED=SWARM-SECRET -e KEEPER_KEYPAIR=KEEPER-SECRET \
  -e MM_KEYPAIR=MM-SECRET -e FAUCET_KEYPAIR=FAUCET-SECRET -e PREDICANT_BADGE_ATTESTER_KEYPAIR=ATTESTER-SECRET -e ANTHROPIC_API_KEY=GATEWAY-SECRET -e PYTH_API_KEY=PYTH-SECRET \
  -e MONGODB_URI=MONGO-SECRET -e PREDICANT_RPC=http://rpc.example -e WARP_ENABLE=1 \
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
docker exec -u witness "$tag" env -i sh -c 'for d in /proc/[0-9]*; do [ "$(tr "\0" " " < $d/cmdline 2>/dev/null)" = "sleep 100001 " ] && awk "/^Uid:/{print \$2}" $d/status; done' | grep -qx "$(docker exec "$tag" id -u witness)" \
  && echo "ok   wireproxy runs as the witness" || { echo "FAIL wireproxy isn't running as the witness"; fail=1; }
docker exec -u witness "$tag" env -i sh -c 'for d in /proc/[0-9]*; do tr "\0" "\n" < $d/environ 2>/dev/null; done' | grep -q "PREDICANT_WITNESS_FALLBACK_PROXY=socks5://127.0.0.1:40000" \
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
# No part keeps capabilities or can gain privileges.
caps=$(docker exec "$tag" sh -c 'for d in /proc/[0-9]*; do u=$(awk "/^Uid:/{print \$2}" $d/status 2>/dev/null); [ "${u:-0}" = 0 ] && continue; awk "/^CapEff:|^NoNewPrivs:/{printf \"%s \", \$2}" $d/status; echo; done | sort -u')
[ "$caps" = "0000000000000000 1 " ] && echo "ok   no part has capabilities; none can gain privileges" || { echo "FAIL capabilities/no_new_privs: $caps"; fail=1; }
exit $fail
