//! WeatherLight application orchestrator, Tauri IPC bridge, and background scheduler.
//!
//! ## Architecture Overview
//! - `color`: Continuous `-50°C .. +70°C` color scale, interpolation, and hex parsing.
//! - `models`: Shared JSON DTOs exchanged with the Settings & Diagnostics frontend.
//! - `config`: Persistent `AppConfig` serialization under `<DATA_DIR>/WeatherLight/config.json`.
//! - `busylight`: Low-level USB HID packet transport and ~30 FPS breathing pulse controller.
//! - `weather`: Open-Meteo / OpenWeatherMap API clients, IP geolocation, and night detection.
//! - `tray`: System tray menu creation and 16x16 dynamic RGBA icon generation.
//!
//! `lib.rs` wires these subsystems together via `AppState`, exposes 12 Tauri commands to the
//! frontend WebView, emits live `"busylight-status"` updates, and runs a 15-minute polling loop.

pub mod busylight;
pub mod color;
pub mod config;
pub mod earthquake;
pub mod models;
pub mod tray;
pub mod weather;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Listener, Manager, State};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_opener::OpenerExt;

use crate::busylight::{Busylight, BusylightController, LightPattern, PulseState, SoundState};
use crate::color::{calculate_weather_color, hex_to_rgb};
use crate::config::{load_config, save_config, AppConfig};
use crate::earthquake::{format_quake_tooltip_line, select_active_alert, EarthquakeService};
use crate::models::{
    DeviceInfoResult, EarthquakeEvent, EarthquakeState, LocationDetectResult,
    LocationValidationResult, ManualQuakeTest, ManualState, WeatherState,
};
use crate::weather::WeatherService;

/// Weather polling interval between automatic background updates (15 minutes).
const WEATHER_POLL_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// Earthquake polling interval when earthquake alerts are enabled (2 minutes).
const QUAKE_POLL_INTERVAL: Duration = Duration::from_secs(120);

/// Default Settings window logical width in device-independent pixels.
const SETTINGS_WINDOW_WIDTH: f64 = 800.0;

/// Resolves the audible alert tone duration from config (`None` = match full alert duration).
fn resolved_sound_duration(config: &AppConfig) -> Option<Duration> {
    if config.quake_sound_duration_sec == 0 {
        None
    } else {
        let alert_cap_sec = config.quake_alert_duration_min.clamp(1, 60) * 60;
        Some(Duration::from_secs(
            config.quake_sound_duration_sec.min(alert_cap_sec),
        ))
    }
}

/// Thread-safe application container registered with Tauri's state manager.
pub struct AppState {
    /// Cached user configuration synchronized with `config.json`.
    pub config: Mutex<AppConfig>,
    /// Most recent successfully fetched `WeatherState`, displayed in Configuration & Diagnostics.
    pub weather_state: Mutex<Option<WeatherState>>,
    /// Most recent earthquake catalog snapshot and active alert.
    pub earthquake_state: Mutex<Option<EarthquakeState>>,
    /// Event IDs dismissed by the user so subsequent polls do not re-trigger them.
    pub dismissed_quake_ids: Mutex<HashSet<String>>,
    /// Event IDs for which one-shot chime / Windows notification have already fired.
    pub notified_quake_ids: Mutex<HashSet<String>>,
    /// Handles to dynamic earthquake tray menu items.
    pub tray_menu: Option<tray::TrayMenuHandles>,
    /// USB HID hardware facade and pulse worker handle.
    pub busylight: Arc<BusylightController>,
    /// Shared HTTP client wrapper for weather and geocoding APIs.
    pub weather_svc: Arc<WeatherService>,
    /// Shared HTTP client wrapper for GeoNet / EMSC / USGS earthquake feeds.
    pub earthquake_svc: Arc<EarthquakeService>,
}

// ============================================================================
// Tauri IPC Commands (Frontend Bridge)
// ============================================================================

/// Returns the active `AppConfig` snapshot to populate the Settings form.
#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<AppConfig, String> {
    Ok(state.config.lock().unwrap().clone())
}

/// Persists updated settings, syncs OS autostart state, and triggers immediate weather/quake refreshes.
#[tauri::command]
async fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: AppConfig,
) -> Result<(), String> {
    let prev_quake_provider = {
        let mut cfg = state.config.lock().unwrap();
        let prev = cfg.quake_provider.clone();
        *cfg = settings.clone();
        prev
    };
    save_config(&settings)?;

    // Keep OS login registration in sync with persisted `autoStart`.
    let autostart_manager = app.autolaunch();
    if settings.auto_start {
        let _ = autostart_manager.enable();
    } else {
        let _ = autostart_manager.disable();
    }

    // Re-evaluate cached earthquake alert immediately so filter/color/pattern changes apply instantly.
    let should_fetch_quakes = settings.quake_enabled
        && (settings.quake_provider != prev_quake_provider
            || state
                .earthquake_state
                .lock()
                .map(|g| g.is_none())
                .unwrap_or(true));
    if !settings.quake_enabled {
        state.busylight.stop_sound();
    }
    reevaluate_cached_earthquake_alert(&app, &state, &settings);

    // Apply updated horizons, brightness, pulse speed, or units immediately.
    let app_weather = app.clone();
    tauri::async_runtime::spawn(async move {
        update_weather_pipeline(&app_weather).await;
        if should_fetch_quakes {
            update_earthquake_pipeline(&app_weather, false).await;
        }
    });

    Ok(())
}

/// Hides the Settings window without exiting the background tray process.
#[tauri::command]
async fn close_settings(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Runs IP-based geolocation on demand (`ip-api.com`) for Diagnostics or Settings.
#[tauri::command]
async fn detect_location(state: State<'_, AppState>) -> Result<Option<LocationDetectResult>, String> {
    state.weather_svc.detect_location().await
}

/// Validates a manual `"City, Country"` string against Open-Meteo geocoding.
#[tauri::command]
async fn validate_location(
    location: String,
    state: State<'_, AppState>,
) -> Result<LocationValidationResult, String> {
    state.weather_svc.validate_location(&location).await
}

/// Returns the latest cached `WeatherState` snapshot, or `None` if no fetch has succeeded yet.
#[tauri::command]
async fn get_weather_state(state: State<'_, AppState>) -> Result<Option<WeatherState>, String> {
    Ok(state.weather_state.lock().unwrap().clone())
}

/// Returns the latest cached `EarthquakeState` snapshot, or `None` if not yet fetched.
#[tauri::command]
async fn get_earthquake_state(
    state: State<'_, AppState>,
) -> Result<Option<EarthquakeState>, String> {
    Ok(state.earthquake_state.lock().unwrap().clone())
}

/// Forces an immediate earthquake feed refresh using cached coordinates (even if alerts are off).
#[tauri::command]
async fn refresh_earthquake_state(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<EarthquakeState>, String> {
    update_earthquake_pipeline(&app, true).await;
    Ok(state.earthquake_state.lock().unwrap().clone())
}

/// Dismisses the currently active earthquake alert and immediately restores weather lighting.
#[tauri::command]
async fn dismiss_earthquake_alert(app: AppHandle) -> Result<(), String> {
    dismiss_active_quake(&app);
    Ok(())
}

/// Previews configured earthquake alert light pattern, optional chime, and optional toast while in manual mode.
#[tauri::command]
async fn test_earthquake_alert(
    payload: ManualQuakeTest,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<(), String> {
    if state.busylight.is_manual_mode() {
        let primary = hex_to_rgb(&payload.color).unwrap_or((255, 0, 0));
        let secondary = hex_to_rgb(&payload.secondary_color).unwrap_or((255, 255, 255));
        let brightness = if payload.full_brightness {
            100
        } else {
            payload.max_brightness
        };
        state.busylight.set_alert_light(
            &payload.light_pattern,
            primary,
            secondary,
            brightness,
            payload.signal_flashes,
        );
        if payload.sound_enabled {
            let chime_duration = if payload.sound_duration_sec == 0 {
                None
            } else {
                Some(Duration::from_secs(payload.sound_duration_sec))
            };
            state.busylight.play_alert_chime(
                &payload.sound_tone,
                payload.sound_volume,
                chime_duration,
            );
        } else {
            state.busylight.stop_sound();
        }
        emit_busylight_status(&app, &state.busylight);
    }

    if payload.notify_windows {
        let sample_dist = if payload.distance_unit.eq_ignore_ascii_case("mi") {
            "22 mi"
        } else {
            "35 km"
        };
        let body = format!(
            "Sample earthquake notification (M4.2 \u{00b7} {} away \u{00b7} Light shaking, MMI 4).",
            sample_dist
        );
        tray::show_tray_notification(&app, "WeatherLight Test Alert", &body);
    }

    Ok(())
}

/// Returns USB HID descriptor metadata for the Diagnostics "Device Information" panel.
#[tauri::command]
async fn get_device_info(state: State<'_, AppState>) -> Result<Option<DeviceInfoResult>, String> {
    Ok(state.busylight.get_device_info().map(|info| DeviceInfoResult {
        product: info.product,
        path: info.path,
        vendor_id: info.vendor_id,
        product_id: info.product_id,
    }))
}

/// Returns `true` if a Busylight HID handle is currently open.
#[tauri::command]
async fn get_busylight_status(state: State<'_, AppState>) -> Result<bool, String> {
    Ok(state.busylight.is_connected())
}

/// Updates Diagnostics manual override mode and immediately restores live lighting when exiting.
fn set_manual_mode_state(app: &AppHandle, state: &AppState, enabled: bool) {
    let was_manual = state.busylight.is_manual_mode();
    state.busylight.set_manual_mode(enabled);
    emit_busylight_status(app, &state.busylight);

    if !enabled && was_manual {
        state.busylight.stop_sound();
        let config = state.config.lock().unwrap().clone();
        let cached_weather = state.weather_state.lock().unwrap().clone();
        let active_quake = current_active_quake(state);
        if let Some(weather) = cached_weather {
            apply_weather_state_outputs(app, state, &config, &weather, active_quake.as_ref());
        }

        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            update_weather_pipeline(&app_clone).await;
        });
    }
}

/// Reveals and focuses the Settings window, notifying the frontend only when opening from hidden
/// so focusing an already-visible window preserves any in-progress form edits.
pub(crate) fn show_settings_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let was_visible = window.is_visible().unwrap_or(false);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        if !was_visible {
            let _ = app.emit("settings-window-opened", ());
        }
    }
}

/// Toggles Diagnostics manual test override mode.
///
/// When disabled (`enabled == false`), triggers an immediate weather pipeline run so the
/// hardware returns smoothly to live forecast conditions.
#[tauri::command]
async fn set_manual_mode(
    enabled: bool,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<(), String> {
    set_manual_mode_state(&app, &state, enabled);
    Ok(())
}

/// Opens an external documentation or attribution URL in the user's default browser.
#[tauri::command]
async fn open_external(url: String, app: AppHandle) -> Result<(), String> {
    let _ = app.opener().open_url(url, None::<&str>);
    Ok(())
}

/// Applies manual Diagnostics sliders (temperature in °C + pulse toggle) directly to the LED.
#[tauri::command]
async fn apply_manual_state(
    state_payload: ManualState,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<(), String> {
    if state.busylight.is_manual_mode() {
        state.busylight.stop_sound();
        let hex_color = calculate_weather_color(state_payload.temp);
        apply_lighting_target(
            &state.busylight,
            &hex_color,
            state_payload.pulse,
            state_payload.max_brightness,
            state_payload.pulse_speed,
        );
        emit_busylight_status(&app, &state.busylight);
    }
    Ok(())
}

/// Dynamically resizes the Settings window height to hug visible form or Diagnostics content.
#[tauri::command]
async fn resize_settings(height: f64, app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize {
            width: SETTINGS_WINDOW_WIDTH,
            height,
        }));
    }
    Ok(())
}

// ============================================================================
// Application Entrypoint & Lifecycle
// ============================================================================

/// Initializes Tauri plugins, application state, system tray, and the background scheduler.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // Focus the existing Settings window instead of spawning a second tray instance.
            show_settings_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            // Intercept the window close ("X") button so WeatherLight stays running in the tray,
            // restoring live lighting if manual test mode was active and resetting the UI on hide.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                let app = window.app_handle();
                let state: State<'_, AppState> = app.state();
                set_manual_mode_state(app, &state, false);
                let _ = app.emit("settings-window-closed", ());
            }
        })
        .setup(|app| {
            let config = load_config();

            let busylight = BusylightController::new().unwrap_or_else(|_e| {
                Arc::new(BusylightController {
                    bl: Mutex::new(Busylight::new()),
                    manual_mode: Mutex::new(false),
                    pulse_state: Arc::new(Mutex::new(PulseState {
                        active: false,
                        pattern: LightPattern::Breathing,
                        color_srgb: (0, 0, 0),
                        secondary_color_srgb: (255, 255, 255),
                        pct_high: 100,
                        pct_low: 50,
                        speed_ms: 1000,
                        signal_flashes: 4,
                    })),
                    sound_state: Arc::new(Mutex::new(SoundState::default())),
                })
            });
            let weather_svc = Arc::new(WeatherService::new());
            let earthquake_svc = Arc::new(EarthquakeService::new());

            let tray_menu = tray::create_tray(app.handle())?;

            app.manage(AppState {
                config: Mutex::new(config.clone()),
                weather_state: Mutex::new(None),
                earthquake_state: Mutex::new(None),
                dismissed_quake_ids: Mutex::new(HashSet::new()),
                notified_quake_ids: Mutex::new(HashSet::new()),
                tray_menu: Some(tray_menu),
                busylight,
                weather_svc,
                earthquake_svc,
            });

            // Reconcile OS login autostart entry with persisted configuration on startup.
            let autostart_manager = app.autolaunch();
            if config.auto_start {
                let _ = autostart_manager.enable();
            } else {
                let _ = autostart_manager.disable();
            }

            // Spawn background polling loop (weather every 15m, earthquakes every 2m when enabled,
            // idle 1s ticks for schedule transitions & alert expiry).
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut last_weather_fetch = std::time::Instant::now();
                let mut last_quake_fetch = std::time::Instant::now();
                let mut first_run = true;

                loop {
                    let quake_enabled = app_handle
                        .state::<AppState>()
                        .config
                        .lock()
                        .map(|c| c.quake_enabled)
                        .unwrap_or(false);

                    if first_run || last_weather_fetch.elapsed() >= WEATHER_POLL_INTERVAL {
                        let was_first = first_run;
                        first_run = false;
                        last_weather_fetch = std::time::Instant::now();
                        update_weather_pipeline(&app_handle).await;
                        if was_first && quake_enabled {
                            last_quake_fetch = std::time::Instant::now();
                            update_earthquake_pipeline(&app_handle, false).await;
                        }
                    } else if quake_enabled && last_quake_fetch.elapsed() >= QUAKE_POLL_INTERVAL {
                        last_quake_fetch = std::time::Instant::now();
                        update_earthquake_pipeline(&app_handle, false).await;
                    } else {
                        sync_runtime_states(&app_handle);
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            });

            // Allow tray "Refresh" menu action to force an immediate update outside the poll cadence.
            let refresh_app = app.handle().clone();
            app.listen("refresh_weather", move |_| {
                let handle = refresh_app.clone();
                tauri::async_runtime::spawn(async move {
                    update_weather_pipeline(&handle).await;
                    let quake_enabled = handle
                        .state::<AppState>()
                        .config
                        .lock()
                        .map(|c| c.quake_enabled)
                        .unwrap_or(false);
                    if quake_enabled {
                        update_earthquake_pipeline(&handle, false).await;
                    }
                });
            });

            let dismiss_app = app.handle().clone();
            app.listen("dismiss_quake_alert", move |_| {
                dismiss_active_quake(&dismiss_app);
            });

            let open_quake_app = app.handle().clone();
            app.listen("open_quake_url", move |_| {
                let state: State<'_, AppState> = open_quake_app.state();
                let url = current_active_quake(&state).and_then(|ev| ev.url);
                if let Some(target) = url {
                    let _ = open_quake_app.opener().open_url(target, None::<&str>);
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_settings,
            close_settings,
            detect_location,
            validate_location,
            get_weather_state,
            get_earthquake_state,
            refresh_earthquake_state,
            dismiss_earthquake_alert,
            test_earthquake_alert,
            get_device_info,
            get_busylight_status,
            set_manual_mode,
            apply_manual_state,
            open_external,
            resize_settings
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app_handle, event| {
            // Keep the headless event loop alive even when all WebView windows are hidden.
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                api.prevent_exit();
            }
        });
}

// ============================================================================
// Weather Pipeline & Formatting Helpers
// ============================================================================

/// Maximum UTF-16 code units allowed in a Windows system tray tooltip (`NOTIFYICONDATAW::szTip` minus NUL).
const MAX_TRAY_TOOLTIP_UTF16: usize = 127;

/// Truncates `text` cleanly to at most `max_units` UTF-16 code units, appending `"..."` when shortened.
fn truncate_utf16_with_ellipsis(text: &str, max_units: usize) -> String {
    if text.encode_utf16().count() <= max_units {
        return text.to_string();
    }
    if max_units <= 3 {
        let mut out = String::new();
        let mut used = 0;
        for ch in text.chars() {
            let u = ch.len_utf16();
            if used + u > max_units {
                break;
            }
            out.push(ch);
            used += u;
        }
        return out;
    }

    let cap = max_units - 3;
    let mut prefix = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let u = ch.len_utf16();
        if used + u > cap {
            break;
        }
        prefix.push(ch);
        used += u;
    }
    let trimmed = prefix.trim_end_matches(|c: char| c.is_whitespace() || c == ',');
    format!("{}...", trimmed)
}

/// Formats Line 2 of the tray tooltip so the displayed temperature accurately reflects `config.temp_horizon`.
pub fn format_tooltip_temp_line(display_temp: f64, config: &AppConfig) -> String {
    match config.temp_horizon.as_str() {
        "short_high" => format!("High of {}°{} (next 6 hours)", display_temp, config.unit),
        "today_high" => format!("High of {}°{} (rest of today)", display_temp, config.unit),
        "day_high" => format!("High of {}°{} (next 24 hours)", display_temp, config.unit),
        _ => format!("Currently {}°{}", display_temp, config.unit),
    }
}

/// Formats the stacked system tray hover tooltip with an optional active earthquake alert line.
pub fn format_tray_tooltip_with_quake(
    weather: &WeatherState,
    config: &AppConfig,
    active_quake: Option<&EarthquakeEvent>,
) -> String {
    let display_temp = config.format_temperature(weather.temperature).round() + 0.0;
    let is_night_mode = config.sunset_sunrise && weather.is_night;
    let short_location = weather
        .location_name
        .split(',')
        .next()
        .unwrap_or(&weather.location_name)
        .trim();

    let loc_line = short_location.to_string();
    let temp_line = format_tooltip_temp_line(display_temp, config);
    let quake_line = active_quake.map(|ev| format_quake_tooltip_line(ev, config));
    let precip_line = if let Some(detail) = weather.precip_summary.as_deref() {
        Some(detail.to_string())
    } else if weather.has_precipitation {
        Some("Precip".to_string())
    } else {
        None
    };

    let build = |precip: Option<&str>| {
        let mut lines = vec![loc_line.as_str(), temp_line.as_str()];
        if let Some(q) = quake_line.as_deref() {
            lines.push(q);
        }
        if let Some(p) = precip {
            lines.push(p);
        }
        if is_night_mode {
            lines.push("Night mode");
        }
        lines.join("\n")
    };

    if let Some(detail) = precip_line {
        let full = build(Some(&detail));
        if full.encode_utf16().count() <= MAX_TRAY_TOOLTIP_UTF16 {
            return full;
        }
        let fixed_units = build(None).encode_utf16().count() + 1; // +1 for extra '\n' before precip line
        let budget = MAX_TRAY_TOOLTIP_UTF16.saturating_sub(fixed_units);
        if budget >= 6 {
            return build(Some(&truncate_utf16_with_ellipsis(&detail, budget)));
        }
        return build(None);
    }

    build(None)
}

/// Formats the stacked system tray hover tooltip without an active earthquake alert.
pub fn format_tray_tooltip(weather: &WeatherState, config: &AppConfig) -> String {
    format_tray_tooltip_with_quake(weather, config, None)
}

/// Applies either a solid brightness-scaled color or a breathing pulse to the Busylight.
fn apply_lighting_target(
    busylight: &BusylightController,
    hex_color: &str,
    should_pulse: bool,
    max_brightness: u8,
    pulse_speed: u64,
) {
    if let Some((r, g, b)) = hex_to_rgb(hex_color) {
        if should_pulse {
            busylight.set_pulse(
                r,
                g,
                b,
                max_brightness,
                max_brightness / 2,
                pulse_speed,
            );
        } else {
            busylight.set_solid_pct(r, g, b, max_brightness);
        }
    }
}

fn current_active_quake(state: &AppState) -> Option<EarthquakeEvent> {
    state
        .earthquake_state
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|eq| eq.active_alert.clone()))
}

fn quake_alert_displays(
    config: &AppConfig,
    is_night_mode: bool,
    active_quake: Option<&EarthquakeEvent>,
) -> bool {
    config.quake_enabled
        && active_quake.is_some()
        && (!is_night_mode || config.quake_break_night_mode)
}

/// Updates tray tooltip, tray icon, tray menu state, and hardware LEDs with alert precedence:
/// 1. Diagnostics `manual_mode` (always wins while testing)
/// 2. Active earthquake alert (when daytime or `quake_break_night_mode`)
/// 3. Scheduled Night Mode (LED off)
/// 4. Live weather (solid or precipitation pulse)
fn apply_weather_state_outputs(
    app: &AppHandle,
    state: &AppState,
    config: &AppConfig,
    weather: &WeatherState,
    active_quake: Option<&EarthquakeEvent>,
) {
    let is_night_mode = config.sunset_sunrise && weather.is_night;
    let show_quake = quake_alert_displays(config, is_night_mode, active_quake);
    let hex_color = calculate_weather_color(weather.temperature);

    if let Some(handles) = &state.tray_menu {
        tray::set_quake_menu_active(handles, active_quake.is_some());
    }

    tray::update_tray_icon(
        app,
        &hex_color,
        is_night_mode,
        if show_quake {
            Some(config.quake_color.as_str())
        } else {
            None
        },
    );

    // Apply tooltip after icon updates so the 128-WCHAR `NOTIFYICONDATAW` modification is last.
    let tooltip = format_tray_tooltip_with_quake(
        weather,
        config,
        if show_quake { active_quake } else { None },
    );
    tray::update_tray_tooltip(app, &tooltip);

    if !state.busylight.is_manual_mode() {
        if show_quake {
            let primary = hex_to_rgb(&config.quake_color).unwrap_or((255, 0, 0));
            let secondary = hex_to_rgb(&config.quake_secondary_color).unwrap_or((255, 255, 255));
            let brightness = if config.quake_full_brightness {
                100
            } else {
                config.max_brightness
            };
            let signal_flashes = active_quake
                .map(|ev| ev.estimated_mmi.round().clamp(1.0, 10.0) as u8)
                .unwrap_or(4);
            state.busylight.set_alert_light(
                &config.quake_light_pattern,
                primary,
                secondary,
                brightness,
                signal_flashes,
            );
        } else if is_night_mode || hex_color == "#000000" {
            state.busylight.set_solid(0, 0, 0);
        } else {
            apply_lighting_target(
                &state.busylight,
                &hex_color,
                weather.has_precipitation && config.pulse,
                config.max_brightness,
                config.pulse_speed,
            );
        }
    }
}

/// Broadcasts current USB HID connection state to any open Settings/Diagnostics WebView.
fn emit_busylight_status(app: &AppHandle, busylight: &BusylightController) {
    let _ = app.emit("busylight-status", busylight.is_connected());
}

fn trigger_quake_one_shots(
    app: &AppHandle,
    state: &AppState,
    config: &AppConfig,
    is_night_mode: bool,
    event: &EarthquakeEvent,
) {
    if !quake_alert_displays(config, is_night_mode, Some(event)) {
        return;
    }

    let already_notified = {
        let Ok(mut seen) = state.notified_quake_ids.lock() else {
            return;
        };
        if seen.contains(&event.id) {
            true
        } else {
            seen.insert(event.id.clone());
            false
        }
    };
    if already_notified {
        return;
    }

    if config.quake_sound_enabled && !state.busylight.is_manual_mode() {
        state.busylight.play_alert_chime(
            &config.quake_sound_tone,
            config.quake_sound_volume,
            resolved_sound_duration(config),
        );
    }

    if config.quake_notify_windows {
        let (dist_val, dist_unit) = config.format_distance(event.distance_km);
        let title = format!("Earthquake Detected (M{:.1})", event.magnitude);
        let body = format!(
            "{:.0} {} away \u{00b7} {} shaking (MMI {:.1})\n{}",
            dist_val.round(),
            dist_unit,
            event.shaking_label,
            event.estimated_mmi,
            event.place
        );
        tray::show_tray_notification(app, &title, &body);
    }
}

fn reevaluate_cached_earthquake_alert(app: &AppHandle, state: &AppState, config: &AppConfig) {
    let dismissed = state
        .dismissed_quake_ids
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let now = chrono::Utc::now();

    let updated_active = {
        let Ok(mut eq_guard) = state.earthquake_state.lock() else {
            return;
        };
        let Some(eq) = eq_guard.as_mut() else {
            return;
        };
        for ev in &mut eq.events {
            ev.matches_criteria = crate::earthquake::event_matches_config(ev, config);
        }
        eq.active_alert = select_active_alert(&eq.events, config, now, &dismissed);
        eq.active_alert.clone()
    };

    if let Some(weather) = state.weather_state.lock().ok().and_then(|g| g.clone()) {
        let is_night_mode = config.sunset_sunrise && weather.is_night;
        if !config.quake_sound_enabled
            || !quake_alert_displays(config, is_night_mode, updated_active.as_ref())
        {
            state.busylight.stop_sound();
        }
        if let Some(ev) = updated_active.as_ref() {
            trigger_quake_one_shots(app, state, config, is_night_mode, ev);
        }
        apply_weather_state_outputs(app, state, config, &weather, updated_active.as_ref());
    } else {
        if !config.quake_sound_enabled || updated_active.is_none() {
            state.busylight.stop_sound();
        }
        if let Some(handles) = &state.tray_menu {
            tray::set_quake_menu_active(handles, updated_active.is_some());
        }
    }
}

fn dismiss_active_quake(app: &AppHandle) {
    let state: State<'_, AppState> = app.state();
    let config = state.config.lock().unwrap().clone();
    let dismissed_id = {
        let Ok(mut eq_guard) = state.earthquake_state.lock() else {
            return;
        };
        eq_guard
            .as_mut()
            .and_then(|eq| eq.active_alert.take().map(|ev| ev.id))
    };

    if let Some(id) = dismissed_id {
        if let Ok(mut dismissed) = state.dismissed_quake_ids.lock() {
            dismissed.insert(id);
        }
    }
    state.busylight.stop_sound();

    if let Some(handles) = &state.tray_menu {
        tray::set_quake_menu_active(handles, false);
    }
    if let Some(weather) = state.weather_state.lock().ok().and_then(|g| g.clone()) {
        apply_weather_state_outputs(app, &state, &config, &weather, None);
    }
}

/// Re-evaluates scheduled off-hours and active earthquake alert expiry on idle 1-second ticks.
fn sync_runtime_states(app: &AppHandle) {
    let state: State<'_, AppState> = app.state();
    let config = state.config.lock().unwrap().clone();
    let mut needs_refresh = false;
    let mut weather_snapshot: Option<WeatherState> = None;

    // 1. Check scheduled night-mode transition.
    {
        let Ok(mut guard) = state.weather_state.lock() else {
            return;
        };
        if let Some(weather) = guard.as_mut() {
            if config.sunset_sunrise {
                let new_is_night = crate::weather::evaluate_night_state(
                    &config,
                    &weather.sun_times,
                    chrono::Utc::now(),
                    chrono::Local::now().time(),
                );
                if new_is_night != weather.is_night {
                    weather.is_night = new_is_night;
                    needs_refresh = true;
                }
            }
            weather_snapshot = Some(weather.clone());
        }
    }

    // 2. Check active earthquake alert expiration.
    let dismissed = state
        .dismissed_quake_ids
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let active_quake = {
        let Ok(mut eq_guard) = state.earthquake_state.lock() else {
            return;
        };
        if let Some(eq) = eq_guard.as_mut() {
            let next_active =
                select_active_alert(&eq.events, &config, chrono::Utc::now(), &dismissed);
            if next_active.as_ref().map(|e| &e.id) != eq.active_alert.as_ref().map(|e| &e.id) {
                eq.active_alert = next_active;
                needs_refresh = true;
            }
            eq.active_alert.clone()
        } else {
            None
        }
    };

    if needs_refresh {
        if let Some(weather) = weather_snapshot {
            let is_night_mode = config.sunset_sunrise && weather.is_night;
            if !quake_alert_displays(&config, is_night_mode, active_quake.as_ref()) {
                state.busylight.stop_sound();
            }
            if let Some(ev) = active_quake.as_ref() {
                trigger_quake_one_shots(app, &state, &config, is_night_mode, ev);
            }
            apply_weather_state_outputs(app, &state, &config, &weather, active_quake.as_ref());
        } else if active_quake.is_none() {
            state.busylight.stop_sound();
        }
    }
}

/// Fetches recent earthquakes near the cached weather coordinates and updates alert state/outputs.
async fn update_earthquake_pipeline(app: &AppHandle, force_fetch: bool) {
    let state: State<'_, AppState> = app.state();
    let config = state.config.lock().unwrap().clone();

    if !force_fetch && !config.quake_enabled {
        state.busylight.stop_sound();
        if let Ok(mut eq_guard) = state.earthquake_state.lock() {
            if let Some(eq) = eq_guard.as_mut() {
                eq.active_alert = None;
            }
        }
        if let Some(handles) = &state.tray_menu {
            tray::set_quake_menu_active(handles, false);
        }
        return;
    }

    let weather_opt = state.weather_state.lock().ok().and_then(|g| g.clone());
    let (Some(lat), Some(lon)) = weather_opt
        .as_ref()
        .map(|w| (w.lat, w.lon))
        .unwrap_or((None, None))
    else {
        if force_fetch {
            if let Ok(mut eq_guard) = state.earthquake_state.lock() {
                *eq_guard = Some(EarthquakeState {
                    source_name: config.quake_provider.clone(),
                    last_updated: chrono::Utc::now(),
                    events: Vec::new(),
                    active_alert: None,
                    error: Some("Waiting for weather location coordinates...".to_string()),
                });
            }
        }
        return;
    };

    match state.earthquake_svc.fetch(lat, lon, &config).await {
        Ok((source_name, events)) => {
            let dismissed = state
                .dismissed_quake_ids
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            let active_alert =
                select_active_alert(&events, &config, chrono::Utc::now(), &dismissed);

            if let Ok(mut eq_guard) = state.earthquake_state.lock() {
                *eq_guard = Some(EarthquakeState {
                    source_name,
                    last_updated: chrono::Utc::now(),
                    events,
                    active_alert: active_alert.clone(),
                    error: None,
                });
            }

            if active_alert.is_none() {
                state.busylight.stop_sound();
            }
            if let Some(weather) = weather_opt {
                let is_night_mode = config.sunset_sunrise && weather.is_night;
                if let Some(ev) = active_alert.as_ref() {
                    trigger_quake_one_shots(app, &state, &config, is_night_mode, ev);
                }
                apply_weather_state_outputs(app, &state, &config, &weather, active_alert.as_ref());
            }
        }
        Err(err) => {
            if let Ok(mut eq_guard) = state.earthquake_state.lock() {
                if let Some(existing) = eq_guard.as_mut() {
                    existing.error = Some(err);
                } else {
                    *eq_guard = Some(EarthquakeState {
                        source_name: config.quake_provider.clone(),
                        last_updated: chrono::Utc::now(),
                        events: Vec::new(),
                        active_alert: None,
                        error: Some(err),
                    });
                }
            }
        }
    }
}

/// End-to-end weather update pass: fetches forecast, updates tray UI, and drives hardware LEDs.
async fn update_weather_pipeline(app: &AppHandle) {
    let state: State<'_, AppState> = app.state();
    let config = state.config.lock().unwrap().clone();

    if (config.location.is_empty() && !config.auto_location)
        || (config.requires_api_key() && config.api_key.is_empty())
    {
        tray::update_tray_tooltip(app, "WeatherLight - Setup Required");
        emit_busylight_status(app, &state.busylight);
        return;
    }

    match state.weather_svc.fetch(&config).await {
        Ok(weather) => {
            let active_quake = current_active_quake(&state);
            apply_weather_state_outputs(app, &state, &config, &weather, active_quake.as_ref());

            if let Ok(mut ws) = state.weather_state.lock() {
                *ws = Some(weather);
            }
        }
        Err(_) => {
            tray::update_tray_tooltip(app, "Error fetching weather");
            state.busylight.set_solid(0, 0, 0);
        }
    }

    emit_busylight_status(app, &state.busylight);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SunTimes;
    use chrono::Utc;

    fn sample_weather(
        temp_c: f64,
        precip: bool,
        precip_summary: Option<&str>,
        is_night: bool,
    ) -> WeatherState {
        WeatherState {
            temperature: temp_c,
            has_precipitation: precip,
            precip_summary: precip_summary.map(|s| s.to_string()),
            location_name: "Havelock North, Hawke's Bay Region, New Zealand".to_string(),
            lat: Some(-39.67),
            lon: Some(176.88),
            sun_times: SunTimes {
                sunrise: None,
                sunset: None,
            },
            is_night,
            provider: "Open-Meteo".to_string(),
            last_updated: Utc::now(),
            debug_forecast: Vec::new(),
            provider_feeds: Vec::new(),
        }
    }

    #[test]
    fn test_format_tray_tooltip_celsius_and_fahrenheit() {
        let mut cfg = AppConfig::default();
        let ws = sample_weather(20.4, false, None, false);
        assert_eq!(
            format_tray_tooltip(&ws, &cfg),
            "Havelock North\nCurrently 20°C"
        );

        // Fahrenheit regression test + detailed precipitation summary formatting.
        cfg.unit = "F".to_string();
        let ws_f = sample_weather(
            20.0,
            true,
            Some("Heavy rain 38% likely at 6:00 PM"),
            true,
        );
        // `sunset_sunrise` is false by default, so "Night mode" must not appear yet.
        assert_eq!(
            format_tray_tooltip(&ws_f, &cfg),
            "Havelock North\nCurrently 68°F\nHeavy rain 38% likely at 6:00 PM"
        );

        cfg.sunset_sunrise = true;
        assert_eq!(
            format_tray_tooltip(&ws_f, &cfg),
            "Havelock North\nCurrently 68°F\nHeavy rain 38% likely at 6:00 PM\nNight mode"
        );

        // Night mode without precipitation omits any blank third line.
        let ws_night_clear = sample_weather(14.0, false, None, true);
        cfg.unit = "C".to_string();
        assert_eq!(
            format_tray_tooltip(&ws_night_clear, &cfg),
            "Havelock North\nCurrently 14°C\nNight mode"
        );

        // Fallback to "Precip" if `precip_summary` is missing while `has_precipitation` is true.
        cfg.unit = "F".to_string();
        let ws_fallback = sample_weather(20.0, true, None, false);
        cfg.sunset_sunrise = false;
        assert_eq!(
            format_tray_tooltip(&ws_fallback, &cfg),
            "Havelock North\nCurrently 68°F\nPrecip"
        );

        // Tooltip still displays upcoming 24h precipitation even when `has_precipitation` is false
        // (e.g., user chose "None" or "Immediate" pulsing horizon while rain starts in 6 hours).
        let ws_future_only = sample_weather(20.0, false, Some("Light rain starting at 6:00 PM"), false);
        assert_eq!(
            format_tray_tooltip(&ws_future_only, &cfg),
            "Havelock North\nCurrently 68°F\nLight rain starting at 6:00 PM"
        );

        // Near-zero negative temperatures must format as "0°C", never "-0°C".
        cfg.unit = "C".to_string();
        let ws_zero = sample_weather(-0.2, false, None, false);
        assert_eq!(
            format_tray_tooltip(&ws_zero, &cfg),
            "Havelock North\nCurrently 0°C"
        );

        // Multi-line tooltips exceeding the legacy 64-WCHAR ceiling stay intact when <= 127 UTF-16 units.
        cfg.sunset_sunrise = true;
        let ws_long = sample_weather(
            14.0,
            true,
            Some("Light rain until 2:00 AM tomorrow, then heavy rain until 6:00 AM tomorrow"),
            true,
        );
        let tip_long = format_tray_tooltip(&ws_long, &cfg);
        assert_eq!(
            tip_long,
            "Havelock North\nCurrently 14°C\nLight rain until 2:00 AM tomorrow, then heavy rain until 6:00 AM tomorrow\nNight mode"
        );
        assert!(tip_long.encode_utf16().count() > 64);
        assert!(tip_long.encode_utf16().count() <= 127);

        // Extremely long summaries exceeding 127 UTF-16 units truncate only Line 3 so Line 4 stays intact.
        let mut ws_over = sample_weather(
            14.0,
            true,
            Some("Light rain until 2:00 AM tomorrow, then moderate rain continuing well past breakfast tomorrow"),
            true,
        );
        ws_over.location_name = "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch, Wales".to_string();
        let tip_over = format_tray_tooltip(&ws_over, &cfg);
        assert!(tip_over.encode_utf16().count() <= 127);
        assert!(tip_over.ends_with("\nNight mode"));
        assert!(tip_over.contains("...\nNight mode"));
    }

    #[test]
    fn test_format_tray_tooltip_temperature_horizons() {
        let mut cfg = AppConfig::default();
        let ws = sample_weather(20.4, false, None, false);

        cfg.temp_horizon = "current".to_string();
        assert_eq!(
            format_tray_tooltip(&ws, &cfg),
            "Havelock North\nCurrently 20°C"
        );

        cfg.temp_horizon = "short_high".to_string();
        assert_eq!(
            format_tray_tooltip(&ws, &cfg),
            "Havelock North\nHigh of 20°C (next 6 hours)"
        );

        cfg.temp_horizon = "today_high".to_string();
        assert_eq!(
            format_tray_tooltip(&ws, &cfg),
            "Havelock North\nHigh of 20°C (rest of today)"
        );

        // Verify Fahrenheit conversion and -0.0 normalization with a non-immediate horizon.
        cfg.unit = "F".to_string();
        let ws_f = sample_weather(20.0, false, None, false);
        assert_eq!(
            format_tray_tooltip(&ws_f, &cfg),
            "Havelock North\nHigh of 68°F (rest of today)"
        );

        cfg.unit = "C".to_string();
        let ws_zero = sample_weather(-0.2, false, None, false);
        assert_eq!(
            format_tray_tooltip(&ws_zero, &cfg),
            "Havelock North\nHigh of 0°C (rest of today)"
        );

        cfg.temp_horizon = "day_high".to_string();
        assert_eq!(
            format_tray_tooltip(&ws, &cfg),
            "Havelock North\nHigh of 20°C (next 24 hours)"
        );

        // Unknown temp_horizon strings fall back safely to "Currently ...".
        cfg.temp_horizon = "unexpected_value".to_string();
        assert_eq!(
            format_tray_tooltip(&ws, &cfg),
            "Havelock North\nCurrently 20°C"
        );

        // Long future-high tooltip with long precip summary and Night mode preserves Line 4 within 127 UTF-16 units.
        cfg.temp_horizon = "today_high".to_string();
        cfg.sunset_sunrise = true;
        let ws_long = sample_weather(
            20.0,
            true,
            Some("Light rain until 2:00 AM tomorrow, then moderate rain continuing well past breakfast tomorrow"),
            true,
        );
        let tip_long = format_tray_tooltip(&ws_long, &cfg);
        assert!(tip_long.encode_utf16().count() <= 127);
        assert!(tip_long.starts_with("Havelock North\nHigh of 20°C (rest of today)\n"));
        assert!(tip_long.ends_with("\nNight mode"));
        assert!(tip_long.contains("...\nNight mode"));
    }

    #[test]
    fn test_format_tray_tooltip_with_quake_and_ceiling() {
        let mut cfg = AppConfig::default();
        cfg.sunset_sunrise = true;
        let ws = sample_weather(
            14.0,
            true,
            Some("Light rain until 2:00 AM tomorrow, then heavy rain until 6:00 AM tomorrow"),
            true,
        );
        let quake = EarthquakeEvent {
            id: "geonet:test".to_string(),
            source: "GeoNet".to_string(),
            time: Utc::now(),
            magnitude: 4.3,
            depth_km: 12.0,
            lat: -39.6,
            lon: 176.9,
            distance_km: 35.0,
            estimated_mmi: 4.0,
            shaking_label: "Light".to_string(),
            place: "35 km from Havelock North".to_string(),
            url: None,
            matches_criteria: true,
        };

        let tip_c = format_tray_tooltip_with_quake(&ws, &cfg, Some(&quake));
        assert!(tip_c.encode_utf16().count() <= 127);
        assert!(tip_c.contains("\nQuake: M4.3 \u{00b7} 35 km away\n"));
        assert!(tip_c.ends_with("\nNight mode"));

        // Changing temperature unit alone must not switch earthquake distance units.
        cfg.unit = "F".to_string();
        let tip_temp_f_dist_km = format_tray_tooltip_with_quake(&ws, &cfg, Some(&quake));
        assert!(tip_temp_f_dist_km.contains("\nQuake: M4.3 \u{00b7} 35 km away\n"));

        cfg.quake_distance_unit = "mi".to_string();
        let tip_f = format_tray_tooltip_with_quake(&ws, &cfg, Some(&quake));
        assert!(tip_f.encode_utf16().count() <= 127);
        assert!(tip_f.contains("\nQuake: M4.3 \u{00b7} 22 mi away\n"));
        assert!(tip_f.ends_with("\nNight mode"));
    }
}
