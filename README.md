# ENV-450S — TS-450S-style environment dashboard

A single small Rust/axum binary that serves a self-contained web page styled
like the vacuum-fluorescent display of a Kenwood TS-450S. It shows:

- **METAR** for **KSQL** (San Carlos) — wind, vis, sky, temp/dewpoint, altimeter, flight category
- **TAF** for **KSFO** (the nearest field that issues a forecast; KSQL doesn't)
- **Tides** for **Redwood City, Wharf 5** (NOAA CO-OPS station 9414523, MLLW)
- **Sunrise / sunset / solar noon / day length** — computed locally, no API

All upstream calls happen on the server (so the browser never deals with CORS),
on a background task every 5 minutes, with **last-good retention**: if a feed
blips, the previous value stays on screen and the footer flags `STALE` rather
than blanking the panel. The clock ticks client-side every second.

## Run it

You need a Rust toolchain (`rustup`), then:

```sh
cargo run --release
```

It listens on `0.0.0.0:8450`. Open `http://<host>:8450/`.

`GET /api/env` returns the raw aggregated JSON if you want to reuse the data.
`GET /healthz` is a plain liveness check.

## Deploy on a Raspberry Pi

Simplest path is to build natively on the Pi (Raspberry Pi OS, 64-bit):

```sh
sudo apt install -y build-essential pkg-config ca-certificates
curl https://sh.rustup.rs -sSf | sh -s -- -y
source "$HOME/.cargo/env"
cd ts450-dashboard
cargo build --release
./target/release/ts450-dashboard
```

The release binary is fully self-contained (HTML/CSS/JS are baked in via
`include_str!`) — copy the single file anywhere and run it.

### Run on boot (systemd)

`/etc/systemd/system/env450.service`:

```ini
[Unit]
Description=ENV-450S dashboard
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/home/pi/ts450-dashboard/target/release/ts450-dashboard
Restart=always
Environment=TZ=America/Los_Angeles
User=pi

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl enable --now env450
```

**Timezone matters.** The clock, sun, TAF, and tide times are all shown in the
server's local timezone (the offset is sent to the page, so it reads correctly
no matter what device you view it on). Set the Pi's zone:
`sudo timedatectl set-timezone America/Los_Angeles`.

### Dedicated wall display (kiosk)

If the Pi *is* the screen, autostart Chromium pointed at itself:

```sh
chromium-browser --kiosk --noerrdialogs --disable-infobars http://localhost:8450/
```

## Configuration

Edit the constants at the top of `src/main.rs` and rebuild:

| Constant            | Meaning                                  |
|---------------------|------------------------------------------|
| `METAR_STATION`     | ICAO id for the observation (e.g. KSQL)  |
| `TAF_STATION`       | ICAO id for the forecast (e.g. KSFO)     |
| `TIDE_STATION`      | NOAA CO-OPS station id                   |
| `TIDE_STATION_NAME` | label shown on the tide panel            |
| `SITE_LAT/LON`      | coordinates for the sun calculation      |
| `REFRESH_SECS`      | upstream poll interval (default 300)     |
| `BIND_ADDR`         | listen address/port (default 0.0.0.0:8450)|

Find a tide station id at <https://tidesandcurrents.noaa.gov/>. METAR/TAF use
the aviationweather.gov data API.

## TLS note (why `rustls-tls-native-roots`)

`reqwest` is configured to use the **OS certificate store**
(`rustls-tls-native-roots`). Raspberry Pi OS has this via the
`ca-certificates` package (installed above). This also makes it work behind
corporate/intercepting proxies that inject their own CA.

If you ever run it somewhere with **no** system CA bundle (a minimal scratch
container, say), switch the feature in `Cargo.toml` to bundled Mozilla roots:

```toml
reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }
```

## Notes / caveats

- The aviationweather feed occasionally emits a malformed ob (e.g. a wind group
  with a gust below the sustained speed). The dashboard renders what it's given
  rather than trying to "correct" the source — the raw ob is always shown at the
  bottom of the METAR panel so you can see exactly what came down.
- The tide curve is a cosine interpolation between the published high/low
  extrema, not a full harmonic prediction — it's there to show the shape and
  where "now" sits, not to read heights off of. The numeric H/L values are the
  real NOAA predictions.
- Sun times use the standard NOAA sunrise equation; accurate to well within a
  minute, which is plenty for a wall clock.
- All text is rendered in a segmented-display style. The large numeric
  readouts (clock, temperature, tide, sun) use a hand-built CSS/JS
  seven-segment engine with the signature faint "ghost" unlit segments.
  Everything else — labels, the raw METAR/TAF strings, the housing silkscreen,
  button caps — uses the DSEG14 fourteen-segment font (pure seven-segment
  can't render letters legibly, so its starburst sibling does the words). The
  font is base64-embedded in the page, so the dashboard stays fully
  offline-capable apart from the data itself.

73 de W6JSV
