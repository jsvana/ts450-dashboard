//! TS-450S dashboard shared library.
//!
//! Each Vercel function in `api/` is a tiny binary that pulls fetchers, types,
//! and the Upstash cache helper from here.
//!
//! Caching model: per-section keys in Upstash with a 24h TTL. Each cached value
//! is a `Cached<T>` carrying its own `fetched_at`. On each request we read the
//! cache; if `fetched_at` is within `FRESH_SECS` we serve as-is, otherwise we
//! refetch upstream and write back. If the refetch fails we fall back to the
//! stale cached value — preserving the "last good" contract of the Pi version.

use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

pub const FRESH_SECS: i64 = 300;
pub const CACHE_TTL_SECS: u64 = 86_400;

// ---- Config (resolved from cookies + defaults) ---------------------------

pub const DEFAULT_METAR: &str = "KSQL";
pub const DEFAULT_TAF: &str = "KSFO";
pub const DEFAULT_TIDE: &str = "9414523";
pub const DEFAULT_TIDE_NAME: &str = "REDWOOD CITY";
pub const DEFAULT_LAT: f64 = 37.5119;
pub const DEFAULT_LON: f64 = -122.2483;
pub const DEFAULT_CALLSIGN: &str = "W6JSV";

#[derive(Clone, Serialize)]
pub struct Config {
    pub metar: String,
    pub taf: String,
    pub tide: String,
    pub tide_name: String,
    pub lat: f64,
    pub lon: f64,
    pub callsign: String,
    pub tz_offset_secs: i64,
}

impl Config {
    pub fn from_cookies(jar: &CookieJar) -> Self {
        Self {
            metar: jar.get("metar").unwrap_or_else(|| DEFAULT_METAR.into()),
            taf: jar.get("taf").unwrap_or_else(|| DEFAULT_TAF.into()),
            tide: jar.get("tide").unwrap_or_else(|| DEFAULT_TIDE.into()),
            tide_name: jar
                .get("tide_name")
                .unwrap_or_else(|| DEFAULT_TIDE_NAME.into()),
            lat: jar
                .get("lat")
                .and_then(|s| s.parse().ok())
                .unwrap_or(DEFAULT_LAT),
            lon: jar
                .get("lon")
                .and_then(|s| s.parse().ok())
                .unwrap_or(DEFAULT_LON),
            callsign: jar
                .get("callsign")
                .unwrap_or_else(|| DEFAULT_CALLSIGN.into()),
            tz_offset_secs: jar
                .get("tz_offset_secs")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
        }
    }
}

// ---- Cookie parsing ------------------------------------------------------

#[derive(Default)]
pub struct CookieJar(Vec<(String, String)>);

impl CookieJar {
    pub fn parse(header: Option<&str>) -> Self {
        let Some(header) = header else {
            return Self::default();
        };
        let items = header
            .split(';')
            .filter_map(|kv| {
                let (k, v) = kv.split_once('=')?;
                let k = k.trim().to_string();
                let v = urlencoding::decode(v.trim()).ok()?.into_owned();
                if k.is_empty() { None } else { Some((k, v)) }
            })
            .collect();
        Self(items)
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }
}

// ---- Public data model (serialized to the browser) -----------------------

#[derive(Clone, Default, Serialize)]
pub struct EnvData {
    pub generated: String,
    pub config: Option<Config>,
    pub metar: Option<Metar>,
    pub metar_ts: Option<i64>,
    pub taf: Option<Taf>,
    pub taf_ts: Option<i64>,
    pub tides: Option<Tides>,
    pub tides_ts: Option<i64>,
    pub sun: Option<Sun>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Metar {
    pub station: String,
    pub raw: String,
    pub obs_time: i64,
    pub temp_c: Option<f64>,
    pub dewp_c: Option<f64>,
    pub wdir: Option<i64>,
    pub wspd_kt: Option<f64>,
    pub wgst_kt: Option<f64>,
    pub visib: Option<String>,
    pub altim_hpa: Option<f64>,
    pub altim_inhg: Option<f64>,
    pub cover: Option<String>,
    pub flt_cat: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Taf {
    pub station: String,
    pub raw: String,
    pub issue_time: i64,
    pub periods: Vec<TafPeriod>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TafPeriod {
    pub from: i64,
    pub to: i64,
    pub change: Option<String>,
    pub wdir: Option<i64>,
    pub wspd: Option<f64>,
    pub wgst: Option<f64>,
    pub visib: Option<String>,
    pub cover: Option<String>,
    pub base: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Tides {
    pub station: String,
    pub name: String,
    pub events: Vec<TideEvent>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TideEvent {
    pub time: String, // "YYYY-MM-DD HH:MM" GMT as returned by NOAA when time_zone=gmt
    pub ts: i64,      // unix seconds (UTC)
    pub height_ft: f64,
    pub kind: String, // "H" or "L"
}

#[derive(Clone, Serialize)]
pub struct Sun {
    pub sunrise_ts: i64,
    pub sunset_ts: i64,
    pub solar_noon_ts: i64,
    pub day_length_secs: i64,
}

// ---- Cache wrapper -------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Cached<T> {
    fetched_at: i64,
    data: T,
}

// ---- Upstream JSON shapes (only the fields we use) -----------------------

#[derive(Deserialize)]
struct RawMetar {
    #[serde(rename = "icaoId")]
    icao_id: Option<String>,
    #[serde(rename = "rawOb")]
    raw_ob: Option<String>,
    #[serde(rename = "obsTime")]
    obs_time: Option<i64>,
    temp: Option<f64>,
    dewp: Option<f64>,
    wdir: Option<serde_json::Value>,
    wspd: Option<f64>,
    wgst: Option<f64>,
    visib: Option<serde_json::Value>,
    altim: Option<f64>,
    cover: Option<String>,
    #[serde(rename = "fltCat")]
    flt_cat: Option<String>,
}

#[derive(Deserialize)]
struct RawTaf {
    #[serde(rename = "icaoId")]
    icao_id: Option<String>,
    #[serde(rename = "rawTAF")]
    raw_taf: Option<String>,
    #[serde(rename = "issueTime")]
    issue_time: Option<String>,
    fcsts: Option<Vec<RawFcst>>,
}

#[derive(Deserialize)]
struct RawFcst {
    #[serde(rename = "timeFrom")]
    time_from: Option<i64>,
    #[serde(rename = "timeTo")]
    time_to: Option<i64>,
    #[serde(rename = "fcstChange")]
    fcst_change: Option<String>,
    wdir: Option<serde_json::Value>,
    wspd: Option<f64>,
    wgst: Option<f64>,
    visib: Option<serde_json::Value>,
    clouds: Option<Vec<RawCloud>>,
}

#[derive(Deserialize)]
struct RawCloud {
    cover: Option<String>,
    base: Option<i64>,
}

#[derive(Deserialize)]
struct TideResponse {
    predictions: Option<Vec<RawTide>>,
}

#[derive(Deserialize)]
struct RawTide {
    t: String,
    v: String,
    #[serde(rename = "type")]
    kind: String,
}

// ---- HTTP client ---------------------------------------------------------

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("ts450-dashboard/0.2 (vercel)")
        .timeout(Duration::from_secs(12))
        .build()
        .expect("build reqwest client")
}

// ---- Upstash REST client -------------------------------------------------

#[derive(Clone)]
pub struct Kv {
    base: String,
    token: String,
    client: reqwest::Client,
}

impl Kv {
    pub fn from_env(client: reqwest::Client) -> Option<Self> {
        let base = std::env::var("UPSTASH_REDIS_REST_URL").ok()?;
        let token = std::env::var("UPSTASH_REDIS_REST_TOKEN").ok()?;
        Some(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            client,
        })
    }

    pub async fn get(&self, key: &str) -> Option<String> {
        let resp = self
            .client
            .post(&self.base)
            .bearer_auth(&self.token)
            .json(&serde_json::json!(["GET", key]))
            .send()
            .await
            .ok()?;
        let v: serde_json::Value = resp.json().await.ok()?;
        match v.get("result") {
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub async fn set(&self, key: &str, value: &str, ttl_secs: u64) {
        let _ = self
            .client
            .post(&self.base)
            .bearer_auth(&self.token)
            .json(&serde_json::json!([
                "SET",
                key,
                value,
                "EX",
                ttl_secs.to_string()
            ]))
            .send()
            .await;
    }
}

// ---- Section orchestration -----------------------------------------------

pub fn now_unix() -> i64 {
    Utc::now().timestamp()
}

async fn cached_or_fetch<T, F, Fut>(
    kv: &Option<Kv>,
    key: &str,
    fetch: F,
) -> (Option<T>, Option<i64>)
where
    T: Serialize + for<'de> Deserialize<'de> + Clone,
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<T>>,
{
    let now = now_unix();

    let cached: Option<Cached<T>> = if let Some(kv) = kv.as_ref() {
        kv.get(key).await.and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    };

    if let Some(c) = &cached {
        if now - c.fetched_at < FRESH_SECS {
            return (Some(c.data.clone()), Some(c.fetched_at));
        }
    }

    match fetch().await {
        Ok(fresh) => {
            if let Some(kv) = kv.as_ref() {
                if let Ok(json) = serde_json::to_string(&Cached {
                    fetched_at: now,
                    data: &fresh,
                }) {
                    kv.set(key, &json, CACHE_TTL_SECS).await;
                }
            }
            (Some(fresh), Some(now))
        }
        Err(e) => {
            eprintln!("[{key}] upstream fetch failed: {e:#}");
            match cached {
                Some(c) => (Some(c.data), Some(c.fetched_at)),
                None => (None, None),
            }
        }
    }
}

pub async fn build_env(client: &reqwest::Client, kv: &Option<Kv>, cfg: &Config) -> EnvData {
    let metar_key = format!("ts450:metar:{}", cfg.metar);
    let taf_key = format!("ts450:taf:{}", cfg.taf);
    let tide_key = format!("ts450:tide:{}", cfg.tide);

    let (metar, taf, tides) = tokio::join!(
        cached_or_fetch(kv, &metar_key, || fetch_metar(client, &cfg.metar)),
        cached_or_fetch(kv, &taf_key, || fetch_taf(client, &cfg.taf)),
        cached_or_fetch(kv, &tide_key, || fetch_tides(
            client,
            &cfg.tide,
            &cfg.tide_name
        )),
    );

    let today = today_in_offset(cfg.tz_offset_secs);
    let sun = compute_sun(cfg.lat, cfg.lon, today);

    EnvData {
        generated: Utc::now().to_rfc3339(),
        config: Some(cfg.clone()),
        metar: metar.0,
        metar_ts: metar.1,
        taf: taf.0,
        taf_ts: taf.1,
        tides: tides.0,
        tides_ts: tides.1,
        sun: Some(sun),
    }
}

fn today_in_offset(tz_offset_secs: i64) -> NaiveDate {
    // Viewer's "now" as a naive datetime in their local tz.
    let viewer_now = Utc::now() + chrono::Duration::seconds(tz_offset_secs);
    viewer_now.date_naive()
}

// ---- Upstream fetchers ---------------------------------------------------

fn jval_to_int(v: &Option<serde_json::Value>) -> Option<i64> {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

fn jval_to_string(v: &Option<serde_json::Value>) -> Option<String> {
    match v {
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

async fn fetch_metar(client: &reqwest::Client, station: &str) -> anyhow::Result<Metar> {
    let url = format!(
        "https://aviationweather.gov/api/data/metar?ids={}&format=json",
        urlencoding::encode(station)
    );
    let arr: Vec<RawMetar> = client
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let raw = arr
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("empty METAR response"))?;

    let altim_hpa = raw.altim;
    let altim_inhg = altim_hpa.map(|h| h * 0.0295299830714);

    Ok(Metar {
        station: raw.icao_id.unwrap_or_else(|| station.into()),
        raw: raw.raw_ob.unwrap_or_default(),
        obs_time: raw.obs_time.unwrap_or(0),
        temp_c: raw.temp,
        dewp_c: raw.dewp,
        wdir: jval_to_int(&raw.wdir),
        wspd_kt: raw.wspd,
        wgst_kt: raw.wgst,
        visib: jval_to_string(&raw.visib),
        altim_hpa,
        altim_inhg,
        cover: raw.cover,
        flt_cat: raw.flt_cat,
    })
}

async fn fetch_taf(client: &reqwest::Client, station: &str) -> anyhow::Result<Taf> {
    let url = format!(
        "https://aviationweather.gov/api/data/taf?ids={}&format=json",
        urlencoding::encode(station)
    );
    let arr: Vec<RawTaf> = client
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let raw = arr
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("empty TAF response"))?;

    let issue_time = raw
        .issue_time
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp())
        .unwrap_or(0);

    let periods = raw
        .fcsts
        .unwrap_or_default()
        .into_iter()
        .map(|f| {
            let (cover, base) = f
                .clouds
                .as_ref()
                .and_then(|c| c.first())
                .map(|c| (c.cover.clone(), c.base))
                .unwrap_or((None, None));
            TafPeriod {
                from: f.time_from.unwrap_or(0),
                to: f.time_to.unwrap_or(0),
                change: f.fcst_change,
                wdir: jval_to_int(&f.wdir),
                wspd: f.wspd,
                wgst: f.wgst,
                visib: jval_to_string(&f.visib),
                cover,
                base,
            }
        })
        .collect();

    Ok(Taf {
        station: raw.icao_id.unwrap_or_else(|| station.into()),
        raw: raw.raw_taf.unwrap_or_default(),
        issue_time,
        periods,
    })
}

async fn fetch_tides(
    client: &reqwest::Client,
    station: &str,
    station_name: &str,
) -> anyhow::Result<Tides> {
    // NOAA expects YYYYMMDD. Use UTC date range covering "today and tomorrow"
    // (in GMT). The frontend renders the events in the viewer's local tz from
    // the unix ts, so the server's day boundary is fine here.
    let today = Utc::now().date_naive();
    let end = today + chrono::Duration::days(2);
    let begin_date = today.format("%Y%m%d").to_string();
    let end_date = end.format("%Y%m%d").to_string();

    let url = format!(
        "https://api.tidesandcurrents.noaa.gov/api/prod/datagetter?\
         product=predictions&application=ts450-dashboard&\
         begin_date={begin_date}&end_date={end_date}&datum=MLLW&\
         station={station}&time_zone=gmt&interval=hilo&\
         units=english&format=json",
        station = urlencoding::encode(station),
    );

    let resp: TideResponse = client
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let preds = resp
        .predictions
        .ok_or_else(|| anyhow::anyhow!("no tide predictions (bad station/date?)"))?;

    let events = preds
        .into_iter()
        .filter_map(|p| {
            let height: f64 = p.v.trim().parse().ok()?;
            // With time_zone=gmt the `t` field is GMT.
            let naive = NaiveDateTime::parse_from_str(&p.t, "%Y-%m-%d %H:%M").ok()?;
            let ts = Utc.from_utc_datetime(&naive).timestamp();
            Some(TideEvent {
                time: p.t,
                ts,
                height_ft: height,
                kind: p.kind,
            })
        })
        .collect();

    Ok(Tides {
        station: station.into(),
        name: station_name.into(),
        events,
    })
}

// ---- Sunrise / sunset (NOAA sunrise equation, pure math) -----------------

pub fn compute_sun(lat: f64, lon: f64, date: NaiveDate) -> Sun {
    let jdn = julian_day(date.year(), date.month() as i32, date.day() as i32);
    let n = (jdn as f64) - 2451545.0 + 0.0008;

    let rad = std::f64::consts::PI / 180.0;
    let mean_solar_noon = n - lon / 360.0;
    let m = (357.5291 + 0.98560028 * mean_solar_noon).rem_euclid(360.0);
    let c = 1.9148 * (m * rad).sin()
        + 0.0200 * (2.0 * m * rad).sin()
        + 0.0003 * (3.0 * m * rad).sin();
    let lambda = (m + c + 180.0 + 102.9372).rem_euclid(360.0);
    let j_transit = 2451545.0 + mean_solar_noon + 0.0053 * (m * rad).sin()
        - 0.0069 * (2.0 * lambda * rad).sin();
    let sin_decl = (lambda * rad).sin() * (23.44 * rad).sin();
    let decl = sin_decl.asin();
    let cos_omega =
        ((-0.83_f64 * rad).sin() - (lat * rad).sin() * decl.sin()) / ((lat * rad).cos() * decl.cos());

    let cos_omega = cos_omega.clamp(-1.0, 1.0);
    let omega = cos_omega.acos() / rad;

    let j_rise = j_transit - omega / 360.0;
    let j_set = j_transit + omega / 360.0;

    let sunrise_ts = julian_to_unix(j_rise);
    let sunset_ts = julian_to_unix(j_set);
    let solar_noon_ts = julian_to_unix(j_transit);

    Sun {
        sunrise_ts,
        sunset_ts,
        solar_noon_ts,
        day_length_secs: (sunset_ts - sunrise_ts).max(0),
    }
}

fn julian_day(year: i32, month: i32, day: i32) -> i64 {
    let a = (14 - month) / 12;
    let y = year + 4800 - a;
    let m = month + 12 * a - 3;
    (day as i64)
        + ((153 * m as i64 + 2) / 5)
        + 365 * y as i64
        + (y as i64) / 4
        - (y as i64) / 100
        + (y as i64) / 400
        - 32045
}

fn julian_to_unix(jd: f64) -> i64 {
    ((jd - 2440587.5) * 86400.0).round() as i64
}
