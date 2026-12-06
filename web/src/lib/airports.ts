/**
 * World airports for the METAR temperature template, by city. Each code was
 * checked against the Aviation Weather Center's METAR API
 * (aviationweather.gov/api/data/metar?ids={code}&format=json) when this list
 * was written: it returned a report with a numeric temperature. The SDK keeps
 * the same codes and names (crates/predicant-sdk/src/airports.rs), so a
 * market's headline reads the same in the app, the API and the CLI.
 * [ICAO code, city, country, name, latitude, longitude]
 */
export const AIRPORTS: ReadonlyArray<readonly [string, string, string, string, number, number]> = [
  ["EGLL", "London", "United Kingdom", "London Heathrow", 51.477, -0.461],
  ["EGKK", "London", "United Kingdom", "London Gatwick", 51.148, -0.19],
  ["LFPG", "Paris", "France", "Paris Charles de Gaulle", 49.015, 2.534],
  ["EDDF", "Frankfurt", "Germany", "Frankfurt", 50.045, 8.598],
  ["EDDM", "Munich", "Germany", "Munich", 48.348, 11.813],
  ["EDDB", "Berlin", "Germany", "Berlin Brandenburg", 52.381, 13.531],
  ["LEMD", "Madrid", "Spain", "Madrid Barajas", 40.466, -3.555],
  ["LEBL", "Barcelona", "Spain", "Barcelona El Prat", 41.293, 2.07],
  ["LIRF", "Rome", "Italy", "Rome Fiumicino", 41.8, 12.239],
  ["LIMC", "Milan", "Italy", "Milan Malpensa", 45.631, 8.728],
  ["EHAM", "Amsterdam", "Netherlands", "Amsterdam Schiphol", 52.315, 4.79],
  ["EBBR", "Brussels", "Belgium", "Brussels", 50.896, 4.526],
  ["LSZH", "Zurich", "Switzerland", "Zurich", 47.48, 8.536],
  ["LOWW", "Vienna", "Austria", "Vienna", 48.117, 16.582],
  ["EKCH", "Copenhagen", "Denmark", "Copenhagen Kastrup", 55.618, 12.656],
  ["ESSA", "Stockholm", "Sweden", "Stockholm Arlanda", 59.664, 17.92],
  ["ENGM", "Oslo", "Norway", "Oslo Gardermoen", 60.201, 11.08],
  ["EFHK", "Helsinki", "Finland", "Helsinki-Vantaa", 60.327, 24.957],
  ["EIDW", "Dublin", "Ireland", "Dublin", 53.422, -6.298],
  ["LPPT", "Lisbon", "Portugal", "Lisbon", 38.781, -9.136],
  ["LGAV", "Athens", "Greece", "Athens", 37.936, 23.945],
  ["EPWA", "Warsaw", "Poland", "Warsaw Chopin", 52.163, 20.961],
  ["LKPR", "Prague", "Czechia", "Prague", 50.101, 14.26],
  ["LHBP", "Budapest", "Hungary", "Budapest", 47.437, 19.256],
  ["LROP", "Bucharest", "Romania", "Bucharest Otopeni", 44.572, 26.102],
  ["LTFM", "Istanbul", "Turkey", "Istanbul", 41.262, 28.74],
  ["OMDB", "Dubai", "United Arab Emirates", "Dubai", 25.254, 55.366],
  ["OTHH", "Doha", "Qatar", "Doha Hamad", 25.273, 51.609],
  ["OERK", "Riyadh", "Saudi Arabia", "Riyadh King Khalid", 24.945, 46.702],
  ["LLBG", "Tel Aviv", "Israel", "Tel Aviv Ben Gurion", 32.011, 34.887],
  ["HECA", "Cairo", "Egypt", "Cairo", 30.133, 31.405],
  ["GMMN", "Casablanca", "Morocco", "Casablanca Mohammed V", 33.367, -7.59],
  ["DNMM", "Lagos", "Nigeria", "Lagos Murtala Muhammed", 6.577, 3.321],
  ["DGAA", "Accra", "Ghana", "Accra Kotoka", 5.6, -0.17],
  ["HAAB", "Addis Ababa", "Ethiopia", "Addis Ababa Bole", 8.978, 38.799],
  ["HKJK", "Nairobi", "Kenya", "Nairobi Jomo Kenyatta", -1.319, 36.928],
  ["FAOR", "Johannesburg", "South Africa", "Johannesburg O. R. Tambo", -26.139, 28.246],
  ["FACT", "Cape Town", "South Africa", "Cape Town", -33.965, 18.602],
  ["VABB", "Mumbai", "India", "Mumbai", 19.1, 72.859],
  ["VIDP", "Delhi", "India", "Delhi Indira Gandhi", 28.567, 77.117],
  ["VOBL", "Bengaluru", "India", "Bengaluru Kempegowda", 13.205, 77.704],
  ["OPKC", "Karachi", "Pakistan", "Karachi Jinnah", 24.902, 67.139],
  ["VGHS", "Dhaka", "Bangladesh", "Dhaka Shahjalal", 23.846, 90.4],
  ["WSSS", "Singapore", "Singapore", "Singapore Changi", 1.368, 103.982],
  ["WMKK", "Kuala Lumpur", "Malaysia", "Kuala Lumpur", 2.747, 101.714],
  ["WIII", "Jakarta", "Indonesia", "Jakarta Soekarno-Hatta", -6.125, 106.659],
  ["VTBS", "Bangkok", "Thailand", "Bangkok Suvarnabhumi", 13.686, 100.767],
  ["VVTS", "Ho Chi Minh City", "Vietnam", "Ho Chi Minh City Tan Son Nhat", 10.817, 106.667],
  ["RPLL", "Manila", "Philippines", "Manila Ninoy Aquino", 14.507, 121.004],
  ["VHHH", "Hong Kong", "Hong Kong", "Hong Kong", 22.309, 113.922],
  ["RCTP", "Taipei", "Taiwan", "Taipei Taoyuan", 25.078, 121.233],
  ["ZGGG", "Guangzhou", "China", "Guangzhou Baiyun", 23.392, 113.307],
  ["ZSPD", "Shanghai", "China", "Shanghai Pudong", 31.146, 121.8],
  ["ZBAA", "Beijing", "China", "Beijing Capital", 40.082, 116.603],
  ["RKSI", "Seoul", "South Korea", "Seoul Incheon", 37.469, 126.451],
  ["RJTT", "Tokyo", "Japan", "Tokyo Haneda", 35.553, 139.781],
  ["RJAA", "Tokyo", "Japan", "Tokyo Narita", 35.765, 140.386],
  ["RJBB", "Osaka", "Japan", "Osaka Kansai", 34.434, 135.233],
  ["YSSY", "Sydney", "Australia", "Sydney", -33.946, 151.173],
  ["YMML", "Melbourne", "Australia", "Melbourne", -37.666, 144.832],
  ["YBBN", "Brisbane", "Australia", "Brisbane", -27.391, 153.13],
  ["YPPH", "Perth", "Australia", "Perth", -31.927, 115.976],
  ["NZAA", "Auckland", "New Zealand", "Auckland", -37.008, 174.792],
  ["SBGR", "São Paulo", "Brazil", "São Paulo Guarulhos", -23.432, -46.469],
  ["SBGL", "Rio de Janeiro", "Brazil", "Rio de Janeiro Galeão", -22.815, -43.261],
  ["SAEZ", "Buenos Aires", "Argentina", "Buenos Aires Ezeiza", -34.822, -58.536],
  ["SCEL", "Santiago", "Chile", "Santiago", -33.393, -70.786],
  ["SPJC", "Lima", "Peru", "Lima Jorge Chávez", -12.024, -77.113],
  ["SKBO", "Bogotá", "Colombia", "Bogotá El Dorado", 4.706, -74.151],
  ["MPTO", "Panama City", "Panama", "Panama City Tocumen", 9.056, -79.391],
  ["MMMX", "Mexico City", "Mexico", "Mexico City", 19.436, -99.072],
  ["MMUN", "Cancún", "Mexico", "Cancún", 21.038, -86.855],
  ["CYYZ", "Toronto", "Canada", "Toronto Pearson", 43.679, -79.629],
  ["CYUL", "Montreal", "Canada", "Montreal Trudeau", 45.468, -73.742],
  ["CYVR", "Vancouver", "Canada", "Vancouver", 49.183, -123.168],
  ["KJFK", "New York", "United States", "New York JFK", 40.639, -73.764],
  ["KORD", "Chicago", "United States", "Chicago O'Hare", 41.96, -87.932],
  ["KLAX", "Los Angeles", "United States", "Los Angeles", 33.938, -118.387],
];

export interface Airport {
  icao: string;
  city: string;
  country: string;
  name: string;
  lat: number;
  lon: number;
}

export const CURATED_AIRPORTS: Airport[] = AIRPORTS.map(([icao, city, country, name, lat, lon]) => ({ icao, city, country, name, lat, lon }));

/** An airport's display name ("London Heathrow"), when the list has its code (airports::name). */
export function airportName(icao: string): string | null {
  return CURATED_AIRPORTS.find((a) => a.icao === icao)?.name ?? null;
}

/** A four-character ICAO code as the template writes it: A–Z and 0–9, upper case (airports::icao_ok). */
export const ICAO = /^[A-Z0-9]{4}$/;

/** Airports whose code, city, country or name contains every word typed (accents and punctuation ignored). */
export function searchAirports(q: string, list: Airport[] = CURATED_AIRPORTS): Airport[] {
  const clean = (t: string) =>
    t
      .normalize("NFKD")
      .replace(/[̀-ͯ]/g, "")
      .toLowerCase()
      .replace(/['’.]/g, "")
      .replace(/[^a-z0-9]+/g, " ");
  const words = clean(q).split(" ").filter(Boolean);
  if (!words.length) return list;
  return list.filter((a) => {
    const hay = clean(`${a.icao} ${a.city} ${a.country} ${a.name}`);
    return words.every((w) => hay.includes(w));
  });
}

type Json = Record<string, unknown>;

/**
 * The Aviation Weather Center's METAR answer (a JSON array, newest report
 * first) in the shape of the gateway's /v1/lookup/metar, for the codes asked
 * (lookup.rs parse_reports). The demo answers from a saved real response.
 */
export function awcLookup(json: unknown, ids: string[], source = "https://aviationweather.gov/api/data/metar"): import("./types").MetarLookupView {
  const byCode = new Map<string, import("./types").MetarReportView>();
  for (const x of Array.isArray(json) ? json : []) {
    const r = (x && typeof x === "object" ? x : {}) as Json;
    const icao = typeof r.icaoId === "string" ? r.icaoId : "";
    if (!ICAO.test(icao) || byCode.has(icao)) continue;
    byCode.set(icao, {
      icao,
      name: typeof r.name === "string" ? r.name : null,
      temp_c: typeof r.temp === "number" ? r.temp : null,
      observed_ts: typeof r.obsTime === "number" ? r.obsTime : null,
      raw: typeof r.rawOb === "string" ? r.rawOb : null,
    });
  }
  const reports = ids.map((c) => byCode.get(c)).filter((r): r is import("./types").MetarReportView => !!r);
  return { reports, missing: ids.filter((c) => !byCode.has(c)), source };
}
