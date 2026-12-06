#!/usr/bin/env python3
"""Print the SHA-256 of a deployed upgradeable Solana program, computed the way
`solana-verify get-program-hash` does: the program's ELF from its ProgramData
account, after the 45-byte header, with trailing zero bytes removed.

Usage: onchain-program-hash.py <program-id> [rpc-url]   (default: devnet)
       onchain-program-hash.py --file <program.so>      (a local build, hashed the same way)
Standard library only, so it runs anywhere Python 3 does."""
import base64, hashlib, json, sys, urllib.request

ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def b58encode(b: bytes) -> str:
    n, out = int.from_bytes(b, "big"), ""
    while n:
        n, r = divmod(n, 58)
        out = ALPHABET[r] + out
    return "1" * (len(b) - len(b.lstrip(b"\0"))) + out


def account(rpc: str, address: str) -> bytes:
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "getAccountInfo",
                       "params": [address, {"encoding": "base64", "commitment": "finalized"}]}).encode()
    req = urllib.request.Request(rpc, body, {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        value = json.load(r)["result"]["value"]
    if value is None:
        sys.exit(f"no account at {address}")
    return base64.b64decode(value["data"][0])


def main() -> None:
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    if sys.argv[1] == "--file":
        with open(sys.argv[2], "rb") as f:
            print(hashlib.sha256(f.read().rstrip(b"\0")).hexdigest())
        return
    program, rpc = sys.argv[1], (sys.argv[2] if len(sys.argv) > 2 else "https://api.devnet.solana.com")
    data = account(rpc, program)
    if len(data) != 36 or data[:4] != b"\x02\0\0\0":
        sys.exit(f"{program} is not an upgradeable program")
    elf = account(rpc, b58encode(data[4:36]))[45:].rstrip(b"\0")
    print(hashlib.sha256(elf).hexdigest())


main()
