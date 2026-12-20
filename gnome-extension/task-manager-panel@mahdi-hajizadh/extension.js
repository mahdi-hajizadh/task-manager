import Cairo from 'cairo';
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Pango from 'gi://Pango';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

const TEXT_DECODER = new TextDecoder('utf-8');
const HISTORY_LEN = 32;
const PAGE_SIZE_BYTES = 4096;

// ---------------------------------------------------------------------------
// Low-level Linux sysfs / procfs helpers
// ---------------------------------------------------------------------------

function readTextFile(path) {
    try {
        const [ok, bytes] = GLib.file_get_contents(path);
        if (!ok || !bytes)
            return null;
        return TEXT_DECODER.decode(bytes).trim();
    } catch {
        return null;
    }
}

function listDir(path) {
    const names = [];
    try {
        const dir = Gio.File.new_for_path(path);
        const enumerator = dir.enumerate_children(
            'standard::name',
            Gio.FileQueryInfoFlags.NONE,
            null
        );
        let info;
        while ((info = enumerator.next_file(null)) !== null)
            names.push(info.get_name());
        enumerator.close(null);
    } catch {
        // Ignore missing directories
    }
    names.sort();
    return names;
}

function hexToRgb(hex) {
    const clean = hex.replace('#', '');
    const n = parseInt(clean, 16);
    return [
        ((n >> 16) & 255) / 255,
        ((n >> 8) & 255) / 255,
        (n & 255) / 255,
    ];
}

function roundedRectPath(cr, x, y, w, h, r) {
    const radius = Math.max(0, Math.min(r, w / 2, h / 2));
    cr.newSubPath();
    cr.arc(x + w - radius, y + radius, radius, -Math.PI / 2, 0);
    cr.arc(x + w - radius, y + h - radius, radius, 0, Math.PI / 2);
    cr.arc(x + radius, y + h - radius, radius, Math.PI / 2, Math.PI);
    cr.arc(x + radius, y + radius, radius, Math.PI, 1.5 * Math.PI);
    cr.closePath();
}

function formatBytesShort(bytes) {
    if (!Number.isFinite(bytes) || bytes < 0)
        return '0 B';
    if (bytes >= 1024 ** 3)
        return `${(bytes / (1024 ** 3)).toFixed(bytes >= 10 * (1024 ** 3) ? 1 : 2)} GB`;
    if (bytes >= 1024 ** 2)
        return `${(bytes / (1024 ** 2)).toFixed(bytes >= 100 * (1024 ** 2) ? 0 : 1)} MB`;
    if (bytes >= 1024)
        return `${(bytes / 1024).toFixed(0)} KB`;
    return `${Math.round(bytes)} B`;
}

function formatRateParts(bytesPerSec) {
    if (!Number.isFinite(bytesPerSec) || bytesPerSec < 0)
        return ['0', 'KB/s'];
    if (bytesPerSec >= 1024 ** 3)
        return [(bytesPerSec / (1024 ** 3)).toFixed(2), 'GB/s'];
    if (bytesPerSec >= 1024 ** 2)
        return [(bytesPerSec / (1024 ** 2)).toFixed(1), 'MB/s'];
    return [Math.round(bytesPerSec / 1024).toString(), 'KB/s'];
}

function formatRateCompact(bytesPerSec) {
    const [val, unit] = formatRateParts(bytesPerSec);
    return `${val} ${unit}`;
}

function formatUptime(secs) {
    if (!Number.isFinite(secs) || secs < 60)
        return 'up <1m';
    const days = Math.floor(secs / 86400);
    const hours = Math.floor((secs % 86400) / 3600);
    const mins = Math.floor((secs % 3600) / 60);
    if (days > 0)
        return `up ${days}d, ${hours} hr`;
    if (hours > 0)
        return `up ${hours} hr, ${mins}m`;
    return `up ${mins} min`;
}

function shortCpuModel() {
    const cpuinfo = readTextFile('/proc/cpuinfo');
    if (!cpuinfo)
        return 'Linux CPU';
    for (const line of cpuinfo.split('\n')) {
        if (line.startsWith('model name')) {
            const raw = (line.split(':')[1] || '').trim();
            const intelMatch = raw.match(/\b(i[3579]-[A-Za-z0-9]+|Ultra\s+\d+\s+[A-Za-z0-9]+|Xeon\s+[A-Za-z0-9-]+)/i);
            if (intelMatch)
                return intelMatch[1];
            const amdMatch = raw.match(/\b(Ryzen\s+\d+\s+[A-Za-z0-9]+)/i);
            if (amdMatch)
                return amdMatch[1];
            const cleaned = raw
                .replace(/\(R\)|\(TM\)|CPU|Processor|@\s*[\d.]+\s*GHz/gi, '')
                .replace(/\s+/g, ' ')
                .trim();
            return cleaned.slice(0, 18) || 'Linux CPU';
        }
    }
    return 'Linux CPU';
}

function shortOsName() {
    const raw = readTextFile('/etc/os-release');
    if (!raw)
        return 'Linux';
    let name = '';
    let ver = '';
    for (const line of raw.split('\n')) {
        if (line.startsWith('NAME='))
            name = line.slice(5).replace(/^["']|["']$/g, '').trim();
        else if (line.startsWith('VERSION_ID='))
            ver = line.slice(11).replace(/^["']|["']$/g, '').trim();
    }
    if (name && ver)
        return `${name.split(' ')[0]} ${ver}`;
    return name || 'Linux';
}

function orderedChoices(choices) {
    const rank = {
        'low-power': 0,
        'quiet': 1,
        'cool': 2,
        'balanced': 3,
        'balanced-performance': 4,
        'performance': 5,
    };
    return [...choices].sort((a, b) => (rank[a] ?? 6) - (rank[b] ?? 6));
}

function shortFanPillLabel(step) {
    switch (step) {
    case 'quiet':
        return 'Quiet';
    case 'low-power':
        return 'Eco';
    case 'cool':
        return 'Cool';
    case 'balanced':
        return 'Bal';
    case 'balanced-performance':
        return 'Boost';
    case 'performance':
        return 'Perf';
    case 'auto':
        return 'Auto';
    case 'full':
        return 'Max';
    default:
        return step.slice(0, 5);
    }
}

function fullFanStepLabel(step) {
    switch (step) {
    case 'quiet':
        return 'Quiet mode';
    case 'low-power':
        return 'Low power mode';
    case 'cool':
        return 'Cool mode';
    case 'balanced':
        return 'Balanced auto curve';
    case 'balanced-performance':
        return 'Balanced performance';
    case 'performance':
        return 'Performance curve';
    case 'auto':
        return 'Auto thermal curve';
    case 'full':
        return 'Full speed (100%)';
    default:
        return step;
    }
}

function pushHistory(arr, val) {
    arr.push(val);
    if (arr.length > HISTORY_LEN)
        arr.shift();
}

function makeEqualRow(styleClass = 'tm-row') {
    const row = new St.BoxLayout({style_class: styleClass, x_expand: true});
    row.layout_manager.homogeneous = true;
    return row;
}

function ellipsizeLabel(label) {
    label.clutter_text.ellipsize = Pango.EllipsizeMode.END;
    return label;
}

// ---------------------------------------------------------------------------
// Cairo custom visual renderers (zero layout loops, crisp HiDPI rendering)
// ---------------------------------------------------------------------------

function drawHealthSun(area, colorHex) {
    const cr = area.get_context();
    const [w, h] = area.get_surface_size();
    if (w <= 0 || h <= 0) {
        cr.$dispose();
        return;
    }

    const [r, g, b] = hexToRgb(colorHex);
    const cx = w / 2;
    const cy = h / 2;

    // Soft outer glow
    cr.setSourceRGBA(r, g, b, 0.16);
    cr.arc(cx, cy, Math.min(w, h) * 0.46, 0, Math.PI * 2);
    cr.fill();

    // 8 sun rays
    cr.setSourceRGBA(r, g, b, 0.92);
    cr.setLineWidth(1.8);
    cr.setLineCap(Cairo.LineCap.ROUND);
    const innerR = Math.min(w, h) * 0.27;
    const outerR = Math.min(w, h) * 0.42;
    for (let i = 0; i < 8; i++) {
        const a = (i * Math.PI) / 4;
        cr.moveTo(cx + Math.cos(a) * innerR, cy + Math.sin(a) * innerR);
        cr.lineTo(cx + Math.cos(a) * outerR, cy + Math.sin(a) * outerR);
    }
    cr.stroke();

    // Center dot
    cr.arc(cx, cy, Math.min(w, h) * 0.17, 0, Math.PI * 2);
    cr.fill();
    cr.$dispose();
}

function drawCpuCoreBars(area, coreLoads) {
    const cr = area.get_context();
    const [w, h] = area.get_surface_size();
    if (w <= 0 || h <= 0) {
        cr.$dispose();
        return;
    }

    // Group into up to 8 crisp visual columns matching the reference design
    const targetCols = coreLoads.length > 0 ? Math.min(8, coreLoads.length) : 8;
    const buckets = [];
    if (coreLoads.length === 0) {
        for (let i = 0; i < targetCols; i++)
            buckets.push(0);
    } else if (coreLoads.length <= targetCols) {
        for (const v of coreLoads)
            buckets.push(v);
    } else {
        for (let c = 0; c < targetCols; c++) {
            const start = Math.floor((c * coreLoads.length) / targetCols);
            const end = Math.floor(((c + 1) * coreLoads.length) / targetCols);
            let sum = 0;
            let cnt = 0;
            for (let i = start; i < end; i++) {
                sum += coreLoads[i];
                cnt++;
            }
            buckets.push(cnt > 0 ? sum / cnt : 0);
        }
    }

    const gap = 4;
    const barW = Math.max(4, (w - gap * (targetCols - 1)) / targetCols);
    const baseY = h - 3;
    const maxBarH = Math.max(6, h - 6);

    for (let i = 0; i < buckets.length; i++) {
        const pct = Math.max(0, Math.min(100, buckets[i]));
        const x = i * (barW + gap);

        // Subtle base bar
        cr.setSourceRGBA(1, 1, 1, 0.10);
        roundedRectPath(cr, x, baseY - 3, barW, 3, 1.5);
        cr.fill();

        const barH = Math.max(3, (pct / 100) * maxBarH);
        let colHex = '#34d399';
        if (pct >= 80)
            colHex = '#fb7185';
        else if (pct >= 55)
            colHex = '#f59e0b';
        else if (i < 2)
            colHex = '#38bdf8';

        const [r, g, b] = hexToRgb(colHex);
        cr.setSourceRGBA(r, g, b, pct > 2 ? 0.92 : 0.40);
        roundedRectPath(cr, x, baseY - barH, barW, barH, 2);
        cr.fill();
    }

    cr.$dispose();
}

function drawSparkline(area, seriesList, maxVal) {
    const cr = area.get_context();
    const [w, h] = area.get_surface_size();
    if (w <= 0 || h <= 0) {
        cr.$dispose();
        return;
    }

    const padY = 3;
    const plotH = Math.max(4, h - padY * 2);
    const safeMax = Math.max(1, maxVal);

    // Subtle bottom baseline
    cr.setSourceRGBA(1, 1, 1, 0.08);
    cr.setLineWidth(1);
    cr.moveTo(0, h - 1);
    cr.lineTo(w, h - 1);
    cr.stroke();

    for (let sIdx = 0; sIdx < seriesList.length; sIdx++) {
        const {data, color, fillAlpha = 0.26} = seriesList[sIdx];
        if (!data || data.length === 0)
            continue;

        const [r, g, b] = hexToRgb(color);
        const pts = [];
        for (let i = 0; i < data.length; i++) {
            const val = Number.isFinite(data[i]) ? data[i] : 0;
            const tx = data.length === 1 ? 0 : i / (HISTORY_LEN - 1);
            const ty = Math.max(0, Math.min(1, val / safeMax));
            pts.push({
                x: Math.min(w, tx * w),
                y: padY + plotH * (1 - ty),
            });
        }

        if (pts.length === 1) {
            cr.setSourceRGBA(r, g, b, 0.95);
            cr.arc(pts[0].x + 2, pts[0].y, 2, 0, Math.PI * 2);
            cr.fill();
            continue;
        }

        // Gradient fill underneath
        if (fillAlpha > 0) {
            const grad = new Cairo.LinearGradient(0, padY, 0, h);
            grad.addColorStopRGBA(0, r, g, b, fillAlpha);
            grad.addColorStopRGBA(1, r, g, b, 0.01);
            cr.setSource(grad);
            cr.moveTo(pts[0].x, h - 1);
            for (const p of pts)
                cr.lineTo(p.x, p.y);
            cr.lineTo(pts[pts.length - 1].x, h - 1);
            cr.closePath();
            cr.fill();
        }

        // Smooth stroke
        cr.setSourceRGBA(r, g, b, 0.95);
        cr.setLineWidth(1.8);
        cr.setLineCap(Cairo.LineCap.ROUND);
        cr.setLineJoin(Cairo.LineJoin.ROUND);
        cr.moveTo(pts[0].x, pts[0].y);
        for (let i = 1; i < pts.length; i++)
            cr.lineTo(pts[i].x, pts[i].y);
        cr.stroke();
    }

    cr.$dispose();
}

function drawStoragePillBar(area, frac) {
    const cr = area.get_context();
    const [w, h] = area.get_surface_size();
    if (w <= 0 || h <= 0) {
        cr.$dispose();
        return;
    }

    const barH = 9;
    const y = Math.round((h - barH) / 2);
    const radius = barH / 2;
    const clamped = Math.max(0, Math.min(1, Number.isFinite(frac) ? frac : 0));

    // Track
    cr.setSourceRGBA(1, 1, 1, 0.12);
    roundedRectPath(cr, 0, y, w, barH, radius);
    cr.fill();

    // Left-to-right blue gradient fill
    const fillW = clamped >= 0.999 ? w : clamped > 0 ? Math.max(barH, Math.round(clamped * w)) : 0;
    if (fillW > 0) {
        const grad = new Cairo.LinearGradient(0, 0, fillW, 0);
        if (clamped >= 0.90) {
            grad.addColorStopRGBA(0, 0.93, 0.27, 0.27, 1);
            grad.addColorStopRGBA(1, 0.98, 0.45, 0.52, 1);
        } else if (clamped >= 0.80) {
            grad.addColorStopRGBA(0, 0.92, 0.58, 0.05, 1);
            grad.addColorStopRGBA(1, 0.98, 0.75, 0.14, 1);
        } else {
            grad.addColorStopRGBA(0, 0.18, 0.42, 0.82, 1);
            grad.addColorStopRGBA(1, 0.36, 0.62, 0.98, 1);
        }
        cr.setSource(grad);
        roundedRectPath(cr, 0, y, fillW, barH, radius);
        cr.fill();
    }

    cr.$dispose();
}

function drawRingGauge(area, frac, colorHex, glyphType) {
    const cr = area.get_context();
    const [w, h] = area.get_surface_size();
    if (w <= 0 || h <= 0) {
        cr.$dispose();
        return;
    }

    const cx = w / 2;
    const cy = h / 2;
    const stroke = 3.2;
    const radius = Math.min(w, h) / 2 - stroke;
    const clamped = Math.max(0, Math.min(1, Number.isFinite(frac) ? frac : 0));
    const [r, g, b] = hexToRgb(colorHex);

    // Track ring
    cr.setSourceRGBA(1, 1, 1, 0.12);
    cr.setLineWidth(stroke);
    cr.arc(cx, cy, radius, 0, Math.PI * 2);
    cr.stroke();

    // Active progress arc starting at 12 o'clock
    if (clamped > 0.005) {
        cr.setSourceRGBA(r, g, b, 0.95);
        cr.setLineWidth(stroke);
        cr.setLineCap(Cairo.LineCap.ROUND);
        cr.arc(cx, cy, radius, -Math.PI / 2, -Math.PI / 2 + clamped * Math.PI * 2);
        cr.stroke();
    }

    // Minimalist glyph inside ring
    cr.setSourceRGBA(0.88, 0.90, 0.92, 0.85);
    cr.setLineWidth(1.3);
    cr.setLineCap(Cairo.LineCap.ROUND);
    cr.setLineJoin(Cairo.LineJoin.ROUND);

    if (glyphType === 'laptop') {
        roundedRectPath(cr, cx - 5.5, cy - 4.2, 11, 7, 1.2);
        cr.stroke();
        cr.moveTo(cx - 7.5, cy + 4.4);
        cr.lineTo(cx + 7.5, cy + 4.4);
        cr.stroke();
    } else {
        // Plug / Health glyph
        cr.moveTo(cx - 2.4, cy - 5.2);
        cr.lineTo(cx - 2.4, cy - 1.5);
        cr.moveTo(cx + 2.4, cy - 5.2);
        cr.lineTo(cx + 2.4, cy - 1.5);
        cr.stroke();
        roundedRectPath(cr, cx - 4.2, cy - 1.5, 8.4, 4.4, 1.8);
        cr.stroke();
        cr.moveTo(cx, cy + 2.9);
        cr.lineTo(cx, cy + 6.0);
        cr.stroke();
    }

    cr.$dispose();
}

// ---------------------------------------------------------------------------
// Main GNOME Shell Top-Bar Indicator & Control Center Popover
// ---------------------------------------------------------------------------

const TaskManagerIndicator = GObject.registerClass(
class TaskManagerIndicator extends PanelMenu.Button {
    _init(extensionPath) {
        super._init(0.0, 'System Task Manager');
        this._extensionPath = extensionPath;
        this._destroyed = false;
        this._cancellable = new Gio.Cancellable();
        this._timerId = null;
        this._warmTimerId = null;
        this._statusTimerId = null;

        // Telemetry baselines & history
        this._prevCpuTotal = null;
        this._prevCores = new Map();
        this._prevRc6 = null;
        this._prevNet = null;
        this._prevDisk = null;
        this._prevProcTicks = new Map();
        this._prevSampleMs = 0;
        this._cpuCoreCount = 1;

        this._coreLoads = [];
        this._gpuHistory = [];
        this._memHistory = [];
        this._netDownHistory = [];
        this._netUpHistory = [];
        this._diskFrac = 0;
        this._batChargeFrac = 0;
        this._batHealthFrac = 0;
        this._healthColor = '#22c55e';

        // GPU state (supports hybrid NVIDIA + Intel/AMD toggle)
        this._nvidiaAvailable = GLib.find_program_in_path('nvidia-smi') !== null
            && this._hasNvidiaPciDevice();
        this._nvidiaPending = false;
        this._nvidiaInfo = null;
        this._drmGpuInfo = null;
        this._selectedGpuIdx = 0; // 0 = NVIDIA (if available), 1 = Intel/AMD

        // Fan state
        this._fanSteps = ['quiet', 'balanced', 'performance', 'full'];
        this._activeFanStep = 'balanced';
        this._fanButtons = [];

        // Top processes sort mode ('mem' | 'cpu')
        this._procSort = 'mem';
        this._procRows = [];

        // Static spec metadata
        this._cpuShortName = shortCpuModel();
        this._osShortName = shortOsName();
        this._ramTotalLabel = '...';

        // Top-bar icon
        const iconPath = `${extensionPath}/icons/task-manager-symbolic.svg`;
        const gicon = GLib.file_test(iconPath, GLib.FileTest.EXISTS)
            ? Gio.icon_new_for_string(iconPath)
            : new Gio.ThemedIcon({name: 'utilities-system-monitor-symbolic'});

        const panelBox = new St.BoxLayout({style_class: 'panel-status-menu-box'});
        this._icon = new St.Icon({
            gicon,
            style_class: 'system-status-icon tm-panel-icon',
        });
        panelBox.add_child(this._icon);
        this.add_child(panelBox);

        this._buildPopover();

        this.menu.connect('open-state-changed', (_menu, isOpen) => {
            if (isOpen) {
                const needsWarmup = this._prevCpuTotal === null;
                this._refreshAll();
                if (needsWarmup) {
                    this._stopWarmTimer();
                    this._warmTimerId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 350, () => {
                        this._warmTimerId = null;
                        if (!this._destroyed && this.menu.isOpen)
                            this._refreshAll();
                        return GLib.SOURCE_REMOVE;
                    });
                }
                this._startTimer();
            } else {
                this._stopTimer();
            }
        });
    }

    _buildPopover() {
        const containerItem = new PopupMenu.PopupBaseMenuItem({
            reactive: false,
            can_focus: false,
        });
        containerItem.set_style('padding: 0px; margin: 0px;');

        const root = new St.BoxLayout({
            style_class: 'tm-popover-box',
            vertical: true,
            x_expand: true,
        });

        // ── 1. Health Score Header + Spec Pill Bar ─────────────────────────
        const healthRow = new St.BoxLayout({style_class: 'tm-health-row', x_expand: true});
        this._healthCanvas = new St.DrawingArea({
            style_class: 'tm-health-icon',
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._healthCanvas.connect('repaint', area => drawHealthSun(area, this._healthColor));

        this._healthScoreLabel = new St.Label({
            text: '100',
            style_class: 'tm-health-score',
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._healthTextLabel = new St.Label({
            text: 'Excellent',
            style_class: 'tm-health-label',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._statusToast = ellipsizeLabel(new St.Label({
            text: '',
            style_class: 'tm-status-toast',
            y_align: Clutter.ActorAlign.CENTER,
            visible: false,
        }));

        healthRow.add_child(this._healthCanvas);
        healthRow.add_child(this._healthScoreLabel);
        healthRow.add_child(this._healthTextLabel);
        healthRow.add_child(this._statusToast);
        root.add_child(healthRow);

        const specBar = new St.BoxLayout({style_class: 'tm-spec-bar', x_expand: true});
        this._specCpuLabel = ellipsizeLabel(new St.Label({text: this._cpuShortName, style_class: 'tm-spec-item'}));
        this._specRamLabel = new St.Label({text: '...', style_class: 'tm-spec-item'});
        this._specOsLabel = ellipsizeLabel(new St.Label({text: this._osShortName, style_class: 'tm-spec-item', x_expand: true}));
        this._specUptimeLabel = new St.Label({text: 'up ...', style_class: 'tm-spec-item'});
        specBar.add_child(this._specCpuLabel);
        specBar.add_child(this._specRamLabel);
        specBar.add_child(this._specOsLabel);
        specBar.add_child(this._specUptimeLabel);
        root.add_child(specBar);

        // ── 2. Row 1: CPU & GPU Cards ──────────────────────────────────────
        const row1 = makeEqualRow();
        row1.add_child(this._buildCpuCard());
        row1.add_child(this._buildGpuCard());
        root.add_child(row1);

        // ── 3. Row 2: MEM & Free Space Cards ───────────────────────────────
        const row2 = makeEqualRow();
        row2.add_child(this._buildMemCard());
        row2.add_child(this._buildDiskCard());
        root.add_child(row2);

        // ── 4. Row 3: Network & Fan Cards ──────────────────────────────────
        const row3 = makeEqualRow();
        row3.add_child(this._buildNetCard());
        row3.add_child(this._buildFanCard());
        root.add_child(row3);

        // ── 5. Row 4: Full-Width Battery Card ──────────────────────────────
        root.add_child(this._buildBatteryCard());

        // ── 6. Row 5: Top 5 Processes Card ─────────────────────────────────
        root.add_child(this._buildProcessesCard());

        // ── 7. Row 6: Bottom Action & Stats Footer ─────────────────────────
        root.add_child(this._buildFooterCard());

        containerItem.add_child(root);
        this.menu.addMenuItem(containerItem);
    }

    _makeCardHeader(iconName, iconColor, title, pillText) {
        const hdr = new St.BoxLayout({style_class: 'tm-card-header', x_expand: true});
        const icon = new St.Icon({
            icon_name: iconName,
            style_class: 'tm-card-icon',
            style: `color: ${iconColor};`,
            y_align: Clutter.ActorAlign.CENTER,
        });
        const titleLbl = ellipsizeLabel(new St.Label({
            text: title,
            style_class: 'tm-card-title',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        }));
        const pill = new St.Label({
            text: pillText,
            style_class: 'tm-pill',
            y_align: Clutter.ActorAlign.CENTER,
        });
        hdr.add_child(icon);
        hdr.add_child(titleLbl);
        hdr.add_child(pill);
        return {hdr, titleLbl, pill};
    }

    _makeMetricRow(numText, unitText) {
        const row = new St.BoxLayout({style_class: 'tm-metric-row', x_expand: true});
        const num = new St.Label({text: numText, style_class: 'tm-metric-num'});
        const unit = new St.Label({text: unitText, style_class: 'tm-metric-unit'});
        row.add_child(num);
        row.add_child(unit);
        return {row, num, unit};
    }

    _buildCpuCard() {
        const card = new St.BoxLayout({style_class: 'tm-card', vertical: true, x_expand: true});
        const {hdr, pill} = this._makeCardHeader('applications-system-symbolic', '#34d399', 'CPU', '--°C');
        this._cpuTempPill = pill;

        const {row: mRow, num} = this._makeMetricRow('--', '%');
        this._cpuValLabel = num;

        this._cpuCanvas = new St.DrawingArea({style_class: 'tm-canvas-chart', x_expand: true});
        this._cpuCanvas.connect('repaint', area => drawCpuCoreBars(area, this._coreLoads));

        this._cpuFootLabel = ellipsizeLabel(new St.Label({text: 'Loading...', style_class: 'tm-card-foot'}));

        card.add_child(hdr);
        card.add_child(mRow);
        card.add_child(this._cpuCanvas);
        card.add_child(this._cpuFootLabel);
        return card;
    }

    _buildGpuCard() {
        const btn = new St.Button({
            style_class: 'tm-card tm-card-clickable',
            x_expand: true,
            x_align: Clutter.ActorAlign.FILL,
        });
        btn.connect('clicked', () => {
            if (this._nvidiaAvailable && this._drmGpuInfo) {
                this._selectedGpuIdx = this._selectedGpuIdx === 0 ? 1 : 0;
                this._gpuHistory = [];
                this._renderGpuCard();
            }
        });

        const card = new St.BoxLayout({vertical: true, x_expand: true, style: 'spacing: 4px;'});
        const {hdr, titleLbl, pill} = this._makeCardHeader('video-display-symbolic', '#f59e0b', 'GPU', '--°C');
        this._gpuTitleLabel = titleLbl;
        this._gpuPill = pill;

        const {row: mRow, num, unit} = this._makeMetricRow('--', '%');
        this._gpuValLabel = num;
        this._gpuUnitLabel = unit;

        this._gpuCanvas = new St.DrawingArea({style_class: 'tm-canvas-chart', x_expand: true});
        this._gpuCanvas.connect('repaint', area => {
            drawSparkline(area, [{data: this._gpuHistory, color: '#f59e0b', fillAlpha: 0.25}], 100);
        });

        this._gpuFootLabel = ellipsizeLabel(new St.Label({text: 'Detecting...', style_class: 'tm-card-foot'}));

        card.add_child(hdr);
        card.add_child(mRow);
        card.add_child(this._gpuCanvas);
        card.add_child(this._gpuFootLabel);
        btn.set_child(card);
        return btn;
    }

    _buildMemCard() {
        const card = new St.BoxLayout({style_class: 'tm-card', vertical: true, x_expand: true});
        const {hdr, pill} = this._makeCardHeader('drive-harddisk-solidstate-symbolic', '#eab308', 'MEM', 'Normal');
        this._memPill = pill;

        const {row: mRow, num} = this._makeMetricRow('--', '%');
        this._memValLabel = num;

        this._memCanvas = new St.DrawingArea({style_class: 'tm-canvas-chart', x_expand: true});
        this._memCanvas.connect('repaint', area => {
            drawSparkline(area, [{data: this._memHistory, color: '#eab308', fillAlpha: 0.24}], 100);
        });

        this._memFootLabel = ellipsizeLabel(new St.Label({text: '... / ... GB', style_class: 'tm-card-foot'}));

        card.add_child(hdr);
        card.add_child(mRow);
        card.add_child(this._memCanvas);
        card.add_child(this._memFootLabel);
        return card;
    }

    _buildDiskCard() {
        const card = new St.BoxLayout({style_class: 'tm-card', vertical: true, x_expand: true});
        const {hdr, pill} = this._makeCardHeader('drive-harddisk-symbolic', '#60a5fa', 'Free space', '-- GB');
        this._diskTotalPill = pill;

        const {row: mRow, num, unit} = this._makeMetricRow('--', 'GB');
        this._diskFreeLabel = num;
        this._diskUnitLabel = unit;

        this._diskCanvas = new St.DrawingArea({style_class: 'tm-canvas-bar', x_expand: true});
        this._diskCanvas.connect('repaint', area => drawStoragePillBar(area, this._diskFrac));

        this._diskFootLabel = ellipsizeLabel(new St.Label({text: '... used', style_class: 'tm-card-foot'}));

        card.add_child(hdr);
        card.add_child(mRow);
        card.add_child(this._diskCanvas);
        card.add_child(this._diskFootLabel);
        return card;
    }

    _buildNetCard() {
        const card = new St.BoxLayout({style_class: 'tm-card', vertical: true, x_expand: true});
        const {hdr, pill} = this._makeCardHeader('network-wireless-symbolic', '#38bdf8', 'Network', 'Wi-Fi');
        this._netTypePill = pill;

        const {row: mRow, num, unit} = this._makeMetricRow('0', 'KB/s');
        this._netValLabel = num;
        this._netUnitLabel = unit;

        this._netCanvas = new St.DrawingArea({style_class: 'tm-canvas-chart', x_expand: true});
        this._netCanvas.connect('repaint', area => {
            const peak = Math.max(
                64 * 1024,
                ...this._netDownHistory,
                ...this._netUpHistory
            ) * 1.15;
            drawSparkline(area, [
                {data: this._netDownHistory, color: '#38bdf8', fillAlpha: 0.22},
                {data: this._netUpHistory, color: '#34d399', fillAlpha: 0.0},
            ], peak);
        });

        const footRow = new St.BoxLayout({x_expand: true, style: 'spacing: 4px;'});
        this._netUploadLabel = ellipsizeLabel(new St.Label({
            text: 'Upload 0 KB/s',
            style_class: 'tm-card-foot',
            x_expand: true,
        }));
        this._netStateLabel = new St.Label({text: 'Idle', style_class: 'tm-card-foot-right'});
        footRow.add_child(this._netUploadLabel);
        footRow.add_child(this._netStateLabel);

        card.add_child(hdr);
        card.add_child(mRow);
        card.add_child(this._netCanvas);
        card.add_child(footRow);
        return card;
    }

    _buildFanCard() {
        const card = new St.BoxLayout({style_class: 'tm-card', vertical: true, x_expand: true});
        const {hdr, pill} = this._makeCardHeader('weather-windy-symbolic', '#f59e0b', 'Fan', 'Auto');
        this._fanModePill = pill;

        const {row: mRow, num} = this._makeMetricRow('--', 'RPM');
        this._fanRpmLabel = num;

        this._fanSubLabel = ellipsizeLabel(new St.Label({
            text: 'Auto thermal curve',
            style_class: 'tm-fan-sub',
        }));

        this._fanPillsBox = makeEqualRow('tm-fan-pills');
        this._rebuildFanButtons(['quiet', 'balanced', 'performance', 'full']);

        card.add_child(hdr);
        card.add_child(mRow);
        card.add_child(this._fanSubLabel);
        card.add_child(this._fanPillsBox);
        return card;
    }

    _rebuildFanButtons(steps) {
        const same = steps.length === this._fanSteps.length
            && steps.every((s, i) => s === this._fanSteps[i])
            && this._fanButtons.length > 0;
        if (same) {
            this._highlightFanButtons();
            return;
        }

        this._fanSteps = steps;
        this._fanPillsBox.destroy_all_children();
        this._fanButtons = [];

        for (const step of steps) {
            const btn = new St.Button({
                label: shortFanPillLabel(step),
                style_class: 'tm-fan-pill',
                x_expand: true,
            });
            btn.connect('clicked', () => this._applyFanLevel(step));
            this._fanPillsBox.add_child(btn);
            this._fanButtons.push({step, btn});
        }
        this._highlightFanButtons();
    }

    _highlightFanButtons() {
        for (const {step, btn} of this._fanButtons) {
            btn.style_class = step === this._activeFanStep
                ? 'tm-fan-pill-active'
                : 'tm-fan-pill';
        }
    }

    _buildBatteryCard() {
        const card = new St.BoxLayout({style_class: 'tm-card', vertical: true, x_expand: true});

        const topRow = new St.BoxLayout({style_class: 'tm-card-header', x_expand: true});
        topRow.add_child(new St.Icon({
            icon_name: 'battery-good-symbolic',
            style_class: 'tm-card-icon',
            style: 'color: #34d399;',
            y_align: Clutter.ActorAlign.CENTER,
        }));
        topRow.add_child(new St.Label({
            text: 'Battery',
            style_class: 'tm-card-title',
            y_align: Clutter.ActorAlign.CENTER,
        }));
        this._batCyclesLabel = new St.Label({
            text: '',
            style_class: 'tm-bat-cycles',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._batHealthPill = new St.Label({
            text: 'Health N/A',
            style_class: 'tm-pill-health',
            y_align: Clutter.ActorAlign.CENTER,
        });
        topRow.add_child(this._batCyclesLabel);
        topRow.add_child(this._batHealthPill);

        const midRow = new St.BoxLayout({x_expand: true, style: 'spacing: 8px;'});
        const leftCol = new St.BoxLayout({vertical: true, x_expand: true, y_align: Clutter.ActorAlign.CENTER});

        const valRow = new St.BoxLayout({style_class: 'tm-metric-row'});
        this._batPctLabel = new St.Label({text: '--%', style_class: 'tm-metric-num'});
        this._batPowerLabel = new St.Label({text: '', style_class: 'tm-metric-power'});
        valRow.add_child(this._batPctLabel);
        valRow.add_child(this._batPowerLabel);

        this._batSubLabel = ellipsizeLabel(new St.Label({
            text: 'Checking battery...',
            style_class: 'tm-card-foot',
        }));

        leftCol.add_child(valRow);
        leftCol.add_child(this._batSubLabel);

        const ringsBox = new St.BoxLayout({style_class: 'tm-bat-rings', y_align: Clutter.ActorAlign.CENTER});
        this._batChargeRing = new St.DrawingArea({style_class: 'tm-canvas-ring'});
        this._batChargeRing.connect('repaint', area => {
            const col = this._batChargeFrac <= 0.20 ? '#ef4444' : '#34d399';
            drawRingGauge(area, this._batChargeFrac, col, 'laptop');
        });
        this._batHealthRing = new St.DrawingArea({style_class: 'tm-canvas-ring'});
        this._batHealthRing.connect('repaint', area => {
            const col = this._batHealthFrac < 0.70 ? '#f59e0b' : '#34d399';
            drawRingGauge(area, this._batHealthFrac, col, 'plug');
        });
        ringsBox.add_child(this._batChargeRing);
        ringsBox.add_child(this._batHealthRing);

        midRow.add_child(leftCol);
        midRow.add_child(ringsBox);

        card.add_child(topRow);
        card.add_child(midRow);
        return card;
    }

    _buildProcessesCard() {
        const card = new St.BoxLayout({style_class: 'tm-proc-card', vertical: true, x_expand: true});

        const hdr = new St.BoxLayout({style_class: 'tm-proc-header', x_expand: true});
        hdr.add_child(new St.Label({
            text: 'Top Processes',
            style_class: 'tm-proc-col-hdr',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        }));

        this._sortMemBtn = new St.Button({
            label: 'Memory',
            style_class: 'tm-proc-col-btn-active',
            style: 'width: 64px; text-align: right;',
        });
        this._sortMemBtn.connect('clicked', () => {
            this._procSort = 'mem';
            this._updateProcSortHeaders();
            this._refreshProcesses(1.0);
        });

        this._sortCpuBtn = new St.Button({
            label: '% CPU',
            style_class: 'tm-proc-col-btn',
            style: 'width: 44px; text-align: right;',
        });
        this._sortCpuBtn.connect('clicked', () => {
            this._procSort = 'cpu';
            this._updateProcSortHeaders();
            this._refreshProcesses(1.0);
        });

        hdr.add_child(this._sortMemBtn);
        hdr.add_child(this._sortCpuBtn);
        card.add_child(hdr);

        this._procRows = [];
        for (let i = 0; i < 5; i++) {
            const rowBtn = new St.Button({
                style_class: 'tm-proc-row',
                x_expand: true,
                x_align: Clutter.ActorAlign.FILL,
            });
            rowBtn.connect('clicked', () => {
                this.menu.close();
                this._launchApp([]);
            });

            const inner = new St.BoxLayout({style_class: 'tm-proc-row-inner', x_expand: true});
            const nameLbl = ellipsizeLabel(new St.Label({
                text: '...',
                style_class: 'tm-proc-name',
                x_expand: true,
                y_align: Clutter.ActorAlign.CENTER,
            }));
            const memLbl = new St.Label({
                text: '—',
                style_class: 'tm-proc-mem',
                y_align: Clutter.ActorAlign.CENTER,
            });
            const cpuLbl = new St.Label({
                text: '—',
                style_class: 'tm-proc-cpu',
                y_align: Clutter.ActorAlign.CENTER,
            });
            inner.add_child(nameLbl);
            inner.add_child(memLbl);
            inner.add_child(cpuLbl);
            rowBtn.set_child(inner);
            card.add_child(rowBtn);
            this._procRows.push({rowBtn, nameLbl, memLbl, cpuLbl});
        }

        return card;
    }

    _updateProcSortHeaders() {
        this._sortMemBtn.style_class = this._procSort === 'mem'
            ? 'tm-proc-col-btn-active'
            : 'tm-proc-col-btn';
        this._sortCpuBtn.style_class = this._procSort === 'cpu'
            ? 'tm-proc-col-btn-active'
            : 'tm-proc-col-btn';
    }

    _buildFooterCard() {
        const card = new St.BoxLayout({style_class: 'tm-footer-card', vertical: true, x_expand: true});

        const actRow = makeEqualRow('tm-footer-actions');
        const panelBtn = new St.Button({
            label: 'Control Panel',
            style_class: 'tm-footer-btn',
            x_expand: true,
        });
        panelBtn.connect('clicked', () => {
            this.menu.close();
            this._launchApp(['--panel']);
        });

        const fullBtn = new St.Button({
            label: 'Full Task Manager',
            style_class: 'tm-footer-btn-primary',
            x_expand: true,
        });
        fullBtn.connect('clicked', () => {
            this.menu.close();
            this._launchApp([]);
        });

        actRow.add_child(panelBtn);
        actRow.add_child(fullBtn);
        card.add_child(actRow);

        const statsRow = makeEqualRow('tm-footer-stats');
        const mkStat = (lbl) => {
            const box = new St.BoxLayout({vertical: true, x_expand: true});
            const valLabel = new St.Label({text: '--', style_class: 'tm-stat-val', x_align: Clutter.ActorAlign.CENTER});
            const lblLabel = new St.Label({text: lbl, style_class: 'tm-stat-lbl', x_align: Clutter.ActorAlign.CENTER});
            box.add_child(valLabel);
            box.add_child(lblLabel);
            return {box, valLabel, lblLabel};
        };

        this._statTasks = mkStat('Processes');
        this._statDiskIo = mkStat('Disk I/O');
        this._statExtra = mkStat('Swap Used');
        statsRow.add_child(this._statTasks.box);
        statsRow.add_child(this._statDiskIo.box);
        statsRow.add_child(this._statExtra.box);
        card.add_child(statsRow);

        return card;
    }

    // -----------------------------------------------------------------------
    // App launch & Fan control CLI integration
    // -----------------------------------------------------------------------

    _resolveAppBinary() {
        const candidates = [
            `${GLib.get_home_dir()}/.local/bin/rust-task-manager`,
            '/usr/bin/rust-task-manager',
        ];
        for (const p of candidates) {
            if (GLib.file_test(p, GLib.FileTest.IS_EXECUTABLE))
                return p;
        }
        return 'rust-task-manager';
    }

    _launchApp(args) {
        try {
            const bin = this._resolveAppBinary();
            Gio.Subprocess.new([bin, ...args], Gio.SubprocessFlags.NONE);
        } catch (e) {
            logError(e, 'Failed to launch rust-task-manager');
        }
    }

    _showToast(text, resetSecs = 5) {
        if (this._statusTimerId !== null) {
            GLib.Source.remove(this._statusTimerId);
            this._statusTimerId = null;
        }
        this._statusToast.set_text(text);
        this._statusToast.visible = Boolean(text);
        if (resetSecs > 0 && text) {
            this._statusTimerId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, resetSecs, () => {
                this._statusTimerId = null;
                if (!this._destroyed)
                    this._statusToast.visible = false;
                return GLib.SOURCE_REMOVE;
            });
        }
    }

    _applyFanLevel(level) {
        try {
            const bin = this._resolveAppBinary();
            this._showToast(`Applying ${shortFanPillLabel(level)}...`, 0);
            const proc = Gio.Subprocess.new(
                [bin, '--set-fan', level],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE
            );
            proc.communicate_utf8_async(null, this._cancellable, (p, res) => {
                if (this._destroyed)
                    return;
                try {
                    const [, stdout, stderr] = p.communicate_utf8_finish(res);
                    if (p.get_successful()) {
                        this._showToast(stdout.trim() || `Fan: ${shortFanPillLabel(level)}`, 4);
                    } else {
                        const errLine = (stderr || '').trim().split('\n')[0] || 'Cancelled';
                        this._showToast(errLine, 5);
                    }
                } catch {
                    if (!this._destroyed)
                        this._showToast('Error', 4);
                }
                if (!this._destroyed)
                    this._refreshFanAndProfile();
            });
        } catch (e) {
            this._showToast('App not found', 4);
            logError(e, 'Failed to apply fan level');
        }
    }

    // -----------------------------------------------------------------------
    // Timers
    // -----------------------------------------------------------------------

    _startTimer() {
        this._stopTimer();
        this._timerId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 2, () => {
            this._refreshAll();
            return GLib.SOURCE_CONTINUE;
        });
    }

    _stopWarmTimer() {
        if (this._warmTimerId !== null) {
            GLib.Source.remove(this._warmTimerId);
            this._warmTimerId = null;
        }
    }

    _stopTimer() {
        this._stopWarmTimer();
        if (this._statusTimerId !== null) {
            GLib.Source.remove(this._statusTimerId);
            this._statusTimerId = null;
        }
        if (this._timerId !== null) {
            GLib.Source.remove(this._timerId);
            this._timerId = null;
        }
    }

    // -----------------------------------------------------------------------
    // Live telemetry collectors
    // -----------------------------------------------------------------------

    _refreshAll() {
        const nowMs = GLib.get_monotonic_time() / 1000.0;
        const dtSecs = this._prevSampleMs > 0
            ? Math.max(0.2, (nowMs - this._prevSampleMs) / 1000.0)
            : 1.0;
        this._prevSampleMs = nowMs;

        this._refreshUptime();
        const hwmon = this._readHwmonSummary();
        const cpuPct = this._refreshCpu(hwmon.cpuTemp);
        const memPct = this._refreshRam();
        const diskPct = this._refreshDisk(dtSecs, hwmon.storageTemp);
        this._refreshNetwork(dtSecs);
        this._refreshNvidiaAsync();
        this._refreshDrmGpu(dtSecs);
        this._renderGpuCard();
        this._refreshFanAndProfile(hwmon);
        this._refreshBattery();
        this._refreshProcesses(dtSecs);
        this._updateHealthScore(cpuPct, memPct, diskPct, hwmon.cpuTemp);
    }

    _refreshUptime() {
        const raw = readTextFile('/proc/uptime');
        if (!raw)
            return;
        const secs = parseFloat(raw.split(/\s+/)[0]);
        if (Number.isFinite(secs))
            this._specUptimeLabel.set_text(formatUptime(secs));
    }

    _readHwmonSummary() {
        let cpuTemp = null;
        let storageTemp = null;
        let fanRpm = null;
        let pwmEnable = null;

        for (const name of listDir('/sys/class/hwmon')) {
            const base = `/sys/class/hwmon/${name}`;
            const chip = (readTextFile(`${base}/name`) || '').toLowerCase();

            if (chip.includes('coretemp') || chip.includes('k10temp') || chip.includes('zenpower')) {
                const raw = readTextFile(`${base}/temp1_input`);
                if (raw !== null)
                    cpuTemp = parseInt(raw, 10) / 1000.0;
            }
            if (chip.includes('nvme') || chip.includes('drivetemp')) {
                const raw = readTextFile(`${base}/temp1_input`);
                if (raw !== null) {
                    const t = parseInt(raw, 10) / 1000.0;
                    if (storageTemp === null || t > storageTemp)
                        storageTemp = t;
                }
            }

            const rawFan = readTextFile(`${base}/fan1_input`);
            if (fanRpm === null && rawFan !== null) {
                fanRpm = parseInt(rawFan, 10);
                const rawEn = readTextFile(`${base}/pwm1_enable`);
                if (rawEn !== null)
                    pwmEnable = parseInt(rawEn, 10);
            } else if (pwmEnable === null) {
                const rawEn = readTextFile(`${base}/pwm1_enable`);
                if (rawEn !== null)
                    pwmEnable = parseInt(rawEn, 10);
            }
        }

        return {cpuTemp, storageTemp, fanRpm, pwmEnable};
    }

    _refreshCpu(cpuTemp) {
        const stat = readTextFile('/proc/stat');
        if (!stat)
            return 0;

        let totalPct = 0;
        const nextLoads = [];
        let coresSeen = 0;

        for (const line of stat.split('\n')) {
            if (!line.startsWith('cpu'))
                break;
            const cols = line.trim().split(/\s+/);
            const tag = cols[0];
            const nums = cols.slice(1).map(Number);
            if (nums.length < 4)
                continue;
            const idle = nums[3] + (nums[4] || 0);
            const total = nums.reduce((a, b) => a + b, 0);

            if (tag === 'cpu') {
                if (this._prevCpuTotal) {
                    const dT = Math.max(1, total - this._prevCpuTotal.total);
                    const dI = Math.max(0, idle - this._prevCpuTotal.idle);
                    totalPct = Math.max(0, Math.min(100, ((dT - dI) / dT) * 100));
                }
                this._prevCpuTotal = {total, idle};
            } else if (/^cpu\d+$/.test(tag)) {
                coresSeen++;
                const prev = this._prevCores.get(tag);
                let pct = 0;
                if (prev) {
                    const dT = Math.max(1, total - prev.total);
                    const dI = Math.max(0, idle - prev.idle);
                    pct = Math.max(0, Math.min(100, ((dT - dI) / dT) * 100));
                }
                this._prevCores.set(tag, {total, idle});
                nextLoads.push(pct);
            }
        }

        if (coresSeen > 0)
            this._cpuCoreCount = coresSeen;

        this._coreLoads = nextLoads;
        this._cpuValLabel.set_text(`${Math.round(totalPct)}`);
        this._cpuTempPill.set_text(cpuTemp !== null ? `${Math.round(cpuTemp)}°C` : 'N/A');
        const stateWord = totalPct >= 70 ? 'busy' : totalPct >= 25 ? 'active' : 'idle';
        this._cpuFootLabel.set_text(`${stateWord} · ${this._cpuCoreCount} cores`);
        this._cpuCanvas.queue_repaint();
        return totalPct;
    }

    _refreshRam() {
        const meminfo = readTextFile('/proc/meminfo');
        if (!meminfo)
            return 0;

        let totalKb = 0;
        let availKb = 0;
        let swapTotalKb = 0;
        let swapFreeKb = 0;
        for (const line of meminfo.split('\n')) {
            if (line.startsWith('MemTotal:'))
                totalKb = parseInt(line.replace(/\D+/g, ''), 10);
            else if (line.startsWith('MemAvailable:'))
                availKb = parseInt(line.replace(/\D+/g, ''), 10);
            else if (line.startsWith('SwapTotal:'))
                swapTotalKb = parseInt(line.replace(/\D+/g, ''), 10);
            else if (line.startsWith('SwapFree:'))
                swapFreeKb = parseInt(line.replace(/\D+/g, ''), 10);
        }
        if (totalKb <= 0)
            return 0;

        const usedKb = Math.max(0, totalKb - availKb);
        const pct = (usedKb / totalKb) * 100;
        const usedGb = usedKb / (1024 * 1024);
        const totalGb = totalKb / (1024 * 1024);

        this._ramTotalLabel = `${Math.round(totalGb)} GB`;
        this._specRamLabel.set_text(this._ramTotalLabel);

        this._memValLabel.set_text(`${Math.round(pct)}`);
        this._memPill.set_text(pct >= 88 ? 'High' : pct >= 72 ? 'Moderate' : 'Normal');
        this._memFootLabel.set_text(`${usedGb.toFixed(2)} GB / ${totalGb.toFixed(1)} GB`);

        pushHistory(this._memHistory, pct);
        this._memCanvas.queue_repaint();

        // Update footer extra stat with Swap (or iGPU when dual-GPU)
        const swapUsedBytes = Math.max(0, swapTotalKb - swapFreeKb) * 1024;
        if (!this._nvidiaAvailable || !this._drmGpuInfo) {
            this._statExtra.lblLabel.set_text('Swap Used');
            this._statExtra.valLabel.set_text(formatBytesShort(swapUsedBytes));
        }

        return pct;
    }

    _refreshDisk(dtSecs, storageTemp) {
        let usedPct = 0;
        try {
            const fsInfo = Gio.File.new_for_path('/').query_filesystem_info(
                'filesystem::size,filesystem::free',
                null
            );
            const totalBytes = fsInfo.get_attribute_uint64('filesystem::size');
            const freeBytes = fsInfo.get_attribute_uint64('filesystem::free');
            if (totalBytes > 0) {
                const usedBytes = Math.max(0, totalBytes - freeBytes);
                usedPct = (usedBytes / totalBytes) * 100;
                const totalGb = totalBytes / (1024 ** 3);
                const freeGb = freeBytes / (1024 ** 3);
                const usedGb = usedBytes / (1024 ** 3);

                this._diskTotalPill.set_text(`${Math.round(totalGb)} GB`);
                if (freeGb >= 1000) {
                    this._diskFreeLabel.set_text((freeGb / 1024).toFixed(2));
                    this._diskUnitLabel.set_text('TB');
                } else {
                    this._diskFreeLabel.set_text(`${Math.round(freeGb)}`);
                    this._diskUnitLabel.set_text('GB');
                }
                const tempSuffix = storageTemp !== null ? ` · ${Math.round(storageTemp)}°C` : '';
                this._diskFootLabel.set_text(`${Math.round(usedGb)} GB used · ${Math.round(usedPct)}%${tempSuffix}`);
                this._diskFrac = usedPct / 100;
                this._diskCanvas.queue_repaint();
            }
        } catch {
            // Filesystem info unavailable
        }

        // Disk I/O throughput for footer stat
        const raw = readTextFile('/proc/diskstats');
        if (raw) {
            const wholeDevs = new Set(
                listDir('/sys/block').filter(
                    d => !d.startsWith('loop') && !d.startsWith('ram') && !d.startsWith('zram') && !d.startsWith('dm-')
                )
            );
            const curr = new Map();
            for (const line of raw.split('\n')) {
                const cols = line.trim().split(/\s+/);
                if (cols.length < 13 || !wholeDevs.has(cols[2]))
                    continue;
                curr.set(cols[2], {
                    r: parseInt(cols[5], 10),
                    w: parseInt(cols[9], 10),
                });
            }
            let totalBps = 0;
            if (this._prevDisk) {
                let sectors = 0;
                for (const [dev, now] of curr.entries()) {
                    const prev = this._prevDisk.get(dev);
                    if (!prev)
                        continue;
                    sectors += Math.max(0, now.r - prev.r) + Math.max(0, now.w - prev.w);
                }
                totalBps = (sectors * 512) / dtSecs;
            }
            this._prevDisk = curr;
            this._statDiskIo.valLabel.set_text(formatRateCompact(totalBps));
        }

        return usedPct;
    }

    _refreshNetwork(dtSecs) {
        const raw = readTextFile('/proc/net/dev');
        if (!raw)
            return;

        let rxTotal = 0;
        let txTotal = 0;
        let activeType = 'Offline';

        for (const line of raw.split('\n').slice(2)) {
            const idx = line.indexOf(':');
            if (idx < 0)
                continue;
            const iface = line.slice(0, idx).trim();
            if (!iface || iface === 'lo')
                continue;

            const oper = (readTextFile(`/sys/class/net/${iface}/operstate`) || '').toLowerCase();
            if (oper === 'up') {
                if (GLib.file_test(`/sys/class/net/${iface}/wireless`, GLib.FileTest.EXISTS)
                    || iface.startsWith('wl'))
                    activeType = 'Wi-Fi';
                else if (iface.startsWith('en') || iface.startsWith('eth'))
                    activeType = activeType === 'Wi-Fi' ? 'Wi-Fi' : 'Ethernet';
                else if (activeType === 'Offline')
                    activeType = 'Active';
            }

            const cols = line.slice(idx + 1).trim().split(/\s+/);
            if (cols.length >= 9) {
                rxTotal += parseInt(cols[0], 10) || 0;
                txTotal += parseInt(cols[8], 10) || 0;
            }
        }

        let downBps = 0;
        let upBps = 0;
        if (this._prevNet) {
            downBps = Math.max(0, rxTotal - this._prevNet.rx) / dtSecs;
            upBps = Math.max(0, txTotal - this._prevNet.tx) / dtSecs;
        }
        this._prevNet = {rx: rxTotal, tx: txTotal};

        const [downNum, downUnit] = formatRateParts(downBps);
        this._netTypePill.set_text(activeType);
        this._netValLabel.set_text(downNum);
        this._netUnitLabel.set_text(downUnit);
        this._netUploadLabel.set_text(`Upload ${formatRateCompact(upBps)}`);
        this._netStateLabel.set_text(
            activeType === 'Offline' ? 'Offline' : (downBps + upBps > 50 * 1024 ? 'Active' : 'Low Lag')
        );

        pushHistory(this._netDownHistory, downBps);
        pushHistory(this._netUpHistory, upBps);
        this._netCanvas.queue_repaint();
    }

    _hasNvidiaPciDevice() {
        for (const entry of listDir('/sys/class/drm')) {
            if (!/^card\d+$/.test(entry))
                continue;
            const vendor = (readTextFile(`/sys/class/drm/${entry}/device/vendor`) || '').toLowerCase();
            if (vendor === '0x10de')
                return true;
        }
        return false;
    }

    _refreshNvidiaAsync() {
        if (!this._nvidiaAvailable || this._nvidiaPending)
            return;
        this._nvidiaPending = true;
        try {
            const proc = Gio.Subprocess.new(
                [
                    'nvidia-smi',
                    '--query-gpu=name,utilization.gpu,temperature.gpu,power.draw,memory.used,memory.total',
                    '--format=csv,noheader,nounits',
                ],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE
            );
            proc.communicate_utf8_async(null, this._cancellable, (p, res) => {
                this._nvidiaPending = false;
                if (this._destroyed)
                    return;
                try {
                    const [, stdout] = p.communicate_utf8_finish(res);
                    if (p.get_successful() && stdout) {
                        const line = stdout.trim().split('\n')[0];
                        const parts = line.split(',').map(s => s.trim());
                        if (parts.length >= 6) {
                            const shortName = parts[0]
                                .replace(/NVIDIA\s+GeForce\s+/i, '')
                                .replace(/\s+Laptop\s+GPU/i, '')
                                .trim();
                            const usage = parseFloat(parts[1]);
                            const temp = parseFloat(parts[2]);
                            const power = parseFloat(parts[3]);
                            const vramUsed = parseFloat(parts[4]);
                            const vramTotal = parseFloat(parts[5]);
                            this._nvidiaInfo = {
                                vendor: 'NVIDIA',
                                name: shortName || 'NVIDIA',
                                usage: Number.isFinite(usage) ? usage : 0,
                                temp: Number.isFinite(temp) ? temp : null,
                                power: Number.isFinite(power) ? power : null,
                                vramUsed: Number.isFinite(vramUsed) ? Math.round(vramUsed) : null,
                                vramTotal: Number.isFinite(vramTotal) ? Math.round(vramTotal) : null,
                            };
                            this._renderGpuCard();
                            return;
                        }
                    }
                    this._nvidiaInfo = {vendor: 'NVIDIA', name: 'NVIDIA', usage: 0, temp: null, power: null, sleeping: true};
                    this._renderGpuCard();
                } catch {
                    // Ignore transient failure
                }
            });
        } catch {
            this._nvidiaPending = false;
            this._nvidiaAvailable = false;
        }
    }

    _refreshDrmGpu(dtSecs) {
        for (const entry of listDir('/sys/class/drm')) {
            if (!/^card\d+$/.test(entry))
                continue;
            const base = `/sys/class/drm/${entry}`;
            const vendor = (readTextFile(`${base}/device/vendor`) || '').toLowerCase();
            if (vendor === '0x10de')
                continue;

            const vendorName = vendor === '0x8086' ? 'Intel' : vendor === '0x1002' ? 'AMD' : 'GPU';
            let usage = null;
            let clock = null;
            let maxClock = null;

            const amdBusy = readTextFile(`${base}/device/gpu_busy_percent`);
            if (amdBusy !== null) {
                usage = parseFloat(amdBusy);
            } else {
                const rc6Raw = readTextFile(`${base}/gt/gt0/rc6_residency_ms`)
                    || readTextFile(`${base}/power/rc6_residency_ms`);
                if (rc6Raw !== null) {
                    const currRc6 = parseInt(rc6Raw, 10);
                    if (this._prevRc6 !== null) {
                        const idleMs = Math.max(0, currRc6 - this._prevRc6);
                        usage = Math.max(0, Math.min(100, (1 - idleMs / (dtSecs * 1000)) * 100));
                    } else {
                        usage = 0;
                    }
                    this._prevRc6 = currRc6;
                }
            }

            const freqCandidates = [
                readTextFile(`${base}/gt_act_freq_mhz`),
                readTextFile(`${base}/gt/gt0/rps_act_freq_mhz`),
                readTextFile(`${base}/gt_cur_freq_mhz`),
                readTextFile(`${base}/gt/gt0/rps_cur_freq_mhz`),
            ]
                .filter(v => v !== null)
                .map(v => parseInt(v, 10))
                .filter(n => Number.isFinite(n));
            const nonZeroFreq = freqCandidates.find(n => n > 0);
            if (nonZeroFreq !== undefined)
                clock = nonZeroFreq;
            else if (freqCandidates.length > 0)
                clock = freqCandidates[0];

            const maxFreq = readTextFile(`${base}/gt_RP0_freq_mhz`)
                || readTextFile(`${base}/gt_max_freq_mhz`)
                || readTextFile(`${base}/gt/gt0/rps_RP0_freq_mhz`);
            if (maxFreq !== null)
                maxClock = parseInt(maxFreq, 10);

            this._drmGpuInfo = {
                vendor: vendorName,
                name: vendorName,
                usage: usage !== null ? usage : 0,
                clock,
                maxClock,
            };
            return;
        }
    }

    _renderGpuCard() {
        const hasDual = Boolean(this._nvidiaAvailable && this._drmGpuInfo);
        const showNvidia = this._nvidiaAvailable && (this._selectedGpuIdx === 0 || !this._drmGpuInfo);

        if (showNvidia && this._nvidiaInfo) {
            const g = this._nvidiaInfo;
            this._gpuTitleLabel.set_text(hasDual ? 'GPU · NVIDIA' : 'GPU');
            this._gpuPill.set_text(g.temp !== null ? `${Math.round(g.temp)}°C` : (g.sleeping ? 'Sleep' : 'N/A'));
            this._gpuValLabel.set_text(`${Math.round(g.usage)}`);
            this._gpuUnitLabel.set_text('%');
            const pwrStr = g.power !== null ? `${g.power.toFixed(1)}W` : (g.vramUsed !== null ? `${g.vramUsed} MB` : 'idle');
            this._gpuFootLabel.set_text(`${g.name} · ${pwrStr}`);
            pushHistory(this._gpuHistory, g.usage);
            this._gpuCanvas.queue_repaint();

            if (hasDual && this._drmGpuInfo) {
                this._statExtra.lblLabel.set_text(`GPU 2 (${this._drmGpuInfo.vendor})`);
                this._statExtra.valLabel.set_text(`${Math.round(this._drmGpuInfo.usage)}%`);
            }
        } else if (this._drmGpuInfo) {
            const g = this._drmGpuInfo;
            this._gpuTitleLabel.set_text(hasDual ? `GPU · ${g.vendor}` : 'GPU');
            this._gpuPill.set_text(g.clock !== null ? `${g.clock} MHz` : g.vendor);
            this._gpuValLabel.set_text(`${Math.round(g.usage)}`);
            this._gpuUnitLabel.set_text('%');
            const sub = g.clock !== null && g.maxClock !== null
                ? `${g.vendor} · ${g.clock}/${g.maxClock}M`
                : `${g.vendor} iGPU`;
            this._gpuFootLabel.set_text(sub);
            pushHistory(this._gpuHistory, g.usage);
            this._gpuCanvas.queue_repaint();

            if (hasDual && this._nvidiaInfo) {
                this._statExtra.lblLabel.set_text('NVIDIA GPU');
                const nvTxt = this._nvidiaInfo.temp !== null
                    ? `${Math.round(this._nvidiaInfo.usage)}% · ${Math.round(this._nvidiaInfo.temp)}°C`
                    : `${Math.round(this._nvidiaInfo.usage)}%`;
                this._statExtra.valLabel.set_text(nvTxt);
            }
        } else {
            this._gpuTitleLabel.set_text('GPU');
            this._gpuPill.set_text('N/A');
            this._gpuValLabel.set_text('0');
            this._gpuFootLabel.set_text('No GPU telemetry');
        }
    }

    _refreshFanAndProfile(hwmon = null) {
        const info = hwmon || this._readHwmonSummary();
        this._fanRpmLabel.set_text(info.fanRpm !== null ? `${info.fanRpm}` : 'N/A');

        let choices = [];
        let currentProfile = null;
        for (const dir of listDir('/sys/class/platform-profile')) {
            const base = `/sys/class/platform-profile/${dir}`;
            const ch = readTextFile(`${base}/choices`);
            const cur = readTextFile(`${base}/profile`);
            if (ch && cur) {
                choices = orderedChoices(ch.split(/\s+/).filter(Boolean));
                currentProfile = cur;
                break;
            }
        }
        if (choices.length === 0) {
            const ch = readTextFile('/sys/firmware/acpi/platform_profile_choices');
            const cur = readTextFile('/sys/firmware/acpi/platform_profile');
            if (ch && cur) {
                choices = orderedChoices(ch.split(/\s+/).filter(Boolean));
                currentProfile = cur;
            }
        }

        const steps = choices.length > 0 ? [...choices, 'full'] : ['auto', 'full'];
        if (info.pwmEnable === 0)
            this._activeFanStep = 'full';
        else if (currentProfile !== null && steps.includes(currentProfile))
            this._activeFanStep = currentProfile;
        else
            this._activeFanStep = steps[0];

        this._fanModePill.set_text(shortFanPillLabel(this._activeFanStep));
        this._fanSubLabel.set_text(fullFanStepLabel(this._activeFanStep));
        this._rebuildFanButtons(steps);
    }

    _refreshBattery() {
        for (const name of listDir('/sys/class/power_supply')) {
            const base = `/sys/class/power_supply/${name}`;
            const type = (readTextFile(`${base}/type`) || '').toLowerCase();
            if (type !== 'battery' && !name.startsWith('BAT'))
                continue;

            const rawCap = parseInt(readTextFile(`${base}/capacity`) || '0', 10);
            const cap = Number.isFinite(rawCap) ? Math.max(0, Math.min(100, rawCap)) : 0;
            const status = readTextFile(`${base}/status`) || 'Unknown';
            const cyclesRaw = readTextFile(`${base}/cycle_count`);
            const cycles = cyclesRaw !== null ? parseInt(cyclesRaw, 10) : null;

            const fullRaw = readTextFile(`${base}/energy_full`) || readTextFile(`${base}/charge_full`);
            const designRaw = readTextFile(`${base}/energy_full_design`) || readTextFile(`${base}/charge_full_design`);
            let healthPct = null;
            if (fullRaw !== null && designRaw !== null) {
                const f = parseFloat(fullRaw);
                const d = parseFloat(designRaw);
                if (d > 0)
                    healthPct = Math.max(0, Math.min(100, (f / d) * 100));
            }

            let powerW = null;
            const pwrRaw = readTextFile(`${base}/power_now`);
            if (pwrRaw !== null) {
                powerW = Math.abs(parseFloat(pwrRaw)) / 1e6;
            } else {
                const curRaw = readTextFile(`${base}/current_now`);
                const voltRaw = readTextFile(`${base}/voltage_now`);
                if (curRaw !== null && voltRaw !== null)
                    powerW = (Math.abs(parseFloat(curRaw)) * Math.abs(parseFloat(voltRaw))) / 1e12;
            }

            this._batPctLabel.set_text(`${cap}%`);
            this._batCyclesLabel.set_text(
                cycles !== null && Number.isFinite(cycles) && cycles > 0 ? `${cycles} cycles` : ''
            );
            this._batHealthPill.set_text(
                healthPct !== null ? `${Math.round(healthPct)}% Health` : 'Health N/A'
            );

            const isPlugged = status === 'Charging' || status === 'Full' || status === 'Not charging';
            this._batPowerLabel.set_text(
                powerW !== null && powerW > 0.1 ? `⚡ ${powerW.toFixed(1)}W` : (isPlugged ? '⚡ AC' : '')
            );

            let subText = status;
            if (status === 'Full')
                subText = 'Plugged in · Fully charged';
            else if (status === 'Charging')
                subText = powerW && powerW > 0.1 ? `Plugged in · Charging at ${powerW.toFixed(1)}W` : 'Plugged in · Charging';
            else if (status === 'Discharging')
                subText = powerW && powerW > 0.1 ? `On battery · Discharge power ${powerW.toFixed(1)}W` : 'On battery';
            else if (status === 'Not charging')
                subText = 'Plugged in · Charge limit active';
            this._batSubLabel.set_text(subText);

            this._batChargeFrac = cap / 100;
            this._batHealthFrac = healthPct !== null ? healthPct / 100 : 1.0;
            this._batChargeRing.queue_repaint();
            this._batHealthRing.queue_repaint();
            return;
        }

        this._batPctLabel.set_text('AC');
        this._batCyclesLabel.set_text('');
        this._batHealthPill.set_text('Desktop');
        this._batPowerLabel.set_text('');
        this._batSubLabel.set_text('No battery detected');
        this._batChargeFrac = 1.0;
        this._batHealthFrac = 1.0;
        this._batChargeRing.queue_repaint();
        this._batHealthRing.queue_repaint();
    }

    _refreshProcesses(dtSecs) {
        const nextTicks = new Map();
        const grouped = new Map();
        let totalProcCount = 0;

        const clkTck = 100;
        const denomTicks = Math.max(1, dtSecs * clkTck * Math.max(1, this._cpuCoreCount));

        for (const entry of listDir('/proc')) {
            if (!/^\d+$/.test(entry))
                continue;
            const stat = readTextFile(`/proc/${entry}/stat`);
            if (!stat)
                continue;
            const lParen = stat.indexOf('(');
            const rParen = stat.lastIndexOf(')');
            if (lParen < 0 || rParen <= lParen)
                continue;

            totalProcCount++;
            const comm = stat.slice(lParen + 1, rParen);
            const rest = stat.slice(rParen + 2).split(' ');
            if (rest.length < 22)
                continue;

            const utime = parseInt(rest[11], 10) || 0;
            const stime = parseInt(rest[12], 10) || 0;
            const rssPages = parseInt(rest[21], 10) || 0;
            const totalTicks = utime + stime;
            nextTicks.set(entry, totalTicks);

            let cpuPct = 0;
            const prev = this._prevProcTicks.get(entry);
            if (prev !== undefined && totalTicks >= prev)
                cpuPct = ((totalTicks - prev) / denomTicks) * 100;

            const memBytes = Math.max(0, rssPages) * PAGE_SIZE_BYTES;
            const key = comm.toLowerCase();
            const existing = grouped.get(key);
            if (existing) {
                existing.mem += memBytes;
                existing.cpu += cpuPct;
                existing.count++;
            } else {
                grouped.set(key, {name: comm, mem: memBytes, cpu: cpuPct, count: 1});
            }
        }

        this._prevProcTicks = nextTicks;
        this._statTasks.valLabel.set_text(`${totalProcCount}`);

        const list = [...grouped.values()];
        if (this._procSort === 'cpu')
            list.sort((a, b) => (b.cpu - a.cpu) || (b.mem - a.mem));
        else
            list.sort((a, b) => (b.mem - a.mem) || (b.cpu - a.cpu));

        for (let i = 0; i < this._procRows.length; i++) {
            const row = this._procRows[i];
            const item = list[i];
            if (!item) {
                row.rowBtn.visible = false;
                continue;
            }
            row.rowBtn.visible = true;
            const displayName = item.count > 1 ? `${item.name} (${item.count})` : item.name;
            const cpuVal = Math.min(100, item.cpu);
            row.nameLbl.set_text(displayName);
            row.memLbl.set_text(formatBytesShort(item.mem));
            row.cpuLbl.set_text(cpuVal.toFixed(1));
            const cpuColor = cpuVal >= 25
                ? '#fb923c'
                : cpuVal >= 10
                    ? '#fbbf24'
                    : 'rgba(228, 228, 231, 0.78)';
            row.cpuLbl.set_style(`color: ${cpuColor};`);
        }
    }

    _updateHealthScore(cpuPct, memPct, diskPct, cpuTemp) {
        let score = 100;
        if (cpuPct > 80)
            score -= Math.round((cpuPct - 80) * 0.9);
        if (memPct > 85)
            score -= Math.round((memPct - 85) * 1.2);
        if (diskPct > 90)
            score -= Math.round((diskPct - 90) * 1.5);
        if (cpuTemp !== null && cpuTemp > 78)
            score -= Math.round((cpuTemp - 78) * 1.1);

        score = Math.max(15, Math.min(100, score));

        let label = 'Excellent';
        let color = '#22c55e';
        if (score < 55) {
            label = 'Heavy Load';
            color = '#ef4444';
        } else if (score < 75) {
            label = 'Moderate';
            color = '#f59e0b';
        } else if (score < 90) {
            label = 'Good';
            color = '#34d399';
        }

        this._healthColor = color;
        this._healthScoreLabel.set_text(`${score}`);
        this._healthTextLabel.set_text(label);
        this._healthCanvas.queue_repaint();
    }

    destroy() {
        this._destroyed = true;
        this._cancellable.cancel();
        this._stopTimer();
        super.destroy();
    }
});

export default class TaskManagerPanelExtension extends Extension {
    enable() {
        this._indicator = new TaskManagerIndicator(this.path);
        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    disable() {
        if (this._indicator) {
            this._indicator.destroy();
            this._indicator = null;
        }
    }
}
