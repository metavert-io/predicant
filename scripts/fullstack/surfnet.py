#!/usr/bin/env python3
"""Surfpool helpers for the full-stack run (stdlib only).

  surfnet.py RPC program <program-id> <file.so>        load a program at its fixed address (surfnet_writeProgram)
  surfnet.py RPC pyth <price> <publish_ts> [prev_ts]   write the SOL/USD sponsored feed account (a PriceUpdateV2)
  surfnet.py RPC now                                   the chain's unix time (Clock sysvar)
  surfnet.py RPC wait-time <unix_ts>                   wait until the chain's clock reaches it

The Pyth account is the one the keeper reads for SOL/USD (7UVimff…), owned by the Pyth
receiver and marked fully verified, as Pyth's own posting would leave it; it stands in for
the real feed, which an offline Surfpool can't reach.
"""
import base64
import json
import struct
import sys
import time
import urllib.request

PYTH_ACCOUNT = "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE"
PYTH_RECEIVER = "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ"
SOL_USD_FEED = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d"
PRICE_UPDATE_V2_DISC = bytes([34, 241, 35, 99, 157, 126, 244, 205])
CHUNK = 64 * 1024


def rpc(url, method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    req = urllib.request.Request(url, body, {"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        out = json.load(r)
    if "error" in out:
        raise SystemExit(f"{method}: {out['error']}")
    return out.get("result")


def chain_now(url):
    acct = rpc(url, "getAccountInfo", ["SysvarC1ock11111111111111111111111111111111", {"encoding": "base64"}])
    data = base64.b64decode(acct["value"]["data"][0])
    return struct.unpack("<QqQQq", data[:40])[4]


def load_program(url, program_id, path):
    data = open(path, "rb").read()
    for off in range(0, len(data), CHUNK):
        rpc(url, "surfnet_writeProgram", [program_id, data[off:off + CHUNK].hex(), off])
    acct = rpc(url, "getAccountInfo", [program_id, {"encoding": "base64"}])
    if not acct or not acct.get("value") or not acct["value"]["executable"]:
        raise SystemExit(f"{program_id} is not executable after writing {path}")
    print(f"{program_id}: {len(data)} bytes")


def pyth(url, price, publish_ts, prev_ts):
    p = int(round(float(price) * 1e8))
    conf = max(1, p // 10_000)  # 1 bp: inside any market's max_conf_bps
    data = (PRICE_UPDATE_V2_DISC + bytes(32) + bytes([1]) + bytes.fromhex(SOL_USD_FEED)
            + struct.pack("<qQiqqqQQ", p, conf, -8, publish_ts, prev_ts, p, conf, 1))
    rpc(url, "surfnet_setAccount", [PYTH_ACCOUNT, {
        "lamports": 2_000_000, "data": data.hex(), "owner": PYTH_RECEIVER, "executable": False, "rentEpoch": 0}])
    print(f"pyth SOL/USD {price} published {publish_ts}")


def main():
    url, cmd, args = sys.argv[1], sys.argv[2], sys.argv[3:]
    if cmd == "program":
        load_program(url, args[0], args[1])
    elif cmd == "pyth":
        publish = int(args[1])
        pyth(url, args[0], publish, int(args[2]) if len(args) > 2 else publish - 1)
    elif cmd == "now":
        print(chain_now(url))
    elif cmd == "wait-time":
        target = int(args[0])
        while chain_now(url) < target:
            time.sleep(0.5)
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
