/**
 * Data for the create form's pickers: games from ESPN's scoreboard (cricket
 * matches from ESPN's day-by-day score panel) and MLB's schedule, weather stations and readings from the National Weather Service,
 * and the latest debt figure from the US Treasury. All four allow requests
 * from any site (Access-Control-Allow-Origin: *), so the browser asks them
 * directly. The pickers only fill in the template's fields: the rule a
 * market is created with is built exactly as before (lib/webproof.ts).
 */
import { STATIONS } from "./stations";

// ---------------------------------------------------------------- fetching

const cache = new Map<string, { at: number; data: Promise<unknown> }>();
const CACHE_MS = 5 * 60_000;

/** GET a JSON document, shared by every picker for five minutes; a failed request is forgotten so it can be tried again. */
export function getJson<T = unknown>(url: string): Promise<T> {
  const hit = cache.get(url);
  if (hit && Date.now() - hit.at < CACHE_MS) return hit.data as Promise<T>;
  const data = fetch(url, { headers: { accept: "application/json, application/geo+json" } }).then(async (r) => {
    if (!r.ok) throw new Error(`${new URL(url).host} answered ${r.status}`);
    return r.json();
  });
  data.catch(() => cache.delete(url));
  cache.set(url, { at: Date.now(), data });
  return data as Promise<T>;
}

// ---------------------------------------------------------------- games

export type GameState = "pre" | "in" | "post";

export interface GameTeam {
  side: "home" | "away";
  /** ESPN's abbreviation (what the ESPN template matches), or MLB's. */
  abbr: string;
  name: string;
  short: string;
  logo: string | null;
  /** Hex colour without #, when the source gives one. */
  color: string | null;
}

export interface Game {
  /** ESPN event id or MLB gamePk. */
  id: string;
  startTs: number;
  state: GameState;
  /** The source's own status line ("12/7 - 7:00 PM EST", "Final", "Scheduled"). */
  status: string;
  /** Away first, then home. */
  teams: [GameTeam, GameTeam];
  /** MLB only: spring training, regular season, postseason. */
  kind?: string;
  /** Cricket only: the competition and the match's class. */
  cricket?: CricketInfo;
}

export interface CricketInfo {
  /** ESPN's numeric competition id (what the cricket template's URL names). */
  leagueId: string;
  /** "Big Bash League", "Sri Lanka tour of India 2026/27". */
  leagueName: string;
  /** ESPN's class: "Test", "ODI", "T20I", "Twenty20", "First-class". */
  classCard: string;
  /** A Test or other multi-day match (ESPN's eventType "Test"). */
  multiDay: boolean;
  /** A senior international (Test, ODI, T20I; men's or women's). */
  international: boolean;
  /** Under-19 and other youth matches. */
  youth: boolean;
}

export type Region = "North America" | "Europe" | "Latin America" | "Asia & Oceania" | "Cricket";
/** The league list's groups, in order. */
export const REGIONS: Region[] = ["North America", "Europe", "Latin America", "Asia & Oceania", "Cricket"];

export interface League {
  id: string;
  name: string;
  sport: "basketball" | "football" | "hockey" | "baseball" | "soccer" | "cricket";
  /** ESPN's league code in its URLs (cricket: the numeric competition id; "" for every cricket match of the day). */
  league: string;
  /** ESPN's division filter, so college scoreboards list every top-division game rather than the ranked few. */
  groups?: string;
  tag: string;
  region: Region;
}

/**
 * Leagues ESPN covers, grouped by region in the order the picker lists them.
 * Every soccer code was checked against ESPN's live scoreboard (Dec 2026).
 */
export const LEAGUES: League[] = [
  { id: "nba", name: "NBA", sport: "basketball", league: "nba", tag: "nba", region: "North America" },
  { id: "nfl", name: "NFL", sport: "football", league: "nfl", tag: "nfl", region: "North America" },
  { id: "nhl", name: "NHL", sport: "hockey", league: "nhl", tag: "nhl", region: "North America" },
  { id: "mlb", name: "MLB", sport: "baseball", league: "mlb", tag: "mlb", region: "North America" },
  { id: "wnba", name: "WNBA", sport: "basketball", league: "wnba", tag: "wnba", region: "North America" },
  { id: "ncaaf", name: "College football", sport: "football", league: "college-football", groups: "80", tag: "college-football", region: "North America" },
  { id: "ncaam", name: "Men's college basketball", sport: "basketball", league: "mens-college-basketball", groups: "50", tag: "college-basketball", region: "North America" },
  { id: "ncaaw", name: "Women's college basketball", sport: "basketball", league: "womens-college-basketball", groups: "50", tag: "college-basketball", region: "North America" },
  { id: "mls", name: "MLS", sport: "soccer", league: "usa.1", tag: "mls", region: "North America" },
  { id: "epl", name: "Premier League", sport: "soccer", league: "eng.1", tag: "premier-league", region: "Europe" },
  { id: "laliga", name: "La Liga", sport: "soccer", league: "esp.1", tag: "la-liga", region: "Europe" },
  { id: "bundesliga", name: "Bundesliga", sport: "soccer", league: "ger.1", tag: "bundesliga", region: "Europe" },
  { id: "seriea", name: "Serie A", sport: "soccer", league: "ita.1", tag: "serie-a", region: "Europe" },
  { id: "ligue1", name: "Ligue 1", sport: "soccer", league: "fra.1", tag: "ligue-1", region: "Europe" },
  { id: "ucl", name: "Champions League", sport: "soccer", league: "uefa.champions", tag: "champions-league", region: "Europe" },
  { id: "uel", name: "Europa League", sport: "soccer", league: "uefa.europa", tag: "europa-league", region: "Europe" },
  { id: "uecl", name: "Conference League", sport: "soccer", league: "uefa.europa.conf", tag: "conference-league", region: "Europe" },
  { id: "eredivisie", name: "Eredivisie", sport: "soccer", league: "ned.1", tag: "eredivisie", region: "Europe" },
  { id: "primeira", name: "Primeira Liga", sport: "soccer", league: "por.1", tag: "primeira-liga", region: "Europe" },
  { id: "spfl", name: "Scottish Premiership", sport: "soccer", league: "sco.1", tag: "scottish-premiership", region: "Europe" },
  { id: "superlig", name: "Süper Lig", sport: "soccer", league: "tur.1", tag: "super-lig", region: "Europe" },
  { id: "facup", name: "FA Cup", sport: "soccer", league: "eng.fa", tag: "fa-cup", region: "Europe" },
  { id: "copadelrey", name: "Copa del Rey", sport: "soccer", league: "esp.copa_del_rey", tag: "copa-del-rey", region: "Europe" },
  { id: "ligamx", name: "Liga MX", sport: "soccer", league: "mex.1", tag: "liga-mx", region: "Latin America" },
  { id: "libertadores", name: "Copa Libertadores", sport: "soccer", league: "conmebol.libertadores", tag: "copa-libertadores", region: "Latin America" },
  { id: "saudi", name: "Saudi Pro League", sport: "soccer", league: "ksa.1", tag: "saudi-pro-league", region: "Asia & Oceania" },
  { id: "aleague", name: "A-League Men", sport: "soccer", league: "aus.1", tag: "a-league", region: "Asia & Oceania" },
  // Cricket: competitions come and go, so the finder lists each day's matches from
  // ESPN's score panel; these well-known ones are pinned first (ESPN's ids).
  { id: "cricket", name: "All cricket matches", sport: "cricket", league: "", tag: "cricket", region: "Cricket" },
  { id: "bbl", name: "Big Bash League", sport: "cricket", league: "8044", tag: "big-bash", region: "Cricket" },
  { id: "ilt20", name: "ILT20", sport: "cricket", league: "20921", tag: "ilt20", region: "Cricket" },
  { id: "ind-sl", name: "India v Sri Lanka", sport: "cricket", league: "24286", tag: "india", region: "Cricket" },
  { id: "aus-nz", name: "Australia v New Zealand", sport: "cricket", league: "24270", tag: "australia", region: "Cricket" },
  { id: "sa-eng", name: "South Africa v England", sport: "cricket", league: "24198", tag: "south-africa", region: "Cricket" },
  { id: "sa-ban", name: "South Africa v Bangladesh", sport: "cricket", league: "24484", tag: "south-africa", region: "Cricket" },
  { id: "sa20", name: "SA20", sport: "cricket", league: "21275", tag: "sa20", region: "Cricket" },
  { id: "supersmash", name: "Super Smash", sport: "cricket", league: "8654", tag: "super-smash", region: "Cricket" },
];

/** The pinned cricket competitions, in the order the finder lists them first. */
export const PINNED_CRICKET: League[] = LEAGUES.filter((l) => l.sport === "cricket" && l.league);
export const ALL_CRICKET: League = LEAGUES.find((l) => l.id === "cricket")!;

export function leagueOf(sport: string, league: string): League | undefined {
  return LEAGUES.find((l) => l.sport === sport && l.league === league);
}

/** Soccer clubs and cricket sides go without "the" ("Arsenal", "India"); US teams take it ("the Boston Celtics"). */
export const theFor = (sport: string) => (sport === "soccer" || sport === "cricket" ? "" : "the ");

/** ESPN's scoreboard for one day (ESPN no longer answers date ranges). */
export function espnScoreboardUrl(l: Pick<League, "sport" | "league" | "groups">, day: string): string {
  return `https://site.api.espn.com/apis/site/v2/sports/${l.sport}/${l.league}/scoreboard?dates=${day.replace(/-/g, "")}&limit=300${l.groups ? `&groups=${l.groups}` : ""}`;
}

type Json = Record<string, unknown>;
const obj = (v: unknown): Json => (v && typeof v === "object" ? (v as Json) : {});
const str = (v: unknown): string => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

/** ESPN dates look like 2026-12-08T00:00Z. */
const tsOf = (iso: string) => {
  const t = Date.parse(iso);
  return Number.isFinite(t) ? Math.floor(t / 1000) : NaN;
};

/** Games on an ESPN scoreboard; events without two teams are skipped. */
export function parseEspnScoreboard(json: unknown): Game[] {
  const out: Game[] = [];
  for (const e of arr(obj(json).events)) {
    const ev = obj(e);
    const comp = obj(arr(ev.competitions)[0]);
    const teams = arr(comp.competitors).map((c): GameTeam | null => {
      const x = obj(c);
      const t = obj(x.team);
      const side = x.homeAway === "home" ? "home" : x.homeAway === "away" ? "away" : null;
      if (!side || !str(t.abbreviation)) return null;
      return {
        side,
        abbr: str(t.abbreviation),
        name: str(t.displayName) || str(t.name),
        short: str(t.shortDisplayName) || str(t.name) || str(t.abbreviation),
        logo: str(t.logo) || null,
        color: /^[0-9a-fA-F]{6}$/.test(str(t.color)) ? str(t.color) : null,
      };
    });
    const away = teams.find((t) => t?.side === "away");
    const home = teams.find((t) => t?.side === "home");
    const type = obj(obj(ev.status).type);
    const state = type.state === "in" || type.state === "post" ? type.state : "pre";
    const startTs = tsOf(str(comp.date) || str(ev.date));
    if (!away || !home || !str(ev.id) || !Number.isFinite(startTs)) continue;
    out.push({ id: str(ev.id), startTs, state, status: str(type.shortDetail), teams: [away, home] });
  }
  return out.sort((a, b) => a.startTs - b.startTs);
}

/**
 * Whether the ESPN template can name this team: it matches the abbreviation
 * exactly as typed in upper case, so it must already be upper case and differ
 * from the opponent's.
 */
export function espnPickable(g: Game, t: GameTeam): boolean {
  const other = g.teams.find((x) => x !== t);
  return t.abbr === t.abbr.toUpperCase() && /^[A-Z0-9&.'-]{1,12}$/.test(t.abbr) && other?.abbr !== t.abbr;
}

// ---------------------------------------------------------------- cricket

/** ESPN's cricket score panel for one day: every competition's matches (it allows any origin). */
export function cricketScorepanelUrl(day: string): string {
  return `https://site.web.api.espn.com/apis/site/v2/sports/cricket/scorepanel?dates=${day.replace(/-/g, "")}`;
}

/** ESPN's international class ids for senior Tests, ODIs and T20Is (men's 1–3, women's 8–10). */
const SENIOR_INTERNATIONAL = new Set(["1", "2", "3", "8", "9", "10"]);
const YOUTH = /under[- ]?19|\bu-?19\b|youth/i;

/** Matches on ESPN's cricket score panel; events without two named sides are skipped. */
export function parseCricketScorepanel(json: unknown): Game[] {
  const out: Game[] = [];
  for (const sc of arr(obj(json).scores)) {
    const lg = obj(arr(obj(sc).leagues)[0]);
    const leagueId = str(lg.id);
    const leagueName = str(lg.name) || str(lg.abbreviation);
    if (!/^\d+$/.test(leagueId)) continue;
    for (const e of arr(obj(sc).events)) {
      const ev = obj(e);
      const comp = obj(arr(ev.competitions)[0]);
      const cls = obj(comp.class);
      const teams = arr(comp.competitors).map((c): GameTeam | null => {
        const x = obj(c);
        const t = obj(x.team);
        const side = x.homeAway === "home" ? "home" : x.homeAway === "away" ? "away" : null;
        if (!side || !str(t.abbreviation) || !str(t.displayName)) return null;
        const logo = str(t.logo) || str(obj(arr(t.logos)[0]).href);
        return {
          side,
          abbr: str(t.abbreviation),
          name: str(t.displayName),
          // ESPN's short name for a cricket side is often its abbreviation ("AUCK"): use the full name.
          short: str(t.displayName),
          logo: logo.startsWith("https://") ? logo : null,
          color: /^#?[0-9a-fA-F]{6}$/.test(str(t.color)) ? str(t.color).replace(/^#/, "") : null,
        };
      });
      const away = teams.find((t) => t?.side === "away");
      const home = teams.find((t) => t?.side === "home");
      const type = obj(obj(ev.status).type);
      const state = type.state === "in" || type.state === "post" ? type.state : "pre";
      const startTs = tsOf(str(comp.date) || str(ev.date));
      if (!away || !home || !/^\d+$/.test(str(ev.id)) || !Number.isFinite(startTs)) continue;
      const classCard = str(cls.generalClassCard) || str(cls.name);
      out.push({
        id: str(ev.id),
        startTs,
        state,
        status: str(type.description) || str(type.shortDetail),
        teams: [away, home],
        cricket: {
          leagueId,
          leagueName,
          classCard,
          multiDay: str(cls.eventType) === "Test" || /test|first-class/i.test(classCard),
          international: SENIOR_INTERNATIONAL.has(str(cls.internationalClassId)),
          youth: YOUTH.test(`${classCard} ${leagueName} ${str(ev.name)}`),
        },
      });
    }
  }
  return out;
}

/** Where a competition sits in the pinned list (Infinity when it isn't pinned). */
export function cricketPin(leagueId: string): number {
  const i = PINNED_CRICKET.findIndex((l) => l.league === leagueId);
  return i < 0 ? Infinity : i;
}

/** Shown before "Show all": pinned competitions and senior internationals, never youth matches. */
export function cricketShownByDefault(g: Game): boolean {
  const c = g.cricket;
  if (!c || c.youth) return false;
  return cricketPin(c.leagueId) < Infinity || c.international;
}

/** Pinned competitions first (in pin order), then by start. */
export function sortCricket(games: Game[]): Game[] {
  return [...games].sort((a, b) => cricketPin(a.cricket?.leagueId ?? "") - cricketPin(b.cricket?.leagueId ?? "") || a.startTs - b.startTs || a.id.localeCompare(b.id));
}

/**
 * Whether the cricket template can name this side: ESPN's abbreviation, matched
 * exactly as ESPN writes it (some are mixed case, like "Mali"), must differ
 * from the opponent's, and a side still to be decided ("TBA") can't be backed.
 */
export function cricketPickable(g: Game, t: GameTeam): boolean {
  const other = g.teams.find((x) => x !== t);
  const tbd = (x: GameTeam | undefined) => !x || /^(tba|tbc|tbd)$/i.test(x.abbr) || /^(tba|tbc|tbd)$/i.test(x.name);
  return /^[A-Za-z0-9&.'-]{1,16}$/.test(t.abbr) && !tbd(t) && !tbd(other) && other!.abbr.toLowerCase() !== t.abbr.toLowerCase();
}

/** The League a picked match belongs to: its pinned entry, or one made from the score panel. */
export function cricketLeagueOf(g: Game): League {
  const c = g.cricket;
  const pinned = c ? PINNED_CRICKET.find((l) => l.league === c.leagueId) : undefined;
  if (pinned) return pinned;
  return { id: `cricket-${c?.leagueId ?? ""}`, name: c?.leagueName ?? "Cricket", sport: "cricket", league: c?.leagueId ?? "", tag: "cricket", region: "Cricket" };
}

/** MLB's schedule for one day, with team names and abbreviations. */
export function mlbScheduleUrl(day: string): string {
  return `https://statsapi.mlb.com/api/v1/schedule?sportId=1&date=${day}&hydrate=team`;
}

/** Only the dates that have games, from `day` for about five months: how the picker finds the next game in the off-season. */
export function mlbDatesUrl(day: string): string {
  const d = new Date(`${day}T12:00:00Z`);
  const end = new Date(d.getTime() + 160 * 86_400_000).toISOString().slice(0, 10);
  return `https://statsapi.mlb.com/api/v1/schedule?sportId=1&startDate=${day}&endDate=${end}&fields=dates,date,totalGames`;
}

export function parseMlbFirstDate(json: unknown): string | null {
  const d = str(obj(arr(obj(json).dates)[0]).date);
  return /^\d{4}-\d{2}-\d{2}$/.test(d) ? d : null;
}

const MLB_KINDS: Record<string, string> = { S: "Spring training", E: "Exhibition", R: "Regular season", F: "Wild card", D: "Division series", L: "League championship", W: "World Series", A: "All-Star game" };

export function parseMlbSchedule(json: unknown): Game[] {
  const out: Game[] = [];
  for (const d of arr(obj(json).dates)) {
    for (const g of arr(obj(d).games)) {
      const x = obj(g);
      const st = obj(x.status);
      const side = (s: "home" | "away"): GameTeam | null => {
        const t = obj(obj(obj(x.teams)[s]).team);
        const id = str(t.id);
        if (!str(t.name)) return null;
        return {
          side: s,
          abbr: str(t.abbreviation) || str(t.teamName) || str(t.name),
          name: str(t.name),
          short: str(t.teamName) || str(t.name),
          logo: /^\d+$/.test(id) ? `https://www.mlbstatic.com/team-logos/${id}.svg` : null,
          color: null,
        };
      };
      const away = side("away");
      const home = side("home");
      const startTs = tsOf(str(x.gameDate));
      const abstract = str(st.abstractGameState);
      if (!away || !home || !/^\d+$/.test(str(x.gamePk)) || !Number.isFinite(startTs)) continue;
      out.push({
        id: str(x.gamePk),
        startTs,
        state: abstract === "Final" ? "post" : abstract === "Live" ? "in" : "pre",
        status: str(st.detailedState),
        teams: [away, home],
        kind: MLB_KINDS[str(x.gameType)],
      });
    }
  }
  return out.sort((a, b) => a.startTs - b.startTs);
}

const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");

/**
 * ESPN's event for an MLB game: the same two teams on the same sides, the
 * nearest start within 18 hours (ESPN sometimes lists a placeholder time).
 * Null when nothing matches, or when two ESPN games match equally well.
 */
export function matchEspnMlb(espn: Game[], g: Game): string | null {
  const same = espn.filter((e) => e.teams.every((t, i) => norm(t.name) === norm(g.teams[i].name)) && Math.abs(e.startTs - g.startTs) <= 18 * 3600);
  if (!same.length) return null;
  const dist = (e: Game) => Math.abs(e.startTs - g.startTs);
  same.sort((a, b) => dist(a) - dist(b));
  return same.length > 1 && dist(same[0]) === dist(same[1]) ? null : same[0].id;
}

// ---------------------------------------------------------------- weather

export interface Station {
  id: string;
  /** City, as the picker lists it (empty for stations looked up live). */
  city: string;
  name: string;
  lat: number;
  lon: number;
}

export const CURATED_STATIONS: Station[] = STATIONS.map(([id, city, name, lat, lon]) => ({ id, city, name, lat, lon }));

/** Curated stations whose code, city or name contains every word typed. */
export function searchStations(q: string, list: Station[] = CURATED_STATIONS): Station[] {
  // Punctuation is ignored, so "ohare" finds O'Hare and "dallas fort worth" finds Dallas/Fort Worth.
  const clean = (t: string) => t.toLowerCase().replace(/['’.]/g, "").replace(/[^a-z0-9]+/g, " ");
  const words = clean(q).split(" ").filter(Boolean);
  if (!words.length) return list;
  return list.filter((s) => {
    const hay = clean(`${s.id} ${s.city} ${s.name}`);
    return words.every((w) => hay.includes(w));
  });
}

export const nwsStationUrl = (id: string) => `https://api.weather.gov/stations/${encodeURIComponent(id.toUpperCase())}`;
export const nwsLatestUrl = (id: string) => `${nwsStationUrl(id)}/observations/latest`;
export const nwsPointUrl = (lat: number, lon: number) => `https://api.weather.gov/points/${lat.toFixed(4)},${lon.toFixed(4)}`;

/** One station record (api.weather.gov/stations/{id}). */
export function parseNwsStation(json: unknown): Station | null {
  const f = obj(json);
  const p = obj(f.properties);
  const c = arr(obj(f.geometry).coordinates);
  const id = str(p.stationIdentifier);
  if (!id || typeof c[0] !== "number" || typeof c[1] !== "number") return null;
  return { id, city: "", name: str(p.name), lat: c[1], lon: c[0] };
}

/** A station list (a point's observationStations), nearest first as the Weather Service sends it. */
export function parseNwsStations(json: unknown): Station[] {
  return arr(obj(json).features)
    .map(parseNwsStation)
    .filter((s): s is Station => !!s);
}

export interface Reading {
  celsius: number | null;
  ts: number;
}

export function parseLatest(json: unknown): Reading | null {
  const p = obj(obj(json).properties);
  const ts = tsOf(str(p.timestamp));
  if (!Number.isFinite(ts)) return null;
  const v = obj(p.temperature).value;
  return { celsius: typeof v === "number" ? v : null, ts };
}

export function parsePoint(json: unknown): { forecast: string | null; stations: string | null } {
  const p = obj(obj(json).properties);
  const ok = (u: string) => (u.startsWith("https://api.weather.gov/") ? u : null);
  return { forecast: ok(str(p.forecast)), stations: ok(str(p.observationStations)) };
}

/** The next daytime forecast period's high, in °F as the Weather Service gives it. */
export function parseForecastHigh(json: unknown): { name: string; fahrenheit: number; text: string } | null {
  for (const x of arr(obj(obj(json).properties).periods)) {
    const p = obj(x);
    if (p.isDaytime === true && typeof p.temperature === "number") {
      const f = p.temperatureUnit === "C" ? p.temperature * 1.8 + 32 : p.temperature;
      return { name: str(p.name), fahrenheit: f, text: str(p.shortForecast) };
    }
  }
  return null;
}

export const cToF = (c: number) => c * 1.8 + 32;

/** °F typed → °C to one decimal (the template's precision), as text; null if not a number. */
export function fahrenheitToCelsiusText(text: string): string | null {
  const t = text.trim();
  if (!/^-?\d+(\.\d+)?$/.test(t)) return null;
  const c = Math.round(((Number(t) - 32) / 1.8) * 10) / 10;
  return (Object.is(c, -0) ? 0 : c).toFixed(1);
}

// ---------------------------------------------------------------- treasury

export const TREASURY_LATEST_URL = "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?sort=-record_date&page%5Bsize%5D=1";

export function parseDebt(json: unknown): { date: string; dollars: number } | null {
  const row = obj(arr(obj(json).data)[0]);
  const date = str(row.record_date);
  const dollars = Number(str(row.tot_pub_debt_out_amt));
  return /^\d{4}-\d{2}-\d{2}$/.test(date) && Number.isFinite(dollars) ? { date, dollars } : null;
}

/** Round thresholds near the latest figure: the tenth of a trillion below it and the next three above. */
/**
 * Price levels to offer around a token's live price: six round numbers, three at
 * or below it and three above, a step apart of about 2% of the price, rounded to
 * 1, 2 or 5 times a power of ten ($70.82 → 68…73; $59,379 → 57,000…62,000). As
 * decimal text, so they go into the form as typed. Empty without a positive price.
 */
export function priceSteps(price: number): string[] {
  if (!Number.isFinite(price) || price <= 0) return [];
  const target = price * 0.02;
  const pow = 10 ** Math.floor(Math.log10(target));
  const step = [5, 2, 1].map((x) => x * pow).find((x) => x <= target) ?? pow;
  const digits = Math.max(0, -Math.floor(Math.log10(step)));
  const base = Math.floor(price / step);
  return [-2, -1, 0, 1, 2, 3]
    .map((i) => (base + i) * step)
    .filter((v) => v > 0)
    .map((v) => v.toFixed(digits));
}

export function debtSteps(dollars: number): number[] {
  const step = 1e11;
  const base = Math.floor(dollars / step);
  return [0, 1, 2, 3].map((i) => (base + i) * step);
}

const ymd = (y: number, m: number, d: number) => `${y}-${String(m).padStart(2, "0")}-${String(d).padStart(2, "0")}`;

/** The n-th (1-based; -1 = last) given weekday (0 = Sunday) of a month, as a day of the month. */
function nthWeekday(y: number, m: number, weekday: number, n: number): number {
  if (n > 0) {
    const first = new Date(Date.UTC(y, m - 1, 1)).getUTCDay();
    return 1 + ((weekday - first + 7) % 7) + (n - 1) * 7;
  }
  const lastDay = new Date(Date.UTC(y, m, 0)).getUTCDate();
  const last = new Date(Date.UTC(y, m - 1, lastDay)).getUTCDay();
  return lastDay - ((last - weekday + 7) % 7);
}

/** A fixed-date holiday's observed day: Saturday moves to Friday, Sunday to Monday. */
function observed(y: number, m: number, d: number): string {
  const t = new Date(Date.UTC(y, m - 1, d));
  const w = t.getUTCDay();
  if (w === 6) t.setUTCDate(d - 1);
  if (w === 0) t.setUTCDate(d + 1);
  return t.toISOString().slice(0, 10);
}

/** US federal holidays (observed dates) of a year, name by date. */
export function federalHolidays(y: number): Map<string, string> {
  return new Map([
    [observed(y, 1, 1), "New Year's Day"],
    [ymd(y, 1, nthWeekday(y, 1, 1, 3)), "Martin Luther King Jr. Day"],
    [ymd(y, 2, nthWeekday(y, 2, 1, 3)), "Washington's Birthday"],
    [ymd(y, 5, nthWeekday(y, 5, 1, -1)), "Memorial Day"],
    [observed(y, 6, 19), "Juneteenth"],
    [observed(y, 7, 4), "Independence Day"],
    [ymd(y, 9, nthWeekday(y, 9, 1, 1)), "Labor Day"],
    [ymd(y, 10, nthWeekday(y, 10, 1, 2)), "Columbus Day"],
    [observed(y, 11, 11), "Veterans Day"],
    [ymd(y, 11, nthWeekday(y, 11, 4, 4)), "Thanksgiving Day"],
    [observed(y, 12, 25), "Christmas Day"],
    // New Year's Day on a Saturday is observed on the Friday before, in the old year.
    [observed(y + 1, 1, 1), "New Year's Day"],
  ]);
}

/** Why the Treasury publishes no figure for this record date (a weekend or federal holiday), or null for a business day. */
export function noRecordReason(date: string): string | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  if (!m) return null;
  const w = new Date(`${date}T12:00:00Z`).getUTCDay();
  if (w === 0 || w === 6) return w === 0 ? "a Sunday" : "a Saturday";
  const h = federalHolidays(Number(m[1])).get(date);
  return h ? `${h}, a federal holiday` : null;
}

/** The first business day strictly after `date` (YYYY-MM-DD). */
export function nextBusinessDay(date: string): string {
  let t = new Date(`${date}T12:00:00Z`);
  do t = new Date(t.getTime() + 86_400_000);
  while (noRecordReason(t.toISOString().slice(0, 10)));
  return t.toISOString().slice(0, 10);
}

// ---------------------------------------------------------------- tags

/** A display name as a tag: lower case, letters and digits, words joined by hyphens, at most 24 characters. */
export function tagOf(text: string): string | null {
  const t = text
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/&/g, "and")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  if (!t) return null;
  if (t.length <= 24) return t;
  const cut = t.slice(0, 24).replace(/-[^-]*$/, "");
  return cut || null;
}

/** Up to `max` distinct tags, in order. */
export function uniqueTags(list: Array<string | null | undefined>, max = 3): string[] {
  const out: string[] = [];
  for (const t of list) if (t && !out.includes(t) && out.length < max) out.push(t);
  return out;
}
