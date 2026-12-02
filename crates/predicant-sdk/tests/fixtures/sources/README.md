# Source fixtures

Trimmed excerpts of public JSON API responses, fetched 2026-12-02 UTC. Only the
fields the tests read are kept, at their original paths and with their
original JSON types (numbers stay numbers, strings stay strings), plus a few
sibling items so list lookups have something to skip.

| File | Endpoint |
|---|---|
| `mlb_schedule.json` | `https://statsapi.mlb.com/api/v1/schedule?sportId=1&date=2026-09-27` |
| `mlb_game.json` | `https://statsapi.mlb.com/api/v1.1/game/822679/feed/live` |
| `nhl_score.json` | `https://api-web.nhle.com/v1/score/2026-11-29` |
| `espn_nfl_summary.json` | `https://site.api.espn.com/apis/site/v2/sports/football/nfl/summary?event=401873087` |
| `f1_results.json` | `https://api.jolpi.ca/ergast/f1/2026/22/results.json` |
| `treasury_debt.json` | `https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?filter=record_date:eq:2026-11-30` |
| `noaa_observation.json` | `https://api.weather.gov/stations/KNYC/observations/latest` (at fetch time) |

`cargo test -p predicant-sdk --test sources -- --ignored` runs the same checks
against the live endpoints.
