# Architecture Documentation

## Overview
**WeatherLight** is a native ambient weather visualization tool that interfaces with a **Kuando Busylight**. Rewritten from Electron to **Tauri v2**, it significantly reduces memory footprint and bundle size (~67MB down to ~6MB) while running silently in the Windows system tray, fetching local weather data, and translating temperature and precipitation into continuous light patterns and a dynamic tray icon.

## System Design

The Rust backend follows a **Shared State Concurrency** pattern built around `Arc<AppState>` (owned by Tauri's managed state) and dedicated background threads for weather polling and ~30 FPS HID animation.

```mermaid
graph TD
    User[End User] -->|Interact| Tray[Native System Tray]
    User -->|Configure / Test| SettingsWin["Settings & Diagnostics UI (src/)"]

    subgraph "Rust Backend (src-tauri/src)"
        Orchestrator[lib.rs Orchestrator & IPC Commands]
        Color[color.rs]
        Models[models.rs]
        Config[config.rs]
        Weather[weather.rs]
        Busylight[busylight.rs]
        TrayModule[tray.rs]
    end

    subgraph "External Services & Hardware"
        API_IP[ip-api.com Geolocation]
        API_OM[Open-Meteo API]
        API_OWM[OpenWeatherMap API]
        HW_Busy[Kuando Busylight USB HID]
    end

    SettingsWin <-->|api.js / Tauri IPC & Events| Orchestrator
    Orchestrator --> Models
    Orchestrator --> Config
    Orchestrator --> Color
    Orchestrator --> Weather
    Orchestrator --> TrayModule
    Orchestrator --> Busylight

    Weather -->|reqwest| API_IP
    Weather -->|reqwest| API_OM
    Weather -->|reqwest| API_OWM

    TrayModule -->|image crate| Tray
    Busylight -->|hidapi| HW_Busy
```

## Module Breakdown

### Backend (`src-tauri/src/`)

1. **`lib.rs` (Application Orchestrator & IPC Bridge)**
   - **Lifecycle**: Configures Tauri plugins (`single-instance`, `autostart`, `opener`), intercepts `WindowEvent::CloseRequested` (hiding `"main"`, restoring live weather lighting if Diagnostics manual mode was active, and emitting `"settings-window-closed"`) and `RunEvent::ExitRequested` so closing the Settings window hides to the system tray instead of quitting. `show_settings_window` unminimizes, shows, and focuses `"main"`, emitting `"settings-window-opened"` only when transitioning from hidden so refocusing an already-visible window preserves in-progress edits.
   - **Background Scheduler**: Spawns a Tokio task that runs `update_weather_pipeline` immediately at startup and every 15 minutes (`WEATHER_POLL_INTERVAL`), plus on demand when triggered by `"refresh_weather"` or `set_settings`, while idle 1-second ticks run `sync_scheduled_night_state` so sunset/sunrise and custom off-hour transitions apply promptly.
   - **IPC Commands**: Exposes 12 `#[tauri::command]` handlers (`get_settings`, `set_settings`, `close_settings`, `detect_location`, `validate_location`, `get_weather_state`, `get_device_info`, `get_busylight_status`, `set_manual_mode`, `apply_manual_state`, `open_external`, `resize_settings`) and emits `"busylight-status"`, `"settings-window-closed"`, and `"settings-window-opened"` lifecycle events.
   - **Formatting & Control Helpers**: `format_tooltip_temp_line` and `format_tray_tooltip` (build stacked multi-line text with Location, horizon-aware temperature line — `"Currently <Temp>°<Unit>"` for `"current"` or `"High of <Temp>°<Unit> (next 6 hours | rest of today | next 24 hours)"` for forecast highs — with `-0.0` guard, optional precipitation summary/`Precip`, and optional `Night mode`, keeping the total within the 127-UTF-16-unit `NOTIFYICONDATAW` limit so `Night mode` is preserved), `apply_lighting_target`, `apply_weather_state_outputs`, `set_manual_mode_state`, `show_settings_window`, and `sync_scheduled_night_state`.

2. **`color.rs` (Color Scale & Hex Parsing)**
   - Owns the canonical 121-stop `COLOR_SCALE` (`-50.0°C` to `+70.0°C`), `calculate_weather_color` (linear per-channel interpolation with `.round()` clamping), `hex_to_rgb`, and `hex_to_rgba`.
   - Shared single source of truth for both `BusylightController` lighting output and `tray.rs` icon rendering.

3. **`models.rs` (Shared IPC DTOs)**
   - Defines `SunTimes`, `WeatherState`, `ProviderFeedSnapshot`, `ForecastItem`, `LocationDetectResult`, `LocationValidationResult`, `DeviceInfoResult`, and `ManualState`.
   - Uses `#[serde(rename_all = "camelCase")]` on multi-word structs to align 1:1 with JavaScript property names.

4. **`config.rs` (Persistent Configuration)**
   - Manages `AppConfig` serialized to `<DATA_DIR>/WeatherLight/config.json` (`%APPDATA%\WeatherLight\config.json` on Windows) with `#[serde(rename_all = "camelCase", default)]`.
   - Provides `load_config`, `save_config`, `get_config_path`, `AppConfig::requires_api_key`, and `AppConfig::format_temperature`.

5. **`busylight.rs` (USB HID Driver & Smooth Pulse Engine)**
   - Drives Plenom/Kuando Omega/Alpha devices (`VID 0x27bb`, 65-byte report with 16-bit big-endian checksum) and legacy Microchip UC devices (`VID 0x04d8`, 9-byte report) directly over `hidapi`.
   - Enforces Kuando's `0..=100` hardware PWM duty-cycle ceiling (`MAX_HARDWARE_PWM = 100.0`, via `hardware_ceiling_for_color`) across `compute_pulse_power_bounds`, `light_pct`, and `degamma` so high-saturation temperatures (such as `40°C` `(255, 1, 1)` or `-19°C` `(25, 25, 140)`) never pin flat at 100% DC.
   - Spawns a dedicated `std::thread` polling `PulseState` at ~30 FPS (`compute_pulse_frame`), isolated from async weather requests.
   - Applies a `1.5` perceptual brightness exponent (`BRIGHTNESS_GAMMA`) with rounded scaling (`scale_color_with_power`) and low-PWM beat-flicker stabilization (`stabilize_pulse_channel` + `MIN_ACTIVE_CHANNEL_FLOOR = 13.0` / `MIN_SMOOTH_PULSE_PWM = 13` capped at `MAX_FLOOR_POWER_RATIO = 0.55`): active channels whose peak reaches `>= 13` are floored at `13` (staying clear of the `1..=12` 30 FPS beat-flicker zone), while tiny trace channels (`peak < 13`, such as `G=1, B=1` at `40°C`) are suppressed to `0` so they never strobe at ~10 Hz.
   - Emits active pulse frames at a steady 33ms USB HID cadence without skipping repeated turnaround frames (preventing transient `+35%` PWM-reset brightness pops at cycle troughs), while idle solid states send a 20-second keep-alive packet (`KEEPALIVE_INTERVAL`) for the hardware watchdog.

6. **`weather.rs` (Weather Providers, Smart Blend & Horizons)**
   - Wraps `reqwest::Client` (10-second timeout) with an in-memory `geo_cache` (avoiding repeated manual geocoding API calls across 15-minute polls) for IP geolocation (`ip-api.com`), free-form location geocoding (Open-Meteo and OpenWeatherMap), and weather feeds (`"open-meteo"`, `"openweathermap"`, and `"both"`).
   - In `"both"` (Smart Blend) mode, fetches Open-Meteo (up to 7 days hourly) and OpenWeatherMap (up to 5 days / 40 x 3-hour blocks) concurrently (`tokio::join!`) with automatic failover to whichever provider responds; aligns OWM's live reading and 3-hour blocks onto Open-Meteo's hourly timeline via linear interpolation (`blend_weather_states`), keeping Open-Meteo's days 6–7 directly beyond OWM's 5-day horizon.
   - Evaluates `is_night` via `evaluate_night_state`, supporting solar sunrise/sunset (`check_is_night_at`, handling wrapped UTC midnight intervals such as NZ/AU) and user-configured local `"HH:MM"` custom hours (`check_is_custom_night_at`).
   - Evaluates configurable temperature high horizons (`current`, `short_high`, `today_high`, `day_high`) and LED precipitation pulse horizons (`none`, `immediate`, `short`, `today`, `day`) separately from the 24-hour tooltip/Diagnostics precipitation summary (`evaluate_forecast_precip` / `is_precip_triggered`): pulsing respects the user's configured horizon, while `precip_summary` scans up to 24 hours (reporting `"<Label> starting at <Time>[ tomorrow|<Weekday>]"` when upcoming, or scanning across the full multi-day buffer for transitions and clearing via `is_meaningful_precip_change` + `format_relative_clock` when currently precipitating), classifies sub-threshold trace odds (`1%–34%` and `< 0.5 mm/hr`) as `"Low chance of rain"` / `"Low chance of snow"` (`classify_precip_label`), and returns the complete multi-day `debug_forecast` to Diagnostics Mode.

7. **`tray.rs` (System Tray & Dynamic Swatch Icon)**
   - Builds the system tray menu (`Refresh`, `Settings`, `Start with Windows`, `Quit`) via Tauri's tray API. Note that `Quit` calls `std::process::exit(0)` to bypass exit prevention.
   - Syncs OS autostart changes back to `AppConfig` and `config.json`.
   - Generates a 16x16 RGBA swatch (`render_tray_icon_rgba`) with 2px rounded-corner transparency; when Night Mode is active, paints the upper half black with 5 white stars (`NIGHT_STAR_COORDS`).
   - On Windows, `update_tray_tooltip` also sends a `Shell_NotifyIconW(NIM_MODIFY)` update with explicit `NOTIFYICONDATAW.cbSize` (`encode_wide_sz_tip`) so multi-line tooltips use the full 127-UTF-16-unit buffer instead of being truncated at the legacy 64-WCHAR limit by `tray-icon 0.21.3` (`cbSize = 0`).

### Frontend (`src/`)
- **`src/api.js`**: Clean JSDoc-documented `window.api` facade over Tauri's `invoke` and `listen`, including `onSettingsWindowClosed` and `onSettingsWindowOpened` lifecycle event subscriptions.
- **`src/settings.html` / `src/settings.js`**: Vanilla HTML/CSS/JS controller structured into 5 sections (DOM Registry, Auto-Resize/Hydration, Location/Settings Handlers, Hardware Status/External Links, Diagnostics Mode). Uses a single `ResizeObserver` so the native window dynamically matches content height, preserves background flags like `autoStart` when saving, resets cleanly to the main Configuration view while discarding unapplied edits (with a monotonic `formSessionGen` token to drop stale in-flight location/diagnostics responses) whenever the window closes via `Cancel`/`X` or reopens from hidden, and renders Diagnostics feed tabs (`Smart Blend`, `Open-Meteo`, `OpenWeatherMap`) whenever `weather.providerFeeds` has multiple snapshots.

## Data Flow

1. **Initialization**: `setup()` loads `AppConfig`, initializes `BusylightController` and `WeatherService`, reconciles OS autostart state, registers the tray icon, and starts the 15-minute scheduler.
2. **Weather Update (`update_weather_pipeline`)**:
   - Validates location/API key readiness (`WeatherLight - Setup Required` if incomplete).
   - Fetches normalized `WeatherState` from Open-Meteo, OpenWeatherMap, or both concurrently (`"both"` Smart Blend).
   - Formats display-unit tray tooltip (`°C`/`°F`) and regenerates the 16x16 tray icon.
   - Unless Diagnostics `manual_mode` is active, turns off the LED during night mode (`config.sunset_sunrise && weather.is_night`) or drives either `set_pulse` (when `weather.has_precipitation && config.pulse`) or `set_solid_pct`.
   - Emits `"busylight-status"` so any open Settings UI reflects current hardware connectivity.

## Build & Test Pipeline
- **Unit Tests**: Run `cargo test` inside `src-tauri/` to verify color interpolation, config serialization/conversion, pulse curves/bounds, weather horizons/night logic, tray RGBA rendering, and tooltip formatting without physical USB hardware.
- **Release Binary**: Run `npm run tauri build` (or `cargo build --release` in `src-tauri/`) with `Cargo.toml` LTO/size optimizations to produce the standalone portable Windows binary at `src-tauri/target/release/weatherlight.exe` (~6MB, relies on host WebView2).
