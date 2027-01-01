//! Regional and global earthquake monitoring, intensity estimation, and feed parsing.
//!
//! Supports four keyless public seismic catalogs:
//! 1. **USGS** (`earthquake.usgs.gov`): Global M4.5+ and dense domestic US/North America coverage.
//! 2. **EMSC SeismicPortal** (`seismicportal.eu`): Global aggregator covering Europe (INGV/BGS/etc.),
//!    Australia (Geoscience Australia `AUST`), NZ, and Pacific networks.
//! 3. **JMA** (`jma.go.jp/bosai/quake`): Japan Meteorological Agency official English-labeled feed.
//! 4. **GeoNet** (`api.geonet.org.nz`): New Zealand coverage with fast local reports.
//!
//! Local shaking intensity uses the **Allen, Wald & Worden (2012)** Table 3 hypocentral
//! Intensity Prediction Equation (active crustal regions, same functional form used in ShakeMap).

use crate::config::AppConfig;
use crate::models::EarthquakeEvent;
use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use reqwest::Client;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

const EARTH_RADIUS_KM: f64 = 6371.0;
const MAX_EVENTS_STORED: usize = 30;
const DEFAULT_FEED_LOOKBACK_DAYS: i64 = 7;
const REQUEST_USER_AGENT: &str = "WeatherLight/1.4.1";

/// Sentinel depth (km) representing "Any depth" in custom filter mode.
pub const UNLIMITED_DEPTH_KM: f64 = 700.0;

/// Computes great-circle surface distance in kilometers between two `(lat, lon)` coordinates.
pub fn haversine_distance_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let d_lat = (lat2 - lat1).to_radians();
    let d_lon = (lon2 - lon1).to_radians();
    let r_lat1 = lat1.to_radians();
    let r_lat2 = lat2.to_radians();

    let a = (d_lat / 2.0).sin().powi(2)
        + r_lat1.cos() * r_lat2.cos() * (d_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().min(1.0).asin();
    EARTH_RADIUS_KM * c
}

/// Estimates local Modified Mercalli Intensity (MMI) using Allen, Wald & Worden (2012) Table 3
/// for active crustal regions (hypocentral distance model, baseline site term `S = 0`).
pub fn estimate_local_mmi(magnitude: f64, surface_distance_km: f64, depth_km: f64) -> f64 {
    let d = surface_distance_km.max(0.0);
    let z = depth_km.max(0.0);
    let r_hyp = (d * d + z * z).sqrt().max(1.0);
    let r_m = (-0.209 + 2.042 * (magnitude - 5.0).exp()).max(0.0);
    let mut mmi = 2.085 + 1.428 * magnitude - 1.402 * (r_hyp * r_hyp + r_m * r_m).sqrt().ln();
    if r_hyp >= 50.0 {
        mmi += 0.078 * (r_hyp / 50.0).ln();
    }
    (mmi.clamp(1.0, 10.0) * 10.0).round() / 10.0
}

/// Maps a numeric MMI value to a concise plain-language shaking descriptor.
pub fn mmi_shaking_label(mmi: f64) -> &'static str {
    if mmi < 2.0 {
        "Not felt"
    } else if mmi < 2.5 {
        "Barely felt"
    } else if mmi < 3.5 {
        "Weak"
    } else if mmi < 4.5 {
        "Light"
    } else if mmi < 5.5 {
        "Moderate"
    } else if mmi < 6.5 {
        "Strong"
    } else if mmi < 7.5 {
        "Very strong"
    } else {
        "Severe"
    }
}

/// Returns `true` when `(lat, lon)` falls inside the GeoNet New Zealand monitoring bounding box.
pub fn is_in_new_zealand(lat: f64, lon: f64) -> bool {
    (-48.5..=-33.0).contains(&lat) && (164.0..=180.0).contains(&lon)
}

/// Returns `true` when `(lat, lon)` falls inside North America (US, Alaska, Hawaii, Canada, Mexico, Caribbean).
pub fn is_in_north_america(lat: f64, lon: f64) -> bool {
    (14.0..=72.0).contains(&lat) && (-172.0..=-50.0).contains(&lon)
}

/// Returns `true` when `(lat, lon)` falls inside Japan (main islands + Okinawa/Ryukyu),
/// excluding neighboring Seoul/Busan and Taipei so they route to EMSC.
pub fn is_in_japan(lat: f64, lon: f64) -> bool {
    ((30.0..=46.0).contains(&lat) && (129.5..=146.5).contains(&lon))
        || ((24.0..=30.0).contains(&lat) && (122.5..=131.5).contains(&lon))
}

/// Parses a JMA ISO 6709 coordinate string (e.g., `"+36.7+140.6-10000/"`) into `(lat, lon, depth_km)`.
pub fn parse_iso6709_cod(cod: &str) -> Option<(f64, f64, f64)> {
    let trimmed = cod.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let mut tokens = Vec::new();
    let mut start = None;
    for (idx, ch) in trimmed.char_indices() {
        if ch == '+' || ch == '-' {
            if let Some(s) = start {
                tokens.push(&trimmed[s..idx]);
            }
            start = Some(idx);
        }
    }
    if let Some(s) = start {
        tokens.push(&trimmed[s..]);
    }
    if tokens.len() < 2 {
        return None;
    }

    let lat = tokens[0].parse::<f64>().ok()?;
    let lon = tokens[1].parse::<f64>().ok()?;
    let depth_km = tokens
        .get(2)
        .and_then(|s| s.parse::<f64>().ok())
        .map(|elev_m| (-elev_m / 1000.0).max(0.0))
        .unwrap_or(10.0);

    Some((lat, lon, depth_km))
}

/// Evaluates whether `event` meets the user's active earthquake filter settings.
pub fn event_matches_config(event: &EarthquakeEvent, config: &AppConfig) -> bool {
    if config.quake_filter_mode == "custom" {
        let within_depth = config.quake_max_depth_km >= UNLIMITED_DEPTH_KM
            || event.depth_km <= config.quake_max_depth_km;
        event.magnitude >= config.quake_min_magnitude
            && event.distance_km <= config.quake_max_radius_km
            && within_depth
    } else {
        event.estimated_mmi >= config.quake_min_mmi
    }
}

/// Picks the highest-priority active earthquake alert inside `config.quake_alert_duration_min`
/// that has not been dismissed by the user.
pub fn select_active_alert(
    events: &[EarthquakeEvent],
    config: &AppConfig,
    now: DateTime<Utc>,
    dismissed_ids: &HashSet<String>,
) -> Option<EarthquakeEvent> {
    if !config.quake_enabled {
        return None;
    }

    let max_age = ChronoDuration::minutes(config.quake_alert_duration_min.clamp(1, 60) as i64);
    let max_future_skew = ChronoDuration::minutes(5);

    events
        .iter()
        .filter(|ev| event_matches_config(ev, config))
        .filter(|ev| !dismissed_ids.contains(&ev.id))
        .filter(|ev| {
            let age = now.signed_duration_since(ev.time);
            age <= max_age && age >= -max_future_skew
        })
        .max_by(|a, b| {
            a.estimated_mmi
                .partial_cmp(&b.estimated_mmi)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.time.cmp(&b.time))
        })
        .cloned()
}

/// Formats a concise earthquake alert line for the stacked system tray tooltip.
pub fn format_quake_tooltip_line(event: &EarthquakeEvent, config: &AppConfig) -> String {
    let (dist_val, dist_unit) = config.format_distance(event.distance_km);
    format!(
        "Quake: M{:.1} \u{00b7} {:.0} {} away",
        event.magnitude,
        dist_val.round(),
        dist_unit
    )
}

fn round_tenths(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn query_params_for_config(config: &AppConfig) -> (f64, f64) {
    if config.quake_filter_mode == "custom" {
        (
            config.quake_max_radius_km.max(500.0).min(20000.0),
            config.quake_min_magnitude.min(2.5).max(0.0),
        )
    } else {
        (1000.0, 2.5)
    }
}

fn build_event(
    id: String,
    source: &str,
    time: DateTime<Utc>,
    magnitude: f64,
    depth_km: f64,
    ev_lat: f64,
    ev_lon: f64,
    place: String,
    url: Option<String>,
    user_lat: f64,
    user_lon: f64,
    config: &AppConfig,
) -> EarthquakeEvent {
    let clean_depth = depth_km.max(0.0);
    let distance_km = haversine_distance_km(user_lat, user_lon, ev_lat, ev_lon);
    let estimated_mmi = estimate_local_mmi(magnitude, distance_km, clean_depth);
    let shaking_label = mmi_shaking_label(estimated_mmi).to_string();

    let mut event = EarthquakeEvent {
        id,
        source: source.to_string(),
        time,
        magnitude: round_tenths(magnitude),
        depth_km: round_tenths(clean_depth),
        lat: ev_lat,
        lon: ev_lon,
        distance_km: round_tenths(distance_km),
        estimated_mmi,
        shaking_label,
        place,
        url,
        matches_criteria: false,
    };
    event.matches_criteria = event_matches_config(&event, config);
    event
}

fn finalize_events(mut events: Vec<EarthquakeEvent>) -> Vec<EarthquakeEvent> {
    events.sort_by(|a, b| b.time.cmp(&a.time));
    events.truncate(MAX_EVENTS_STORED);
    events
}

/// Parses a GeoNet `/quake?MMI=1` GeoJSON response into normalized `EarthquakeEvent` records.
pub fn parse_geonet_geojson(
    data: &Value,
    user_lat: f64,
    user_lon: f64,
    config: &AppConfig,
) -> Vec<EarthquakeEvent> {
    let Some(features) = data.get("features").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let (query_radius_km, _) = query_params_for_config(config);

    let mut events = Vec::new();
    for feat in features {
        let Some(props) = feat.get("properties") else {
            continue;
        };
        if props.get("quality").and_then(|v| v.as_str()) == Some("deleted") {
            continue;
        }
        let Some(public_id) = props.get("publicID").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(time_str) = props.get("time").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(time_str) else {
            continue;
        };
        let Some(coords) = feat
            .get("geometry")
            .and_then(|g| g.get("coordinates"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        let (Some(ev_lon), Some(ev_lat)) = (
            coords.first().and_then(|v| v.as_f64()),
            coords.get(1).and_then(|v| v.as_f64()),
        ) else {
            continue;
        };
        let Some(magnitude) = props.get("magnitude").and_then(|v| v.as_f64()) else {
            continue;
        };
        let depth_km = props.get("depth").and_then(|v| v.as_f64()).unwrap_or(10.0);
        let place = props
            .get("locality")
            .and_then(|v| v.as_str())
            .unwrap_or("New Zealand")
            .to_string();

        let event = build_event(
            format!("geonet:{}", public_id),
            "GeoNet",
            dt.with_timezone(&Utc),
            magnitude,
            depth_km,
            ev_lat,
            ev_lon,
            place,
            Some(format!("https://www.geonet.org.nz/earthquake/{}", public_id)),
            user_lat,
            user_lon,
            config,
        );

        if event.distance_km <= query_radius_km || event.matches_criteria {
            events.push(event);
        }
    }

    finalize_events(events)
}

/// Parses an EMSC SeismicPortal FDSNWS JSON response into normalized `EarthquakeEvent` records.
pub fn parse_emsc_geojson(
    data: &Value,
    user_lat: f64,
    user_lon: f64,
    config: &AppConfig,
) -> Vec<EarthquakeEvent> {
    let Some(features) = data.get("features").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut events = Vec::new();
    for feat in features {
        let Some(props) = feat.get("properties") else {
            continue;
        };
        let Some(unid) = props
            .get("unid")
            .and_then(|v| v.as_str())
            .or_else(|| feat.get("id").and_then(|v| v.as_str()))
        else {
            continue;
        };
        let Some(time_str) = props.get("time").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(time_str) else {
            continue;
        };
        let coords = feat
            .get("geometry")
            .and_then(|g| g.get("coordinates"))
            .and_then(|v| v.as_array());
        let ev_lat = props
            .get("lat")
            .and_then(|v| v.as_f64())
            .or_else(|| coords.and_then(|c| c.get(1)).and_then(|v| v.as_f64()));
        let ev_lon = props
            .get("lon")
            .and_then(|v| v.as_f64())
            .or_else(|| coords.and_then(|c| c.first()).and_then(|v| v.as_f64()));
        let (Some(ev_lat), Some(ev_lon)) = (ev_lat, ev_lon) else {
            continue;
        };
        let Some(magnitude) = props.get("mag").and_then(|v| v.as_f64()) else {
            continue;
        };
        // Use `properties.depth` (positive km); EMSC's `geometry.coordinates[2]` is negated.
        let depth_km = props.get("depth").and_then(|v| v.as_f64()).unwrap_or(10.0);
        let place = props
            .get("flynn_region")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown region")
            .to_string();

        events.push(build_event(
            format!("emsc:{}", unid),
            "EMSC",
            dt.with_timezone(&Utc),
            magnitude,
            depth_km,
            ev_lat,
            ev_lon,
            place,
            Some(format!(
                "https://www.seismicportal.eu/eventdetails.html?unid={}",
                unid
            )),
            user_lat,
            user_lon,
            config,
        ));
    }

    finalize_events(events)
}

/// Parses a USGS FDSNWS GeoJSON response into normalized `EarthquakeEvent` records.
pub fn parse_usgs_geojson(
    data: &Value,
    user_lat: f64,
    user_lon: f64,
    config: &AppConfig,
) -> Vec<EarthquakeEvent> {
    let Some(features) = data.get("features").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut events = Vec::new();
    for feat in features {
        let Some(props) = feat.get("properties") else {
            continue;
        };
        let Some(id) = feat.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(time_ms) = props.get("time").and_then(|v| v.as_i64()) else {
            continue;
        };
        let Some(dt) = Utc.timestamp_millis_opt(time_ms).single() else {
            continue;
        };
        let Some(coords) = feat
            .get("geometry")
            .and_then(|g| g.get("coordinates"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        let (Some(ev_lon), Some(ev_lat)) = (
            coords.first().and_then(|v| v.as_f64()),
            coords.get(1).and_then(|v| v.as_f64()),
        ) else {
            continue;
        };
        let depth_km = coords.get(2).and_then(|v| v.as_f64()).unwrap_or(10.0);
        let Some(magnitude) = props.get("mag").and_then(|v| v.as_f64()) else {
            continue;
        };
        let place = props
            .get("place")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown location")
            .to_string();
        let url = props
            .get("url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        events.push(build_event(
            format!("usgs:{}", id),
            "USGS",
            dt,
            magnitude,
            depth_km,
            ev_lat,
            ev_lon,
            place,
            url,
            user_lat,
            user_lon,
            config,
        ));
    }

    finalize_events(events)
}

/// Parses a JMA `bosai/quake/data/list.json` array into normalized `EarthquakeEvent` records.
pub fn parse_jma_list_json(
    data: &Value,
    user_lat: f64,
    user_lon: f64,
    config: &AppConfig,
) -> Vec<EarthquakeEvent> {
    let Some(items) = data.as_array() else {
        return Vec::new();
    };
    let (query_radius_km, _) = query_params_for_config(config);

    let mut seen_eids = HashSet::new();
    let mut events = Vec::new();

    for item in items {
        let Some(eid) = item
            .get("eid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if seen_eids.contains(eid) {
            continue;
        }
        let Some(at_str) = item
            .get("at")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(at_str) else {
            continue;
        };
        let Some(cod) = item.get("cod").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((ev_lat, ev_lon, depth_km)) = parse_iso6709_cod(cod) else {
            continue;
        };
        let mag_opt = item.get("mag").and_then(|v| {
            v.as_str()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .or_else(|| v.as_f64())
        });
        let Some(magnitude) = mag_opt else {
            continue;
        };

        seen_eids.insert(eid.to_string());

        let place = item
            .get("en_anm")
            .and_then(|v| v.as_str())
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("anm")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "Japan".to_string());

        let event = build_event(
            format!("jma:{}", eid),
            "JMA",
            dt.with_timezone(&Utc),
            magnitude,
            depth_km,
            ev_lat,
            ev_lon,
            place,
            Some("https://www.jma.go.jp/bosai/quake/#lang=en".to_string()),
            user_lat,
            user_lon,
            config,
        );

        if event.distance_km <= query_radius_km || event.matches_criteria {
            events.push(event);
        }
    }

    finalize_events(events)
}

/// Async HTTP client for fetching normalized earthquake feeds with automatic provider fallback.
pub struct EarthquakeService {
    client: Client,
}

impl EarthquakeService {
    /// Creates a new `EarthquakeService` with a 10-second timeout and descriptive `User-Agent`.
    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(REQUEST_USER_AGENT)
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { client }
    }

    /// Fetches earthquakes according to `config.quake_provider` (`"auto"`, `"usgs"`, `"emsc"`, `"jma"`, `"geonet"`).
    ///
    /// Returns `(provider_display_name, events)`.
    pub async fn fetch(
        &self,
        lat: f64,
        lon: f64,
        config: &AppConfig,
    ) -> Result<(String, Vec<EarthquakeEvent>), String> {
        let candidates: Vec<&str> = match config.quake_provider.as_str() {
            "geonet" => vec!["geonet"],
            "jma" => vec!["jma"],
            "emsc" => vec!["emsc"],
            "usgs" => vec!["usgs"],
            _ if is_in_new_zealand(lat, lon) => vec!["geonet", "emsc", "usgs"],
            _ if is_in_japan(lat, lon) => vec!["jma", "emsc", "usgs"],
            _ if is_in_north_america(lat, lon) => vec!["usgs", "emsc"],
            _ => vec!["emsc", "usgs"],
        };

        let mut last_err = String::from("No earthquake provider succeeded");
        for provider in candidates {
            let res = match provider {
                "geonet" => self
                    .fetch_geonet(lat, lon, config)
                    .await
                    .map(|evs| ("GeoNet".to_string(), evs)),
                "jma" => self
                    .fetch_jma(lat, lon, config)
                    .await
                    .map(|evs| ("JMA".to_string(), evs)),
                "emsc" => self
                    .fetch_emsc(lat, lon, config)
                    .await
                    .map(|evs| ("EMSC".to_string(), evs)),
                _ => self
                    .fetch_usgs(lat, lon, config)
                    .await
                    .map(|evs| ("USGS".to_string(), evs)),
            };

            match res {
                Ok(ok) => return Ok(ok),
                Err(e) => last_err = e,
            }
        }

        Err(last_err)
    }

    async fn fetch_jma(
        &self,
        user_lat: f64,
        user_lon: f64,
        config: &AppConfig,
    ) -> Result<Vec<EarthquakeEvent>, String> {
        let resp = self
            .client
            .get("https://www.jma.go.jp/bosai/quake/data/list.json")
            .send()
            .await
            .map_err(|e| format!("JMA request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("JMA returned HTTP {}", resp.status()));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("JMA JSON error: {}", e))?;
        Ok(parse_jma_list_json(&data, user_lat, user_lon, config))
    }

    async fn fetch_geonet(
        &self,
        user_lat: f64,
        user_lon: f64,
        config: &AppConfig,
    ) -> Result<Vec<EarthquakeEvent>, String> {
        let resp = self
            .client
            .get("https://api.geonet.org.nz/quake?MMI=1")
            .header("Accept", "application/vnd.geo+json;version=2")
            .send()
            .await
            .map_err(|e| format!("GeoNet request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("GeoNet returned HTTP {}", resp.status()));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("GeoNet JSON error: {}", e))?;
        Ok(parse_geonet_geojson(&data, user_lat, user_lon, config))
    }

    async fn fetch_emsc(
        &self,
        user_lat: f64,
        user_lon: f64,
        config: &AppConfig,
    ) -> Result<Vec<EarthquakeEvent>, String> {
        let (radius_km, min_mag) = query_params_for_config(config);
        let max_radius_deg = (radius_km / 111.195).clamp(0.1, 180.0);
        let start = (Utc::now() - ChronoDuration::days(DEFAULT_FEED_LOOKBACK_DAYS))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();

        let url = format!(
            "https://www.seismicportal.eu/fdsnws/event/1/query?format=json&limit={}&lat={:.4}&lon={:.4}&maxradius={:.3}&minmag={:.1}&start={}",
            MAX_EVENTS_STORED, user_lat, user_lon, max_radius_deg, min_mag, start
        );
        let resp = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("EMSC request failed: {}", e))?;

        if resp.status().as_u16() == 204 {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            return Err(format!("EMSC returned HTTP {}", resp.status()));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("EMSC JSON error: {}", e))?;
        Ok(parse_emsc_geojson(&data, user_lat, user_lon, config))
    }

    async fn fetch_usgs(
        &self,
        user_lat: f64,
        user_lon: f64,
        config: &AppConfig,
    ) -> Result<Vec<EarthquakeEvent>, String> {
        let (radius_km, min_mag) = query_params_for_config(config);
        let clamped_radius_km = radius_km.clamp(10.0, 20001.5);
        let start = (Utc::now() - ChronoDuration::days(DEFAULT_FEED_LOOKBACK_DAYS))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();

        let url = format!(
            "https://earthquake.usgs.gov/fdsnws/event/1/query?format=geojson&limit={}&orderby=time&latitude={:.4}&longitude={:.4}&maxradiuskm={:.1}&minmagnitude={:.1}&starttime={}",
            MAX_EVENTS_STORED, user_lat, user_lon, clamped_radius_km, min_mag, start
        );
        let resp = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("USGS request failed: {}", e))?;

        if resp.status().as_u16() == 204 {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            return Err(format!("USGS returned HTTP {}", resp.status()));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("USGS JSON error: {}", e))?;
        Ok(parse_usgs_geojson(&data, user_lat, user_lon, config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_haversine_distance_havelock_north_to_dannevirke() {
        // Havelock North (-39.67, 176.88) to ~20 km SW of Dannevirke (-40.36, 175.99)
        let d = haversine_distance_km(-39.67, 176.88, -40.36, 175.99);
        assert!((d - 107.0).abs() < 5.0, "Expected ~107 km, got {}", d);
        assert!(haversine_distance_km(-39.67, 176.88, -39.67, 176.88) < 0.01);
    }

    #[test]
    fn test_estimate_local_mmi_allen_wald_worden_2012() {
        // Shallow local M4.5 (20 km away, 10 km deep) should feel Light (MMI ~4.2).
        let shallow = estimate_local_mmi(4.5, 20.0, 10.0);
        assert!((3.8..=4.6).contains(&shallow), "shallow={}", shallow);
        assert_eq!(mmi_shaking_label(shallow), "Light");

        // Deep M4.5 (20 km away, 150 km deep) attenuates sharply (MMI < 2.0, Not felt).
        let deep = estimate_local_mmi(4.5, 20.0, 150.0);
        assert!(deep < 2.0, "deep={}", deep);
        assert_eq!(mmi_shaking_label(deep), "Not felt");

        // Close M3.6 (10 km away, 10 km deep) is felt Weak/Light; 100 km away is Not felt.
        assert!(estimate_local_mmi(3.6, 10.0, 10.0) >= 3.0);
        assert!(estimate_local_mmi(3.6, 100.0, 10.0) < 2.0);

        // Large regional M6.5 (200 km away, 20 km deep) is still Light (~4.0) and triggers alerts.
        let regional = estimate_local_mmi(6.5, 200.0, 20.0);
        assert!((3.5..=4.6).contains(&regional), "regional={}", regional);
    }

    #[test]
    fn test_parse_geonet_emsc_and_usgs_schemas() {
        let cfg = AppConfig::default();

        // GeoNet fixture (lowercase `mmi`, skips `quality == "deleted"`).
        let geonet = json!({
            "type": "FeatureCollection",
            "features": [
                {
                    "geometry": { "coordinates": [176.95, -39.65] },
                    "properties": {
                        "publicID": "2027p001",
                        "time": "2027-01-01T10:00:00Z",
                        "depth": 12.0,
                        "magnitude": 4.2,
                        "mmi": 4,
                        "locality": "10 km east of Havelock North",
                        "quality": "best"
                    }
                },
                {
                    "geometry": { "coordinates": [176.95, -39.65] },
                    "properties": {
                        "publicID": "2027p002",
                        "time": "2027-01-01T09:00:00Z",
                        "depth": 12.0,
                        "magnitude": 5.0,
                        "mmi": 5,
                        "locality": "Deleted",
                        "quality": "deleted"
                    }
                }
            ]
        });
        let gn_evs = parse_geonet_geojson(&geonet, -39.67, 176.88, &cfg);
        assert_eq!(gn_evs.len(), 1);
        assert_eq!(gn_evs[0].id, "geonet:2027p001");
        assert!(gn_evs[0].matches_criteria);
        assert_eq!(gn_evs[0].depth_km, 12.0);
        assert!(gn_evs[0].url.as_deref().unwrap().contains("geonet.org.nz"));

        // EMSC fixture (positive `properties.depth`, NOT negative `geometry.coordinates[2]`).
        let emsc = json!({
            "features": [
                {
                    "id": "20270101_0000118",
                    "geometry": { "coordinates": [176.9, -39.6, -15.0] },
                    "properties": {
                        "unid": "20270101_0000118",
                        "time": "2027-01-01T08:35:27Z",
                        "lat": -39.6,
                        "lon": 176.9,
                        "depth": 15.0,
                        "mag": 4.0,
                        "flynn_region": "NORTH ISLAND OF NEW ZEALAND"
                    }
                }
            ]
        });
        let emsc_evs = parse_emsc_geojson(&emsc, -39.67, 176.88, &cfg);
        assert_eq!(emsc_evs.len(), 1);
        assert_eq!(emsc_evs[0].depth_km, 15.0);
        assert_eq!(emsc_evs[0].source, "EMSC");

        // USGS fixture (Unix ms timestamp + depth in coordinates[2]).
        let usgs = json!({
            "features": [
                {
                    "id": "nc75486511",
                    "geometry": { "coordinates": [-122.42, 37.77, 8.5] },
                    "properties": {
                        "mag": 3.8,
                        "place": "2 km W of San Francisco, CA",
                        "time": 1798790740690i64,
                        "url": "https://earthquake.usgs.gov/earthquakes/eventpage/nc75486511"
                    }
                }
            ]
        });
        let usgs_evs = parse_usgs_geojson(&usgs, 37.77, -122.42, &cfg);
        assert_eq!(usgs_evs.len(), 1);
        assert_eq!(usgs_evs[0].id, "usgs:nc75486511");
        assert_eq!(usgs_evs[0].depth_km, 8.5);
        assert!(usgs_evs[0].matches_criteria);
    }

    #[test]
    fn test_event_filtering_and_active_alert_selection() {
        let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();
        let mut cfg = AppConfig::default();
        cfg.quake_enabled = true;
        cfg.quake_alert_duration_min = 15;

        let recent_felt = EarthquakeEvent {
            id: "e1".to_string(),
            source: "GeoNet".to_string(),
            time: now - ChronoDuration::minutes(5),
            magnitude: 4.1,
            depth_km: 15.0,
            lat: -39.67,
            lon: 176.88,
            distance_km: 10.0,
            estimated_mmi: 4.2,
            shaking_label: "Light".to_string(),
            place: "Near town".to_string(),
            url: None,
            matches_criteria: true,
        };
        let expired = EarthquakeEvent {
            id: "e2".to_string(),
            time: now - ChronoDuration::minutes(20),
            ..recent_felt.clone()
        };

        let dismissed = HashSet::new();
        assert_eq!(
            select_active_alert(&[recent_felt.clone(), expired.clone()], &cfg, now, &dismissed)
                .map(|e| e.id),
            Some("e1".to_string())
        );

        let mut dismissed_e1 = HashSet::new();
        dismissed_e1.insert("e1".to_string());
        assert_eq!(
            select_active_alert(&[recent_felt.clone(), expired], &cfg, now, &dismissed_e1),
            None
        );

        // Custom mode enforces mag, radius, and depth (700 = unlimited).
        cfg.quake_filter_mode = "custom".to_string();
        cfg.quake_min_magnitude = 4.0;
        cfg.quake_max_radius_km = 50.0;
        cfg.quake_max_depth_km = 10.0;
        assert!(!event_matches_config(&recent_felt, &cfg));
        cfg.quake_max_depth_km = UNLIMITED_DEPTH_KM;
        assert!(event_matches_config(&recent_felt, &cfg));

        assert_eq!(
            format_quake_tooltip_line(&recent_felt, &cfg),
            "Quake: M4.1 \u{00b7} 10 km away"
        );
        cfg.quake_distance_unit = "mi".to_string();
        assert_eq!(
            format_quake_tooltip_line(&recent_felt, &cfg),
            "Quake: M4.1 \u{00b7} 6 mi away"
        );
    }

    #[test]
    fn test_parse_iso6709_cod_and_jma_list_json() {
        assert_eq!(
            parse_iso6709_cod("+36.7+140.6-10000/"),
            Some((36.7, 140.6, 10.0))
        );
        assert_eq!(
            parse_iso6709_cod("+32.3+130.5+0/"),
            Some((32.3, 130.5, 0.0))
        );
        assert_eq!(
            parse_iso6709_cod("+38.7+141.3-110000/"),
            Some((38.7, 141.3, 110.0))
        );
        assert_eq!(parse_iso6709_cod(""), None);
        assert_eq!(parse_iso6709_cod("invalid"), None);

        let cfg = AppConfig::default();
        let jma = json!([
            {
                "eid": "20270101152039",
                "at": "2027-01-01T15:13:00+09:00",
                "cod": "",
                "mag": "",
                "en_anm": ""
            },
            {
                "eid": "20270101152039",
                "at": "2027-01-01T15:13:00+09:00",
                "cod": "+36.7+140.6-10000/",
                "mag": "4.2",
                "anm": "茨城県北部",
                "en_anm": "Northern  Ibaraki  Prefecture"
            },
            {
                "eid": "20270101152039",
                "at": "2027-01-01T15:13:00+09:00",
                "cod": "+36.7+140.6-10000/",
                "mag": "4.1",
                "en_anm": "Duplicate Older Bulletin"
            }
        ]);

        let events = parse_jma_list_json(&jma, 36.5, 140.5, &cfg);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, "jma:20270101152039");
        assert_eq!(events[0].source, "JMA");
        assert_eq!(events[0].magnitude, 4.2);
        assert_eq!(events[0].depth_km, 10.0);
        assert_eq!(events[0].place, "Northern Ibaraki Prefecture");
        assert!(events[0].matches_criteria);
        assert_eq!(
            events[0].url.as_deref(),
            Some("https://www.jma.go.jp/bosai/quake/#lang=en")
        );
    }

    #[test]
    fn test_regional_routing_boxes() {
        assert!(is_in_new_zealand(-39.67, 176.88));
        assert!(is_in_new_zealand(-41.29, 174.78));
        assert!(!is_in_new_zealand(37.77, -122.42));
        assert!(!is_in_new_zealand(51.50, -0.12));

        assert!(is_in_north_america(37.77, -122.42)); // San Francisco
        assert!(is_in_north_america(43.65, -79.38)); // Toronto
        assert!(is_in_north_america(21.31, -157.86)); // Honolulu
        assert!(is_in_north_america(61.22, -149.90)); // Anchorage
        assert!(is_in_north_america(19.43, -99.13)); // Mexico City
        assert!(!is_in_north_america(51.50, -0.12)); // London
        assert!(!is_in_north_america(-33.86, 151.20)); // Sydney

        assert!(is_in_japan(35.68, 139.65)); // Tokyo
        assert!(is_in_japan(34.69, 135.50)); // Osaka
        assert!(is_in_japan(26.21, 127.68)); // Naha / Okinawa
        assert!(!is_in_japan(37.57, 126.98)); // Seoul
        assert!(!is_in_japan(35.18, 129.07)); // Busan
        assert!(!is_in_japan(25.03, 121.56)); // Taipei
        assert!(!is_in_japan(-33.86, 151.20)); // Sydney
    }
}
