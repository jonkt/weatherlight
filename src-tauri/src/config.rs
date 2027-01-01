//! Persistent application configuration management.
//!
//! `AppConfig` stores user preferences (weather provider, location, brightness,
//! pulsing cadence, and forecast horizons) as pretty-printed camelCase JSON inside
//! the OS application data directory (`%APPDATA%\WeatherLight\config.json` on Windows).
//!
//! Using `#[serde(rename_all = "camelCase", default)]` guarantees backward and forward
//! compatibility: partial or older config files seamlessly fall back to `AppConfig::default()`
//! for any missing keys, and serialized fields match the JavaScript frontend object layout.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// User configuration persisted to disk and cached in `AppState`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    /// Selected upstream weather API: `"open-meteo"` (default, keyless), `"openweathermap"`,
    /// or `"both"` (Smart Blend combining Open-Meteo hourly + OpenWeatherMap live/3h feeds).
    pub provider: String,
    /// Display temperature unit for tray tooltips and UI labels: `"C"` or `"F"`.
    /// Note: all internal calculations and color mappings operate in Celsius.
    pub unit: String,
    /// When `true`, resolves approximate coordinates via IP geolocation instead of `location`.
    pub auto_location: bool,
    /// When `true`, WeatherLight registers itself to launch automatically at OS login.
    pub auto_start: bool,
    /// User-entered city/region string used when `auto_location` is `false`.
    pub location: String,
    /// Optional OpenWeatherMap API key (required when `provider` is `"openweathermap"` or `"both"`).
    pub api_key: String,
    /// Enables breathing pulse animation on the Busylight when precipitation is detected.
    pub pulse: bool,
    /// Full breathing pulse cycle period in milliseconds (default `5000` ms).
    pub pulse_speed: u64,
    /// Maximum hardware LED brightness percentage (`0..=100`, default `60`).
    pub max_brightness: u8,
    /// Enables dimming and starry tray indicator on the configured off-hours schedule.
    pub sunset_sunrise: bool,
    /// Schedule type for turning off the light: `"sunset"` or `"custom"`.
    pub night_mode_type: String,
    /// Custom schedule turn-off time in 24-hour `"HH:MM"` local time.
    pub night_start_time: String,
    /// Custom schedule turn-on time in 24-hour `"HH:MM"` local time.
    pub night_end_time: String,
    /// Temperature lookahead mode: `"current"`, `"short_high"`, `"today_high"`, or `"day_high"`.
    pub temp_horizon: String,
    /// Precipitation lookahead mode: `"immediate"`, `"short"`, `"today"`, `"day"`, or `"none"`.
    pub precip_horizon: String,
    /// Enables nearby earthquake awareness alerts.
    pub quake_enabled: bool,
    /// Earthquake catalog source: `"auto"`, `"usgs"`, `"emsc"`, `"jma"`, or `"geonet"`.
    pub quake_provider: String,
    /// Filtering mode: `"felt"` (Allen–Wald–Worden MMI) or `"custom"` (mag/radius/depth).
    pub quake_filter_mode: String,
    /// Display unit for earthquake distance and depth: `"km"` or `"mi"`.
    pub quake_distance_unit: String,
    /// Minimum estimated local MMI shaking threshold in `"felt"` mode.
    pub quake_min_mmi: f64,
    /// Minimum magnitude threshold in `"custom"` mode.
    pub quake_min_magnitude: f64,
    /// Maximum surface distance from the user's location in km in `"custom"` mode.
    pub quake_max_radius_km: f64,
    /// Maximum hypocentral depth in km in `"custom"` mode (`>= 700.0` means unlimited).
    pub quake_max_depth_km: f64,
    /// Duration in minutes (`1..=60`) an active earthquake alert remains lit.
    pub quake_alert_duration_min: u64,
    /// Light animation pattern: `"solid"`, `"pulse"`, `"fast_pulse"`, `"strobe"`, `"signal"`, or `"alternating"`.
    pub quake_light_pattern: String,
    /// Primary hex color for earthquake alerts.
    pub quake_color: String,
    /// Secondary hex color used when `quake_light_pattern == "alternating"`.
    pub quake_secondary_color: String,
    /// When `true`, overrides `max_brightness` to `100%` during earthquake alerts.
    pub quake_full_brightness: bool,
    /// When `true`, allows earthquake alerts to illuminate even during scheduled Night Mode.
    pub quake_break_night_mode: bool,
    /// Enables an audible tone on Omega/Alpha Busylights when an earthquake triggers.
    pub quake_sound_enabled: bool,
    /// Audible tone duration in seconds (`0` = match alert duration; otherwise fixed duration).
    pub quake_sound_duration_sec: u64,
    /// Built-in Kuando ringtone key (e.g., `"kuando_train"`).
    pub quake_sound_tone: String,
    /// Kuando hardware speaker volume (`1..=7`).
    pub quake_sound_volume: u8,
    /// Enables a Windows system tray toast notification when an earthquake triggers.
    pub quake_notify_windows: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            provider: "open-meteo".to_string(),
            unit: "C".to_string(),
            auto_location: true,
            auto_start: false,
            location: String::new(),
            api_key: String::new(),
            pulse: true,
            pulse_speed: 5000,
            max_brightness: 60,
            sunset_sunrise: false,
            night_mode_type: "sunset".to_string(),
            night_start_time: "22:00".to_string(),
            night_end_time: "07:00".to_string(),
            temp_horizon: "current".to_string(),
            precip_horizon: "immediate".to_string(),
            quake_enabled: false,
            quake_provider: "auto".to_string(),
            quake_filter_mode: "felt".to_string(),
            quake_distance_unit: "km".to_string(),
            quake_min_mmi: 3.0,
            quake_min_magnitude: 4.0,
            quake_max_radius_km: 150.0,
            quake_max_depth_km: 700.0,
            quake_alert_duration_min: 15,
            quake_light_pattern: "alternating".to_string(),
            quake_color: "#ff0000".to_string(),
            quake_secondary_color: "#ffffff".to_string(),
            quake_full_brightness: true,
            quake_break_night_mode: false,
            quake_sound_enabled: false,
            quake_sound_duration_sec: 0,
            quake_sound_tone: "kuando_train".to_string(),
            quake_sound_volume: 3,
            quake_notify_windows: true,
        }
    }
}

impl AppConfig {
    /// Returns `true` when the selected provider requires an OpenWeatherMap API key
    /// (`"openweathermap"` or `"both"`).
    pub fn requires_api_key(&self) -> bool {
        self.provider == "openweathermap" || self.provider == "both"
    }

    /// Persists this configuration to disk as formatted JSON.
    pub fn save(&self) -> Result<(), String> {
        let path = get_config_path();
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Converts an internal Celsius temperature into the user's configured display unit (`"C"` or `"F"`).
    pub fn format_temperature(&self, temp_c: f64) -> f64 {
        if self.unit.eq_ignore_ascii_case("F") {
            (temp_c * 9.0 / 5.0) + 32.0
        } else {
            temp_c
        }
    }

    /// Converts an internal distance in kilometers into `self.quake_distance_unit` (`"mi"` or `"km"`).
    pub fn format_distance(&self, km: f64) -> (f64, &'static str) {
        if self.quake_distance_unit.eq_ignore_ascii_case("mi") {
            (km * 0.621371, "mi")
        } else {
            (km, "km")
        }
    }
}

/// Resolves the platform-specific config file path (`<DATA_DIR>/WeatherLight/config.json`).
///
/// Ensures the parent directory exists before returning the path.
pub fn get_config_path() -> PathBuf {
    let mut path = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    path.push("WeatherLight");

    if !path.exists() {
        let _ = fs::create_dir_all(&path);
    }

    path.push("config.json");
    path
}

/// Loads `AppConfig` from disk, falling back to `AppConfig::default()` if missing or malformed.
pub fn load_config() -> AppConfig {
    let path = get_config_path();
    if let Ok(data) = fs::read_to_string(path) {
        if let Ok(config) = serde_json::from_str(&data) {
            return config;
        }
    }
    AppConfig::default()
}

/// Convenience wrapper for saving an `AppConfig` instance to disk.
pub fn save_config(config: &AppConfig) -> Result<(), String> {
    config.save()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config_values() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.provider, "open-meteo");
        assert_eq!(cfg.unit, "C");
        assert!(cfg.auto_location);
        assert!(!cfg.auto_start);
        assert!(cfg.pulse);
        assert_eq!(cfg.pulse_speed, 5000);
        assert_eq!(cfg.max_brightness, 60);
        assert!(!cfg.sunset_sunrise);
        assert_eq!(cfg.night_mode_type, "sunset");
        assert_eq!(cfg.night_start_time, "22:00");
        assert_eq!(cfg.night_end_time, "07:00");
        assert_eq!(cfg.temp_horizon, "current");
        assert_eq!(cfg.precip_horizon, "immediate");
        assert!(!cfg.quake_enabled);
        assert_eq!(cfg.quake_provider, "auto");
        assert_eq!(cfg.quake_filter_mode, "felt");
        assert_eq!(cfg.quake_distance_unit, "km");
        assert_eq!(cfg.quake_min_mmi, 3.0);
        assert_eq!(cfg.quake_min_magnitude, 4.0);
        assert_eq!(cfg.quake_max_radius_km, 150.0);
        assert_eq!(cfg.quake_max_depth_km, 700.0);
        assert_eq!(cfg.quake_alert_duration_min, 15);
        assert_eq!(cfg.quake_light_pattern, "alternating");
        assert_eq!(cfg.quake_color, "#ff0000");
        assert_eq!(cfg.quake_secondary_color, "#ffffff");
        assert!(cfg.quake_full_brightness);
        assert!(!cfg.quake_break_night_mode);
        assert!(!cfg.quake_sound_enabled);
        assert_eq!(cfg.quake_sound_duration_sec, 0);
        assert_eq!(cfg.quake_sound_tone, "kuando_train");
        assert_eq!(cfg.quake_sound_volume, 3);
        assert!(cfg.quake_notify_windows);
        assert_eq!(cfg.format_distance(100.0), (100.0, "km"));
    }

    #[test]
    fn test_config_camel_case_json_roundtrip() {
        let mut cfg = AppConfig::default();
        cfg.provider = "openweathermap".to_string();
        cfg.unit = "F".to_string();
        // Temperature unit alone must not change earthquake distance unit.
        assert_eq!(cfg.format_distance(100.0), (100.0, "km"));
        cfg.auto_start = true;
        cfg.max_brightness = 85;
        cfg.night_mode_type = "custom".to_string();
        cfg.night_start_time = "21:30".to_string();
        cfg.night_end_time = "06:45".to_string();
        cfg.temp_horizon = "today_high".to_string();
        cfg.quake_enabled = true;
        cfg.quake_provider = "geonet".to_string();
        cfg.quake_filter_mode = "custom".to_string();
        cfg.quake_distance_unit = "mi".to_string();
        cfg.quake_alert_duration_min = 25;
        cfg.quake_break_night_mode = true;
        cfg.quake_sound_enabled = true;
        cfg.quake_sound_duration_sec = 30;

        let json = serde_json::to_string(&cfg).expect("serialize AppConfig");
        assert!(json.contains("\"autoLocation\""));
        assert!(json.contains("\"autoStart\":true"));
        assert!(json.contains("\"maxBrightness\":85"));
        assert!(json.contains("\"nightModeType\":\"custom\""));
        assert!(json.contains("\"nightStartTime\":\"21:30\""));
        assert!(json.contains("\"nightEndTime\":\"06:45\""));
        assert!(json.contains("\"tempHorizon\":\"today_high\""));
        assert!(json.contains("\"quakeEnabled\":true"));
        assert!(json.contains("\"quakeProvider\":\"geonet\""));
        assert!(json.contains("\"quakeFilterMode\":\"custom\""));
        assert!(json.contains("\"quakeDistanceUnit\":\"mi\""));
        assert!(json.contains("\"quakeAlertDurationMin\":25"));
        assert!(json.contains("\"quakeBreakNightMode\":true"));
        assert!(json.contains("\"quakeSoundEnabled\":true"));
        assert!(json.contains("\"quakeSoundDurationSec\":30"));
        let (dist_mi, unit) = cfg.format_distance(100.0);
        assert_eq!(unit, "mi");
        assert!((dist_mi - 62.1371).abs() < 0.01);

        let decoded: AppConfig = serde_json::from_str(&json).expect("deserialize AppConfig");
        assert_eq!(decoded, cfg);
    }

    #[test]
    fn test_config_deserializes_partial_json_with_defaults() {
        // Simulates an older config file that lacks newer horizon/autostart fields.
        let partial_json = r#"{"unit":"F","maxBrightness":40}"#;
        let cfg: AppConfig = serde_json::from_str(partial_json).expect("parse partial config");

        assert_eq!(cfg.unit, "F");
        assert_eq!(cfg.max_brightness, 40);
        // Unspecified fields retain their documented defaults
        assert_eq!(cfg.provider, "open-meteo");
        assert!(cfg.auto_location);
        assert!(!cfg.auto_start);
        assert_eq!(cfg.pulse_speed, 5000);
    }

    #[test]
    fn test_temperature_conversion() {
        let mut cfg = AppConfig::default();
        assert!((cfg.format_temperature(25.0) - 25.0).abs() < f64::EPSILON);

        cfg.unit = "F".to_string();
        assert!((cfg.format_temperature(0.0) - 32.0).abs() < f64::EPSILON);
        assert!((cfg.format_temperature(100.0) - 212.0).abs() < f64::EPSILON);
        assert!((cfg.format_temperature(20.0) - 68.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_requires_api_key() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.requires_api_key());

        cfg.provider = "openweathermap".to_string();
        assert!(cfg.requires_api_key());

        cfg.provider = "both".to_string();
        assert!(cfg.requires_api_key());
    }
}
