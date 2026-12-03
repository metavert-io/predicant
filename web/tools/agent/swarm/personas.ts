/**
 * The swarm's thirty-four agents. Each is one of ten kinds of trader (an
 * archetype, with its rules and default settings) plus its own pace, time zone
 * and quirks. Edit this file to change who trades what; order matters, because
 * agent i's keys are derived from its position in PERSONAS.
 *
 * Amounts are pUSDC. Prices and edges are probability points (0.05 = 5 points).
 */
import type { Category } from "./fairvalue";

export type Archetype = "longshot" | "grinder" | "value" | "momentum" | "contrarian" | "sports_fan" | "weather" | "crypto" | "casual" | "scout";

export interface Persona {
  name: string;
  archetype: Archetype;
  /** Relative chance of being picked by the clock while in a session (heavy 1, light ~0.05). */
  activity: number;
  /** Sessions started per day, inside the active hours. */
  sessionsPerDay: number;
  /** Session length range, minutes. */
  sessionMinutes: [number, number];
  /** Local time zone (hours from UTC) and the local hours in which sessions start. */
  utcOffset: number;
  activeHours: [number, number];
  /** Stake size: lognormal with this median (pUSDC) and log-space sigma. */
  stake: { median: number; sigma: number };
  /** Spread of the agent's own opinion around the shared fair value (probability points). */
  noise: number;
  /** How much the agent likes each kind of market (relative weights). */
  categories: Partial<Record<Category, number>>;
  /** Value-style traders: least gap between opinion and price before trading. */
  edge: number;
  /** Fraction of the Kelly stake (value traders). */
  kelly?: number;
  /** Longshot hunters and favourite grinders: the price band of the side they buy. */
  band?: [number, number];
  /** Exit rules: close when the held side's price has risen this much (take profit) or fallen this much (cut loss). */
  takeProfit: number;
  stopLoss: number;
  /** Longshot hunters: also take profit when the price has multiplied by this. */
  takeProfitMultiple?: number;
  /** Momentum and contrarian traders: least move over the lookback before acting. */
  moveTrigger?: number;
  /** Sports fans: teams (ESPN abbreviations) they overrate, and by how much. */
  favourites?: string[];
  teamBias?: number;
  /** Crypto degens: volatility multiplier on the shared price model. */
  volMult?: number;
  /** Largest share of the bankroll held in one market. */
  maxExposure: number;
}

type Defaults = Omit<Persona, "name" | "archetype" | "utcOffset" | "activity" | "sessionsPerDay">;

const day: [number, number] = [8, 23];

/** Each archetype's rules and default settings. */
export const ARCHETYPES: Record<Archetype, Defaults> = {
  // Buys sides priced 3-25%, small stakes, holds unless one multiplies.
  longshot: { sessionMinutes: [10, 40], activeHours: day, stake: { median: 1.3, sigma: 0.45 }, noise: 0.05, categories: { price: 1, weather: 1, sports: 1 }, edge: 0, band: [0.03, 0.25], takeProfit: 0.3, takeProfitMultiple: 2.5, stopLoss: 0.6, maxExposure: 0.15 },
  // Buys favourites priced 70-95% with larger stakes; takes small profits, cuts at 15 points.
  grinder: { sessionMinutes: [20, 60], activeHours: day, stake: { median: 7, sigma: 0.35 }, noise: 0.03, categories: { price: 1, weather: 1, sports: 1 }, edge: 0, band: [0.7, 0.95], takeProfit: 0.06, stopLoss: 0.15, maxExposure: 0.15 },
  // Trades only when its estimate beats the price by its edge; Kelly-fraction sizing.
  value: { sessionMinutes: [15, 50], activeHours: day, stake: { median: 4, sigma: 0.3 }, noise: 0.025, categories: { price: 1, weather: 1, sports: 1 }, edge: 0.05, kelly: 0.25, takeProfit: 0.1, stopLoss: 0.12, maxExposure: 0.15 },
  // Buys in the direction the price has moved over the last 20 minutes.
  momentum: { sessionMinutes: [10, 45], activeHours: day, stake: { median: 3, sigma: 0.4 }, noise: 0.05, categories: { price: 1, weather: 0.6, sports: 0.8, unknown: 0.5 }, edge: 0, moveTrigger: 0.03, takeProfit: 0.05, stopLoss: 0.06, maxExposure: 0.15 },
  // Fades moves of 4 points or more.
  contrarian: { sessionMinutes: [10, 45], activeHours: day, stake: { median: 3, sigma: 0.4 }, noise: 0.04, categories: { price: 1, weather: 0.6, sports: 0.8 }, edge: 0, moveTrigger: 0.04, takeProfit: 0.05, stopLoss: 0.08, maxExposure: 0.15 },
  // ~80% sports; overrates its teams by 5-10 points.
  sports_fan: { sessionMinutes: [20, 60], activeHours: [11, 24], stake: { median: 3, sigma: 0.5 }, noise: 0.04, categories: { sports: 8, price: 1, weather: 1 }, edge: 0.02, takeProfit: 0.12, stopLoss: 0.15, teamBias: 0.07, maxExposure: 0.15 },
  // Weather markets, read closely (low noise).
  weather: { sessionMinutes: [10, 40], activeHours: [6, 22], stake: { median: 3.5, sigma: 0.35 }, noise: 0.02, categories: { weather: 8, price: 0.5, sports: 0.5 }, edge: 0.03, kelly: 0.2, takeProfit: 0.12, stopLoss: 0.12, maxExposure: 0.15 },
  // Price markets, higher volatility, bigger sizes, a little momentum.
  crypto: { sessionMinutes: [15, 60], activeHours: [0, 24], stake: { median: 10, sigma: 0.6 }, noise: 0.05, categories: { price: 10, sports: 0.3 }, edge: 0.02, volMult: 1.5, takeProfit: 0.15, stopLoss: 0.2, maxExposure: 0.15 },
  // A bit of everything, small stakes, follows its nose.
  casual: { sessionMinutes: [10, 30], activeHours: [9, 23], stake: { median: 1.8, sigma: 0.5 }, noise: 0.08, categories: { price: 1, weather: 1, sports: 1, unknown: 0.5 }, edge: 0, takeProfit: 0.15, stopLoss: 0.2, maxExposure: 0.15 },
  // Seeks out quiet markets (the fewest recent trades) and buys the side its estimate says is
  // priced at or below fair; small stakes, tight spread of opinion. Also the swarm's backstop:
  // when a market has gone an hour without a trade, a scout is sent to it (see swarm.ts).
  scout: { sessionMinutes: [20, 60], activeHours: [7, 23], stake: { median: 1.2, sigma: 0.35 }, noise: 0.015, categories: { price: 1, weather: 1, sports: 1, unknown: 1 }, edge: 0, takeProfit: 0.12, stopLoss: 0.15, maxExposure: 0.1 },
};

/** Pace presets: heavy agents trade every minute or two in a session; light ones a few times a day. */
const HEAVY = { activity: 1, sessionsPerDay: 7 };
const MEDIUM = { activity: 0.35, sessionsPerDay: 4 };
const LIGHT = { activity: 0.06, sessionsPerDay: 2 };

function p(name: string, archetype: Archetype, pace: { activity: number; sessionsPerDay: number }, utcOffset: number, extra: Partial<Persona> = {}): Persona {
  return { ...ARCHETYPES[archetype], name, archetype, ...pace, utcOffset, ...extra };
}

export const PERSONAS: Persona[] = [
  // Longshot hunters (4)
  p("longshot-lena", "longshot", HEAVY, -5),
  p("longshot-ravi", "longshot", MEDIUM, 5.5),
  p("longshot-otto", "longshot", LIGHT, 1),
  p("longshot-maya", "longshot", MEDIUM, -8, { band: [0.05, 0.2] }),
  // Favourite grinders (4)
  p("grinder-hal", "grinder", HEAVY, -5),
  p("grinder-ines", "grinder", MEDIUM, 1, { band: [0.75, 0.93] }),
  p("grinder-kofi", "grinder", LIGHT, 0),
  p("grinder-sung", "grinder", MEDIUM, 9),
  // Value traders (4): edges 3-8 points
  p("value-ada", "value", HEAVY, -5, { edge: 0.03 }),
  p("value-bram", "value", MEDIUM, 1, { edge: 0.05 }),
  p("value-chen", "value", MEDIUM, 8, { edge: 0.065, kelly: 0.3 }),
  p("value-dora", "value", LIGHT, -6, { edge: 0.08, kelly: 0.2 }),
  // Momentum (3)
  p("momentum-eli", "momentum", HEAVY, -5),
  p("momentum-fern", "momentum", MEDIUM, 0, { moveTrigger: 0.025 }),
  p("momentum-gus", "momentum", LIGHT, -7),
  // Contrarians (3)
  p("contra-hana", "contrarian", MEDIUM, 9),
  p("contra-ivo", "contrarian", HEAVY, -5, { moveTrigger: 0.05 }),
  p("contra-jun", "contrarian", LIGHT, 2),
  // Sports fans (4)
  p("fan-boston", "sports_fan", HEAVY, -5, { favourites: ["BOS"], teamBias: 0.08 }),
  p("fan-bay", "sports_fan", MEDIUM, -8, { favourites: ["GS", "SF"], teamBias: 0.06 }),
  p("fan-seattle", "sports_fan", MEDIUM, -8, { favourites: ["SEA"], teamBias: 0.1 }),
  p("fan-north", "sports_fan", LIGHT, -5, { favourites: ["TOR", "LAR", "DAL"], teamBias: 0.05 }),
  // Weather watchers (3)
  p("wx-iris", "weather", HEAVY, -5),
  p("wx-kai", "weather", MEDIUM, -6, { edge: 0.04 }),
  p("wx-lumi", "weather", LIGHT, -8),
  // Crypto degens (3)
  p("degen-moon", "crypto", HEAVY, 0),
  p("degen-nyx", "crypto", MEDIUM, 8, { volMult: 1.8 }),
  p("degen-ozzy", "crypto", MEDIUM, -5, { stake: { median: 14, sigma: 0.7 } }),
  // Casuals (2)
  p("casual-pip", "casual", LIGHT, -5),
  p("casual-quin", "casual", LIGHT, 1),
  // Quiet-market scouts (4), spread round the clock. Added last: earlier agents keep their keys.
  p("scout-rue", "scout", MEDIUM, -5),
  p("scout-tam", "scout", MEDIUM, 1),
  p("scout-wen", "scout", MEDIUM, 8),
  p("scout-yara", "scout", MEDIUM, -8),
];

export function checkPersonas(list: Persona[] = PERSONAS): void {
  const names = new Set<string>();
  for (const x of list) {
    if (names.has(x.name)) throw new Error(`Two personas are called ${x.name}.`);
    names.add(x.name);
    if (!(x.activity > 0) || !(x.sessionsPerDay > 0)) throw new Error(`${x.name}: activity and sessionsPerDay must be positive.`);
    if (x.maxExposure <= 0 || x.maxExposure > 0.5) throw new Error(`${x.name}: maxExposure must be in (0, 0.5].`);
  }
}
