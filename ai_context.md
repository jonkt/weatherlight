# AI Context Documentation

This document is optimized for AI agents and future engineers developing and maintaining the WeatherLight codebase. It outlines the module map, technical constraints, coding patterns, critical invariants, and verification protocols.

---

## Module Map

| Path | Responsibility | Key Entrypoints / Symbols |
|---|---|---|
| `src-tauri/src/lib.rs` | App lifecycle, scheduler, alert precedence, Tauri IPC bridge | `AppState`, `run()`, `update_weather_pipeline()`, `update_earthquake_pipeline()`, `sync_runtime_states()`, `format_tray_tooltip_with_quake()`, `format_tooltip_temp_line()`, `format_tray_tooltip()`, `apply_lighting_target()`, `set_manual_mode_state()`, `show_settings_window()` |
| `src-tauri/src/color.rs` | `-50°C..+70°C` palette, interpolation, hex parsing | `COLOR_SCALE`, `calculate_weather_color()`, `hex_to_rgb()`, `hex_to_rgba()` |
| `src-tauri/src/models.rs` | Shared camelCase JSON DTOs across IPC | `SunTimes`, `WeatherState`, `ProviderFeedSnapshot`, `ForecastItem`, `EarthquakeEvent`, `EarthquakeState`, `ManualQuakeTest`, `LocationDetectResult`, `LocationValidationResult`, `DeviceInfoResult`, `ManualState` |
| `src-tauri/src/config.rs` | Persistent config (`config.json`) & unit conversion | `AppConfig`, `AppConfig::requires_api_key()`, `AppConfig::format_temperature()`, `AppConfig::format_distance()`, `load_config()`, `save_config()`, `get_config_path()` |
| `src-tauri/src/busylight.rs` | USB HID packet driver, 30 FPS patterns & one-shot chimes | `Busylight`, `BusylightController`, `LightPattern`, `PulseState`, `SoundState`, `ringtone_byte()`, `compute_pulse_power_bounds()`, `compute_pulse_frame()`, `scale_color_with_power()` |
| `src-tauri/src/weather.rs` | IP geolocation, geocoding, Open-Meteo / OWM / Smart Blend feeds | `WeatherService`, `blend_weather_states()`, `blend_precip_prob()`, `blend_precip_rate()`, `evaluate_forecast_precip()`, `format_relative_clock()`, `evaluate_night_state()`, `check_is_night_at()`, `check_is_custom_night_at()`, `parse_hhmm_time()`, `horizon_hours_openmeteo()`, `horizon_blocks_owm()`, `is_precip_triggered()`, `classify_precip_label()`, `format_precip_alert()` |
| `src-tauri/src/earthquake.rs` | USGS / EMSC / JMA / GeoNet clients & Allen–Wald–Worden MMI model | `EarthquakeService`, `haversine_distance_km()`, `estimate_local_mmi()`, `mmi_shaking_label()`, `is_in_new_zealand()`, `is_in_north_america()`, `is_in_japan()`, `parse_iso6709_cod()`, `parse_jma_list_json()`, `event_matches_config()`, `select_active_alert()`, `format_quake_tooltip_line()` |
| `src-tauri/src/tray.rs` | System tray menu, autostart sync, 16x16 icon, Win32 notifications | `TrayMenuHandles`, `create_tray()`, `set_quake_menu_active()`, `update_tray_tooltip()`, `show_tray_notification()`, `encode_wide_fixed()`, `encode_wide_sz_tip()`, `update_tray_icon()`, `render_tray_icon_rgba_with_alert()` |
| `src/api.js` | Frontend `window.api` Tauri IPC wrapper | `getSettings`, `saveSettings`, `getEarthquakeState`, `refreshEarthquakeState`, `dismissEarthquakeAlert`, `testEarthquakeAlert`, `applyManualState`, lifecycle listeners |
| `src/earthquake_ui.js` | Earthquake feed table & Diagnostics status helpers | `formatQuakeDistance`, `formatQuakeDepth`, `renderEarthquakeFeed`, `renderDiagnosticsQuakeStatus` |
| `src/settings.html` & `src/settings.js` | 4-tab Settings & Diagnostics WebView UI | Tabs: `Configuration`, `Weather Preferences`, `Earthquake Preferences`, `Diagnostics`; single `ResizeObserver` capped to screen height; `formSessionGen` guard |

---

## Technical Constraints

1. **Framework & Platform**:
   - Built on **Tauri v2** targeting Windows native execution (`WebView2`). Keep frontend assets vanilla HTML/JS/CSS with zero heavy bundler bloat.
   - `tauri.conf.json` keeps the `"main"` window hidden at boot (`"visible": false`) and enables `withGlobalTauri: true`.

2. **Hardware Integration**:
   - Communicates directly with **Kuando Busylight** over USB HID via `hidapi`:
     - Plenom / Kuando (`VID 0x27bb` / `10171`): 65-byte report (`report ID 0`, byte `1 = 16`, RGB at bytes `3..=5`, mute `buffer[8] = 128`, trailer `255` at `59..=62`, 16-bit checksum at `63..=64`).
     - Legacy (`VID 0x04d8`): 9-byte report (`bytes 0..9`).
   - Must gracefully tolerate missing, unplugged, or busy hardware without panicking or blocking startup/UI.

3. **Autostart & App Lifecycle**:
   - Managed via `tauri-plugin-autostart` and `AppConfig::auto_start`.
   - Window close (`CloseRequested`) hides the Settings window (`window.hide()`, `api.prevent_close()`), resets Diagnostics manual override via `set_manual_mode_state(..., false)`, and emits `"settings-window-closed"`; `show_settings_window()` emits `"settings-window-opened"` only when transitioning from hidden so `settings.js` returns to the main Configuration view and discards unapplied edits on `X`/reopen without wiping edits when refocusing an already-visible window. App `ExitRequested` prevents exit so the tray service stays resident; only the tray `Quit` item invokes `std::process::exit(0)`.
   - Frontend saves (`settings.js`) merge over the latest `getSettings()` snapshot so tray-toggled `autoStart` is never clobbered.

4. **Binary Footprint**:
   - `Cargo.toml` configures `[profile.release]` with `codegen-units = 1`, `lto = true`, `opt-level = "s"`, and `strip = true` (~6MB portable `.exe`). Because of full LTO, `cargo build --release` takes several minutes.

---

## Coding Patterns & Invariants

1. **Hardware PWM Ceiling, Perceptual Brightness & Flicker-Zone Stabilization (`busylight.rs`)**:
   - Kuando Busylight (`VID 0x27bb`) firmware interprets bytes `3..=5` as `0..=100%` hardware PWM duty cycles (`MAX_HARDWARE_PWM = 100.0`); any byte `>= 100` saturates at 100% continuous DC. `hardware_ceiling_for_color()` caps power factors so high-saturation colors stay within `0..=100` without clipping or hue shift.
   - Human brightness perception follows `BRIGHTNESS_GAMMA = 1.5` (softer than `2.4`/`2.8` because `COLOR_SCALE` already includes gamma shaping on secondary channels), and color scaling / `calculate_weather_color()` use `.round() as u8` instead of truncating casts.
   - Under 30 FPS HID updates, PWM duty cycles in `1..=12` beat against the MCU's internal PWM clock at ~9–10 Hz. `compute_pulse_power_bounds()` enforces `MIN_ACTIVE_CHANNEL_FLOOR = 13.0` (capped by `power_high * MAX_FLOOR_POWER_RATIO`, `0.55`) only on channels whose peak reaches `>= 13`, and `stabilize_pulse_channel()` keeps those active channels in `13..=100` while suppressing tiny trace secondary channels (`peak < 13`, such as `G=1, B=1` at `40°C`) to `0` so they do not strobe.

2. **Uniform 33ms Pulse Cadence & Hardware Keep-Alive (`busylight.rs`)**:
   - Every 65-byte `JUMP` HID write restarts the Busylight MCU's internal PWM timer; skipping HID writes when consecutive frames repeat at peaks/troughs produces a brief `30 Hz -> 0 Hz -> 30 Hz` brightness pop.
   - The 30 FPS pulse loop therefore writes every 33ms frame steadily while `active == true`; idle solid states resend the current report every `KEEPALIVE_INTERVAL` (`20s`) to satisfy the hardware watchdog.

3. **Single Source of Truth (`color.rs`, `busylight.rs`, `models.rs`)**:
   - All temperature-to-hex logic and hex parsing live in `color.rs` (shared by LED output and `tray.rs`).
   - All hardware pulse/solid updates must go through `BusylightController` methods (`set_solid`, `set_solid_pct`, `set_pulse`, `stop_pulse`) rather than mutating internal fields directly, preserving animation phase across unchanged updates and avoiding races when turning the light off.
   - All internal weather logic uses Celsius (`temperature` in `WeatherState` and `ManualState`); `AppConfig::format_temperature()` converts to `"F"` strictly for UI/tooltip display.

4. **Scheduled Off-Hours (`weather.rs`, `config.rs`, `lib.rs`)**:
   - `evaluate_night_state()` selects either solar time-of-day (`check_is_night_at()`, comparing `NaiveTime` so Open-Meteo `daily.sunrise`/`sunset` remain accurate across UTC midnight in NZ/Australia) or user-configured local `"HH:MM"` custom hours (`check_is_custom_night_at()`, supporting overnight and same-day intervals) based on `AppConfig::night_mode_type`.
   - `sync_scheduled_night_state()` re-evaluates the schedule on the 1-second timer loop so custom and solar transitions toggle the LED and tray icon within a second without extra API polls.

5. **Multi-Provider Smart Blend (`"both"` in `weather.rs`, `config.rs`, `settings.js`) & Decoupled Tooltip Lookahead**:
   - `AppConfig::requires_api_key()` guards setup checks whenever `provider` is `"openweathermap"` or `"both"`.
   - `WeatherService::geo_cache` caches resolved manual-location coordinates per `provider + location` so 15-minute polls avoid redundant geocoding API calls.
   - `evaluate_forecast_precip()` decouples the user's LED pulse horizon (`WeatherState::has_precipitation`) from the 24-hour tooltip lookahead (`WeatherState::precip_summary`): upcoming precipitation within 24 hours displays `"<Label> starting at <Time>"`, while active precipitation scans the multi-day forecast for transitions and end times (`until` / `indefinitely`, treating `"Rain"` <-> `"Light rain"` and `"Snow"` <-> `"Light snow"` symmetrically as non-transitions in `is_meaningful_precip_change()`). `classify_precip_label()` returns `"Low chance of rain"` / `"Low chance of snow"` for non-zero sub-threshold probabilities (`1%–34%` and `< 0.5 mm/hr`) and `"None"` at `0%` (rendered in distinct visual tiers alongside the `>= 35%` / `>= 0.5 mm/hr` caption in Diagnostics Mode).
   - `tray::update_tray_tooltip()` calls `apply_win32_wide_tooltip()` on Windows so `NOTIFYICONDATAW.cbSize` is populated explicitly (`128`-WCHAR `szTip`), bypassing `tray-icon 0.21.3`'s `cbSize = 0` legacy 64-WCHAR truncation, while `format_tray_tooltip()` trims long precipitation lines within `127` UTF-16 code units so `"Night mode"` on line 4 is preserved.
   - When `provider == "both"`, `WeatherService::fetch()` runs Open-Meteo (up to 7 days hourly) and OpenWeatherMap (up to 5 days / 40 x 3-hour blocks) concurrently via `tokio::join!`, falling back automatically if one provider errors, and calls `blend_weather_states()` to linearly align OWM 3-hour blocks onto Open-Meteo's hourly timeline while preserving Open-Meteo's days 6–7 directly beyond OWM's 5-day horizon. `WeatherState::provider_feeds` retains `Smart Blend`, `Open-Meteo`, and `OpenWeatherMap` snapshots so Diagnostics Mode can switch tabs across all three full multi-day streams.

---

## Critical Rules

- **Preserve Windows Subsystem**: Keep `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` in [main.rs](file:///z:/projects/weatherlight/src-tauri/src/main.rs) so production builds never flash a console window.
- **Zero Compiler Warnings**: All Rust modules must compile cleanly (`cargo test` and `cargo build --release`) with 0 warnings.
- **IPC Field Name Stability**: Keep `#[serde(rename_all = "camelCase")]` (and exact Tauri command arg names like `state_payload` -> `statePayload`) synchronized between `models.rs`, `config.rs`, `lib.rs`, and `src/api.js`.
- **Single `ResizeObserver` in UI**: Only register one `ResizeObserver` in `settings.js` during initialization, observing `.container` and measuring `container.getBoundingClientRect().height` + `body` vertical padding (never `document.documentElement.scrollHeight`, which clamps to `>= window.innerHeight` and prevents shrinking after tall views like Diagnostics close); never instantiate observers inside state-refresh helpers.

6. **Earthquake Alerts, Audible Tones & Portable Notifications (`earthquake.rs`, `busylight.rs`, `tray.rs`, `lib.rs`)**:
   - Auto provider selection routes NZ to GeoNet, Japan to JMA (`parse_jma_list_json` deduplicating by `eid`, preferring `en_anm`, and parsing ISO 6709 `cod` strings), North America (US/AK/HI/CA/MX/Caribbean) to USGS, and Europe/Australia/global to EMSC (which aggregates Geoscience Australia `AUST` and European networks), with automatic fallback. Always parse EMSC's positive `properties.depth` (not negated `geometry.coordinates[2]`) and handle `HTTP 204`.
   - Distance unit (`quake_distance_unit`: `"km"` or `"mi"`) is independent of temperature unit (`unit`: `"C"` or `"F"`).
   - `estimate_local_mmi()` implements **Allen, Wald & Worden (2012)** Table 3 (hypocentral distance model) so `"felt"` mode filters on shaking at the user's location rather than epicentral MMI. `LightPattern::Signal` conveys rounded local MMI (`1..=10`) via maritime group-flashing bursts (`220ms ON / 220ms OFF`, `1400ms` pause).
   - Busylight `buffer[8]` audio tones apply strictly on 65-byte Omega/Alpha reports (`is_new_protocol == true`): write `base + vol` once, switch to `0` (`AUDIO_KEEP_PLAYING_BYTE`) so 30 FPS frames do not restart the ringtone, and mute to `128` (`AUDIO_MUTE_BYTE`) after `quake_sound_duration_sec` (or continuously until expiry/dismissal/disable/manual-exit when `0`) across both active and idle worker branches.
   - Windows toast notifications use `Shell_NotifyIconW(NIM_MODIFY)` + `NIF_INFO` (`cbSize = 976`) so standalone portable `.exe` builds display notifications without requiring an installed Start Menu AUMID.

---

## Testing & Verification Protocols

1. **Automated Rust Unit Tests (`cargo test`)**:
   - Run `cargo test` inside `z:\projects\weatherlight\src-tauri`.
   - Covers `color.rs`, `config.rs` (including earthquake defaults/roundtrip/decoupled `format_distance`), `busylight.rs` (including `Strobe`/`Alternating`/`Signal` waveforms and `ringtone_byte`), `weather.rs`, `earthquake.rs` (Haversine, Allen–Wald–Worden calibration, USGS/EMSC/JMA/GeoNet JSON fixtures, ISO 6709 parsing, regional routing boxes, filtering & alert selection), `tray.rs` (`encode_wide_fixed`, alert ring rendering, `NOTIFYICONDATAW` size), and `lib.rs` (stacked tooltips with horizon-aware temp labels, active quake line, 127-UTF-16 ceiling guard & `-0°C` guard).
   - Reference fixtures in root: `Temperature Color Mappings.txt`, `supported.json`, and `generate_scale.js`.

2. **Live Dev / Release Verification**:
   - Interactive dev run: `npm run tauri dev` (supports right-click "Inspect Element" inside WebView).
   - Standalone release binary build: `npm run tauri build` or `cargo build --release` -> outputs `src-tauri/target/release/weatherlight.exe`.
