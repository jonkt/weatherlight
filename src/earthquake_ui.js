/**
 * @fileoverview Rendering and unit-formatting helpers for earthquake feeds and Diagnostics status.
 *
 * Kept separate from `settings.js` so the main Settings controller stays focused on tab
 * navigation, config persistence, and hardware orchestration.
 */

const KM_TO_MI = 0.621371;

/**
 * Escapes HTML special characters for safe interpolation into table/status templates.
 * @param {unknown} value
 * @returns {string}
 */
function escapeEqHtml(value) {
    return String(value ?? '')
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;');
}

/**
 * Formats a distance in kilometers into `"<val> km"` or `"<val> mi"` based on `distanceUnit`.
 * @param {number} km
 * @param {string} distanceUnit `'km' | 'mi'`
 * @returns {string}
 */
function formatQuakeDistance(km, distanceUnit) {
    const val = Number(km) || 0;
    if (String(distanceUnit || 'km').toLowerCase() === 'mi') {
        return `${Math.round(val * KM_TO_MI)} mi`;
    }
    return `${Math.round(val)} km`;
}

/**
 * Formats hypocentral depth in kilometers into `"<val> km"` or `"<val> mi"`.
 * @param {number} km
 * @param {string} distanceUnit `'km' | 'mi'`
 * @returns {string}
 */
function formatQuakeDepth(km, distanceUnit) {
    const val = Number(km) || 0;
    if (String(distanceUnit || 'km').toLowerCase() === 'mi') {
        return `${(val * KM_TO_MI).toFixed(0)} mi`;
    }
    return `${val.toFixed(0)} km`;
}

/**
 * Formats the earthquake max-distance slider label (converting km storage to mi when `distanceUnit` is `mi`).
 * @param {number} km
 * @param {string} distanceUnit
 * @returns {string}
 */
function formatQuakeRadiusLabel(km, distanceUnit) {
    return formatQuakeDistance(km, distanceUnit);
}

/**
 * Formats the earthquake max-depth slider label (`>= 700 km` means unlimited depth).
 * @param {number} km
 * @param {string} distanceUnit
 * @returns {string}
 */
function formatQuakeDepthLabel(km, distanceUnit) {
    if (Number(km) >= 700) return 'Any';
    return formatQuakeDepth(km, distanceUnit);
}

/**
 * Renders the Configuration tab's Earthquake Report Feed table and status line.
 * @param {Object | null} eqState Cached `EarthquakeState` from backend.
 * @param {string} distanceUnit Active distance unit (`'km' | 'mi'`).
 * @param {{ statusEl: HTMLElement | null, tableBody: HTMLElement | null }} refs
 */
function renderEarthquakeFeed(eqState, distanceUnit, refs) {
    const { statusEl, tableBody } = refs;
    if (!tableBody) return;

    if (!eqState) {
        if (statusEl) statusEl.textContent = 'No earthquake data loaded yet. Click Refresh to fetch.';
        tableBody.innerHTML = '';
        return;
    }

    const updated = eqState.lastUpdated
        ? new Date(eqState.lastUpdated).toLocaleString()
        : 'Unknown';
    const events = Array.isArray(eqState.events) ? eqState.events : [];

    if (statusEl) {
        if (eqState.error) {
            statusEl.innerHTML = `<strong>Source:</strong> ${escapeEqHtml(eqState.sourceName || 'Unknown')} &middot; <span style="color: var(--danger);">${escapeEqHtml(eqState.error)}</span>`;
        } else {
            statusEl.innerHTML = `<strong>Source:</strong> ${escapeEqHtml(eqState.sourceName || 'Unknown')} &middot; ${events.length} events &middot; Updated ${escapeEqHtml(updated)}`;
        }
    }

    if (events.length === 0) {
        tableBody.innerHTML =
            '<tr><td colspan="6" style="padding: 8px; color: #777; text-align: center;">No recent earthquakes reported in range.</td></tr>';
        return;
    }

    tableBody.innerHTML = events
        .map((ev) => {
            const dt = new Date(ev.time);
            const timeLabel = `${dt.toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric' })}, ${dt.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}`;
            const rowBg = ev.matchesCriteria ? 'background-color: #fff3f3;' : '';
            const magStyle = ev.matchesCriteria
                ? 'color: var(--danger); font-weight: 700;'
                : 'color: #333; font-weight: 600;';
            const shakingText = `${ev.shakingLabel || 'Not felt'} (${Number(ev.estimatedMmi || 0).toFixed(1)})`;
            const placeText = escapeEqHtml(ev.place || 'Unknown');
            const placeCell = ev.url
                ? `<a href="#" class="quake-event-link" data-url="${escapeEqHtml(ev.url)}" style="color: var(--primary); text-decoration: underline;">${placeText}</a>`
                : placeText;
            return `
            <tr style="border-bottom: 1px solid #eee; ${rowBg}">
                <td style="padding: 4px; white-space: nowrap;">${escapeEqHtml(timeLabel)}</td>
                <td style="padding: 4px; ${magStyle}">M${Number(ev.magnitude || 0).toFixed(1)}</td>
                <td style="padding: 4px; white-space: nowrap;">${escapeEqHtml(formatQuakeDistance(ev.distanceKm, distanceUnit))}</td>
                <td style="padding: 4px; white-space: nowrap;">${escapeEqHtml(formatQuakeDepth(ev.depthKm, distanceUnit))}</td>
                <td style="padding: 4px; white-space: nowrap;">${escapeEqHtml(shakingText)}</td>
                <td style="padding: 4px;">${placeCell}</td>
            </tr>`;
        })
        .join('');

    tableBody.querySelectorAll('.quake-event-link').forEach((link) => {
        link.addEventListener('click', (e) => {
            e.preventDefault();
            const url = link.dataset.url;
            if (url && window.api && window.api.openExternal) {
                window.api.openExternal(url);
            }
        });
    });
}

/**
 * Renders the Diagnostics tab's Earthquake Monitor Status summary card.
 * @param {Object | null} eqState
 * @param {Object} settings
 * @param {Object | null} weather
 * @param {boolean} isNightMode
 * @param {{ infoEl: HTMLElement | null, dismissBtn: HTMLElement | null }} refs
 */
function renderDiagnosticsQuakeStatus(eqState, settings, weather, isNightMode, refs) {
    const { infoEl, dismissBtn } = refs;
    if (!infoEl) return;

    const enabledLabel = settings && settings.quakeEnabled ? 'Enabled' : 'Disabled';
    const distanceUnit = (settings && settings.quakeDistanceUnit) || 'km';
    const hasCoords = weather && typeof weather.lat === 'number' && typeof weather.lon === 'number';
    const locName = (weather && weather.locationName) || 'Unknown';
    const locationLine = hasCoords
        ? `${locName} (${weather.lat.toFixed(2)}, ${weather.lon.toFixed(2)})`
        : locName;
    const modeLabel =
        settings && settings.quakeFilterMode === 'custom'
            ? `Custom (M${Number(settings.quakeMinMagnitude ?? 4.0).toFixed(1)}+, ${formatQuakeDistance(settings.quakeMaxRadiusKm ?? 150, distanceUnit)}, depth ${formatQuakeDepthLabel(settings.quakeMaxDepthKm ?? 700, distanceUnit)})`
            : `Smart (MMI ${Number((settings && settings.quakeMinMmi) ?? 3.0).toFixed(1)}+)`;

    if (!eqState) {
        if (dismissBtn) dismissBtn.style.display = 'none';
        infoEl.innerHTML = `
            <strong>Alerts:</strong> ${enabledLabel}<br>
            <strong>Location:</strong> ${escapeEqHtml(locationLine)}<br>
            <strong>Filter:</strong> ${escapeEqHtml(modeLabel)}<br>
            <strong>Status:</strong> Not fetched yet
        `;
        return;
    }

    const updated = eqState.lastUpdated
        ? new Date(eqState.lastUpdated).toLocaleString()
        : 'Unknown';
    const active = eqState.activeAlert || null;
    const suppressed = Boolean(active && isNightMode && !(settings && settings.quakeBreakNightMode));

    if (dismissBtn) {
        dismissBtn.style.display = active ? 'inline-block' : 'none';
    }

    let alertHtml = 'None';
    if (active) {
        const dist = formatQuakeDistance(active.distanceKm, distanceUnit);
        const note = suppressed ? ' <em>(suppressed by Night Mode)</em>' : '';
        alertHtml = `<span style="color: var(--danger); font-weight: bold;">M${Number(active.magnitude).toFixed(1)} &middot; ${escapeEqHtml(dist)} &middot; ${escapeEqHtml(active.shakingLabel)}</span>${note}`;
    }

    const errLine = eqState.error
        ? `<br><strong>Last Error:</strong> <span style="color: var(--danger);">${escapeEqHtml(eqState.error)}</span>`
        : '';

    infoEl.innerHTML = `
        <strong>Alerts:</strong> ${enabledLabel}<br>
        <strong>Source:</strong> ${escapeEqHtml(eqState.sourceName || 'Unknown')}<br>
        <strong>Location:</strong> ${escapeEqHtml(locationLine)}<br>
        <strong>Filter:</strong> ${escapeEqHtml(modeLabel)}<br>
        <strong>Events in Feed:</strong> ${Array.isArray(eqState.events) ? eqState.events.length : 0}<br>
        <strong>Active Alert:</strong> ${alertHtml}<br>
        <strong>Last Updated:</strong> ${escapeEqHtml(updated)}${errLine}
    `;
}

window.earthquakeUI = {
    formatQuakeDistance,
    formatQuakeDepth,
    formatQuakeRadiusLabel,
    formatQuakeDepthLabel,
    renderEarthquakeFeed,
    renderDiagnosticsQuakeStatus,
};
