import { Baseball, Basketball, Bank, Check, Plus, ThermometerHot, X } from "@phosphor-icons/react";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { useLoad } from "../lib/data";
import type { CmpName, WitnessView } from "../lib/types";
import {
  checkText,
  CMP_WORDS,
  espnMlbSideSource,
  hostOf,
  MAX_SOURCES,
  SourceFields,
  sourceFromJson,
  sourceProblem,
  draftFromJson,
  draftToJson,
  espnTemplate,
  withEarliestFinal,
  fixedPoint,
  defaultThreshold,
  DEFAULT_MAX_OBLIGATION_SECS,
  faultTolerance,
  MAX_WITNESSES,
  mlbTemplate,
  OBLIGATION_MARGIN_SECS,
  noaaTemplate,
  TemplateId,
  treasuryTemplate,
  validThresholds,
  WebDraft,
} from "../lib/webproof";
import { sol } from "./WebProof";

/** What the picker hands the create page: the rule (minus its close time) and who must sign it. */
export interface WebPick {
  draft: WebDraft;
  witnesses: string[];
  threshold: number;
  error: string | null;
  /** The close the template sets (an event's scheduled start); null: the create page's own close field. */
  closeTs: number | null;
  /**
   * The combined stake (lamports) of the `threshold` least-staked chosen
   * witnesses that can attest, as the program counts it at opening (null
   * until the registry loads, or when too few can attest).
   */
  quorumStake: number | null;
}

/**
 * A source after the first: ESPN's summary of the MLB template's game (same
 * side, by ESPN's own event id), or any URL and check as JSON.
 */
type Extra = { id: number; kind: "espn_mlb"; event: string } | { id: number; kind: "json"; raw: string };

/** Typical length of a game, for the default "earliest final" time (start + this). */
const GAME_SECS: Record<string, number> = { basketball: 9_000, football: 12_600, hockey: 9_000, baseball: 10_800, soccer: 7_200 };

/** datetime-local value (UTC) ↔ unix seconds. */
const toInput = (ts: number) => new Date(ts * 1000).toISOString().slice(0, 16);
const fromInput = (v: string) => Math.floor(new Date(`${v}:00Z`).getTime() / 1000);

function nextStart(): string {
  const d = new Date(Date.now() + 2 * 86_400_000);
  d.setUTCHours(0, 30, 0, 0);
  return d.toISOString().slice(0, 16);
}

const TEMPLATES: Array<[TemplateId, string, string, ReactNode]> = [
  ["espn", "Game winner (ESPN)", "Any league ESPN covers, once ESPN marks the game completed.", <Basketball size={20} key="e" />],
  ["mlb", "MLB game winner", "From MLB's own Stats API, once the game is Final.", <Baseball size={20} key="m" />],
  ["noaa", "Temperature reading", "A US weather station reaching a temperature before a deadline (NOAA).", <ThermometerHot size={20} key="n" />],
  ["treasury", "US debt on a date", "Total public debt outstanding for one record date (US Treasury).", <Bank size={20} key="t" />],
];

const NUM_CMPS: CmpName[] = ["gte", "gt", "lte", "lt"];
const SPORTS: Array<[string, string, string]> = [
  ["basketball", "nba", "Basketball"],
  ["football", "nfl", "American football"],
  ["hockey", "nhl", "Hockey"],
  ["baseball", "mlb", "Baseball"],
  ["soccer", "eng.1", "Soccer"],
];

function yesterday(): string {
  return new Date(Date.now() - 86_400_000).toISOString().slice(0, 10);
}

function Field({ id, label, hint, children }: { id: string; label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {children}
      {hint && <span className="field__hint">{hint}</span>}
    </div>
  );
}

function CmpSelect({ id, value, onChange }: { id: string; value: CmpName; onChange: (c: CmpName) => void }) {
  return (
    <select id={id} className="input" value={value} onChange={(e) => onChange(e.target.value as CmpName)}>
      {NUM_CMPS.map((c) => (
        <option key={c} value={c}>
          {CMP_WORDS[c]}
        </option>
      ))}
    </select>
  );
}

export function WebRulePicker({ onChange, closeTs, challengeSlots }: { onChange: (p: WebPick | null) => void; closeTs: number; challengeSlots: number }) {
  const [tpl, setTpl] = useState<TemplateId>("espn");
  const [sport, setSport] = useState("basketball");
  const [league, setLeague] = useState("nba");
  const [event, setEvent] = useState("401705123");
  const [team, setTeam] = useState("BOS");
  const [gamePk, setGamePk] = useState("778412");
  const [side, setSide] = useState<"home" | "away">("home");
  const [station, setStation] = useState("KNYC");
  const [tempCmp, setTempCmp] = useState<CmpName>("gte");
  const [celsius, setCelsius] = useState("30");
  const [date, setDate] = useState(yesterday);
  const [debtCmp, setDebtCmp] = useState<CmpName>("gte");
  const [dollars, setDollars] = useState("38000000000000");
  const [raw, setRaw] = useState<string | null>(null);
  const [start, setStart] = useState(nextStart);
  // The earliest time a final result can exist; null follows the start (start + a typical game).
  const [finalAt, setFinalAt] = useState<string | null>(null);
  const [picked, setPicked] = useState<string[] | null>(null);
  const [threshold, setThreshold] = useState<number | null>(null);
  // Sources after the first, and how many must agree (null: every one).
  const [extra, setExtra] = useState<Extra[]>([]);
  const [needChoice, setNeedChoice] = useState<number | null>(null);
  const [nextId, setNextId] = useState(1);

  const registry = useLoad((s) => s.witnesses(), [], { refreshMs: 60_000 });
  const active = useMemo(() => (registry.data ?? []).filter((w) => w.active), [registry.data]);
  // Default: the first four active witnesses (by registration), which tolerates one faulty.
  const chosen = picked ?? active.slice(0, 4).map((w) => w.address);
  const n = chosen.length;
  const valid = validThresholds(n);
  // Default: the largest fault tolerance n allows.
  const k = threshold !== null && valid.includes(threshold) ? threshold : (defaultThreshold(n) ?? n);
  const f = faultTolerance(n, k);
  // program: stake_cap::quorum_stake, over the chosen witnesses that can attest.
  const quorumStake = useMemo(() => {
    if (!registry.data) return null;
    const stakes = chosen
      .map((a) => registry.data!.find((w) => w.address === a))
      .filter((w): w is WitnessView => !!w && !w.slashed && w.stake > 0)
      .map((w) => w.stake)
      .sort((x, y) => x - y);
    return stakes.length >= k ? stakes.slice(0, k).reduce((x, y) => x + y, 0) : null;
  }, [registry.data, chosen.join(","), k]);

  // Event templates: trading closes at the scheduled start, and readings count from the earliest final time.
  const isGame = raw === null && (tpl === "espn" || tpl === "mlb");
  const startTs = fromInput(start);
  const gameSecs = tpl === "mlb" ? GAME_SECS.baseball : (GAME_SECS[sport] ?? 10_800);
  const recordDay = Math.floor(Date.parse(`${date}T00:00:00Z`) / 1000);
  const templateClose = raw !== null ? null : isGame ? startTs : tpl === "treasury" ? recordDay + 20 * 3600 : null;
  const defaultFinal = isGame ? startTs + gameSecs : tpl === "treasury" ? recordDay + 86_400 : 0;
  const finalTs = raw !== null || tpl === "noaa" ? null : finalAt !== null ? fromInput(finalAt) : defaultFinal;

  const template = useMemo((): { draft: WebDraft; error: string | null } => {
    switch (tpl) {
      case "espn":
        return {
          draft: espnTemplate({ sport, league, event, team }),
          error: !/^\d+$/.test(event.trim()) ? "The ESPN event id is a number." : !/^[A-Za-z0-9]{1,8}$/.test(team.trim()) ? "The team is its ESPN abbreviation, like BOS." : !/^[a-z0-9.-]+$/.test(league.trim()) ? "The league is ESPN's code, like nba." : null,
        };
      case "mlb":
        return { draft: mlbTemplate({ gamePk, side }), error: /^\d+$/.test(gamePk.trim()) ? null : "The gamePk is a number." };
      case "noaa":
        return {
          draft: noaaTemplate({ station, cmp: tempCmp, celsius }),
          error: !/^[A-Za-z0-9]{3,5}$/.test(station.trim()) ? "The station is a 4-letter ICAO code, like KNYC." : fixedPoint(celsius, 1) === null ? "Write the temperature in °C, at most one decimal." : null,
        };
      case "treasury":
        return {
          draft: treasuryTemplate({ date, cmp: debtCmp, dollars }),
          error: !/^\d{4}-\d{2}-\d{2}$/.test(date) ? "Pick a record date." : fixedPoint(dollars, 2) === null ? "Write the amount in dollars, at most two decimals." : null,
        };
    }
  }, [tpl, sport, league, event, team, gamePk, side, station, tempCmp, celsius, date, debtCmp, dollars]);

  const advanced = useMemo((): { draft: WebDraft | null; error: string | null } => {
    if (raw === null) return { draft: null, error: null };
    try {
      return { draft: draftFromJson(raw), error: null };
    } catch (e) {
      return { draft: null, error: `Advanced rule: ${e instanceof Error ? e.message : String(e)}` };
    }
  }, [raw]);

  // The template's rule with the picked earliest-final time: submitted as is, and
  // the starting point of the advanced editor (so opening it keeps that time).
  const templateDraft = withEarliestFinal(template.draft, finalTs);
  const base: WebDraft = advanced.draft ?? templateDraft;
  // Sources the JSON lists itself (sources[]) replace the extra-source editor.
  const jsonLists = advanced.draft !== null && advanced.draft.sources.length > 1;
  const extras = useMemo(
    () =>
      jsonLists
        ? []
        : extra.map((x): { src: SourceFields | null; error: string | null } => {
            if (x.kind === "espn_mlb") {
              if (!/^\d+$/.test(x.event.trim())) return { src: null, error: "ESPN's event id is a number (the one in the game's ESPN link)." };
              return { src: espnMlbSideSource({ event: x.event, side }), error: null };
            }
            try {
              const src = sourceFromJson(JSON.parse(x.raw));
              return { src, error: sourceProblem(src, base.mode) };
            } catch (e) {
              return { src: null, error: e instanceof Error ? e.message : String(e) };
            }
          }),
    [extra, jsonLists, side, base.mode],
  );
  const sourceList: SourceFields[] = [...base.sources, ...(extras.map((x) => x.src).filter(Boolean) as SourceFields[])];
  const count = jsonLists ? base.sources.length : 1 + extra.length;
  const need = jsonLists ? base.sourcesNeeded : needChoice !== null && needChoice >= 1 && needChoice <= count ? needChoice : count;
  const draft: WebDraft = { ...base, sources: sourceList, sourcesNeeded: need };
  const extraError = extras.map((x, i) => (x.error ? `Source ${i + 2}: ${x.error}` : null)).find(Boolean) ?? null;
  const timeError =
    raw === null && isGame && !Number.isFinite(startTs)
      ? "Pick the game's scheduled start."
      : finalTs !== null && !Number.isFinite(finalTs)
        ? "Pick the earliest time the result can be final."
        : finalTs !== null && templateClose !== null && finalTs < templateClose
          ? "The earliest final result can't come before trading closes."
          : null;
  const error = (raw !== null ? advanced.error : (template.error ?? timeError)) ?? extraError;
  const noWitness = registry.data && !active.length ? "No active witness is registered on this cluster yet." : null;

  // Nobody can tie up a witness's stake past the horizon its operator set.
  const effectiveClose = templateClose ?? closeTs;
  const until = effectiveClose + draft.graceSecs + challengeSlots + OBLIGATION_MARGIN_SECS;
  const tooFar = (registry.data ?? []).filter((w) => chosen.includes(w.address) && until - Date.now() / 1000 > (w.max_obligation_secs || DEFAULT_MAX_OBLIGATION_SECS));
  const horizonError = tooFar.length
    ? `${tooFar.map((w) => w.name || w.address.slice(0, 10)).join(", ")} only take${tooFar.length === 1 ? "s" : ""} markets that end within ${Math.round(
        (tooFar[0].max_obligation_secs || DEFAULT_MAX_OBLIGATION_SECS) / 86_400,
      )} days; pick an earlier close or other witnesses.`
    : null;

  useEffect(() => {
    onChange({ draft, witnesses: chosen, threshold: k, closeTs: templateClose, quorumStake, error: error ?? noWitness ?? (n === 0 ? "Pick at least one witness." : null) ?? horizonError });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [JSON.stringify(draft), chosen.join(","), k, error, noWitness, horizonError, templateClose, quorumStake]);

  const toggle = (w: WitnessView) => {
    const has = chosen.includes(w.address);
    if (!has && n >= MAX_WITNESSES) return;
    setPicked(has ? chosen.filter((a) => a !== w.address) : [...chosen, w.address]);
  };

  const tempF = fixedPoint(celsius, 1);

  return (
    <div className="grid min-w-0 grid-cols-1 gap-5">
      <div>
        <p className="field__label text-[14px] font-medium text-soft">Template</p>
        <div className="mt-2 grid gap-2 sm:grid-cols-2" role="group" aria-label="Template">
          {TEMPLATES.map(([id, label, hint, icon]) => (
            <button
              key={id}
              type="button"
              aria-pressed={tpl === id && raw === null}
              onClick={() => {
                setTpl(id);
                setRaw(null);
                // ESPN's MLB summary pairs only with the MLB template's game.
                if (id !== "mlb") setExtra((xs) => xs.filter((x) => x.kind !== "espn_mlb"));
              }}
              className="rounded-md border p-3 text-left transition-colors"
              style={{
                borderColor: tpl === id && raw === null ? "var(--p-accent)" : "var(--line)",
                background: tpl === id && raw === null ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent",
              }}
            >
              <span className="flex items-center gap-2 text-[15px]" style={{ color: tpl === id && raw === null ? "var(--p-accent)" : undefined }}>
                {icon} {label}
              </span>
              <span className="mt-0.5 block text-[13px] text-muted">{hint}</span>
            </button>
          ))}
        </div>
        <p className="mt-2 text-[13px] text-muted">
          The game and debt templates read a final record behind a guard: a page that isn't final yet (a game in progress, a date not yet published) is never evidence either way. The temperature template counts a reading taken before its deadline.
        </p>
      </div>

      <fieldset disabled={raw !== null} className="m-0 grid min-w-0 gap-4 border-0 p-0 disabled:opacity-50">
        {tpl === "espn" && (
          <>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field id="sport" label="Sport">
                <select
                  id="sport"
                  className="input"
                  value={sport}
                  onChange={(e) => {
                    setSport(e.target.value);
                    setLeague(SPORTS.find(([s]) => s === e.target.value)?.[1] ?? league);
                  }}
                >
                  {SPORTS.map(([s, , l]) => (
                    <option key={s} value={s}>
                      {l}
                    </option>
                  ))}
                </select>
              </Field>
              <Field id="league" label="League code">
                <input id="league" className="input input--num" value={league} onChange={(e) => setLeague(e.target.value)} spellCheck={false} />
              </Field>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field id="event" label="ESPN event id" hint="The number in the game's ESPN link (…/gameId/401705123).">
                <input id="event" className="input input--num" inputMode="numeric" value={event} onChange={(e) => setEvent(e.target.value)} />
              </Field>
              <Field id="team" label="YES if this team wins" hint="ESPN's abbreviation, like BOS or LAL.">
                <input id="team" className="input input--num" value={team} onChange={(e) => setTeam(e.target.value.toUpperCase())} spellCheck={false} />
              </Field>
            </div>
          </>
        )}
        {tpl === "mlb" && (
          <div className="grid gap-4 sm:grid-cols-2">
            <Field id="gamepk" label="MLB gamePk" hint="The game's id in MLB's Stats API and on mlb.com/gameday.">
              <input id="gamepk" className="input input--num" inputMode="numeric" value={gamePk} onChange={(e) => setGamePk(e.target.value)} />
            </Field>
            <Field id="side" label="YES if this team wins">
              <select id="side" className="input" value={side} onChange={(e) => setSide(e.target.value as "home" | "away")}>
                <option value="home">The home team</option>
                <option value="away">The away team</option>
              </select>
            </Field>
          </div>
        )}
        {tpl === "noaa" && (
          <div className="grid gap-4 sm:grid-cols-3">
            <Field id="station" label="Station" hint="ICAO code, like KNYC (Central Park).">
              <input id="station" className="input input--num" value={station} onChange={(e) => setStation(e.target.value.toUpperCase())} spellCheck={false} />
            </Field>
            <Field id="tcmp" label="YES if it reads">
              <CmpSelect id="tcmp" value={tempCmp} onChange={setTempCmp} />
            </Field>
            <Field id="celsius" label="Temperature (°C)" hint={tempF !== null ? `${((Number(tempF) / 10) * 1.8 + 32).toFixed(1)} °F` : undefined}>
              <input id="celsius" className="input input--num" inputMode="decimal" value={celsius} onChange={(e) => setCelsius(e.target.value)} />
            </Field>
          </div>
        )}
        {tpl === "treasury" && (
          <div className="grid gap-4 sm:grid-cols-3">
            <Field id="rdate" label="Record date" hint="Published on the next business day.">
              <input id="rdate" type="date" className="input input--num" value={date} onChange={(e) => setDate(e.target.value)} />
            </Field>
            <Field id="dcmp" label="YES if the debt is">
              <CmpSelect id="dcmp" value={debtCmp} onChange={setDebtCmp} />
            </Field>
            <Field id="dollars" label="Amount (US dollars)" hint={fixedPoint(dollars, 2) !== null ? `$${Number(dollars.replace(/[,_\s]/g, "")).toLocaleString("en-US")}` : undefined}>
              <input id="dollars" className="input input--num" inputMode="decimal" value={dollars} onChange={(e) => setDollars(e.target.value)} />
            </Field>
          </div>
        )}
        {(isGame || tpl === "treasury") && (
          <div className="grid gap-4 sm:grid-cols-2">
            {isGame ? (
              <Field id="start" label="Scheduled start (UTC)" hint="Trading closes here, before anyone can know the result.">
                <input id="start" type="datetime-local" className="input input--num" value={start} onChange={(e) => setStart(e.target.value)} />
              </Field>
            ) : (
              <Field id="tclose" label="Trading closes (UTC)" hint="The end of the record date, before the figure is published.">
                <input id="tclose" className="input input--num" value={templateClose ? toInput(templateClose).replace("T", " ") : ""} readOnly />
              </Field>
            )}
            <Field
              id="final"
              label="Earliest final result (UTC)"
              hint={isGame ? "Start plus a typical game. Readings fetched before this never count, so a page can't settle early." : "Readings fetched before this never count."}
            >
              <input
                id="final"
                type="datetime-local"
                className="input input--num"
                value={finalAt ?? (Number.isFinite(defaultFinal) ? toInput(defaultFinal) : "")}
                onChange={(e) => setFinalAt(e.target.value || null)}
              />
            </Field>
          </div>
        )}
        <p className="num break-all text-[13px] text-muted">GET {template.draft.sources[0].url}</p>
      </fieldset>

      <SourcesEditor
        base={base}
        jsonLists={jsonLists}
        extra={extra}
        extras={extras}
        need={need}
        mlbSide={raw === null && tpl === "mlb" ? side : null}
        onExtra={setExtra}
        onNeed={setNeedChoice}
        newId={() => {
          setNextId((n) => n + 1);
          return nextId;
        }}
      />

      <details
        className="rounded-md border border-line p-4"
        open={raw !== null}
        onToggle={(e) => {
          if ((e.currentTarget as HTMLDetailsElement).open && raw === null) setRaw(draftToJson(templateDraft));
        }}
      >
        <summary className="cursor-pointer text-[15px]">Advanced: edit the rule as JSON</summary>
        <p className="mt-2 text-[13px] text-muted">
          The check in the gateway's JSON shape. Literals are JSON text: <span className="num">"true"</span>, <span className="num">"\"Final\""</span>. A final-result rule needs a guard.
        </p>
        {raw !== null && (
          <>
            <textarea
              aria-label="Rule as JSON"
              className="input input--num mt-3 min-h-[260px] text-[13px]"
              spellCheck={false}
              value={raw}
              onChange={(e) => setRaw(e.target.value)}
            />
            <button type="button" className="btn btn--secondary btn--sm mt-3" onClick={() => setRaw(null)}>
              Use the template again
            </button>
          </>
        )}
      </details>

      <div>
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <p className="text-[14px] font-medium text-soft">Witnesses</p>
          <Link to="/witnesses" className="link text-[13px]">
            The registry
          </Link>
        </div>
        <p className="mt-1 text-[13px] text-muted">
          Pick up to {MAX_WITNESSES}. They must be registered and active now, and willing to take a market that ends this far ahead; their stake stays locked until it is done.
        </p>
        {registry.error && !registry.data ? (
          <p className="mt-3 text-[14px]" style={{ color: "var(--no)" }}>
            {registry.error}
          </p>
        ) : !registry.data ? (
          <p className="mt-3 text-[14px] text-muted">Loading the registry…</p>
        ) : (
          <ul className="mt-3 grid grid-cols-1 gap-2">
            {active.map((w) => {
              const on = chosen.includes(w.address);
              return (
                <li key={w.address}>
                  <button
                    type="button"
                    role="checkbox"
                    aria-checked={on}
                    onClick={() => toggle(w)}
                    disabled={!on && n >= MAX_WITNESSES}
                    className="flex w-full items-center gap-3 rounded-md border px-3 py-2.5 text-left transition-colors disabled:opacity-50"
                    style={{ borderColor: on ? "var(--p-accent)" : "var(--line)", background: on ? "color-mix(in oklab, var(--p-accent) 6%, transparent)" : "transparent" }}
                  >
                    <span
                      className="grid h-5 w-5 shrink-0 place-items-center rounded-sm border"
                      style={{ borderColor: on ? "var(--p-accent)" : "var(--line-strong)", background: on ? "var(--p-accent)" : "transparent", color: "var(--p-bg)" }}
                      aria-hidden
                    >
                      {on && <Check size={13} weight="bold" />}
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="block text-[15px]">{w.name || "Unnamed"}</span>
                      <span className="num block truncate text-[12px] text-muted">{w.address}</span>
                    </span>
                    <span className="num shrink-0 text-right text-[13px] text-soft">
                      {sol(w.stake)} SOL
                      <span className="block text-muted">{w.attestations} proofs</span>
                      {w.max_obligation_secs ? <span className="block text-muted">up to {Math.round(w.max_obligation_secs / 86_400)} days</span> : null}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        {n > 0 && (
          <div className="field mt-4 max-w-[320px]">
            <label htmlFor="threshold">Signatures needed</label>
            <select id="threshold" className="input" value={k} onChange={(e) => setThreshold(Number(e.target.value))}>
              {valid.map((t) => (
                <option key={t} value={t}>
                  {t} of {n}, tolerates {faultTolerance(n, t)} faulty
                </option>
              ))}
            </select>
            <span className="field__hint">
              {f === 0
                ? `Every witness must sign: the market trusts all ${n}, and any one dissenting reading makes it INVALID.`
                : `A claim needs n − f = ${k}; ${f + 1} witnesses whose readings contradict it in the challenge window make it INVALID.`}{" "}
              n ≥ 3f + 1, at most 4 signatures per claim. Four witnesses tolerate one faulty.
            </span>
          </div>
        )}
      </div>
    </div>
  );
}

/** The ways a market with several sources can turn their readings into an outcome, in one plain sentence each. */
function agreeChoices(count: number): Array<[number, string, string]> {
  const out: Array<[number, string, string]> = [
    [
      count,
      "Every source must agree",
      "It settles only when each source shows the same result; if one can't be read before the evidence deadline, it settles INVALID.",
    ],
  ];
  if (count === 3) out.push([2, "Two of the three", "Any two sources showing the result settle it; the third can stand in, and any source showing the opposite voids it."]);
  out.push([1, "Any one is enough", "One source showing the result settles it, so another stands in when one is down; any source showing the opposite still voids it."]);
  return out;
}

/**
 * The market's sources after the template's: add a second and third, each
 * with its own URL and check, and choose how many must agree.
 */
function SourcesEditor({
  base,
  jsonLists,
  extra,
  extras,
  need,
  mlbSide,
  onExtra,
  onNeed,
  newId,
}: {
  base: WebDraft;
  jsonLists: boolean;
  extra: Extra[];
  extras: Array<{ src: SourceFields | null; error: string | null }>;
  need: number;
  mlbSide: "home" | "away" | null;
  onExtra: (f: (xs: Extra[]) => Extra[]) => void;
  onNeed: (n: number | null) => void;
  newId: () => number;
}) {
  const first = base.sources[0];
  const count = jsonLists ? base.sources.length : 1 + extra.length;
  const hasEspn = extra.some((x) => x.kind === "espn_mlb");
  const firstJson = JSON.stringify({ url: first?.url ?? "https://", check: first?.check ?? null }, null, 2);
  const card = "min-w-0 rounded-md border border-line p-3";
  return (
    <div>
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <p className="text-[14px] font-medium text-soft">Sources</p>
        <span className="num text-[13px] text-muted">
          {count} of up to {MAX_SOURCES}
        </span>
      </div>
      <p className="mt-1 text-[13px] text-muted">
        The witnesses read every source you list, each with its own check, and the market page shows all of them. A second source can catch one that publishes something wrong;
        list sources you believe are independent of each other.
      </p>

      <ol className="mt-3 grid list-none grid-cols-1 gap-2 p-0">
        {(jsonLists ? base.sources : first ? [first] : []).map((src, i) => (
          <li key={`base-${i}`} className={card}>
            <p className="flex flex-wrap items-baseline gap-x-2 text-[14px]">
              <span className="label">Source {i + 1}</span>
              <span className="num break-all">{hostOf(src.url)}</span>
              <span className="text-[12px] text-muted">{jsonLists ? "from the advanced rule" : "from the template above"}</span>
            </p>
            <p className="mt-1 text-[13px] leading-relaxed text-soft [overflow-wrap:anywhere]">Checks that {checkText(src.check)}.</p>
          </li>
        ))}
        {extra.map((x, i) => {
          const r = extras[i];
          const id = `src-${x.id}`;
          return (
            <li key={x.id} className={card}>
              <div className="flex items-start justify-between gap-2">
                <p className="flex min-w-0 flex-wrap items-baseline gap-x-2 text-[14px]">
                  <span className="label">Source {i + 2}</span>
                  <span className="num break-all">{r?.src ? hostOf(r.src.url) : x.kind === "espn_mlb" ? "site.api.espn.com" : "Your URL and check"}</span>
                  {x.kind === "espn_mlb" && <span className="text-[12px] text-muted">ESPN's summary of the same game</span>}
                </p>
                <button
                  type="button"
                  className="grid h-8 w-8 shrink-0 place-items-center rounded-sm text-muted transition-colors hover:text-ink"
                  aria-label={`Remove source ${i + 2}`}
                  onClick={() => {
                    onExtra((xs) => xs.filter((y) => y.id !== x.id));
                    onNeed(null);
                  }}
                >
                  <X size={16} aria-hidden />
                </button>
              </div>
              {x.kind === "espn_mlb" ? (
                <div className="field mt-2 max-w-[320px]">
                  <label htmlFor={id}>ESPN event id</label>
                  <input
                    id={id}
                    className="input input--num"
                    inputMode="numeric"
                    value={x.event}
                    onChange={(e) => onExtra((xs) => xs.map((y) => (y.id === x.id ? { ...y, event: e.target.value } : y)))}
                  />
                  <span className="field__hint">
                    The number in the game's ESPN link (…/gameId/401816943). ESPN must mark the {mlbSide ?? "same"} team the winner once the game is completed.
                  </span>
                </div>
              ) : (
                <>
                  <textarea
                    id={id}
                    aria-label={`Source ${i + 2} as JSON`}
                    className="input input--num mt-2 min-h-[180px] text-[13px]"
                    spellCheck={false}
                    value={x.raw}
                    onChange={(e) => onExtra((xs) => xs.map((y) => (y.id === x.id ? { ...y, raw: e.target.value } : y)))}
                  />
                  <p className="mt-1 text-[12px] text-muted">
                    The URL and check in the gateway's JSON shape, as in the advanced editor. Literals are JSON text: <span className="num">"true"</span>,{" "}
                    <span className="num">"\"Final\""</span>.
                  </p>
                </>
              )}
              {r?.error ? (
                <p className="mt-2 text-[13px]" style={{ color: "var(--no)" }}>
                  {r.error}
                </p>
              ) : r?.src ? (
                <p className="mt-2 text-[13px] leading-relaxed text-soft [overflow-wrap:anywhere]">
                  <span className="num break-all text-muted">GET {r.src.url}</span>
                  <span className="block">Checks that {checkText(r.src.check)}.</span>
                </p>
              ) : null}
            </li>
          );
        })}
      </ol>

      {!jsonLists && count < MAX_SOURCES && (
        <div className="mt-3 flex flex-wrap gap-2">
          {mlbSide && !hasEspn && (
            <button type="button" className="btn btn--secondary btn--sm" onClick={() => {
                const id = newId();
                onExtra((xs) => [...xs, { id, kind: "espn_mlb", event: "" }]);
              }}>
              <Plus size={15} aria-hidden /> Add ESPN for this game
            </button>
          )}
          <button type="button" className="btn btn--secondary btn--sm" onClick={() => {
              const id = newId();
              onExtra((xs) => [...xs, { id, kind: "json", raw: firstJson }]);
            }}>
            <Plus size={15} aria-hidden /> Add a source
          </button>
        </div>
      )}
      {jsonLists && <p className="mt-2 text-[13px] text-muted">The advanced rule lists its own sources and sources_needed; edit them there.</p>}

      {count > 1 && !jsonLists && (
        <fieldset className="m-0 mt-4 min-w-0 border-0 p-0">
          <legend className="text-[14px] font-medium text-soft">How many sources must show the result</legend>
          <div className="mt-2 grid gap-2" role="radiogroup" aria-label="How many sources must show the result">
            {agreeChoices(count).map(([n, label, hint]) => {
              const on = need === n;
              return (
                <button
                  key={n}
                  type="button"
                  role="radio"
                  aria-checked={on}
                  onClick={() => onNeed(n)}
                  className="rounded-md border p-3 text-left transition-colors"
                  style={{ borderColor: on ? "var(--p-accent)" : "var(--line)", background: on ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent" }}
                >
                  <span className="flex items-center gap-2 text-[15px]" style={{ color: on ? "var(--p-accent)" : undefined }}>
                    <span
                      className="grid h-4 w-4 shrink-0 place-items-center rounded-full border"
                      style={{ borderColor: on ? "var(--p-accent)" : "var(--line-strong)" }}
                      aria-hidden
                    >
                      {on && <span className="h-2 w-2 rounded-full" style={{ background: "var(--p-accent)" }} />}
                    </span>
                    {label}
                    {n === count && <span className="text-[12px] text-muted">default</span>}
                  </span>
                  <span className="mt-0.5 block pl-6 text-[13px] text-muted">{hint}</span>
                </button>
              );
            })}
          </div>
        </fieldset>
      )}
    </div>
  );
}
