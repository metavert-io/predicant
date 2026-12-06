import { Baseball, Basketball, Bank, Check, CurrencyEur, GlobeHemisphereEast, Plus, ThermometerHot, X } from "@phosphor-icons/react";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { useLoad } from "../lib/data";
import {
  ALL_CRICKET,
  cToF,
  CURATED_STATIONS,
  debtSteps,
  espnScoreboardUrl,
  fahrenheitToCelsiusText,
  LEAGUES,
  leagueOf,
  matchEspnMlb,
  nextBusinessDay,
  noRecordReason,
  parseDebt,
  parseEspnScoreboard,
  Station,
  tagOf,
  theFor,
  TREASURY_LATEST_URL,
  uniqueTags,
} from "../lib/pickers";
import { useJson } from "../lib/usejson";
import { GamePicker, PickedGame } from "./GamePicker";
import { dayLong, toZonedInput } from "../lib/time";
import { useTimes, When, ZonedInput } from "../lib/timezone";
import { StationPicker } from "./StationPicker";
import { AirportPicker } from "./AirportPicker";
import { Airport, CURATED_AIRPORTS } from "../lib/airports";
import { currencyOf, ECB_CURRENCIES, ecbCloseTs, ecbLatestUrl, fxAmount, noRateReason, parseEcbLatest, rateLevels, upcomingTargetDays, weekdayDayMonth } from "../lib/fx";
import type { CmpName, WitnessView } from "../lib/types";
import {
  checkText,
  CMP_WORDS,
  CRICKET_GRACE_SECS,
  cricketTemplate,
  espnMlbSideSource,
  hostOf,
  MAX_SOURCES,
  SourceFields,
  sourceFromJson,
  sourceProblem,
  draftFromJson,
  draftToJson,
  espnTemplate,
  ecbTemplate,
  FX_CMP_WORDS,
  metarTemplate,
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
  /** Tags the form suggests from what was picked (league, teams, city). */
  tags: string[];
}

/**
 * A source after the first: ESPN's summary of the MLB template's game (same
 * side, by ESPN's own event id), or any URL and check as JSON.
 */
type Extra = { id: number; kind: "espn_mlb"; event: string } | { id: number; kind: "json"; raw: string };

/**
 * Typical length of a game, for the default "earliest final" time (start + this).
 * Cricket: from the start (a match can be decided early, or washed out), since
 * ESPN only marks it "post" once it is over.
 */
const GAME_SECS: Record<string, number> = { basketball: 9_000, football: 12_600, hockey: 9_000, baseball: 10_800, soccer: 7_200, cricket: 0 };

/** A read-only time field's text in the viewer's zone: "2026-12-08 00:00". */
const shown = (ts: number, zone: string) => toZonedInput(ts, zone).replace("T", " ");

/** Two days out at 00:30 UTC, as unix seconds. */
function nextStart(): number {
  const d = new Date(Date.now() + 2 * 86_400_000);
  d.setUTCHours(0, 30, 0, 0);
  return d.getTime() / 1000;
}

/** The create page's template cards (cricket is a league of the game template, not a card of its own). */
type PickerTemplate = Exclude<TemplateId, "cricket">;

const TEMPLATES: Array<[PickerTemplate, string, string, ReactNode]> = [
  ["espn", "Game winner (ESPN)", "Football, cricket, basketball and more: any league ESPN covers, once ESPN marks the game finished.", <Basketball size={20} key="e" />],
  ["mlb", "MLB game winner", "From MLB's own Stats API, once the game is Final.", <Baseball size={20} key="m" />],
  ["noaa", "Temperature reading", "A US weather station reaching a temperature before a deadline (NOAA).", <ThermometerHot size={20} key="n" />],
  ["treasury", "US debt on a date", "Total public debt outstanding for one record date (US Treasury).", <Bank size={20} key="t" />],
  ["metar", "World temperature", "An airport anywhere in the world reaching a temperature before a deadline (METAR reports).", <GlobeHemisphereEast size={20} key="w" />],
  ["ecb", "Euro exchange rate", "The European Central Bank's euro reference rate for a currency on one day.", <CurrencyEur size={20} key="x" />],
];

const NUM_CMPS: CmpName[] = ["gte", "gt", "lte", "lt"];
const SPORTS: Array<[string, string, string]> = [
  ["basketball", "nba", "Basketball"],
  ["football", "nfl", "American football"],
  ["hockey", "nhl", "Hockey"],
  ["baseball", "mlb", "Baseball"],
  ["soccer", "eng.1", "Soccer"],
  ["cricket", "8044", "Cricket"],
];

/**
 * The first record date whose trading close (20:00 UTC that day) is at least
 * an hour away and for which the Treasury publishes a figure (a business day).
 */
function defaultRecordDate(): string {
  let d = nextBusinessDay(new Date(Date.now() - 2 * 86_400_000).toISOString().slice(0, 10));
  while (Date.parse(`${d}T20:00:00Z`) < Date.now() + 3_600_000) d = nextBusinessDay(d);
  return d;
}

/** °F typed → whole °C (what an airport report gives), as text; null if not a number. */
function fahrenheitToWholeCelsius(text: string): string | null {
  const t = text.trim();
  if (!/^-?\d+(\.\d+)?$/.test(t)) return null;
  const c = Math.round((Number(t) - 32) / 1.8);
  return String(Object.is(c, -0) ? 0 : c);
}

const MLB_LEAGUE = LEAGUES.find((l) => l.id === "mlb")!;
/** MLB picks from MLB's own schedule (the MLB template), told apart from ESPN's MLB scoreboard. */
const MLB_STATS = { ...MLB_LEAGUE, id: "mlb-stats" };

/** The UTC day of a timestamp and the day before, as YYYY-MM-DD: ESPN files a game under its US date. */
function espnDaysOf(ts: number): [string, string] {
  const d = new Date(ts * 1000);
  return [new Date(d.getTime() - 86_400_000).toISOString().slice(0, 10), d.toISOString().slice(0, 10)];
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
  const [tpl, setTpl] = useState<PickerTemplate>("espn");
  const [sport, setSport] = useState("basketball");
  const [league, setLeague] = useState("nba");
  const [event, setEvent] = useState("");
  const [team, setTeam] = useState("");
  const [gamePk, setGamePk] = useState("");
  const [side, setSide] = useState<"home" | "away">("home");
  // The game and team picked in the finder (null: none, or the ids were typed by hand).
  const [pickedGame, setPickedGame] = useState<PickedGame | null>(null);
  // The finder's cricket choice (every match, or one pinned competition), and whether the match runs over several days.
  const [cricketChoice, setCricketChoice] = useState(ALL_CRICKET.id);
  const [multiDay, setMultiDay] = useState(false);
  const [station, setStation] = useState("KNYC");
  const [pickedStation, setPickedStation] = useState<Station | null>(CURATED_STATIONS.find((s) => s.id === "KNYC") ?? null);
  const [tempCmp, setTempCmp] = useState<CmpName>("gte");
  const [unit, setUnit] = useState<"F" | "C">("F");
  const [celsius, setCelsius] = useState("30");
  const [fahrenheit, setFahrenheit] = useState("86");
  const [date, setDate] = useState(defaultRecordDate);
  const [debtCmp, setDebtCmp] = useState<CmpName>("gte");
  const [dollars, setDollars] = useState("38000000000000");
  // Until the amount is typed or picked, it follows the latest published figure.
  const [dollarsSet, setDollarsSet] = useState(false);
  const [icao, setIcao] = useState("EGLL");
  const [pickedAirport, setPickedAirport] = useState<Airport | null>(CURATED_AIRPORTS.find((a) => a.icao === "EGLL") ?? null);
  const [metarCmp, setMetarCmp] = useState<CmpName>("gte");
  const [metarUnit, setMetarUnit] = useState<"C" | "F">("C");
  const [metarC, setMetarC] = useState("12");
  const [metarF, setMetarF] = useState("54");
  const [currency, setCurrency] = useState("USD");
  const [ecbDate, setEcbDate] = useState(() => upcomingTargetDays(Date.now() / 1000, 1)[0]);
  const [fxCmp, setFxCmp] = useState<CmpName>("gte");
  const [rate, setRate] = useState("");
  // Until the rate is typed or picked, it follows the latest published one.
  const [rateSet, setRateSet] = useState(false);
  const [raw, setRaw] = useState<string | null>(null);
  const [start, setStart] = useState(nextStart);
  // The earliest time a final result can exist; null follows the start (start + a typical game).
  const [finalAt, setFinalAt] = useState<number | null>(null);
  const times = useTimes();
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
  const startTs = Math.floor(start);
  const gameSecs = tpl === "mlb" ? GAME_SECS.baseball : (GAME_SECS[sport] ?? 10_800);
  const recordDay = Math.floor(Date.parse(`${date}T00:00:00Z`) / 1000);
  // The ECB's rate appears around 16:00 in Frankfurt: trading closes and readings count from then.
  const ecbClose = /^\d{4}-\d{2}-\d{2}$/.test(ecbDate) ? ecbCloseTs(ecbDate) : NaN;
  const templateClose = raw !== null ? null : isGame ? startTs : tpl === "treasury" ? recordDay + 20 * 3600 : tpl === "ecb" ? ecbClose : null;
  const defaultFinal = isGame ? startTs + gameSecs : tpl === "treasury" ? recordDay + 86_400 : 0;
  const finalTs = raw !== null || tpl === "noaa" || tpl === "metar" ? null : tpl === "ecb" ? ecbClose : finalAt !== null ? Math.floor(finalAt) : defaultFinal;

  // The temperature the rule uses, in °C to a tenth (typed in °F: converted to the nearest tenth).
  const celsiusText = unit === "F" ? (fahrenheitToCelsiusText(fahrenheit) ?? "") : celsius;
  const noRecord = tpl === "treasury" ? noRecordReason(date) : null;
  // Airport reports give whole degrees Celsius.
  const metarText = metarUnit === "F" ? (fahrenheitToWholeCelsius(metarF) ?? "") : metarC.trim();
  const noRate = tpl === "ecb" ? noRateReason(ecbDate) : null;

  const template = useMemo((): { draft: WebDraft; error: string | null } => {
    switch (tpl) {
      case "espn":
        if (sport === "cricket")
          return {
            draft: cricketTemplate({ league, event, team, multiDay }),
            error:
              !event.trim() && !team.trim()
                ? "Pick a match, then the team YES backs (or enter the ids by hand)."
                : !/^\d+$/.test(league.trim())
                  ? "The competition is ESPN's number for it, like 8044 for the Big Bash League."
                  : !/^\d+$/.test(event.trim())
                    ? "The ESPN match id is a number."
                    : !/^[A-Za-z0-9&.'-]{1,16}$/.test(team.trim())
                      ? "The team is its ESPN abbreviation, exactly as ESPN writes it, like IND."
                      : null,
          };
        return {
          draft: espnTemplate({ sport, league, event, team }),
          error:
            !event.trim() && !team.trim()
              ? "Pick a game, then the team YES backs (or enter the ids by hand)."
              : !/^\d+$/.test(event.trim())
                ? "The ESPN event id is a number."
                : !/^[A-Za-z0-9&.'-]{1,12}$/.test(team.trim())
                  ? "The team is its ESPN abbreviation, like BOS."
                  : !/^[a-z0-9._-]+$/.test(league.trim())
                    ? "The league is ESPN's code, like nba."
                    : null,
        };
      case "mlb":
        return {
          draft: mlbTemplate({ gamePk, side }),
          error: !gamePk.trim() ? "Pick a game, then the team YES backs (or enter the gamePk by hand)." : /^\d+$/.test(gamePk.trim()) ? null : "The gamePk is a number.",
        };
      case "noaa":
        return {
          draft: noaaTemplate({ station, cmp: tempCmp, celsius: celsiusText }),
          error: !/^[A-Za-z0-9]{3,5}$/.test(station.trim())
            ? "Pick a weather station."
            : fixedPoint(celsiusText, 1) === null
              ? unit === "F"
                ? "Write the temperature in °F, like 86 or 86.5."
                : "Write the temperature in °C, at most one decimal."
              : null,
        };
      case "treasury":
        return {
          draft: treasuryTemplate({ date, cmp: debtCmp, dollars }),
          error: !/^\d{4}-\d{2}-\d{2}$/.test(date)
            ? "Pick a record date."
            : noRecord
              ? `The Treasury publishes no figure for ${date} (${noRecord}), so the market could only settle INVALID: pick a business day.`
              : fixedPoint(dollars, 2) === null
                ? "Write the amount in dollars, at most two decimals."
                : null,
        };
      case "metar":
        return {
          draft: metarTemplate({ icao, cmp: metarCmp, celsius: metarText }),
          error: !/^[A-Z0-9]{4}$/.test(icao.trim().toUpperCase())
            ? "Pick an airport."
            : fixedPoint(metarText, 0) === null
              ? metarUnit === "F"
                ? "Write the temperature in °F, like 54."
                : "Write the temperature in whole °C, like 12 or -3: airport reports give whole degrees."
              : null,
        };
      case "ecb":
        return {
          draft: ecbTemplate({ currency, date: ecbDate, cmp: fxCmp, rate }),
          error: !/^[A-Z]{3}$/.test(currency)
            ? "Pick a currency."
            : noRate
              ? `The ECB publishes no rate for ${ecbDate} (${noRate}), so the market could only settle INVALID: pick a business day.`
              : !rate.trim()
                ? "Write the rate, in units of the currency per euro."
                : fixedPoint(rate, 4) === null || (fixedPoint(rate, 4) ?? 0n) <= 0n
                  ? "Write the rate as a positive number with at most four decimals, like 1.09."
                  : null,
        };
    }
  }, [tpl, sport, league, event, team, multiDay, gamePk, side, station, tempCmp, celsiusText, unit, date, debtCmp, dollars, noRecord, icao, metarCmp, metarText, metarUnit, currency, ecbDate, fxCmp, rate, noRate]);

  // The finder's pick, while the ids it filled in are still the ones in the rule.
  const game =
    pickedGame &&
    ((tpl === "espn" &&
      pickedGame.league.id !== "mlb-stats" &&
      pickedGame.game.id === event.trim() &&
      // Cricket abbreviations are matched exactly as ESPN writes them; the others in upper case.
      pickedGame.team.abbr === (sport === "cricket" ? team.trim() : team.trim().toUpperCase()) &&
      pickedGame.league.sport === sport &&
      pickedGame.league.league === league.trim()) ||
      (tpl === "mlb" && pickedGame.league.id === "mlb-stats" && pickedGame.game.id === gamePk.trim() && pickedGame.team.side === side))
      ? pickedGame
      : null;
  // The finder's league: for cricket, the choice made there (the rule's own competition may not be pinned).
  const espnLeague = sport === "cricket" ? (LEAGUES.find((l) => l.id === cricketChoice) ?? ALL_CRICKET) : (leagueOf(sport, league.trim()) ?? LEAGUES[0]);

  // ESPN's id for the MLB game picked, for the second source.
  const [espnDayA, espnDayB] = game && tpl === "mlb" ? espnDaysOf(game.game.startTs) : [null, null];
  const espnA = useJson(espnDayA ? espnScoreboardUrl(MLB_LEAGUE, espnDayA) : null, parseEspnScoreboard);
  const espnB = useJson(espnDayB ? espnScoreboardUrl(MLB_LEAGUE, espnDayB) : null, parseEspnScoreboard);
  const espnMatch = game && tpl === "mlb" && espnA.data && espnB.data ? matchEspnMlb([...espnA.data, ...espnB.data], game.game) : null;

  const debt = useJson(tpl === "treasury" ? TREASURY_LATEST_URL : null, parseDebt);
  const fx = useJson(tpl === "ecb" && /^[A-Z]{3}$/.test(currency) ? ecbLatestUrl(currency) : null, parseEcbLatest);
  // Default rate: the first round level above the latest one.
  useEffect(() => {
    if (fx.data && !rateSet) setRate(rateLevels(fx.data.rate)[2]);
  }, [fx.data, rateSet]);
  const ecbDays = useMemo(() => upcomingTargetDays(Date.now() / 1000, 30), []);
  // Default amount: the first round tenth of a trillion above the latest figure.
  useEffect(() => {
    if (debt.data && !dollarsSet) setDollars(String(Math.round(debtSteps(debt.data.dollars)[1])));
  }, [debt.data, dollarsSet]);

  const tags =
    raw !== null
      ? []
      : tpl === "espn" || tpl === "mlb"
        ? game
          ? uniqueTags([
              tpl === "mlb" ? "mlb" : game.league.sport === "cricket" ? "cricket" : game.league.tag,
              tagOf(game.team.short),
              tagOf(game.game.teams.find((t) => t !== game.team)?.short ?? ""),
            ])
          : []
        : tpl === "noaa"
          ? uniqueTags(["weather", pickedStation?.id === station.trim().toUpperCase() && pickedStation.city ? tagOf(pickedStation.city.split(",")[0]) : null, "temperature"])
          : tpl === "metar"
            ? uniqueTags(["weather", pickedAirport?.icao === icao.trim().toUpperCase() && pickedAirport.city ? tagOf(pickedAirport.city) : null, "temperature"])
            : tpl === "ecb"
              ? uniqueTags(["fx", "euro", currency.toLowerCase()])
              : uniqueTags(["us-debt", "treasury"]);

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
    onChange({ draft, witnesses: chosen, threshold: k, closeTs: templateClose, quorumStake, tags, error: error ?? noWitness ?? (n === 0 ? "Pick at least one witness." : null) ?? horizonError });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [JSON.stringify(draft), chosen.join(","), k, error, noWitness, horizonError, templateClose, quorumStake, tags.join(",")]);

  const toggle = (w: WitnessView) => {
    const has = chosen.includes(w.address);
    if (!has && n >= MAX_WITNESSES) return;
    setPicked(has ? chosen.filter((a) => a !== w.address) : [...chosen, w.address]);
  };

  const ruleC = fixedPoint(celsiusText, 1);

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
          The game, debt and exchange-rate templates read a final record behind a guard: a page that isn't final yet (a game in progress, a date not yet published) is never evidence either way. The temperature templates count a reading taken before their deadline.
        </p>
      </div>

      <fieldset disabled={raw !== null} className="m-0 grid min-w-0 gap-4 border-0 p-0 disabled:opacity-50">
        {tpl === "espn" && (
          <>
            <GamePicker
              source="espn"
              league={espnLeague}
              onLeague={(l) => {
                setSport(l.sport);
                if (l.sport === "cricket") {
                  setCricketChoice(l.id);
                  // "All cricket matches" has no competition of its own: keep the last one until a match is picked.
                  if (l.league) setLeague(l.league);
                  else if (!/^\d+$/.test(league.trim())) setLeague("");
                } else setLeague(l.league);
              }}
              picked={game ? { id: game.game.id, side: game.team.side } : null}
              onPick={(p) => {
                setPickedGame(p);
                setSport(p.league.sport);
                setLeague(p.league.league);
                setEvent(p.game.id);
                setTeam(p.team.abbr);
                setStart(p.game.startTs);
                setFinalAt(null);
                if (p.game.cricket) setMultiDay(p.game.cricket.multiDay);
              }}
            />
            {game && <GameSummary p={game} />}
            <details className="rounded-md border border-line px-4 py-3">
              <summary className="cursor-pointer text-[14px] text-soft">Enter the ids by hand</summary>
              <div className="mt-3 grid gap-4">
                <div className="grid gap-4 sm:grid-cols-2">
                  <Field id="sport" label="Sport">
                    <select
                      id="sport"
                      className="input"
                      value={sport}
                      onChange={(e) => {
                        setSport(e.target.value);
                        setLeague(SPORTS.find(([s]) => s === e.target.value)?.[1] ?? league);
                        if (e.target.value === "cricket") setCricketChoice(ALL_CRICKET.id);
                      }}
                    >
                      {SPORTS.map(([s, , l]) => (
                        <option key={s} value={s}>
                          {l}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <Field id="league" label={sport === "cricket" ? "Competition id" : "League code"} hint={sport === "cricket" ? "ESPN's number for the competition, like 8044 (Big Bash League)." : undefined}>
                    <input id="league" className="input input--num" value={league} onChange={(e) => setLeague(e.target.value)} spellCheck={false} />
                  </Field>
                </div>
                <div className="grid gap-4 sm:grid-cols-2">
                  <Field id="event" label={sport === "cricket" ? "ESPN match id" : "ESPN event id"} hint="The number in the game's ESPN link (…/gameId/401705123).">
                    <input id="event" className="input input--num" inputMode="numeric" value={event} onChange={(e) => setEvent(e.target.value)} />
                  </Field>
                  <Field id="team" label="YES if this team wins" hint={sport === "cricket" ? "ESPN's abbreviation exactly as ESPN writes it, like IND or SL." : "ESPN's abbreviation, like BOS or LAL."}>
                    <input id="team" className="input input--num" value={team} onChange={(e) => setTeam(sport === "cricket" ? e.target.value : e.target.value.toUpperCase())} spellCheck={false} />
                  </Field>
                </div>
                {sport === "cricket" && (
                  <Field id="match-length" label="Match length" hint="How long the witnesses have to read the result after the start.">
                    <select id="match-length" className="input" value={multiDay ? "multi" : "one"} onChange={(e) => setMultiDay(e.target.value === "multi")}>
                      <option value="one">One day or T20 ({CRICKET_GRACE_SECS.short / 86_400} days to read the result)</option>
                      <option value="multi">Test or other multi-day match ({CRICKET_GRACE_SECS.multiDay / 86_400} days, the most allowed)</option>
                    </select>
                  </Field>
                )}
                <StartField value={start} onChange={setStart} />
              </div>
            </details>
          </>
        )}
        {tpl === "mlb" && (
          <>
            <GamePicker
              source="mlb"
              league={MLB_STATS}
              picked={game ? { id: game.game.id, side: game.team.side } : null}
              onPick={(p) => {
                setPickedGame(p);
                setGamePk(p.game.id);
                setSide(p.team.side);
                setStart(p.game.startTs);
                setFinalAt(null);
              }}
            />
            {game && <GameSummary p={game} />}
            <details className="rounded-md border border-line px-4 py-3">
              <summary className="cursor-pointer text-[14px] text-soft">Enter the gamePk by hand</summary>
              <div className="mt-3 grid gap-4">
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
                <StartField value={start} onChange={setStart} />
              </div>
            </details>
          </>
        )}
        {tpl === "noaa" && (
          <>
            <StationPicker
              station={station}
              onStation={(s) => {
                setStation(s.id);
                setPickedStation(s);
              }}
            />
            <div className="grid items-start gap-4 sm:grid-cols-3">
              <Field id="tcmp" label="YES if it reads">
                <CmpSelect id="tcmp" value={tempCmp} onChange={setTempCmp} />
              </Field>
              <Field
                id="temp"
                label={`Temperature (°${unit})`}
                hint={
                  ruleC !== null
                    ? unit === "F"
                      ? `The rule uses ${(Number(ruleC) / 10).toFixed(1)} °C (${cToF(Number(ruleC) / 10).toFixed(2)} °F): the Weather Service reports °C to a tenth.`
                      : `${cToF(Number(ruleC) / 10).toFixed(1)} °F`
                    : undefined
                }
              >
                {unit === "F" ? (
                  <input id="temp" className="input input--num" inputMode="decimal" value={fahrenheit} onChange={(e) => setFahrenheit(e.target.value)} />
                ) : (
                  <input id="temp" className="input input--num" inputMode="decimal" value={celsius} onChange={(e) => setCelsius(e.target.value)} />
                )}
              </Field>
              <div className="field">
                <span className="field__label" id="unit-label">
                  Unit
                </span>
                <div className="flex gap-1.5" role="group" aria-labelledby="unit-label">
                  {(["F", "C"] as const).map((u) => (
                    <button
                      key={u}
                      type="button"
                      aria-pressed={unit === u}
                      onClick={() => {
                        if (u === unit) return;
                        // Carry the value across, so switching units keeps the same temperature.
                        if (u === "C" && ruleC !== null) setCelsius((Number(ruleC) / 10).toFixed(1));
                        if (u === "F" && ruleC !== null) setFahrenheit(String(Math.round(cToF(Number(ruleC) / 10) * 10) / 10));
                        setUnit(u);
                      }}
                      className="num h-12 flex-1 rounded-md border text-[14px] transition-colors"
                      style={{
                        borderColor: unit === u ? "var(--p-accent)" : "var(--line)",
                        color: unit === u ? "var(--p-accent)" : undefined,
                        background: unit === u ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent",
                      }}
                    >
                      °{u}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </>
        )}
        {tpl === "treasury" && (
          <>
            <div className="rounded-md border border-line p-3 text-[14px]" aria-live="polite">
              <p className="label">Latest published figure</p>
              {debt.data ? (
                <>
                  <p className="num mt-1 text-[15px]">
                    ${debt.data.dollars.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}
                    <span className="ml-2 text-[13px] text-muted">for {dayLong(debt.data.date)}</span>
                  </p>
                  <div className="mt-2 flex flex-wrap items-center gap-1.5" role="group" aria-label="Amounts near the latest figure">
                    {debtSteps(debt.data.dollars).map((v) => {
                      const on = fixedPoint(dollars, 2) === BigInt(Math.round(v)) * 100n;
                      return (
                        <button
                          key={v}
                          type="button"
                          aria-pressed={on}
                          onClick={() => {
                            setDollars(String(Math.round(v)));
                            setDollarsSet(true);
                          }}
                          className="num h-8 rounded-sm border px-2.5 text-[13px] transition-colors"
                          style={{ borderColor: on ? "var(--p-accent)" : "var(--line)", color: on ? "var(--p-accent)" : undefined }}
                        >
                          ${(v / 1e12).toFixed(1)}T
                        </button>
                      );
                    })}
                  </div>
                </>
              ) : (
                <p className="mt-1 text-muted">{debt.loading ? "Loading…" : `Unavailable${debt.error ? ` (${debt.error})` : ""}.`}</p>
              )}
            </div>
            <div className="grid items-start gap-4 sm:grid-cols-3">
              <Field id="rdate" label="Record date" hint={noRecord ? undefined : "A business day. Published on the next one."}>
                <input id="rdate" type="date" className="input input--num" value={date} onChange={(e) => setDate(e.target.value)} aria-invalid={!!noRecord} />
              </Field>
              <Field id="dcmp" label="YES if the debt is">
                <CmpSelect id="dcmp" value={debtCmp} onChange={setDebtCmp} />
              </Field>
              <Field id="dollars" label="Amount (US dollars)" hint={fixedPoint(dollars, 2) !== null ? `$${Number(dollars.replace(/[,_\s]/g, "")).toLocaleString("en-US")}` : undefined}>
                <input
                  id="dollars"
                  className="input input--num"
                  inputMode="decimal"
                  value={dollars}
                  onChange={(e) => {
                    setDollars(e.target.value);
                    setDollarsSet(true);
                  }}
                />
              </Field>
            </div>
          </>
        )}
        {tpl === "metar" && (
          <>
            <AirportPicker
              icao={icao}
              onAirport={(a) => {
                setIcao(a.icao);
                setPickedAirport(a);
              }}
            />
            <div className="grid items-start gap-4 sm:grid-cols-3">
              <Field id="mcmp" label="YES if it reads">
                <CmpSelect id="mcmp" value={metarCmp} onChange={setMetarCmp} />
              </Field>
              <Field
                id="mtemp"
                label={`Temperature (°${metarUnit})`}
                hint={fixedPoint(metarText, 0) !== null ? `The rule uses ${metarText} °C (${Math.round(cToF(Number(metarText)))} °F): airport reports give whole degrees Celsius.` : undefined}
              >
                {metarUnit === "F" ? (
                  <input id="mtemp" className="input input--num" inputMode="decimal" value={metarF} onChange={(e) => setMetarF(e.target.value)} />
                ) : (
                  <input id="mtemp" className="input input--num" inputMode="numeric" value={metarC} onChange={(e) => setMetarC(e.target.value)} />
                )}
              </Field>
              <div className="field">
                <span className="field__label" id="munit-label">
                  Unit
                </span>
                <div className="flex gap-1.5" role="group" aria-labelledby="munit-label">
                  {(["C", "F"] as const).map((u) => (
                    <button
                      key={u}
                      type="button"
                      aria-pressed={metarUnit === u}
                      onClick={() => {
                        if (u === metarUnit) return;
                        // Carry the value across, so switching units keeps the same temperature.
                        if (fixedPoint(metarText, 0) !== null) {
                          if (u === "C") setMetarC(metarText);
                          else setMetarF(String(Math.round(cToF(Number(metarText)))));
                        }
                        setMetarUnit(u);
                      }}
                      className="num h-12 flex-1 rounded-md border text-[14px] transition-colors"
                      style={{
                        borderColor: metarUnit === u ? "var(--p-accent)" : "var(--line)",
                        color: metarUnit === u ? "var(--p-accent)" : undefined,
                        background: metarUnit === u ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent",
                      }}
                    >
                      °{u}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </>
        )}
        {tpl === "ecb" && (
          <>
            <div className="field">
              <span className="field__label" id="cur-label">
                Currency (per 1 euro)
              </span>
              <div className="flex flex-wrap gap-1.5" role="group" aria-labelledby="cur-label">
                {ECB_CURRENCIES.map(([code, , , single]) => (
                  <button
                    key={code}
                    type="button"
                    aria-pressed={currency === code}
                    title={single}
                    onClick={() => {
                      if (code === currency) return;
                      setCurrency(code);
                      setRateSet(false);
                      setRate("");
                    }}
                    className="num h-9 rounded-sm border px-2.5 text-[13px] transition-colors"
                    style={{
                      borderColor: currency === code ? "var(--p-accent)" : "var(--line)",
                      color: currency === code ? "var(--p-accent)" : undefined,
                      background: currency === code ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent",
                    }}
                  >
                    {code}
                  </button>
                ))}
              </div>
            </div>
            <div className="rounded-md border border-line p-3 text-[14px]" aria-live="polite">
              <p className="label">Latest reference rate, {currencyOf(currency)?.[3] ?? currency} per euro</p>
              {fx.data ? (
                <>
                  <p className="num mt-1 text-[15px]">
                    {fx.data.rate}
                    <span className="ml-2 text-[13px] text-muted">for {weekdayDayMonth(fx.data.date)} {fx.data.date.slice(0, 4)}</span>
                  </p>
                  <div className="mt-2 flex flex-wrap items-center gap-1.5" role="group" aria-label="Rates near the latest one">
                    {rateLevels(fx.data.rate).map((v) => {
                      const on = fixedPoint(rate, 4) === fixedPoint(v, 4);
                      return (
                        <button
                          key={v}
                          type="button"
                          aria-pressed={on}
                          onClick={() => {
                            setRate(v);
                            setRateSet(true);
                          }}
                          className="num h-8 rounded-sm border px-2.5 text-[13px] transition-colors"
                          style={{ borderColor: on ? "var(--p-accent)" : "var(--line)", color: on ? "var(--p-accent)" : undefined }}
                        >
                          {fxAmount(currency, fixedPoint(v, 4) ?? 0n)}
                        </button>
                      );
                    })}
                  </div>
                </>
              ) : (
                <p className="mt-1 text-muted">{fx.loading ? "Loading…" : `Unavailable${fx.error ? ` (${fx.error})` : ""}. Type the rate below.`}</p>
              )}
            </div>
            <div className="grid items-start gap-4 sm:grid-cols-3">
              <Field id="edate" label="Day" hint={noRate ? undefined : "Only days the ECB publishes: weekdays except its holidays."}>
                <select id="edate" className="input input--num" value={ecbDate} onChange={(e) => setEcbDate(e.target.value)} aria-invalid={!!noRate}>
                  {(ecbDays.includes(ecbDate) ? ecbDays : [ecbDate, ...ecbDays]).map((d) => (
                    <option key={d} value={d}>
                      {weekdayDayMonth(d) ?? d} {d.slice(0, 4)}
                    </option>
                  ))}
                </select>
              </Field>
              <Field id="fxcmp" label="YES if the euro is worth">
                <select id="fxcmp" className="input" value={fxCmp} onChange={(e) => setFxCmp(e.target.value as CmpName)}>
                  {NUM_CMPS.map((c) => (
                    <option key={c} value={c}>
                      {FX_CMP_WORDS[c]}
                    </option>
                  ))}
                </select>
              </Field>
              <Field id="rate" label={`Rate (${currency} per euro)`} hint={fixedPoint(rate, 4) !== null && rate.trim() ? fxAmount(currency, fixedPoint(rate, 4)!) : undefined}>
                <input
                  id="rate"
                  className="input input--num"
                  inputMode="decimal"
                  value={rate}
                  onChange={(e) => {
                    setRate(e.target.value);
                    setRateSet(true);
                  }}
                />
              </Field>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <Field id="eclose" label={`Trading closes (${times.label})`} hint="16:00 in Frankfurt, around when the ECB publishes the day's rate.">
                <input id="eclose" className="input input--num" value={Number.isFinite(ecbClose) ? shown(ecbClose, times.zone) : ""} title={Number.isFinite(ecbClose) ? times.title(ecbClose) : undefined} readOnly />
              </Field>
              <Field id="efinal" label={`Readings count from (${times.label})`} hint="The same moment: a reading before the rate is out never counts.">
                <input id="efinal" className="input input--num" value={Number.isFinite(ecbClose) ? shown(ecbClose, times.zone) : ""} title={Number.isFinite(ecbClose) ? times.title(ecbClose) : undefined} readOnly />
              </Field>
            </div>
          </>
        )}
        {((isGame && (game || event.trim() || gamePk.trim())) || tpl === "treasury") && (
          <div className="grid gap-4 sm:grid-cols-2">
            {isGame ? (
              <Field id="close-at" label={`Trading closes (${times.label})`} hint="At the scheduled start, before anyone can know the result.">
                <input id="close-at" className="input input--num" value={Number.isFinite(startTs) ? shown(startTs, times.zone) : ""} title={Number.isFinite(startTs) ? times.title(startTs) : undefined} readOnly />
              </Field>
            ) : (
              <Field id="tclose" label={`Trading closes (${times.label})`} hint="The end of the record date, before the figure is published.">
                <input id="tclose" className="input input--num" value={templateClose ? shown(templateClose, times.zone) : ""} title={templateClose ? times.title(templateClose) : undefined} readOnly />
              </Field>
            )}
            <Field
              id="final"
              label={`Earliest final result (${times.label})`}
              hint={
                isGame && tpl === "espn" && sport === "cricket"
                  ? "The scheduled start. ESPN marks a match finished only once it is over, and readings fetched before this never count."
                  : isGame
                    ? "Start plus a typical game. Readings fetched before this never count, so a page can't settle early."
                    : "Readings fetched before this never count."
              }
            >
              <ZonedInput id="final" ts={finalAt ?? defaultFinal} onChange={(ts) => setFinalAt(Number.isFinite(ts) ? ts : null)} />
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
        espnMatch={espnMatch}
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

/** The scheduled start, for ids typed by hand (the finder fills it in). */
function StartField({ value, onChange }: { value: number; onChange: (ts: number) => void }) {
  const times = useTimes();
  return (
    <Field id="start" label={`Scheduled start (${times.label})`} hint="Trading closes here, before anyone can know the result.">
      <ZonedInput id="start" ts={value} onChange={onChange} />
    </Field>
  );
}

/** What the picked game and team mean for the market, in one card. */
function GameSummary({ p }: { p: PickedGame }) {
  const [away, home] = p.game.teams;
  const sport = p.league.sport;
  const c = p.game.cricket;
  const tie =
    sport === "soccer" ? " A draw counts as NO." : sport === "cricket" ? " A tie, draw or no result counts as NO, and so does a postponed or abandoned match." : sport === "football" ? " A tie counts as NO." : "";
  const read = c ? ` The witnesses have ${c.multiDay ? CRICKET_GRACE_SECS.multiDay / 86_400 : CRICKET_GRACE_SECS.short / 86_400} days from the start to read the result.` : "";
  return (
    <div className="rounded-md border p-3" style={{ borderColor: "var(--p-accent)" }} aria-live="polite">
      <p className="text-[16px]">
        YES if {theFor(sport)}
        <span style={{ color: "var(--p-accent)" }}>{p.team.name}</span> win
      </p>
      <p className="mt-1 text-[14px] text-soft">
        {away.name} {c ? "v" : "at"} {home.name} · <When ts={p.game.startTs} weekday className="num" />
        {p.game.kind ? ` · ${p.game.kind}` : ""}
        {c ? ` · ${[c.leagueName, c.classCard].filter(Boolean).join(", ")}` : ""}
      </p>
      <p className="mt-1 text-[13px] text-muted">
        Trading closes when the {c ? "match" : "game"} starts.{tie}
        {read}
      </p>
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
  espnMatch,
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
  /** ESPN's event id for the MLB game picked, when the finder found one. */
  espnMatch: string | null;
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
                onExtra((xs) => [...xs, { id, kind: "espn_mlb", event: espnMatch ?? "" }]);
              }}>
              <Plus size={15} aria-hidden /> {espnMatch ? `Add ESPN for this game (found ${espnMatch})` : "Add ESPN for this game"}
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
