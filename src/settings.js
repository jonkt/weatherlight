/**
 * @fileoverview Controller logic for the 4-tab WeatherLight Settings & Diagnostics window.
 *
 * Organized into five responsibilities:
 * 1. Initialization, DOM element registry & tab navigation
 * 2. Window auto-sizing (`ResizeObserver`) & UI state synchronization
 * 3. Location detection/validation & Settings form persistence
 * 4. Hardware status updates & external attribution links
 * 5. Feed inspection (Weather + Earthquake) & Diagnostics manual testing
 */

/** Periodic UI refresh cadence (10 seconds) for sunrise/sunset & hardware status. */
const STATUS_POLL_INTERVAL_MS = 10_000;

/** Cap window height cleanly below screen height so expanded feeds never clip off-screen. */
const MAX_WINDOW_HEIGHT_MARGIN_PX = 90;

/** Diagnostics manual test speed (quick 1.5s cycle so pulsing is immediately verifiable). */
const MANUAL_TEST_PULSE_SPEED_MS = 1500;

/** @type {Record<string, HTMLElement | null>} Cached DOM node references initialized on load. */
let dom = {};

/** Pending debounce timer for window auto-resize calculations. */
let resizeTimeout = null;

/** Tracks whether the Settings form contains unapplied edits. */
let isDirty = false;

/** Timer resetting temporary "Applied ✓" label back to "Apply". */
let applyFeedbackTimeout = null;

/** Latest cached `WeatherState` backing Weather Forecast Feed tabs and Diagnostics. */
let cachedWeather = null;

/** Latest cached `EarthquakeState` backing Earthquake Report Feed and Diagnostics. */
let cachedQuakeState = null;

/** Currently selected Weather Forecast Feed tab id (`'blended' | 'open-meteo' | 'openweathermap'`). */
let activeFeedId = 'blended';

/** Currently selected top-level tab id. */
let activeTabId = 'configuration';

/** Monotonic token incremented on window reset so stale async lookups cannot overwrite reverted fields. */
let formSessionGen = 0;

document.addEventListener('DOMContentLoaded', () => {
    initializeApp();
});

// =============================================================================
// 1. Initialization, DOM Registry & Tab Navigation
// =============================================================================

function initializeApp() {
    dom = {
        container: document.querySelector('.container'),
        navTabs: Array.from(document.querySelectorAll('.nav-tab')),
        tabPanels: {
            configuration: document.getElementById('tab-configuration'),
            weather: document.getElementById('tab-weather'),
            earthquake: document.getElementById('tab-earthquake'),
            diagnostics: document.getElementById('tab-diagnostics'),
        },

        // Configuration tab
        autoLocation: document.getElementById('autoLocation'),
        location: document.getElementById('location'),
        locationStatus: document.getElementById('location-status'),
        provider: document.getElementById('provider'),
        providerBlendHint: document.getElementById('provider-blend-hint'),
        apiKeyContainer: document.getElementById('apiKeyContainer'),
        apiKeyHelpIcon: document.getElementById('apiKeyHelpIcon'),
        apiKeyHelp: document.getElementById('apiKeyHelp'),
        apiKey: document.getElementById('apiKey'),
        quakeProvider: document.getElementById('quakeProvider'),
        weatherFeedDetails: document.getElementById('weatherFeedDetails'),
        quakeFeedDetails: document.getElementById('quakeFeedDetails'),
        diagFeedTabs: document.getElementById('diag-feed-tabs'),
        diagTableWrap: document.getElementById('diag-table-wrap'),
        diagForecastTable: document.getElementById('diag-forecast-table'),
        quakeFeedStatus: document.getElementById('quake-feed-status'),
        quakeFeedRefresh: document.getElementById('quake-feed-refresh'),
        quakeFeedTable: document.getElementById('quake-feed-table'),

        // Weather Preferences tab
        tempHorizon: document.getElementById('tempHorizon'),
        precipHorizon: document.getElementById('precipHorizon'),
        pulseSpeedContainer: document.getElementById('pulse-speed-container'),
        pulseSpeed: document.getElementById('pulseSpeed'),
        pulseSpeedValue: document.getElementById('pulseSpeedValue'),
        maxBrightness: document.getElementById('maxBrightness'),
        maxBrightnessValue: document.getElementById('maxBrightnessValue'),
        sunsetSunrise: document.getElementById('sunsetSunrise'),
        nightScheduleContainer: document.getElementById('nightScheduleContainer'),
        nightModeSunset: document.getElementById('nightModeSunset'),
        nightModeCustom: document.getElementById('nightModeCustom'),
        nightStartTime: document.getElementById('nightStartTime'),
        nightEndTime: document.getElementById('nightEndTime'),
        sunTimes: document.getElementById('sunTimes'),

        // Earthquake Preferences tab
        quakeEnabled: document.getElementById('quakeEnabled'),
        quakeOptionsContainer: document.getElementById('quakeOptionsContainer'),
        quakeFilterFelt: document.getElementById('quakeFilterFelt'),
        quakeFilterCustom: document.getElementById('quakeFilterCustom'),
        quakeFeltOptions: document.getElementById('quakeFeltOptions'),
        quakeCustomOptions: document.getElementById('quakeCustomOptions'),
        quakeMinMmi: document.getElementById('quakeMinMmi'),
        quakeMinMag: document.getElementById('quakeMinMag'),
        quakeMinMagValue: document.getElementById('quakeMinMagValue'),
        quakeMaxRadius: document.getElementById('quakeMaxRadius'),
        quakeMaxRadiusValue: document.getElementById('quakeMaxRadiusValue'),
        quakeMaxDepth: document.getElementById('quakeMaxDepth'),
        quakeMaxDepthValue: document.getElementById('quakeMaxDepthValue'),
        quakeDuration: document.getElementById('quakeDuration'),
        quakeDurationValue: document.getElementById('quakeDurationValue'),
        quakeLightBox: document.getElementById('quakeLightBox'),
        quakeLightPattern: document.getElementById('quakeLightPattern'),
        quakeColor: document.getElementById('quakeColor'),
        quakeSecondaryColorWrap: document.getElementById('quakeSecondaryColorWrap'),
        quakeSecondaryColor: document.getElementById('quakeSecondaryColor'),
        quakeSignalHint: document.getElementById('quakeSignalHint'),
        quakeFullBrightness: document.getElementById('quakeFullBrightness'),
        quakeBreakNightMode: document.getElementById('quakeBreakNightMode'),
        quakeBreakNightHelpIcon: document.getElementById('quakeBreakNightHelpIcon'),
        quakeBreakNightHelp: document.getElementById('quakeBreakNightHelp'),
        quakeSoundSection: document.getElementById('quakeSoundSection'),
        quakeSoundEnabled: document.getElementById('quakeSoundEnabled'),
        quakeSoundOptions: document.getElementById('quakeSoundOptions'),
        quakeSoundTone: document.getElementById('quakeSoundTone'),
        quakeSoundDuration: document.getElementById('quakeSoundDuration'),
        quakeSoundVolume: document.getElementById('quakeSoundVolume'),
        quakeSoundVolumeValue: document.getElementById('quakeSoundVolumeValue'),
        quakeNotifyWindows: document.getElementById('quakeNotifyWindows'),

        // Diagnostics tab
        diagDeviceInfo: document.getElementById('diag-device-info'),
        diagWeatherInfo: document.getElementById('diag-weather-info'),
        diagQuakeInfo: document.getElementById('diag-quake-info'),
        diagQuakeDismiss: document.getElementById('diag-quake-dismiss'),
        diagManualMode: document.getElementById('diag-manual-mode'),
        diagControls: document.getElementById('diag-controls'),
        diagTemp: document.getElementById('diag-temp'),
        diagTempValue: document.getElementById('diag-temp-value'),
        diagPulse: document.getElementById('diag-pulse'),
        diagTestQuake: document.getElementById('diag-test-quake'),

        // Footer & shared action buttons
        deviceWarning: document.getElementById('device-warning'),
        connectionStatus: document.getElementById('connection-status'),
        applyButton: document.getElementById('apply'),
        saveButton: document.getElementById('save'),
        closeButton: document.getElementById('close'),

        // External links & attribution
        owmLink: document.getElementById('owmLink'),
        openMeteoLink: document.getElementById('openMeteoLink'),
        owmFooterLink: document.getElementById('owmFooterLink'),
        footerOpenMeteoWrap: document.getElementById('footerOpenMeteoWrap'),
        footerBothSep: document.getElementById('footerBothSep'),
        footerOwmWrap: document.getElementById('footerOwmWrap'),
        geonetLink: document.getElementById('geonetLink'),
        emscLink: document.getElementById('emscLink'),
        jmaLink: document.getElementById('jmaLink'),
        usgsLink: document.getElementById('usgsLink'),
        busylightLink: document.getElementById('busylightLink'),
    };

    setupWindowAutoResize();
    attachTabListeners();
    attachSettingsListeners();
    attachExternalLinkListeners();
    attachFeedAndDiagnosticsListeners();
    hydrateInitialState();
}

/**
 * Switches the active top-level tab, cleaning up Diagnostics manual mode when leaving it
 * and refreshing live summaries when opening Diagnostics.
 * @param {string} tabId
 */
function switchTab(tabId) {
    if (!dom.tabPanels[tabId]) return;
    if (activeTabId === 'diagnostics' && tabId !== 'diagnostics') {
        exitManualModeIfActive(true);
    }
    activeTabId = tabId;

    dom.navTabs.forEach((btn) => {
        btn.classList.toggle('active', btn.dataset.tab === tabId);
    });
    Object.entries(dom.tabPanels).forEach(([id, panel]) => {
        if (panel) panel.classList.toggle('active', id === tabId);
    });

    if (tabId === 'diagnostics') {
        loadDiagnostics();
        if (dom.diagTemp) dom.diagTemp.dispatchEvent(new Event('input'));
    }

    syncWindowSize();
}

function attachTabListeners() {
    dom.navTabs.forEach((btn) => {
        btn.addEventListener('click', () => {
            switchTab(btn.dataset.tab);
        });
    });
}

// =============================================================================
// 2. Window Auto-Sizing & UI State Synchronization
// =============================================================================

function syncWindowSize() {
    if (resizeTimeout) clearTimeout(resizeTimeout);
    resizeTimeout = setTimeout(() => {
        const container = dom.container || document.querySelector('.container');
        if (!container) return;

        const bodyStyle = window.getComputedStyle(document.body);
        const verticalPadding =
            (parseFloat(bodyStyle.paddingTop) || 20) +
            (parseFloat(bodyStyle.paddingBottom) || 20);
        const contentHeight = Math.ceil(
            container.getBoundingClientRect().height + verticalPadding,
        );
        const availHeight = (window.screen && window.screen.availHeight) || 900;
        const maxHeight = Math.max(520, availHeight - MAX_WINDOW_HEIGHT_MARGIN_PX);
        const optimalHeight = Math.min(contentHeight, maxHeight);

        if (window.api && window.api.resizeSettings) {
            window.api.resizeSettings(optimalHeight);
        }
    }, 10);
}

function setupWindowAutoResize() {
    const targetNode = dom.container || document.body;
    if (!targetNode) return;
    const resizeObserver = new ResizeObserver(() => {
        syncWindowSize();
    });
    resizeObserver.observe(targetNode);
}

function getSelectedUnit() {
    return document.querySelector('input[name="unit"]:checked')?.value || 'C';
}

function getSelectedQuakeDistanceUnit() {
    return document.querySelector('input[name="quakeDistanceUnit"]:checked')?.value || 'km';
}

function updateQuakeSliderLabels() {
    const distanceUnit = getSelectedQuakeDistanceUnit();
    if (dom.quakeMinMag && dom.quakeMinMagValue) {
        dom.quakeMinMagValue.textContent = `M${parseFloat(dom.quakeMinMag.value).toFixed(1)}`;
    }
    if (dom.quakeMaxRadius && dom.quakeMaxRadiusValue) {
        dom.quakeMaxRadiusValue.textContent = window.earthquakeUI.formatQuakeRadiusLabel(
            dom.quakeMaxRadius.value,
            distanceUnit,
        );
    }
    if (dom.quakeMaxDepth && dom.quakeMaxDepthValue) {
        dom.quakeMaxDepthValue.textContent = window.earthquakeUI.formatQuakeDepthLabel(
            dom.quakeMaxDepth.value,
            distanceUnit,
        );
    }
    if (dom.quakeDuration && dom.quakeDurationValue) {
        const mins = parseInt(dom.quakeDuration.value, 10);
        dom.quakeDurationValue.textContent = `${mins} min`;
    }
    if (dom.quakeSoundVolume && dom.quakeSoundVolumeValue) {
        dom.quakeSoundVolumeValue.textContent = `${dom.quakeSoundVolume.value} / 7`;
    }
}

function updateUIState() {
    const provider = dom.provider.value;
    const isOWM = provider === 'openweathermap' || provider === 'both';
    const isBoth = provider === 'both';

    dom.apiKeyContainer.style.display = isOWM ? 'block' : 'none';
    if (dom.providerBlendHint) {
        dom.providerBlendHint.style.display = isBoth ? 'block' : 'none';
    }

    if (dom.footerOpenMeteoWrap && dom.footerOwmWrap && dom.footerBothSep) {
        dom.footerOpenMeteoWrap.style.display = provider === 'openweathermap' ? 'none' : 'inline';
        dom.footerBothSep.style.display = isBoth ? 'inline' : 'none';
        dom.footerOwmWrap.style.display = isOWM ? 'inline' : 'none';
    }

    const precipHorizonVal = dom.precipHorizon.value || 'none';
    dom.pulseSpeedContainer.style.display = precipHorizonVal !== 'none' ? 'block' : 'none';

    // Off-hours schedule
    const scheduleEnabled = dom.sunsetSunrise.checked;
    const nightModeType =
        document.querySelector('input[name="nightModeType"]:checked')?.value || 'sunset';
    const isCustomSchedule = nightModeType === 'custom';
    const hardwareDisconnected = dom.sunsetSunrise.disabled;

    if (dom.nightScheduleContainer) {
        dom.nightScheduleContainer.style.display = scheduleEnabled ? 'flex' : 'none';
    }
    if (dom.sunTimes) {
        dom.sunTimes.style.display =
            scheduleEnabled && !isCustomSchedule && dom.sunTimes.innerHTML.trim()
                ? 'flex'
                : 'none';
    }
    if (dom.nightStartTime && dom.nightEndTime) {
        const disableTimes = hardwareDisconnected || !scheduleEnabled || !isCustomSchedule;
        dom.nightStartTime.disabled = disableTimes;
        dom.nightEndTime.disabled = disableTimes;
    }

    // Location input
    const isAuto = dom.autoLocation.checked;
    dom.location.disabled = isAuto;
    if (isAuto) {
        dom.location.placeholder = 'Auto-detecting...';
    } else {
        dom.location.placeholder = 'City, Country';
        if (dom.location.value === 'Detecting location...') {
            dom.location.value = '';
        }
    }

    // Earthquake Preferences conditional visibility
    const quakeEnabled = Boolean(dom.quakeEnabled && dom.quakeEnabled.checked);
    if (dom.quakeOptionsContainer) {
        dom.quakeOptionsContainer.style.opacity = quakeEnabled ? '1' : '0.5';
        dom.quakeOptionsContainer.style.pointerEvents = quakeEnabled ? 'auto' : 'none';
    }

    const filterMode =
        document.querySelector('input[name="quakeFilterMode"]:checked')?.value || 'felt';
    if (dom.quakeFeltOptions) {
        dom.quakeFeltOptions.style.display = filterMode === 'felt' ? 'block' : 'none';
    }
    if (dom.quakeCustomOptions) {
        dom.quakeCustomOptions.style.display = filterMode === 'custom' ? 'block' : 'none';
    }

    const pattern = dom.quakeLightPattern ? dom.quakeLightPattern.value : 'alternating';
    if (dom.quakeSecondaryColorWrap) {
        dom.quakeSecondaryColorWrap.style.display = pattern === 'alternating' ? 'flex' : 'none';
    }
    if (dom.quakeSignalHint) {
        dom.quakeSignalHint.style.display = pattern === 'signal' ? 'block' : 'none';
    }

    const soundEnabled = Boolean(dom.quakeSoundEnabled && dom.quakeSoundEnabled.checked);
    if (dom.quakeSoundOptions) {
        dom.quakeSoundOptions.style.display = soundEnabled ? 'block' : 'none';
    }

    updateQuakeSliderLabels();
    syncWindowSize();
}

function setDirtyState(dirty, showAppliedFeedback = false) {
    isDirty = dirty;

    if (applyFeedbackTimeout) {
        clearTimeout(applyFeedbackTimeout);
        applyFeedbackTimeout = null;
    }

    if (dirty) {
        dom.applyButton.disabled = false;
        dom.applyButton.textContent = 'Apply';
        dom.closeButton.textContent = 'Cancel';
    } else {
        dom.applyButton.disabled = true;
        dom.closeButton.textContent = 'Close';

        if (showAppliedFeedback) {
            dom.applyButton.textContent = 'Applied ✓';
            applyFeedbackTimeout = setTimeout(() => {
                dom.applyButton.textContent = 'Apply';
                applyFeedbackTimeout = null;
            }, 1500);
        } else {
            dom.applyButton.textContent = 'Apply';
        }
    }
}

function populateFormFromSettings(settings, weather) {
    dom.provider.value = settings.provider || 'open-meteo';
    dom.quakeProvider.value = settings.quakeProvider || 'auto';

    const unitVal = settings.unit || 'C';
    const unitRadio = document.querySelector(`input[name="unit"][value="${unitVal}"]`);
    if (unitRadio) unitRadio.checked = true;

    dom.autoLocation.checked = Boolean(settings.autoLocation);
    dom.apiKey.value = settings.apiKey || '';

    if (settings.autoLocation) {
        dom.location.value =
            weather && weather.locationName ? weather.locationName : 'Detecting location...';
    } else {
        dom.location.value = settings.location || '';
    }

    dom.pulseSpeed.value = (settings.pulseSpeed || 5000) / 1000;
    dom.pulseSpeedValue.textContent = `${parseFloat(dom.pulseSpeed.value).toFixed(1)}s`;

    dom.maxBrightness.value = settings.maxBrightness ?? 60;
    dom.maxBrightnessValue.textContent = `${dom.maxBrightness.value}%`;

    dom.sunsetSunrise.checked = Boolean(settings.sunsetSunrise);
    const nightModeType = settings.nightModeType === 'custom' ? 'custom' : 'sunset';
    const nightModeRadio = document.querySelector(
        `input[name="nightModeType"][value="${nightModeType}"]`,
    );
    if (nightModeRadio) nightModeRadio.checked = true;
    dom.nightStartTime.value = settings.nightStartTime || '22:00';
    dom.nightEndTime.value = settings.nightEndTime || '07:00';
    dom.tempHorizon.value = settings.tempHorizon || 'current';
    dom.precipHorizon.value = settings.precipHorizon || 'immediate';

    // Earthquake preferences
    dom.quakeEnabled.checked = Boolean(settings.quakeEnabled);
    const filterMode = settings.quakeFilterMode === 'custom' ? 'custom' : 'felt';
    const filterRadio = document.querySelector(`input[name="quakeFilterMode"][value="${filterMode}"]`);
    if (filterRadio) filterRadio.checked = true;
    const distUnit = settings.quakeDistanceUnit === 'mi' ? 'mi' : 'km';
    const distRadio = document.querySelector(`input[name="quakeDistanceUnit"][value="${distUnit}"]`);
    if (distRadio) distRadio.checked = true;
    dom.quakeMinMmi.value = Number(settings.quakeMinMmi ?? 3.0).toFixed(1);
    dom.quakeMinMag.value = settings.quakeMinMagnitude ?? 4.0;
    dom.quakeMaxRadius.value = settings.quakeMaxRadiusKm ?? 150;
    dom.quakeMaxDepth.value = settings.quakeMaxDepthKm ?? 700;
    dom.quakeDuration.value = settings.quakeAlertDurationMin ?? 15;
    dom.quakeLightPattern.value = settings.quakeLightPattern || 'alternating';
    dom.quakeColor.value = settings.quakeColor || '#ff0000';
    dom.quakeSecondaryColor.value = settings.quakeSecondaryColor || '#ffffff';
    dom.quakeFullBrightness.checked = settings.quakeFullBrightness !== false;
    dom.quakeBreakNightMode.checked = Boolean(settings.quakeBreakNightMode);
    dom.quakeSoundEnabled.checked = Boolean(settings.quakeSoundEnabled);
    dom.quakeSoundDuration.value = String(settings.quakeSoundDurationSec ?? 0);
    dom.quakeSoundTone.value = settings.quakeSoundTone || 'kuando_train';
    dom.quakeSoundVolume.value = settings.quakeSoundVolume ?? 3;
    dom.quakeNotifyWindows.checked = settings.quakeNotifyWindows !== false;

    updateUIState();
}

function collectCurrentSettingsObject(latestSettings) {
    return {
        ...latestSettings,
        provider: dom.provider.value,
        unit: getSelectedUnit(),
        autoLocation: dom.autoLocation.checked,
        location: dom.location.value.trim(),
        apiKey: dom.apiKey.value.trim(),
        pulse: dom.precipHorizon.value !== 'none',
        pulseSpeed: Math.round(parseFloat(dom.pulseSpeed.value) * 1000),
        maxBrightness: parseInt(dom.maxBrightness.value, 10),
        sunsetSunrise: dom.sunsetSunrise.checked,
        nightModeType:
            document.querySelector('input[name="nightModeType"]:checked')?.value || 'sunset',
        nightStartTime: dom.nightStartTime.value || '22:00',
        nightEndTime: dom.nightEndTime.value || '07:00',
        tempHorizon: dom.tempHorizon.value,
        precipHorizon: dom.precipHorizon.value,

        quakeEnabled: dom.quakeEnabled.checked,
        quakeProvider: dom.quakeProvider.value,
        quakeFilterMode:
            document.querySelector('input[name="quakeFilterMode"]:checked')?.value || 'felt',
        quakeDistanceUnit: getSelectedQuakeDistanceUnit(),
        quakeMinMmi: parseFloat(dom.quakeMinMmi.value),
        quakeMinMagnitude: parseFloat(dom.quakeMinMag.value),
        quakeMaxRadiusKm: parseFloat(dom.quakeMaxRadius.value),
        quakeMaxDepthKm: parseFloat(dom.quakeMaxDepth.value),
        quakeAlertDurationMin: parseInt(dom.quakeDuration.value, 10),
        quakeLightPattern: dom.quakeLightPattern.value,
        quakeColor: dom.quakeColor.value,
        quakeSecondaryColor: dom.quakeSecondaryColor.value,
        quakeFullBrightness: dom.quakeFullBrightness.checked,
        quakeBreakNightMode: dom.quakeBreakNightMode.checked,
        quakeSoundEnabled: dom.quakeSoundEnabled.checked,
        quakeSoundDurationSec: parseInt(dom.quakeSoundDuration.value, 10) || 0,
        quakeSoundTone: dom.quakeSoundTone.value,
        quakeSoundVolume: parseInt(dom.quakeSoundVolume.value, 10),
        quakeNotifyWindows: dom.quakeNotifyWindows.checked,
    };
}

async function saveCurrentSettings() {
    const latestSettings = await window.api.getSettings();
    const settings = collectCurrentSettingsObject(latestSettings);
    await window.api.saveSettings(settings);
    return settings;
}

async function hydrateInitialState() {
    const gen = formSessionGen;

    window.api.onBusylightStatus((connected) => {
        updateHardwareStatus(connected);
    });
    window.api.onSettingsWindowClosed(() => {
        resetSettingsWindow();
    });
    window.api.onSettingsWindowOpened(() => {
        resetSettingsWindow();
    });

    const [settings, weather, eqState, isConnected] = await Promise.all([
        window.api.getSettings(),
        window.api.getWeatherState(),
        window.api.getEarthquakeState(),
        window.api.getBusylightStatus(),
    ]);

    if (gen === formSessionGen) {
        cachedWeather = weather;
        cachedQuakeState = eqState;
        populateFormFromSettings(settings, weather);
        renderSunTimes(weather);
        renderWeatherFeed(cachedWeather, activeFeedId);
        renderQuakeFeed();
        setDirtyState(false);
    }
    updateHardwareStatus(isConnected);

    setInterval(async () => {
        const [latestWeather, latestQuake, connected] = await Promise.all([
            window.api.getWeatherState(),
            window.api.getEarthquakeState(),
            window.api.getBusylightStatus(),
        ]);
        cachedWeather = latestWeather;
        cachedQuakeState = latestQuake;
        renderSunTimes(latestWeather);
        if (dom.weatherFeedDetails && dom.weatherFeedDetails.open) {
            renderWeatherFeed(cachedWeather, activeFeedId);
        }
        if (dom.quakeFeedDetails && dom.quakeFeedDetails.open) {
            renderQuakeFeed();
        }
        if (activeTabId === 'diagnostics') {
            renderDiagnosticsWeatherSummary(cachedWeather, activeFeedId);
            window.earthquakeUI.renderDiagnosticsQuakeStatus(
                cachedQuakeState,
                collectCurrentSettingsObject({}),
                cachedWeather,
                Boolean(cachedWeather && cachedWeather.isNight && dom.sunsetSunrise.checked),
                { infoEl: dom.diagQuakeInfo, dismissBtn: dom.diagQuakeDismiss },
            );
        }
        updateHardwareStatus(connected);
    }, STATUS_POLL_INTERVAL_MS);
}

// =============================================================================
// 3. Location Detection & Validation + Settings Form Handlers
// =============================================================================

function setLocationStatus(text, color) {
    dom.locationStatus.textContent = text;
    dom.locationStatus.style.color = color;
}

async function detectAndPopulateLocation() {
    const gen = formSessionGen;
    dom.location.placeholder = 'Detecting location...';
    dom.location.value = 'Detecting location...';
    setLocationStatus('Detecting location...', '#666');

    try {
        const detected = await window.api.detectLocation();
        if (gen !== formSessionGen || !dom.autoLocation.checked) return;

        if (detected && detected.city) {
            dom.location.value = `${detected.city}, ${detected.country}`;
            setLocationStatus('✔ Location detected', '#28a745');
        } else {
            dom.location.value = '';
            setLocationStatus('Could not detect location', 'red');
        }
    } catch (e) {
        console.error(e);
        if (gen !== formSessionGen || !dom.autoLocation.checked) return;
        dom.location.value = '';
        setLocationStatus('Detection failed', 'red');
    }
}

async function validateLocationInput() {
    const loc = dom.location.value.trim();
    if (dom.autoLocation.checked || !loc || loc === 'Detecting location...') return;

    const gen = formSessionGen;
    setLocationStatus('Validating...', '#666');

    const result = await window.api.validateLocation(loc);
    if (gen !== formSessionGen || dom.autoLocation.checked) return;

    if (result.valid) {
        dom.location.value = result.name;
        setLocationStatus('✔ Location OK', '#28a745');
    } else {
        setLocationStatus('✖ Location not found; please use this format: City, Country', '#dc3545');
    }
}

function attachSettingsListeners() {
    const markDirty = () => setDirtyState(true);
    const markDirtyAndSync = () => {
        updateUIState();
        markDirty();
    };

    dom.provider.addEventListener('change', markDirtyAndSync);
    dom.quakeProvider.addEventListener('change', markDirty);

    document.querySelectorAll('input[name="unit"]').forEach((radio) => {
        radio.addEventListener('change', markDirty);
    });

    document.querySelectorAll('input[name="quakeDistanceUnit"]').forEach((radio) => {
        radio.addEventListener('change', () => {
            updateQuakeSliderLabels();
            renderQuakeFeed();
            markDirty();
        });
    });

    dom.autoLocation.addEventListener('change', () => {
        markDirtyAndSync();
        if (dom.autoLocation.checked) {
            detectAndPopulateLocation();
        }
    });

    dom.location.addEventListener('input', markDirty);
    dom.location.addEventListener('blur', () => {
        if (isDirty) validateLocationInput();
    });
    dom.location.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') validateLocationInput();
    });

    dom.apiKey.addEventListener('input', markDirty);
    dom.tempHorizon.addEventListener('change', markDirty);
    dom.precipHorizon.addEventListener('change', markDirtyAndSync);

    dom.pulseSpeed.addEventListener('input', () => {
        dom.pulseSpeedValue.textContent = `${parseFloat(dom.pulseSpeed.value).toFixed(1)}s`;
        markDirty();
    });

    dom.maxBrightness.addEventListener('input', () => {
        dom.maxBrightnessValue.textContent = `${dom.maxBrightness.value}%`;
        markDirty();
    });

    dom.sunsetSunrise.addEventListener('change', markDirtyAndSync);
    document.querySelectorAll('input[name="nightModeType"]').forEach((radio) => {
        radio.addEventListener('change', markDirtyAndSync);
    });
    [dom.nightStartTime, dom.nightEndTime].forEach((input) => {
        if (!input) return;
        input.addEventListener('input', markDirty);
        input.addEventListener('change', markDirty);
    });

    // Earthquake Preferences listeners
    dom.quakeEnabled.addEventListener('change', markDirtyAndSync);
    document.querySelectorAll('input[name="quakeFilterMode"]').forEach((radio) => {
        radio.addEventListener('change', markDirtyAndSync);
    });
    dom.quakeMinMmi.addEventListener('change', markDirty);
    [dom.quakeMinMag, dom.quakeMaxRadius, dom.quakeMaxDepth, dom.quakeDuration, dom.quakeSoundVolume]
        .forEach((slider) => {
            if (!slider) return;
            slider.addEventListener('input', () => {
                updateQuakeSliderLabels();
                markDirty();
            });
        });
    dom.quakeLightPattern.addEventListener('change', markDirtyAndSync);
    dom.quakeColor.addEventListener('input', markDirty);
    dom.quakeSecondaryColor.addEventListener('input', markDirty);
    dom.quakeFullBrightness.addEventListener('change', markDirty);
    dom.quakeBreakNightMode.addEventListener('change', markDirty);
    dom.quakeSoundEnabled.addEventListener('change', markDirtyAndSync);
    dom.quakeSoundDuration.addEventListener('change', markDirty);
    dom.quakeSoundTone.addEventListener('change', markDirty);
    dom.quakeNotifyWindows.addEventListener('change', markDirty);

    if (dom.quakeBreakNightHelpIcon && dom.quakeBreakNightHelp) {
        const toggleBreakNightHelp = (e) => {
            e.preventDefault();
            e.stopPropagation();
            const isShown = dom.quakeBreakNightHelp.style.display === 'block';
            dom.quakeBreakNightHelp.style.display = isShown ? 'none' : 'block';
            syncWindowSize();
        };
        dom.quakeBreakNightHelpIcon.addEventListener('click', toggleBreakNightHelp);
        dom.quakeBreakNightHelpIcon.addEventListener('keydown', (e) => {
            if (e.key === 'Enter' || e.key === ' ') {
                toggleBreakNightHelp(e);
            }
        });
    }

    dom.apiKeyHelpIcon.addEventListener('click', (e) => {
        e.preventDefault();
        const isShown = dom.apiKeyHelp.style.display === 'block';
        dom.apiKeyHelp.style.display = isShown ? 'none' : 'block';
        syncWindowSize();
    });

    dom.applyButton.addEventListener('click', async () => {
        await saveCurrentSettings();
        setDirtyState(false, true);
        setTimeout(async () => {
            cachedWeather = await window.api.getWeatherState();
            cachedQuakeState = await window.api.getEarthquakeState();
            renderSunTimes(cachedWeather);
            renderWeatherFeed(cachedWeather, activeFeedId);
            renderQuakeFeed();
        }, 1500);
    });

    dom.saveButton.addEventListener('click', async () => {
        await saveCurrentSettings();
        setDirtyState(false);
        if (dom.apiKeyHelp) dom.apiKeyHelp.style.display = 'none';
        if (dom.quakeBreakNightHelp) dom.quakeBreakNightHelp.style.display = 'none';
        await window.api.closeSettings();
    });

    dom.closeButton.addEventListener('click', async () => {
        await window.api.closeSettings();
        await resetSettingsWindow();
    });
}

async function resetSettingsWindow() {
    const gen = ++formSessionGen;

    setDirtyState(false);
    exitManualModeIfActive(true);
    switchTab('configuration');
    if (dom.apiKeyHelp) dom.apiKeyHelp.style.display = 'none';
    if (dom.quakeBreakNightHelp) dom.quakeBreakNightHelp.style.display = 'none';
    setLocationStatus('', '#666');

    if (document.activeElement && typeof document.activeElement.blur === 'function') {
        document.activeElement.blur();
    }

    const [persistedSettings, weather, eqState] = await Promise.all([
        window.api.getSettings(),
        window.api.getWeatherState(),
        window.api.getEarthquakeState(),
    ]);
    if (gen !== formSessionGen) return;

    cachedWeather = weather;
    cachedQuakeState = eqState;
    populateFormFromSettings(persistedSettings, weather);
    renderSunTimes(weather);
    renderWeatherFeed(cachedWeather, activeFeedId);
    renderQuakeFeed();
    setLocationStatus('', '#666');
    setDirtyState(false);
}

// =============================================================================
// 4. Hardware Status & External Links
// =============================================================================

function updateHardwareStatus(connected) {
    if (connected) {
        dom.connectionStatus.innerHTML =
            '<span class="connection-indicator connected"></span> Hardware Connected';
    } else {
        dom.connectionStatus.innerHTML =
            '<span class="connection-indicator disconnected"></span> Hardware Disconnected';
    }

    if (dom.deviceWarning) {
        dom.deviceWarning.style.display = connected ? 'none' : 'block';
    }

    const hardwareInputs = [
        dom.precipHorizon,
        dom.pulseSpeed,
        dom.maxBrightness,
        dom.sunsetSunrise,
        dom.nightModeSunset,
        dom.nightModeCustom,
    ];

    hardwareInputs.forEach((el) => {
        if (!el) return;
        el.disabled = !connected;
        const wrapper = el.closest('.setting') || el.closest('.select-wrapper');
        if (wrapper) wrapper.style.opacity = connected ? '1' : '0.5';
    });

    if (dom.precipHorizon) {
        const columnWrapper = dom.precipHorizon.closest('.setting-col');
        if (columnWrapper) columnWrapper.style.opacity = connected ? '1' : '0.5';
    }

    // Dim Busylight-only earthquake controls when unplugged while keeping filters & toast editable.
    if (dom.quakeLightBox) {
        dom.quakeLightBox.style.opacity = connected ? '1' : '0.5';
        dom.quakeLightBox.querySelectorAll('input, select').forEach((el) => {
            el.disabled = !connected;
        });
    }
    if (dom.quakeSoundSection) {
        dom.quakeSoundSection.style.opacity = connected ? '1' : '0.5';
        dom.quakeSoundSection.querySelectorAll('input, select').forEach((el) => {
            el.disabled = !connected;
        });
    }

    if (dom.diagManualMode) {
        dom.diagManualMode.disabled = !connected;
        if (dom.diagManualMode.parentElement) {
            dom.diagManualMode.parentElement.style.opacity = connected ? '1' : '0.5';
        }
        if (!connected) {
            if (dom.diagManualMode.checked) {
                dom.diagManualMode.checked = false;
                window.api.setManualMode(false);
            }
            if (dom.diagControls) {
                dom.diagControls.style.opacity = '0.5';
                dom.diagControls.style.pointerEvents = 'none';
            }
        }
    }

    updateUIState();
}

function renderSunTimes(weather) {
    if (!dom.sunTimes) return;
    if (weather && weather.sunTimes && weather.sunTimes.sunrise) {
        const fmt = (iso) => {
            if (!iso) return '--:--';
            return new Date(iso).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
        };
        const nextSunset = fmt(weather.sunTimes.sunset);
        const nextSunrise = fmt(weather.sunTimes.sunrise);
        dom.sunTimes.innerHTML =
            `<span>Next sunset: <strong>${nextSunset}</strong></span>` +
            `<span>Next sunrise: <strong>${nextSunrise}</strong></span>`;
    } else {
        dom.sunTimes.innerHTML = '';
    }
    updateUIState();
}

function attachExternalLinkListeners() {
    const bindExternal = (el, url) => {
        if (!el) return;
        el.addEventListener('click', (e) => {
            e.preventDefault();
            window.api.openExternal(url);
        });
    };

    bindExternal(dom.owmLink, 'https://openweathermap.org');
    bindExternal(dom.owmFooterLink, 'https://openweathermap.org');
    bindExternal(dom.openMeteoLink, 'https://open-meteo.com/');
    bindExternal(dom.geonetLink, 'https://www.geonet.org.nz/');
    bindExternal(dom.emscLink, 'https://www.emsc-csem.org/');
    bindExternal(dom.jmaLink, 'https://www.jma.go.jp/bosai/quake/#lang=en');
    bindExternal(dom.usgsLink, 'https://earthquake.usgs.gov/');
    bindExternal(dom.busylightLink, 'https://busylight.com/');
}

// =============================================================================
// 5. Feed Inspection (Configuration Tab) & Diagnostics Mode
// =============================================================================

function escapeHtml(value) {
    return String(value ?? '')
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;');
}

function getActiveWeatherFeed(weather, feedId) {
    if (!weather) return { feeds: [], hasTabs: false, activeFeed: null };
    const feeds = Array.isArray(weather.providerFeeds) ? weather.providerFeeds : [];
    const hasTabs = feeds.length > 1;
    const activeFeed = hasTabs ? (feeds.find((f) => f.id === feedId) || feeds[0]) : null;
    if (activeFeed) activeFeedId = activeFeed.id;
    return { feeds, hasTabs, activeFeed };
}

function renderWeatherFeed(weather, feedId = 'blended') {
    if (!dom.diagForecastTable) return;
    if (!weather) {
        if (dom.diagFeedTabs) dom.diagFeedTabs.style.display = 'none';
        if (dom.diagTableWrap) dom.diagTableWrap.style.borderTopLeftRadius = '4px';
        dom.diagForecastTable.innerHTML = '';
        return;
    }

    const { hasTabs, activeFeed } = getActiveWeatherFeed(weather, feedId);
    if (dom.diagFeedTabs) {
        dom.diagFeedTabs.style.display = hasTabs ? 'flex' : 'none';
        if (hasTabs && activeFeed) {
            dom.diagFeedTabs.querySelectorAll('.feed-tab').forEach((btn) => {
                btn.classList.toggle('active', btn.dataset.feedId === activeFeed.id);
            });
        }
    }
    if (dom.diagTableWrap) {
        dom.diagTableWrap.style.borderTopLeftRadius = hasTabs ? '0' : '4px';
        dom.diagTableWrap.scrollTop = 0;
    }

    const rows = activeFeed ? activeFeed.forecast : (weather.debugForecast || []);
    dom.diagForecastTable.innerHTML = rows
        .map((item) => {
            const dt = new Date(item.time);
            const timeLabel = `${dt.toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric' })}, ${dt.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}`;
            const typeLabel = item.precipType || 'None';
            const isNone = typeLabel === 'None';
            const isLowChance = typeLabel.startsWith('Low chance');
            const rowBg = (!isNone && !isLowChance) ? 'background-color: #f2f8ff;' : '';
            const typeStyle = isNone
                ? 'color: #999;'
                : isLowChance
                    ? 'color: #888; font-style: italic;'
                    : 'color: var(--primary); font-weight: 600;';
            return `
            <tr style="border-bottom: 1px solid #eee; ${rowBg}">
                <td style="padding: 4px;">${timeLabel}</td>
                <td style="padding: 4px;">${item.temp.toFixed(1)}°</td>
                <td style="padding: 4px;">${Math.round(item.precipProb)}%</td>
                <td style="padding: 4px; ${typeStyle}">${escapeHtml(typeLabel)}</td>
            </tr>`;
        })
        .join('');
}

function renderQuakeFeed() {
    window.earthquakeUI.renderEarthquakeFeed(cachedQuakeState, getSelectedQuakeDistanceUnit(), {
        statusEl: dom.quakeFeedStatus,
        tableBody: dom.quakeFeedTable,
    });
}

async function refreshQuakeFeedNow() {
    if (dom.quakeFeedStatus) {
        dom.quakeFeedStatus.textContent = 'Refreshing earthquake feed...';
    }
    try {
        cachedQuakeState = await window.api.refreshEarthquakeState();
        renderQuakeFeed();
        if (activeTabId === 'diagnostics') {
            window.earthquakeUI.renderDiagnosticsQuakeStatus(
                cachedQuakeState,
                collectCurrentSettingsObject({}),
                cachedWeather,
                Boolean(cachedWeather && cachedWeather.isNight && dom.sunsetSunrise.checked),
                { infoEl: dom.diagQuakeInfo, dismissBtn: dom.diagQuakeDismiss },
            );
        }
    } catch (e) {
        console.error(e);
        if (dom.quakeFeedStatus) {
            dom.quakeFeedStatus.textContent = 'Failed to fetch earthquake feed.';
        }
    }
    syncWindowSize();
}

function renderDiagnosticsWeatherSummary(weather, feedId = 'blended') {
    if (!dom.diagWeatherInfo) return;
    if (!weather) {
        dom.diagWeatherInfo.textContent = 'No weather data available yet.';
        return;
    }

    const { feeds, hasTabs, activeFeed } = getActiveWeatherFeed(weather, feedId);
    const updated = weather.lastUpdated
        ? new Date(weather.lastUpdated).toLocaleString()
        : 'Unknown';
    const night = weather.isNight ? 'Yes' : 'No';

    const displayTemp = activeFeed ? activeFeed.temperature : weather.temperature;
    const hasPrecip = activeFeed ? activeFeed.hasPrecipitation : weather.hasPrecipitation;
    const precipSummary = activeFeed ? activeFeed.precipSummary : weather.precipSummary;
    const providerLabel = activeFeed && activeFeed.id !== 'blended'
        ? `${activeFeed.name} (Raw Feed)`
        : (weather.provider || 'Unknown');

    const precip = hasPrecip
        ? (precipSummary ? `Yes (${escapeHtml(precipSummary)})` : 'Yes')
        : (precipSummary ? `No (${escapeHtml(precipSummary)})` : 'No');

    let feedCompareHtml = '';
    if (hasTabs && activeFeed && activeFeed.id === 'blended') {
        const omFeed = feeds.find((f) => f.id === 'open-meteo');
        const owmFeed = feeds.find((f) => f.id === 'openweathermap');
        if (omFeed && owmFeed) {
            feedCompareHtml = `<strong>Source Feeds:</strong> Open-Meteo ${omFeed.temperature.toFixed(1)}°C | OpenWeatherMap ${owmFeed.temperature.toFixed(1)}°C<br>`;
        }
    }

    dom.diagWeatherInfo.innerHTML = `
        <strong>Provider:</strong> ${escapeHtml(providerLabel)}<br>
        <strong>Location:</strong> ${escapeHtml(weather.locationName || 'Unknown')}<br>
        <strong>Temperature:</strong> ${displayTemp}°C<br>
        ${feedCompareHtml}<strong>Precipitation:</strong> ${precip}<br>
        <strong>Night Mode:</strong> ${night}<br>
        <strong>Last Updated:</strong> ${escapeHtml(updated)}
    `;
}

async function loadDiagnostics() {
    const gen = formSessionGen;
    dom.diagDeviceInfo.textContent = 'Loading...';
    try {
        const [info, isConnected, weather, eqState] = await Promise.all([
            window.api.getDeviceInfo(),
            window.api.getBusylightStatus(),
            window.api.getWeatherState(),
            window.api.getEarthquakeState(),
        ]);
        if (gen !== formSessionGen) return;
        updateHardwareStatus(isConnected);

        if (info) {
            dom.diagDeviceInfo.innerHTML = `
                <strong>Product:</strong> ${escapeHtml(info.product || 'Unknown')}<br>
                <strong>Path:</strong> ${escapeHtml(info.path || 'Unknown')}<br>
                <strong>VendorID:</strong> ${info.vendorId} (0x${info.vendorId.toString(16)})<br>
                <strong>ProductID:</strong> ${info.productId} (0x${info.productId.toString(16)})
            `;
        } else {
            dom.diagDeviceInfo.textContent = 'No Busylight device connected.';
        }

        cachedWeather = weather;
        cachedQuakeState = eqState;
        renderDiagnosticsWeatherSummary(cachedWeather, activeFeedId);
        window.earthquakeUI.renderDiagnosticsQuakeStatus(
            cachedQuakeState,
            collectCurrentSettingsObject({}),
            cachedWeather,
            Boolean(cachedWeather && cachedWeather.isNight && dom.sunsetSunrise.checked),
            { infoEl: dom.diagQuakeInfo, dismissBtn: dom.diagQuakeDismiss },
        );
    } catch (e) {
        if (gen !== formSessionGen) return;
        dom.diagDeviceInfo.textContent = 'Error loading diagnostics.';
        console.error(e);
    }
    syncWindowSize();
}

function exitManualModeIfActive(notifyBackend = true) {
    const wasManualMode = Boolean(dom.diagManualMode && dom.diagManualMode.checked);
    if (dom.diagManualMode) dom.diagManualMode.checked = false;
    if (dom.diagPulse) dom.diagPulse.checked = false;
    if (dom.diagControls) {
        dom.diagControls.style.opacity = '0.5';
        dom.diagControls.style.pointerEvents = 'none';
    }
    if (notifyBackend && wasManualMode) {
        window.api.setManualMode(false);
    }
}

function updateManualModeUI() {
    if (dom.diagManualMode.checked) {
        dom.diagControls.style.opacity = '1';
        dom.diagControls.style.pointerEvents = 'auto';
        pushManualState();
    } else {
        dom.diagControls.style.opacity = '0.5';
        dom.diagControls.style.pointerEvents = 'none';
    }
}

function pushManualState() {
    if (!dom.diagManualMode.checked) return;

    window.api.applyManualState({
        temp: parseInt(dom.diagTemp.value, 10),
        pulse: dom.diagPulse.checked,
        maxBrightness: 100,
        pulseSpeed: MANUAL_TEST_PULSE_SPEED_MS,
    });
}

function attachFeedAndDiagnosticsListeners() {
    if (dom.diagFeedTabs) {
        dom.diagFeedTabs.querySelectorAll('.feed-tab').forEach((btn) => {
            btn.addEventListener('click', () => {
                if (!cachedWeather) return;
                renderWeatherFeed(cachedWeather, btn.dataset.feedId);
                syncWindowSize();
            });
        });
    }

    if (dom.weatherFeedDetails) {
        dom.weatherFeedDetails.addEventListener('toggle', () => {
            if (dom.weatherFeedDetails.open && cachedWeather) {
                renderWeatherFeed(cachedWeather, activeFeedId);
            }
            syncWindowSize();
        });
    }

    if (dom.quakeFeedDetails) {
        dom.quakeFeedDetails.addEventListener('toggle', () => {
            if (dom.quakeFeedDetails.open && !cachedQuakeState) {
                refreshQuakeFeedNow();
            }
            syncWindowSize();
        });
    }

    if (dom.quakeFeedRefresh) {
        dom.quakeFeedRefresh.addEventListener('click', refreshQuakeFeedNow);
    }

    if (dom.diagQuakeDismiss) {
        dom.diagQuakeDismiss.addEventListener('click', async () => {
            await window.api.dismissEarthquakeAlert();
            cachedQuakeState = await window.api.getEarthquakeState();
            window.earthquakeUI.renderDiagnosticsQuakeStatus(
                cachedQuakeState,
                collectCurrentSettingsObject({}),
                cachedWeather,
                Boolean(cachedWeather && cachedWeather.isNight && dom.sunsetSunrise.checked),
                { infoEl: dom.diagQuakeInfo, dismissBtn: dom.diagQuakeDismiss },
            );
            renderQuakeFeed();
        });
    }

    if (dom.diagTestQuake) {
        dom.diagTestQuake.addEventListener('click', async () => {
            await window.api.testEarthquakeAlert({
                lightPattern: dom.quakeLightPattern.value,
                color: dom.quakeColor.value,
                secondaryColor: dom.quakeSecondaryColor.value,
                maxBrightness: parseInt(dom.maxBrightness.value, 10),
                fullBrightness: dom.quakeFullBrightness.checked,
                soundEnabled: dom.quakeSoundEnabled.checked,
                soundDurationSec: parseInt(dom.quakeSoundDuration.value, 10) || 0,
                soundTone: dom.quakeSoundTone.value,
                soundVolume: parseInt(dom.quakeSoundVolume.value, 10),
                signalFlashes: 4,
                distanceUnit: getSelectedQuakeDistanceUnit(),
                notifyWindows: dom.quakeNotifyWindows.checked,
            });
        });
    }

    dom.diagManualMode.addEventListener('change', () => {
        window.api.setManualMode(dom.diagManualMode.checked);
        updateManualModeUI();
    });

    dom.diagTemp.addEventListener('input', () => {
        const cVal = parseInt(dom.diagTemp.value, 10);
        const fVal = Math.round(cVal * 1.8 + 32);
        dom.diagTempValue.textContent = `${cVal}°C / ${fVal}°F`;
        pushManualState();
    });

    dom.diagPulse.addEventListener('change', pushManualState);
}
