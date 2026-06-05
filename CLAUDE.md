# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Build / Run

```sh
cargo build --release     # release profile is opt-level "z" + LTO; slow but produces the deploy artifact
cargo run                 # debug build, listens on 0.0.0.0:8450
cargo check               # fast type-check during edits
```

There are no tests. There is no lint config beyond stock `cargo clippy`.

`GET /` serves the dashboard. `GET /api/env` returns the aggregated JSON. `GET /healthz` is a liveness probe.

Note the stray top-level `index.html` is an older snapshot; the binary only embeds `static/index.html` via `include_str!`. Edit `static/index.html`, not the root one.

## Architecture

The whole server is one file: `src/main.rs` (~500 lines). The shape that matters:

- **Single shared state** (`AppState`) holds a `reqwest::Client` and an `Arc<RwLock<EnvData>>`. The lock is held only across small field writes — never across an HTTP fetch.
- **One background task** (`refresh_all`) runs every `REFRESH_SECS` (300s). It fetches METAR, TAF, and tides independently and recomputes sun locally. Each section is written into `EnvData` only on success — this is the "last good" retention contract: a transient upstream failure leaves the previous value visible and the UI flags it `STALE` via the per-section `*_ts` timestamps.
- **Request handlers are trivial**: `/` returns the embedded HTML, `/api/env` clones the current `EnvData` under a read lock and returns JSON with `Cache-Control: no-store`.
- **No DB, no config file, no env vars.** All config lives as `const` at the top of `src/main.rs` (`METAR_STATION`, `TAF_STATION`, `TIDE_STATION`, `SITE_LAT`/`SITE_LON`, `REFRESH_SECS`, `BIND_ADDR`). Changing any of these requires a rebuild.
- **Frontend is fully embedded.** `static/index.html` is a single self-contained page (CSS, JS, base64 DSEG14 font, custom seven-segment renderer) baked into the binary with `include_str!`. The release binary is the only artifact you ever ship.
- **Timezone is the server's local zone.** The server sends `tz_offset_secs` to the page so rendering is correct on any viewing device. Systemd unit sets `TZ=America/Los_Angeles`; changing the deploy zone means setting the Pi's zone too (see README).

### Upstream contracts and quirks worth knowing

- METAR/TAF come from `aviationweather.gov/api/data/{metar,taf}?ids=…&format=json` as arrays; we take `[0]`. Several fields (`wdir`, `visib`) can be either a number or a string (e.g. `"VRB"`, `"10+"`), so they're typed as `serde_json::Value` and decoded with the `jval_to_int` / `jval_to_string` helpers. Do not collapse these to `i64`/`String` directly — it will break on perfectly valid upstream data.
- The aviationweather feed occasionally emits a malformed ob (gust below sustained). Per project convention we render what's given and show the `rawOb` at the bottom of the panel rather than "correcting" it.
- Tides come from NOAA CO-OPS `datagetter` with `interval=hilo` (high/low extrema only). The `t` field is `YYYY-MM-DD HH:MM` in **station local time** with no offset — it's parsed as `NaiveDateTime` and reinterpreted in `Local`, which is correct only because the Pi runs in Pacific time. If you move the deploy or station to a different zone, this assumption breaks.
- Sun is pure math (NOAA sunrise equation in `compute_sun`). No network call. Accurate to ~1 minute; do not "fix" the simplicity.

### Frontend rendering notes

- Large numerics (clock, temp, tide, sun) use a hand-built CSS/JS seven-segment engine with faint "ghost" unlit segments. Labels and raw METAR/TAF use the embedded DSEG14 fourteen-segment font.
- The clock ticks client-side every second; everything else is driven by polling `/api/env`. Do not add server push.

## Editing rules specific to this project

- Editing `src/main.rs` constants → rebuild required.
- Editing `static/index.html` → rebuild required (it's `include_str!`-baked at compile time; `cargo run` will pick it up automatically because the source changed, but a running server won't).
- Don't add a config file, env-var loader, or CLI flags unless explicitly asked — the deliberate design is "edit consts, rebuild, copy one file."
- Don't introduce a frontend build step. The page is intentionally a single static HTML with inline everything so it stays offline-capable.
- `reqwest` is pinned to `rustls-tls-native-roots` so it uses the OS CA store (works behind intercepting proxies, requires `ca-certificates` on the Pi). If you need to ship to a minimal environment with no system CA bundle, switch to bundled roots per the README — don't silently change TLS backends.

## Deploy

Build natively on the Pi (`cargo build --release`), copy `target/release/ts450-dashboard` anywhere, run it. The systemd unit example in `README.md` is the canonical install. Kiosk mode: Chromium pointed at `http://localhost:8450/`.
