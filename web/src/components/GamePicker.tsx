/**
 * Find a game and pick the team YES backs: a league, a day, then a team on
 * one of that day's games, from ESPN's scoreboard or MLB's schedule. Picking
 * fills in the template's ids and the scheduled start; nobody needs to know
 * an event id or a team abbreviation.
 */
import { MagnifyingGlass } from "@phosphor-icons/react";
import { useMemo, useState } from "react";
import {
  dayKey,
  espnPickable,
  espnScoreboardUrl,
  Game,
  GameTeam,
  League,
  LEAGUES,
  mlbDatesUrl,
  mlbScheduleUrl,
  nextDays,
  parseEspnScoreboard,
  parseMlbFirstDate,
  parseMlbSchedule,
} from "../lib/pickers";
import { useJson } from "../lib/usejson";

/** A game must start at least this far ahead: trading closes at the start, and has to run a little first. */
export const MIN_LEAD_SECS = 10 * 60;

export interface PickedGame {
  game: Game;
  team: GameTeam;
  league: League;
}

const dayLabel = (day: string, today: string) => {
  const d = new Date(`${day}T12:00:00`);
  if (day === today) return "Today";
  return `${d.toLocaleDateString(undefined, { weekday: "short" })} ${d.getDate()}`;
};

export const gameTime = (ts: number) =>
  new Date(ts * 1000).toLocaleString(undefined, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

export function GamePicker({
  source,
  league,
  onLeague,
  picked,
  onPick,
}: {
  source: "espn" | "mlb";
  league: League;
  onLeague?: (l: League) => void;
  /** The game and team picked, matched by id and side. */
  picked: { id: string; side: "home" | "away" } | null;
  onPick: (p: PickedGame) => void;
}) {
  const now = Date.now() / 1000;
  const today = dayKey(new Date());
  const days = useMemo(() => nextDays(new Date(), 7), [today]);
  const [day, setDay] = useState(today);
  const [query, setQuery] = useState("");

  const url = source === "mlb" ? mlbScheduleUrl(day) : espnScoreboardUrl(league, day);
  const games = useJson(url, source === "mlb" ? parseMlbSchedule : parseEspnScoreboard);
  // MLB off-season: find the next day with games.
  const empty = games.data !== null && games.data.length === 0;
  const next = useJson(source === "mlb" && empty ? mlbDatesUrl(day) : null, parseMlbFirstDate);

  const q = query.trim().toLowerCase();
  const shown = (games.data ?? []).filter((g) => !q || g.teams.some((t) => `${t.name} ${t.short} ${t.abbr}`.toLowerCase().includes(q)));
  const leagueName = source === "mlb" ? "MLB" : league.name;

  return (
    <div className="grid min-w-0 gap-3">
      <div className={`grid gap-3 ${source === "espn" ? "sm:grid-cols-2" : ""}`}>
        {source === "espn" && onLeague && (
          <div className="field">
            <label htmlFor="game-league">League</label>
            <select id="game-league" className="input" value={league.id} onChange={(e) => onLeague(LEAGUES.find((l) => l.id === e.target.value) ?? league)}>
              {LEAGUES.map((l) => (
                <option key={l.id} value={l.id}>
                  {l.name}
                </option>
              ))}
            </select>
          </div>
        )}
        <div className="field">
          <label htmlFor="game-search">Team</label>
          <div className="relative">
            <MagnifyingGlass size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted" aria-hidden />
            <input
              id="game-search"
              className="input"
              style={{ paddingLeft: 34 }}
              placeholder="Filter by team name"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              autoComplete="off"
              spellCheck={false}
            />
          </div>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Day">
        {days.map((d) => (
          <button
            key={d}
            type="button"
            aria-pressed={day === d}
            onClick={() => setDay(d)}
            className="num h-9 rounded-sm border px-3 text-[13px] transition-colors"
            style={{
              borderColor: day === d ? "var(--p-accent)" : "var(--line)",
              color: day === d ? "var(--p-accent)" : undefined,
              background: day === d ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent",
            }}
          >
            {dayLabel(d, today)}
          </button>
        ))}
        <label className="sr-only" htmlFor="game-day">
          Another day
        </label>
        <input
          id="game-day"
          type="date"
          className="input input--num h-9 w-auto text-[13px]"
          style={{ height: 36 }}
          min={today}
          value={days.includes(day) ? "" : day}
          onChange={(e) => e.target.value && setDay(e.target.value)}
          title="Another day"
        />
      </div>

      <div aria-live="polite" className="min-w-0">
        {games.loading ? (
          <p className="text-[14px] text-muted">Loading {leagueName} games…</p>
        ) : games.error ? (
          <p className="text-[14px]" style={{ color: "var(--no)" }}>
            Couldn't load the {leagueName} schedule ({games.error}). Try again, or enter the ids by hand below.
          </p>
        ) : empty ? (
          <div className="text-[14px] text-muted">
            No {leagueName} games on this day.
            {next.data && next.data !== day && (
              <>
                {" "}
                The next are on{" "}
                <button type="button" className="link" onClick={() => setDay(next.data!)}>
                  {new Date(`${next.data}T12:00:00`).toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric", year: "numeric" })}
                </button>
                .
              </>
            )}
          </div>
        ) : shown.length === 0 ? (
          <p className="text-[14px] text-muted">No game on this day matches "{query}".</p>
        ) : (
          <ul className="grid max-h-[460px] list-none grid-cols-1 gap-2 overflow-y-auto p-0 pr-1" aria-label={`${leagueName} games`}>
            {shown.map((g) => {
              const tooSoon = g.state === "pre" && g.startTs < now + MIN_LEAD_SECS;
              const closed = g.state !== "pre" || tooSoon;
              const note = g.state === "post" ? "Final" : g.state === "in" ? "In progress" : tooSoon ? "Starts too soon" : null;
              const [away, home] = g.teams;
              return (
                <li key={g.id} className="min-w-0 rounded-md border border-line p-2.5" style={{ opacity: closed ? 0.55 : 1 }}>
                  <p className="flex flex-wrap items-baseline justify-between gap-x-3 px-1 text-[13px] text-muted">
                    <span className="num">{gameTime(g.startTs)}</span>
                    <span>{note ?? g.kind ?? ""}</span>
                  </p>
                  <div className="mt-2 grid grid-cols-2 gap-2">
                    {[away, home].map((t) => {
                      const on = picked?.id === g.id && picked.side === t.side;
                      const ok = !closed && (source === "mlb" || espnPickable(g, t));
                      return (
                        <button
                          key={t.side}
                          type="button"
                          aria-pressed={on}
                          disabled={!ok}
                          onClick={() => onPick({ game: g, team: t, league })}
                          aria-label={`YES if the ${t.name} win: ${away.name} at ${home.name}, ${gameTime(g.startTs)}`}
                          className="flex min-w-0 items-center gap-2.5 rounded-sm border px-2.5 py-2 text-left transition-colors enabled:hover:border-[var(--line-strong)] disabled:cursor-not-allowed"
                          style={{
                            borderColor: on ? "var(--p-accent)" : "var(--line)",
                            background: on ? "color-mix(in oklab, var(--p-accent) 10%, transparent)" : "transparent",
                          }}
                        >
                          <TeamLogo t={t} />
                          <span className="min-w-0">
                            <span className="block truncate text-[15px]" style={{ color: on ? "var(--p-accent)" : undefined }}>
                              {t.short}
                            </span>
                            <span className="num block truncate text-[12px] text-muted">
                              {t.side === "home" ? "Home" : "Away"} · {t.abbr}
                            </span>
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}

function TeamLogo({ t }: { t: GameTeam }) {
  const [broken, setBroken] = useState(false);
  if (!t.logo || broken)
    return (
      <span
        className="num grid h-7 w-7 shrink-0 place-items-center rounded-full text-[10px]"
        style={{ background: t.color ? `#${t.color}` : "rgb(255 255 255 / .08)", color: "#fff" }}
        aria-hidden
      >
        {t.abbr.slice(0, 3)}
      </span>
    );
  return <img src={t.logo} alt="" width={28} height={28} loading="lazy" className="h-7 w-7 shrink-0 object-contain" onError={() => setBroken(true)} />;
}
