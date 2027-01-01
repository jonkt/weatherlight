//! Shared IPC data transfer objects (DTOs) exchanged between Rust and the frontend UI.
//!
//! All structs here serialize directly to JSON across Tauri's command/event bridge.
//! Multi-word fields use `#[serde(rename_all = "camelCase")]` to match JavaScript
//! conventions in `src/settings.js` and `src/api.js`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Astronomical sunrise and sunset timestamps in UTC for the active location.
///
/// Either field may be `None` in polar latitudes during midnight sun / polar night
/// or when an upstream provider omits astronomy metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SunTimes {
    /// Next or current day's sunrise timestamp in UTC.
    pub sunrise: Option<DateTime<Utc>>,
    /// Next or current day's sunset timestamp in UTC.
    pub sunset: Option<DateTime<Utc>>,
}

/// Complete normalized weather snapshot produced by `WeatherService` and cached in `AppState`.
///
/// Regardless of whether Open-Meteo, OpenWeatherMap, or `"both"` (Smart Blend) fetched the data,
/// downstream modules (color calculation, Busylight controller, tray icon, and Diagnostics UI)
/// consume this uniform shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WeatherState {
    /// Effective temperature in degrees Celsius (already adjusted for the configured `tempHorizon`).
    pub temperature: f64,
    /// `true` if precipitation meets threshold within the configured `precipHorizon`.
    pub has_precipitation: bool,
    /// Human-readable 24-hour tooltip/Diagnostics summary of current or upcoming precipitation
    /// (e.g., `"Light rain starting at 6:00 PM"` or `"Light rain until 5:00 PM"`), independent of `precipHorizon`.
    #[serde(default)]
    pub precip_summary: Option<String>,
    /// Human-readable location label returned by geocoding or IP lookup (e.g., `"Havelock North, ..."`).
    pub location_name: String,
    /// Resolved latitude in decimal degrees (used for regional earthquake monitoring).
    #[serde(default)]
    pub lat: Option<f64>,
    /// Resolved longitude in decimal degrees (used for regional earthquake monitoring).
    #[serde(default)]
    pub lon: Option<f64>,
    /// UTC sunrise/sunset timestamps used for night-mode detection and settings display.
    pub sun_times: SunTimes,
    /// `true` when the active schedule (sunrise..sunset or custom off-hours) is currently in effect.
    pub is_night: bool,
    /// Friendly name of the provider that produced this snapshot
    /// (`"Open-Meteo"`, `"OpenWeatherMap"`, or `"Combined (Open-Meteo + OWM)"`).
    pub provider: String,
    /// Timestamp when this weather snapshot was fetched and processed.
    pub last_updated: DateTime<Utc>,
    /// Upcoming hourly or 3-hour forecast entries displayed in the Diagnostics forecast table.
    pub debug_forecast: Vec<ForecastItem>,
    /// Individual and blended feed snapshots populated in Smart Blend (`"both"`) mode for
    /// side-by-side inspection on the Diagnostics tabs.
    #[serde(default)]
    pub provider_feeds: Vec<ProviderFeedSnapshot>,
}

/// Individual upstream or blended feed snapshot exposed to Diagnostics Mode when Smart Blend is active.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderFeedSnapshot {
    /// Feed key (`"blended"`, `"open-meteo"`, or `"openweathermap"`).
    pub id: String,
    /// Display label shown on the Diagnostics tab (`"Smart Blend"`, `"Open-Meteo"`, `"OpenWeatherMap"`).
    pub name: String,
    /// Effective horizon temperature in degrees Celsius for this feed.
    pub temperature: f64,
    /// Whether precipitation was triggered within the configured horizon on this feed.
    pub has_precipitation: bool,
    /// Formatted precipitation alert string for this feed, if triggered.
    #[serde(default)]
    pub precip_summary: Option<String>,
    /// Upcoming forecast slots (`24 x 1h` for Smart Blend / Open-Meteo, `16 x 3h` for OpenWeatherMap).
    pub forecast: Vec<ForecastItem>,
}

/// Single future forecast slot rendered in the Diagnostics Mode forecast table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ForecastItem {
    /// Forecast timestamp in UTC (rendered in the browser's local timezone on the frontend).
    pub time: DateTime<Utc>,
    /// Temperature in degrees Celsius for this forecast slot.
    pub temp: f64,
    /// Probability of precipitation (`0.0` to `100.0` percentage).
    pub precip_prob: f64,
    /// Dominant precipitation type label (e.g., `"Rain"`, `"Snow"`, `"Showers"`, or `"None"`).
    pub precip_type: String,
    /// Hourly liquid precipitation rate (rain + showers) in `mm/hr` for this slot.
    #[serde(default)]
    pub rain_mm_hr: f64,
    /// Hourly snowfall rate in `mm/hr` for this slot.
    #[serde(default)]
    pub snow_mm_hr: f64,
}

/// Automatic geolocation coordinates and city label resolved via IP lookup (`ip-api.com`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocationDetectResult {
    /// Latitude in decimal degrees.
    pub lat: f64,
    /// Longitude in decimal degrees.
    pub lon: f64,
    /// Resolved city or town name.
    pub city: String,
    /// Resolved country name.
    pub country: String,
}

/// Result returned to the Settings UI when validating a user-entered location string.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocationValidationResult {
    /// `true` if the location resolved cleanly on the selected weather provider.
    pub valid: bool,
    /// Canonical display name (e.g., `"Austin, Texas, United States"`) when valid.
    pub name: Option<String>,
    /// User-friendly error explanation when invalid or missing an API key.
    pub error: Option<String>,
}

/// USB HID metadata for the currently connected Kuando Busylight device, shown in Diagnostics Mode.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfoResult {
    /// USB product descriptor string reported by HID (e.g., `"BUSYLIGHT OMEGA"`).
    pub product: Option<String>,
    /// OS-specific HID device path string used to open the endpoint.
    pub path: Option<String>,
    /// USB Vendor ID (`0x27bb` / `10171` for Plenom/Kuando or legacy `0x04d8`).
    pub vendor_id: u16,
    /// USB Product ID reported by HID enumeration.
    pub product_id: u16,
}

/// Manual test override parameters sent from Diagnostics Mode when testing colors and pulsing live.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManualState {
    /// Simulated temperature in degrees Celsius (`-50.0..=70.0`).
    pub temp: f64,
    /// Whether the precipitation pulse animation should run during manual testing.
    pub pulse: bool,
    /// Full breathing cycle duration in milliseconds (matches `AppConfig::pulse_speed`).
    pub pulse_speed: u64,
    /// Maximum LED brightness percentage (`0..=100`).
    pub max_brightness: u8,
}

/// Normalized earthquake event produced by USGS, EMSC, JMA, or GeoNet.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EarthquakeEvent {
    /// Source-prefixed unique event ID (e.g., `"geonet:2027p001127"`).
    pub id: String,
    /// Upstream catalog name (`"USGS"`, `"EMSC"`, `"JMA"`, or `"GeoNet"`).
    pub source: String,
    /// Origin timestamp in UTC.
    pub time: DateTime<Utc>,
    /// Reported earthquake magnitude (preferred/moment/local scale from provider).
    pub magnitude: f64,
    /// Hypocentral depth in kilometers (`>= 0.0`).
    pub depth_km: f64,
    /// Epicenter latitude in decimal degrees.
    pub lat: f64,
    /// Epicenter longitude in decimal degrees.
    pub lon: f64,
    /// Great-circle surface distance from the user's configured location in kilometers.
    pub distance_km: f64,
    /// Estimated local Modified Mercalli Intensity (Allen, Wald & Worden 2012).
    pub estimated_mmi: f64,
    /// Plain-language shaking descriptor derived from `estimated_mmi`.
    pub shaking_label: String,
    /// Human-readable region or locality description.
    pub place: String,
    /// Link to the upstream event detail page, if available.
    pub url: Option<String>,
    /// Whether this event satisfies the user's active earthquake alert filter.
    pub matches_criteria: bool,
}

/// Cached earthquake monitoring state shared across the tray menu, Configuration feed, and Diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EarthquakeState {
    /// Provider name that produced `events` (e.g., `"USGS"`, `"EMSC"`, `"JMA"`, or `"GeoNet"`).
    pub source_name: String,
    /// Timestamp when the earthquake feed was last refreshed.
    pub last_updated: DateTime<Utc>,
    /// Recent normalized earthquake events (newest first).
    pub events: Vec<EarthquakeEvent>,
    /// Currently active un-dismissed alert within `quake_alert_duration_min`, if any.
    pub active_alert: Option<EarthquakeEvent>,
    /// Last fetch error message, if the most recent refresh failed.
    pub error: Option<String>,
}

fn default_signal_flashes() -> u8 {
    4
}

fn default_distance_unit() -> String {
    "km".to_string()
}

/// Payload sent from Diagnostics Mode to preview the configured earthquake light/tone/toast alert.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManualQuakeTest {
    /// Pattern key (`"solid"`, `"pulse"`, `"fast_pulse"`, `"strobe"`, `"signal"`, `"alternating"`).
    pub light_pattern: String,
    /// Primary hex color (e.g., `"#ff0000"`).
    pub color: String,
    /// Secondary hex color for `"alternating"` mode (e.g., `"#ffffff"`).
    pub secondary_color: String,
    /// Base brightness percentage (`10..=100`).
    pub max_brightness: u8,
    /// When `true`, forces `100%` brightness during the alert preview.
    pub full_brightness: bool,
    /// Whether to play the Busylight chime during the preview.
    pub sound_enabled: bool,
    /// Kuando built-in ringtone identifier.
    pub sound_tone: String,
    /// Kuando hardware volume (`1..=7`).
    pub sound_volume: u8,
    /// Duration in seconds for the preview tone (`0` = continuous until stopped/manual exit).
    #[serde(default)]
    pub sound_duration_sec: u64,
    /// Number of flashes per burst when previewing the `"signal"` pattern.
    #[serde(default = "default_signal_flashes")]
    pub signal_flashes: u8,
    /// Distance unit used in the sample Windows notification (`"km"` or `"mi"`).
    #[serde(default = "default_distance_unit")]
    pub distance_unit: String,
    /// Whether to also emit a test Windows notification.
    pub notify_windows: bool,
}
