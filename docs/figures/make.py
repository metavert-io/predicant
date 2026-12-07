#!/usr/bin/env python3
"""Draw the white paper's figures as standalone SVG files (docs/figures/*.svg).

Run `python3 docs/figures/make.py` after changing one. Each figure is self-contained
(its own dark card, system fonts), so it reads the same on the website and on GitHub.
"""
from pathlib import Path
from xml.sax.saxutils import escape

OUT = Path(__file__).resolve().parent
W = 720

# The website's palette (web/src/styles.css).
BG = "#181512"
CARD = "#201c18"
INK = "#ffffff"
SOFT = "#cdc9c4"
MUTED = "#8f8a84"
LINE = "#3a3530"
STRONG = "#57514a"
ACCENT = "#c9a45a"
YES = "#63c792"
NO = "#ec8a76"

SANS = "ui-sans-serif, system-ui, -apple-system, 'Segoe UI', Helvetica, Arial, sans-serif"
MONO = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"


def svg(name: str, h: int, title: str, body: list[str]) -> None:
    doc = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {h}" width="{W}" height="{h}" role="img" aria-label="{escape(title)}">',
        f"<title>{escape(title)}</title>",
        "<defs>",
        *(
            f'<marker id="a-{n}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">'
            f'<path d="M0 0 L10 5 L0 10 z" fill="{c}"/></marker>'
            for n, c in (("m", MUTED), ("a", ACCENT), ("y", YES), ("n", NO), ("s", SOFT))
        ),
        "</defs>",
        f'<rect x="0.5" y="0.5" width="{W - 1}" height="{h - 1}" rx="14" fill="{BG}" stroke="{LINE}"/>',
        *body,
        "</svg>",
    ]
    (OUT / f"{name}.svg").write_text("\n".join(doc) + "\n")


def text(x, y, s, size=15, color=SOFT, anchor="start", weight=400, mono=False, italic=False, halo=False) -> str:
    fam = MONO if mono else SANS
    style = ' font-style="italic"' if italic else ""
    if halo:  # a background-coloured outline so a label stays readable over lines
        style += f' stroke="{BG}" stroke-width="6" stroke-linejoin="round" paint-order="stroke"'
    return (
        f'<text x="{x}" y="{y}" font-family="{fam}" font-size="{size}" font-weight="{weight}" fill="{color}" '
        f'text-anchor="{anchor}"{style}>{escape(s)}</text>'
    )


def lines(x, y, rows, size=15, color=SOFT, anchor="start", gap=None, weight=400, mono=False) -> list[str]:
    gap = gap or round(size * 1.35)
    return [text(x, y + i * gap, r, size, color, anchor, weight, mono) for i, r in enumerate(rows)]


def box(x, y, w, h, stroke=STRONG, fill=CARD, dash=False, rx=10) -> str:
    d = ' stroke-dasharray="5 4"' if dash else ""
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{rx}" fill="{fill}" stroke="{stroke}" stroke-width="1.3"{d}/>'


def labeled(x, y, w, h, head, sub=(), stroke=STRONG, head_color=INK, dash=False, size=15, anchor="middle") -> list[str]:
    """A box with a bold first line and smaller lines under it, centred (or left-aligned)."""
    out = [box(x, y, w, h, stroke=stroke, dash=dash)]
    n = 1 + len(sub)
    block = 20 + (n - 1) * 18
    top = y + (h - block) / 2 + 15
    tx = x + w / 2 if anchor == "middle" else x + 14
    out.append(text(tx, top, head, size, head_color, anchor, 600))
    out += lines(tx, top + 20, list(sub), 13, SOFT, anchor, gap=18)
    return out


def arrow(x1, y1, x2, y2, color="m", width=1.5, dash=False) -> str:
    c = {"m": MUTED, "a": ACCENT, "y": YES, "n": NO, "s": SOFT}[color]
    d = ' stroke-dasharray="5 4"' if dash else ""
    return f'<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{c}" stroke-width="{width}"{d} marker-end="url(#a-{color})"/>'


def path(d, color="m", width=1.5, dash=False) -> str:
    c = {"m": MUTED, "a": ACCENT, "y": YES, "n": NO, "s": SOFT}[color]
    da = ' stroke-dasharray="5 4"' if dash else ""
    return f'<path d="{d}" fill="none" stroke="{c}" stroke-width="{width}"{da} marker-end="url(#a-{color})"/>'


def chip(x, y, s, color, w=None, size=13) -> list[str]:
    w = w or (len(s) * size * 0.62 + 20)
    return [
        f'<rect x="{x}" y="{y}" width="{w}" height="{size + 13}" rx="{(size + 13) / 2}" fill="{color}" fill-opacity="0.16" stroke="{color}" stroke-width="1.2"/>',
        text(x + w / 2, y + size + 3, s, size, color, "middle", 600),
    ]


# ---------------------------------------------------------------- 1. where the trust sits
def fig_trust():
    b = []
    b.append(text(24, 40, "Where the trust sits", 18, INK, weight=600))
    colw, gap = 318, 36
    lx, rx = 24, 24 + colw + gap + 10
    b.append(text(lx, 78, "A decider settles it", 15, NO, weight=600))
    b.append(text(rx, 78, "Zero-trust settlement", 15, ACCENT, weight=600))
    # left: three steps spread over the same height as the right's five
    ly = [96, 226, 356]
    left = [
        ("The event happens", ()),
        ("Someone decides", ("a token vote, an admin key", "or a committee")),
        ("Shares pay 1 or 0", ()),
    ]
    for i, (h, s) in enumerate(left):
        b += labeled(lx, ly[i], colw, 58, h, s, stroke=NO if i == 1 else STRONG)
        if i < 2:
            b.append(arrow(lx + colw / 2, ly[i] + 58, lx + colw / 2, ly[i + 1] - 4))
    b += lines(lx, 446, ["Whoever controls the decision", "controls the money."], 13, MUTED)
    ry = [96, 161, 226, 291, 356]
    right = [
        ("The event happens", ()),
        ("Public sources show it", ("named in the rule before trading",)),
        ("Witnesses fetch and sign", ("n ≥ 3f + 1; any f of them may lie",)),
        ("The program checks it all", ("every signature, threshold and time",)),
        ("Shares pay 1, 0 or their price", ("the closing price when evidence fails",)),
    ]
    for i, (h, s) in enumerate(right):
        b += labeled(rx, ry[i], colw, 50 if s else 50, h, s, stroke=ACCENT if i in (1, 2, 3) else STRONG)
        if i < 4:
            b.append(arrow(rx + colw / 2, ry[i] + 50, rx + colw / 2, ry[i + 1] - 4, "a"))
    b += lines(rx, 446, ["Anyone can post the evidence.", "Anyone can challenge it."], 13, MUTED)
    b.append(f'<line x1="{lx + colw + gap / 2 + 5}" y1="64" x2="{lx + colw + gap / 2 + 5}" y2="460" stroke="{LINE}"/>')
    svg("fig-trust", 480, "Where the trust sits: a decider versus zero-trust settlement", b)


# ---------------------------------------------------------------- 2. a market's life
def fig_lifecycle():
    b = [text(24, 40, "A market's life", 18, INK, weight=600)]
    stages = [
        ("Create", "The creator funds the subsidy; the most it can lose is fixed now.", False, STRONG),
        ("Opening checks", "Price markets only: a listed feed, $50M a day, a plausible opening price.", True, ACCENT),
        ("Trading", "Orders collect in batches and clear at one price every few seconds.", False, STRONG),
        ("Close", "Orders stop just before; the rule's moment arrives.", False, STRONG),
        ("Evidence", "The median of three Pyth readings, or n − f witness readings per source.", False, ACCENT),
        ("Challenge window", "f + 1 opposite readings around the claim void it.", False, ACCENT),
        ("Settle", "", False, STRONG),
        ("Redeem", "Winning shares pay 1; after INVALID each pays its closing price.", False, STRONG),
    ]
    x0, y0, step = 50, 82, 50
    b.append(f'<line x1="{x0}" y1="{y0}" x2="{x0}" y2="{y0 + step * (len(stages) - 1)}" stroke="{STRONG}" stroke-width="2"/>')
    for i, (name, desc, dashed, col) in enumerate(stages):
        y = y0 + i * step
        if dashed:
            b.append(f'<circle cx="{x0}" cy="{y}" r="8" fill="{BG}" stroke="{col}" stroke-width="2" stroke-dasharray="3 3"/>')
        else:
            b.append(f'<circle cx="{x0}" cy="{y}" r="8" fill="{col if col != STRONG else BG}" stroke="{col if col != STRONG else SOFT}" stroke-width="2"/>')
        b.append(text(x0 + 24, y + 5, name, 15, INK, weight=600))
        if name == "Settle":
            cx = 250
            for label, c in (("YES", YES), ("NO", NO), ("INVALID", ACCENT)):
                b += chip(cx, y - 12, label, c)
                cx += len(label) * 13 * 0.62 + 32
            b.append(text(cx + 4, y + 5, "by the rule, from the evidence alone", 13, MUTED))
        else:
            b.append(text(250, y + 5, desc, 13.5, SOFT))
    b.append(text(250, y0 + step * len(stages) - 14, "Dashed: only some markets have this step.", 12, MUTED, italic=True))
    svg("fig-lifecycle", y0 + step * len(stages) + 4, "A market's life, from creation to redemption", b)


# ---------------------------------------------------------------- 3. a batch
def fig_batch():
    b = [text(24, 40, "One batch, one price", 18, INK, weight=600)]
    b.append(text(696, 40, "illustrative numbers", 12, MUTED, "end", italic=True))
    # timeline
    ty = 150
    b.append(f'<line x1="40" y1="{ty}" x2="680" y2="{ty}" stroke="{STRONG}" stroke-width="2"/>')
    b.append(f'<line x1="40" y1="{ty - 8}" x2="40" y2="{ty + 8}" stroke="{STRONG}" stroke-width="2"/>')
    b.append(f'<line x1="680" y1="{ty - 8}" x2="680" y2="{ty + 8}" stroke="{STRONG}" stroke-width="2"/>')
    b.append(text(40, ty + 28, "batch opens", 12, MUTED))
    b.append(text(680, ty + 28, "batch closes (≥ 5 slots)", 12, MUTED, "end"))
    orders = [  # x, row, label, colour, fills
        (70, 0, "YES buy ≤ 50¢", YES, True),
        (175, 1, "NO buy ≤ 55¢", NO, True),
        (290, 0, "YES buy ≤ 45¢", YES, False),
        (395, 1, "YES sell ≥ 44¢", YES, True),
        (500, 0, "NO buy ≤ 60¢", NO, True),
        (560, 1, "YES buy ≤ 49¢", YES, True),
    ]
    for x, row, label, c, fills in orders:
        y = 70 if row == 0 else 104
        w = len(label) * 12.5 * 0.6 + 18
        b.append(f'<line x1="{x + 10}" y1="{y + 24}" x2="{x + 10}" y2="{ty - 5}" stroke="{c}" stroke-opacity="0.5"/>')
        b.append(f'<circle cx="{x + 10}" cy="{ty}" r="4.5" fill="{c}"/>')
        b.append(
            f'<rect x="{x}" y="{y}" width="{w}" height="24" rx="12" fill="{c}" fill-opacity="0.14" stroke="{c}" stroke-width="1.1"'
            + ("" if fills else ' stroke-dasharray="4 3"')
            + "/>"
        )
        b.append(text(x + w / 2, y + 16.5, label, 12.5, c, "middle", 600))
    # clearing
    b.append(arrow(360, ty + 40, 360, 222, "a"))
    b += labeled(170, 226, 380, 62, "Clearing nets YES against NO", ("and prices the whole batch at one YES price p",), stroke=ACCENT)
    # results
    ry = 330
    b.append(path("M 250 288 L 130 " + str(ry - 4), "y"))
    b.append(path("M 360 288 L 360 " + str(ry - 4), "n"))
    b.append(path("M 470 288 L 590 " + str(ry - 4), "m"))
    b += labeled(24, ry, 212, 64, "YES fills at p = 47¢", ("every YES order alike",), stroke=YES, head_color=YES)
    b += labeled(254, ry, 212, 64, "NO fills at 1 − p = 53¢", ("so a YES + NO pair costs 1",), stroke=NO, head_color=NO)
    b += labeled(484, ry, 212, 64, "YES buy ≤ 45¢ left out", ("the price breaks its limit;", "refunded, less the placement fee"), stroke=MUTED, head_color=SOFT, dash=True)
    b.append(text(360, 428, "Who arrived first changes nothing, and the program, not the person clearing, decides who is left out.", 13, MUTED, "middle"))
    svg("fig-batch", 450, "One batch, one price: orders collected over a batch window clear together", b)


# ---------------------------------------------------------------- 4. fees
def fig_fees():
    b = [text(24, 40, "Where the money goes", 18, INK, weight=600)]
    b.append(text(696, 40, "There is no protocol cut and no protocol wallet.", 13, ACCENT, "end", 600))
    sx, sw = 24, 160
    dx, dw = 428, 268

    def lane(y, src, src_sub, flows, h_each=48, gap=12):
        out = []
        n = len(flows)
        total = n * h_each + (n - 1) * gap
        sy = y + (total - 64) / 2
        out += labeled(sx, sy, sw, 64, src, src_sub)
        for i, (label, dest, dsub, col) in enumerate(flows):
            fy = y + i * (h_each + gap)
            out += labeled(dx, fy, dw, h_each, dest, dsub, stroke={"y": YES, "n": NO, "a": ACCENT, "m": STRONG}[col], size=14, anchor="start")
            midy = fy + h_each / 2
            out.append(path(f"M {sx + sw} {sy + 32} C {sx + sw + 70} {sy + 32}, {dx - 90} {midy}, {dx - 4} {midy}", col))
            out.append(text((sx + sw + dx) / 2 + 14, midy - 8, label, 12.5, SOFT, "middle", halo=True))
        return out, total

    y = 70
    out, t = lane(
        y,
        "Traders",
        ("each filled order",),
        [
            ("80% of the trading fee", "Liquidity provider", ("the market's fee vault",), "y"),
            ("20% of the trading fee", "Whoever clears the batch", (), "a"),
            ("placement fee", "Burned", ("paid by every order, filled or not",), "n"),
        ],
    )
    b += out
    y += t + 30
    out, t = lane(
        y,
        "The creator",
        ("funds it all up front",),
        [
            ("subsidy b · ln(1 / min(p, 1 − p))", "The market maker", ("the most the creator can lose",), "m"),
            ("n × witness fee", "Each listed witness, once", ("for any timely signed reading",), "a"),
            ("keeper bounty", "Whoever posts the deciding reading", ("or shows a claim is in doubt",), "a"),
            ("clearing reserve", "Clearing rewards", ("per batch with at least one fill",), "a"),
        ],
    )
    b += out
    y += t + 30
    out, t = lane(
        y,
        "A witness that",
        ("signed two answers",),
        [
            ("half of its stake", "Whoever reports it", (), "y"),
            ("half of its stake", "Burned", (), "n"),
        ],
    )
    b += out
    y += t
    b.append(text(24, y + 32, "Trading fee = rate × shares × p × (1 − p): largest at 50/50. The creator picks the rate (2% default, 7% at most).", 12.5, MUTED))
    svg("fig-fees", int(y + 52), "Where the money goes: every fee and payment and who receives it", b)


# ---------------------------------------------------------------- 5. price markets open
def fig_price_open():
    b = [text(24, 40, "Before a price market opens", 18, INK, weight=600)]
    cw = 318
    lx, rx = 24, 378
    b.append(text(lx, 76, "1 · Is the token worth trading on?", 15, ACCENT, weight=600))
    b.append(text(rx, 76, "2 · What is the opening price?", 15, ACCENT, weight=600))
    b += labeled(lx, 92, cw, 58, "CoinGecko or GeckoTerminal", ("the program fixes the address; either is enough",))
    b.append(arrow(lx + cw / 2, 150, lx + cw / 2, 172))
    b += labeled(lx, 176, cw, 58, "n − f witness readings", ("of 24-hour volume, at most 10 minutes old",), stroke=ACCENT)
    b.append(arrow(lx + cw / 2, 234, lx + cw / 2, 256))
    b += labeled(lx, 260, cw, 58, "≥ $50 million a day", ("an eligibility screen, the same for all",), stroke=YES, head_color=YES)
    b += labeled(rx, 92, 150, 58, "Pyth price", ("verified, ≤ 60 s old",))
    b += labeled(rx + 168, 92, 150, 58, "n − f witnesses", ("read the token's price",), stroke=ACCENT)
    b.append(arrow(rx + 75, 150, rx + 130, 172))
    b.append(arrow(rx + 243, 150, rx + 190, 172))
    b += labeled(rx, 176, cw, 58, "Each within 2% of Pyth", ("a plausibility check on the opening price",), stroke=ACCENT)
    b.append(arrow(rx + cw / 2, 234, rx + cw / 2, 256))
    b += labeled(rx, 260, cw, 58, "Opening price recorded", ("a “move” market measures from it",), stroke=YES, head_color=YES)
    b.append(path(f"M {lx + cw / 2} 318 L {lx + cw / 2} 344 L 340 344 L 352 360", "y"))
    b.append(path(f"M {rx + cw / 2} 318 L {rx + cw / 2} 344 L 380 344 L 368 360", "y"))
    b += labeled(250, 364, 220, 48, "Market opens", (), stroke=YES, head_color=YES)
    b.append(arrow(360, 412, 360, 436))
    b += labeled(130, 440, 460, 58, "At close, +30 s and +60 s", ("three Pyth readings; the market settles on the median",))
    svg("fig-price-open", 518, "Before a price market opens: the volume check and the opening price", b)


# ---------------------------------------------------------------- 6. witness thresholds
def fig_quorum():
    b = [text(24, 40, "Why n ≥ 3f + 1", 18, INK, weight=600)]
    b.append(text(696, 40, "example: n = 4 witnesses, f = 1 may be faulty", 13, MUTED, "end"))
    panels = [
        ("Claim: n − f = 3 readings", [True, True, False, True], ("At least 2 of the 3 are honest,", "even if the faulty one", "is among them."), YES),
        ("Challenge: f + 1 = 2 readings", [True, False, False, True], ("At least 1 of the 2 is honest,", "so the claim is in doubt:", "INVALID."), ACCENT),
        ("One faulty witness alone", [False, False, False, True], ("Can't reach 3 to claim", "or 2 to challenge."), NO),
    ]
    pw = 216
    for i, (head, picked, caption, col) in enumerate(panels):
        x = 24 + i * (pw + 12)
        b.append(box(x, 62, pw, 214))
        b.append(text(x + pw / 2, 90, head, 14, col, "middle", 600))
        for j in range(4):
            cx = x + 36 + j * 48
            cy = 148
            faulty = j == 3
            on = picked[j]
            stroke = NO if faulty else SOFT
            fill = (col if on else BG)
            b.append(f'<circle cx="{cx}" cy="{cy}" r="17" fill="{fill}" fill-opacity="{0.28 if on else 1}" stroke="{stroke}" stroke-width="{2.2 if on else 1.3}"' + (' stroke-dasharray="4 3"' if not on else "") + "/>")
            b.append(text(cx, cy + 5, f"W{j + 1}", 12.5, INK if on else MUTED, "middle", 600))
            if faulty:
                b.append(text(cx, cy + 36, "faulty", 11.5, NO, "middle"))
        # Each caption line fits the panel (about 26 characters at 13 px).
        b += lines(x + pw / 2, 220, caption, 13, SOFT, "middle", gap=19)
    b.append(text(360, 310, "In general: a claim needs n − f ≥ 2f + 1 readings, so it always includes f + 1 honest witnesses,", 13, MUTED, "middle"))
    b.append(text(360, 330, "and the f + 1 needed to challenge can never be reached by the faulty witnesses alone.", 13, MUTED, "middle"))
    svg("fig-quorum", 352, "Why n ≥ 3f + 1: claim and challenge thresholds with four witnesses", b)


# ---------------------------------------------------------------- 7. an agreement of sources
def fig_sources():
    b = [text(24, 40, "An agreement of sources", 18, INK, weight=600)]
    b.append(text(696, 40, "example: 2 sources, both must agree; n = 4, f = 1", 13, MUTED, "end"))
    # grid
    gx, gy = 24, 70
    colw = [120, 170, 170]
    heads = ["", "Source A", "Source B"]
    subs = ["", "weather station feed", "forecast service"]
    rows = [
        ("W1", "held", "held"),
        ("W2", "held", "held"),
        ("W3", "held", "no reading"),
        ("W4", "held", "held"),
    ]
    x = gx
    for k, w in enumerate(colw):
        if k:
            b.append(text(x + w / 2, gy + 18, heads[k], 14, INK, "middle", 600))
            b.append(text(x + w / 2, gy + 36, subs[k], 12, MUTED, "middle"))
        x += w
    for r, row in enumerate(rows):
        y = gy + 52 + r * 38
        b.append(f'<line x1="{gx}" y1="{y}" x2="{gx + sum(colw)}" y2="{y}" stroke="{LINE}"/>')
        b.append(text(gx + 14, y + 25, f"Witness {row[0][1]}", 13.5, SOFT))
        x = gx + colw[0]
        for k in (1, 2):
            v = row[k]
            if v == "held":
                b += chip(x + colw[k] / 2 - 40, y + 7, "✓ held", YES, w=80, size=12)
            else:
                b.append(text(x + colw[k] / 2, y + 25, "no reading", 12.5, MUTED, "middle", italic=True))
            x += colw[k]
    yb = gy + 52 + 4 * 38
    b.append(f'<line x1="{gx}" y1="{yb}" x2="{gx + sum(colw)}" y2="{yb}" stroke="{LINE}"/>')
    x = gx + colw[0]
    for k, (t1, ok) in enumerate((("4 of 4 ≥ n − f", True), ("3 of 4 ≥ n − f", True)), start=1):
        b.append(text(x + colw[k] / 2, yb + 24, t1 + "  ✓", 13, YES, "middle", 600))
        x += colw[k]
    b.append(text(gx + 14, yb + 24, "Needed: 3", 13, MUTED))
    # right side: outcome
    rx = 512
    b += labeled(rx, 92, 184, 64, "Both sources shown", ("the claim is complete",), stroke=YES, head_color=YES)
    b.append(arrow(rx + 92, 156, rx + 92, 178))
    b += labeled(rx, 182, 184, 64, "Challenge window", ("starts only now",), stroke=ACCENT)
    b.append(arrow(rx + 92, 246, rx + 92, 268))
    b += labeled(rx, 272, 184, 52, "Settles YES", (), stroke=YES, head_color=YES)
    b.append(path(f"M {gx + sum(colw)} 200 L {rx - 4} 124", "y"))
    # failure lines
    by = yb + 58
    b.append(box(24, by, 672, 112, stroke=NO))
    b.append(text(40, by + 26, "What voids it", 14, NO, weight=600))
    b += lines(
        40,
        by + 50,
        [
            "f + 1 = 2 witnesses who saw the opposite on any listed source, around the claim: INVALID.",
            "Not enough sources shown by the deadline: INVALID.",
            "A source that disagrees can't be outvoted, only shown.",
        ],
        13,
        SOFT,
        gap=21,
    )
    svg("fig-sources", int(by + 132), "An agreement of sources: n − f readings on each listed source", b)


# ---------------------------------------------------------------- 8. INVALID and price
def fig_invalid():
    b = [text(24, 40, "What a YES price means when INVALID is possible", 18, INK, weight=600)]
    b.append(text(696, 40, "illustrative", 12, MUTED, "end", italic=True))
    x, y, w, h = 24, 92, 672, 40
    parts = [("P(YES) = 0.60", 0.60, YES), ("P(INVALID) = 0.10", 0.10, ACCENT), ("P(NO) = 0.30", 0.30, NO)]
    cx = x
    for label, p, c in parts:
        pw = w * p
        b.append(f'<rect x="{cx}" y="{y}" width="{pw}" height="{h}" fill="{c}" fill-opacity="0.22" stroke="{c}" stroke-width="1.2"/>')
        if p < 0.2:  # too narrow to hold its label: put it above, with a tick
            b.append(f'<line x1="{cx + pw / 2}" y1="{y - 4}" x2="{cx + pw / 2}" y2="{y - 12}" stroke="{c}"/>')
            b.append(text(cx + pw / 2, y - 17, label, 12.5, c, "middle", 600))
        else:
            b.append(text(cx + pw / 2, y + 25, label, 13.5, c, "middle", 600))
        cx += pw
    # YES token value bracket: all of YES + the price's share of INVALID
    vx2 = x + w * (0.60 / 0.90)
    b.append(f'<path d="M {x} {y + h + 10} L {x} {y + h + 18} L {vx2} {y + h + 18} L {vx2} {y + h + 10}" fill="none" stroke="{INK}" stroke-width="1.4"/>')
    b.append(text(360, y + h + 40, "A YES token is worth P(YES) + p · P(INVALID), so p = 0.60 ÷ 0.90 ≈ 0.667", 14, INK, "middle", 600))
    b.append(text(360, y + h + 66, "INVALID pays each token about its closing price p, so p is the chance of YES if the market resolves.", 13, MUTED, "middle"))
    svg("fig-invalid", 222,"What a YES price means when INVALID is possible", b)


if __name__ == "__main__":
    for f in (fig_trust, fig_lifecycle, fig_batch, fig_fees, fig_price_open, fig_quorum, fig_sources, fig_invalid):
        f()
    print("wrote", ", ".join(sorted(p.name for p in OUT.glob("*.svg"))))
