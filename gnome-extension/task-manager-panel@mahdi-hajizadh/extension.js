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
import {Slider} from 'resource:///org/gnome/shell/ui/slider.js';

const TEXT_DECODER = new TextDecoder('utf-8');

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
        // Ignore missing sysfs directories
    }
    names.sort();
    return names;
}

function usageColorHex(pct) {
    if (pct >= 85)
        return '#e74c3c';
    if (pct >= 65)
        return '#f39c18';
    return '#00bc8c';
}

function formatStepLabel(profile) {
    switch (profile) {
    case 'quiet':
        return 'Quiet';
    case 'low-power':
        return 'Low Power';
    case 'balanced':
        return 'Balanced';
    case 'performance':
        return 'Performance';
    case 'full':
        return 'Full 100%';
    default:
        return profile;
    }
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

function createTile(title, accentHex) {
    const box = new St.BoxLayout({
        style_class: 'tm-tile',
        vertical: true,
        x_expand: true,
    });

    const topRow = new St.BoxLayout({
        x_expand: true,
        style: 'spacing: 6px;',
    });
    const titleLabel = new St.Label({
        text: title,
        style_class: 'tm-tile-title',
        style: `color: ${accentHex};`,
        x_expand: true,
        y_align: Clutter.ActorAlign.CENTER,
    });
    titleLabel.clutter_text.ellipsize = Pango.EllipsizeMode.END;

    const valLabel = new St.Label({
        text: '...',
        style_class: 'tm-tile-val',
        y_align: Clutter.ActorAlign.CENTER,
    });
    topRow.add_child(titleLabel);
    topRow.add_child(valLabel);

    const subLabel = new St.Label({
        text: 'Loading...',
        style_class: 'tm-tile-sub',
        x_expand: true,
    });
    subLabel.clutter_text.ellipsize = Pango.EllipsizeMode.END;

    const barBg = new St.BoxLayout({
        style_class: 'tm-bar-bg',
        x_expand: true,
        clip_to_allocation: true,
    });
    barBg.set_text_direction(Clutter.TextDirection.LTR);

    const barFill = new St.Widget({
        style_class: 'tm-bar-fill',
        x_expand: false,
        y_expand: true,
        x_align: Clutter.ActorAlign.START,
        style: `background-color: ${accentHex}; width: 0px;`,
    });
    barBg.add_child(barFill);

    let lastFrac = 0;
    let lastColor = accentHex;
    let appliedWidth = -1;
    let appliedColor = '';
    let barIdleId = 0;

    const applyBar = () => {
        const allocW = Math.round(barBg.get_width());
        if (allocW <= 10)
            return false;
        let widthPx = Math.round(lastFrac * allocW);
        if (lastFrac > 0 && widthPx < 3)
            widthPx = 3;
        if (lastFrac >= 0.999)
            widthPx = allocW;
        if (widthPx === appliedWidth && lastColor === appliedColor)
            return true;
        appliedWidth = widthPx;
        appliedColor = lastColor;
        barFill.set_style(`background-color: ${lastColor}; width: ${widthPx}px;`);
        return true;
    };

    const scheduleBarSync = () => {
        if (barIdleId !== 0)
            return;
        barIdleId = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            barIdleId = 0;
            if (barBg.get_stage())
                applyBar();
            return GLib.SOURCE_REMOVE;
        });
    };

    barBg.connect('notify::allocation', scheduleBarSync);
    barBg.connect('destroy', () => {
        if (barIdleId !== 0) {
            GLib.Source.remove(barIdleId);
            barIdleId = 0;
        }
    });

    box.add_child(topRow);
    box.add_child(subLabel);
    box.add_child(barBg);

    return {
        box,
        titleLabel,
        valLabel,
        subLabel,
        barBg,
        barFill,
        update(valText, subText, frac, colorHex) {
            valLabel.set_text(valText);
            subLabel.set_text(subText);
            lastFrac = Math.max(0, Math.min(1, Number.isFinite(frac) ? frac : 0));
            lastColor = colorHex;
            if (!applyBar())
                scheduleBarSync();
            titleLabel.set_style(`color: ${colorHex};`);
        },
    };
}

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
        this._prevCpu = null;
        this._prevRc6 = null;
        this._prevDisk = null;
        this._prevSampleMs = 0;
        this._nvidiaAvailable = GLib.find_program_in_path('nvidia-smi') !== null
            && this._hasNvidiaPciDevice();
        this._nvidiaPending = false;
        this._fanSteps = ['quiet', 'balanced', 'performance', 'full'];
        this._selectedFanIdx = 1;
        this._hwFanIdx = 1;
        this._sliderDragging = false;

        // Top-bar icon
        const iconPath = `${extensionPath}/icons/task-manager-symbolic.svg`;
        let gicon;
        if (GLib.file_test(iconPath, GLib.FileTest.EXISTS))
            gicon = Gio.icon_new_for_string(iconPath);
        else
            gicon = new Gio.ThemedIcon({name: 'utilities-system-monitor-symbolic'});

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
                const needsWarmup = this._prevCpu === null;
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

        const root = new St.BoxLayout({
            style_class: 'tm-popover-box',
            vertical: true,
            x_expand: true,
        });

        // Header
        const header = new St.BoxLayout({style_class: 'tm-header', x_expand: true});
        header.add_child(new St.Label({
            text: 'System Control Center',
            style_class: 'tm-header-title',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        }));
        this._statusHeader = new St.Label({
            text: 'Live',
            style_class: 'tm-header-sub',
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._statusHeader.clutter_text.ellipsize = Pango.EllipsizeMode.END;
        header.add_child(this._statusHeader);
        root.add_child(header);

        // Row 1: CPU & RAM
        const row1 = new St.BoxLayout({style_class: 'tm-row', x_expand: true, homogeneous: true});
        this._cpuTile = createTile('CPU', '#00bc8c');
        this._ramTile = createTile('RAM', '#3498db');
        row1.add_child(this._cpuTile.box);
        row1.add_child(this._ramTile.box);
        root.add_child(row1);

        // Row 2: GPU 1 (NVIDIA) & GPU 2 (Intel/AMD)
        const row2 = new St.BoxLayout({style_class: 'tm-row', x_expand: true, homogeneous: true});
        this._gpu1Tile = createTile('GPU 1 · NVIDIA', '#9b59b6');
        this._gpu2Tile = createTile('GPU 2 · Intel', '#00b4d8');
        row2.add_child(this._gpu1Tile.box);
        row2.add_child(this._gpu2Tile.box);
        root.add_child(row2);

        // Row 3: Storage / ROM & Battery
        const row3 = new St.BoxLayout({style_class: 'tm-row', x_expand: true, homogeneous: true});
        this._diskTile = createTile('Storage / ROM', '#f39c18');
        this._batTile = createTile('Battery', '#00bc8c');
        row3.add_child(this._diskTile.box);
        row3.add_child(this._batTile.box);
        root.add_child(row3);

        // Fan Speed Slider Tile
        const fanBox = new St.BoxLayout({
            style_class: 'tm-tile',
            vertical: true,
            x_expand: true,
        });
        const fanHeader = new St.BoxLayout({x_expand: true});
        fanHeader.add_child(new St.Label({
            text: 'FAN SPEED CONTROL',
            style_class: 'tm-tile-title',
            style: 'color: #5dade2;',
            x_expand: true,
        }));
        this._fanRpmLabel = new St.Label({
            text: '... RPM',
            style_class: 'tm-tile-val',
            style: 'font-size: 13px; color: #5dade2;',
        });
        fanHeader.add_child(this._fanRpmLabel);
        fanBox.add_child(fanHeader);

        const sliderRow = new St.BoxLayout({
            style_class: 'tm-fan-slider-row',
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._fanSlider = new Slider(0.33);
        this._fanSlider.x_expand = true;
        this._fanSlider.connect('notify::value', () => {
            const maxIdx = Math.max(1, this._fanSteps.length - 1);
            const idx = Math.round(this._fanSlider.value * maxIdx);
            this._selectedFanIdx = Math.max(0, Math.min(maxIdx, idx));
            this._updateFanStepLabel();
        });
        this._fanSlider.connect('drag-begin', () => {
            this._sliderDragging = true;
        });
        this._fanSlider.connect('drag-end', () => {
            this._sliderDragging = false;
            const maxIdx = Math.max(1, this._fanSteps.length - 1);
            this._fanSlider.value = this._selectedFanIdx / maxIdx;
        });

        this._fanLevelLabel = new St.Label({
            text: 'Balanced',
            style_class: 'tm-fan-level',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._fanApplyBtn = new St.Button({
            label: 'Apply',
            style_class: 'tm-btn-apply',
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._fanApplyBtn.connect('clicked', () => {
            const level = this._fanSteps[this._selectedFanIdx];
            if (level)
                this._applyFanLevel(level);
        });

        sliderRow.add_child(this._fanSlider);
        sliderRow.add_child(this._fanLevelLabel);
        sliderRow.add_child(this._fanApplyBtn);
        fanBox.add_child(sliderRow);

        this._fanTicksLabel = new St.Label({
            text: 'Quiet  →  Balanced  →  Performance  →  Full 100%',
            style_class: 'tm-fan-ticks',
        });
        fanBox.add_child(this._fanTicksLabel);
        root.add_child(fanBox);

        // Action Buttons Row
        const btnRow = new St.BoxLayout({style_class: 'tm-row', x_expand: true, homogeneous: true});

        const panelBtn = new St.Button({
            label: 'Control Panel',
            style_class: 'tm-btn',
            x_expand: true,
        });
        panelBtn.connect('clicked', () => {
            this.menu.close();
            this._launchApp(['--panel']);
        });

        const fullBtn = new St.Button({
            label: 'Full Task Manager',
            style_class: 'tm-btn-primary',
            x_expand: true,
        });
        fullBtn.connect('clicked', () => {
            this.menu.close();
            this._launchApp([]);
        });

        btnRow.add_child(panelBtn);
        btnRow.add_child(fullBtn);
        root.add_child(btnRow);

        containerItem.add_child(root);
        this.menu.addMenuItem(containerItem);
    }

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

    _setTransientStatus(text, resetAfterSecs = 5) {
        if (this._statusTimerId !== null) {
            GLib.Source.remove(this._statusTimerId);
            this._statusTimerId = null;
        }
        this._statusHeader.set_text(text);
        if (resetAfterSecs > 0) {
            this._statusTimerId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, resetAfterSecs, () => {
                this._statusTimerId = null;
                if (!this._destroyed)
                    this._statusHeader.set_text('Live');
                return GLib.SOURCE_REMOVE;
            });
        }
    }

    _applyFanLevel(level) {
        try {
            const bin = this._resolveAppBinary();
            this._setTransientStatus(`Applying ${formatStepLabel(level)}...`, 0);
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
                        this._setTransientStatus(stdout.trim() || `Fan: ${formatStepLabel(level)}`, 5);
                    } else {
                        const errLine = (stderr || '').trim().split('\n')[0] || 'Cancelled';
                        this._setTransientStatus(errLine, 5);
                    }
                } catch {
                    if (!this._destroyed)
                        this._setTransientStatus('Error', 5);
                }
                if (!this._destroyed)
                    this._refreshFanAndProfile();
            });
        } catch (e) {
            this._setTransientStatus('App not found', 5);
            logError(e, 'Failed to apply fan level');
        }
    }

    _updateFanStepLabel() {
        const step = this._fanSteps[this._selectedFanIdx] ?? 'balanced';
        this._fanLevelLabel.set_text(formatStepLabel(step));
        const col = step === 'full' ? '#e74c3c' : step === 'performance' ? '#f39c18' : '#00bc8c';
        this._fanLevelLabel.set_style(`color: ${col};`);
    }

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

    _refreshAll() {
        const nowMs = GLib.get_monotonic_time() / 1000.0;
        const dtSecs = this._prevSampleMs > 0 ? Math.max(0.2, (nowMs - this._prevSampleMs) / 1000.0) : 1.0;
        this._prevSampleMs = nowMs;

        const hwmon = this._readHwmonSummary();
        this._refreshCpu(hwmon.cpuTemp);
        this._refreshRam();
        this._refreshNvidiaAsync();
        this._refreshDrmGpu(dtSecs);
        this._refreshDisk(dtSecs, hwmon.storageTemp);
        this._refreshBattery();
        this._refreshFanAndProfile(hwmon);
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
            return;
        const first = stat.split('\n')[0];
        const parts = first.trim().split(/\s+/).slice(1).map(Number);
        if (parts.length < 4)
            return;

        const idle = parts[3] + (parts[4] || 0);
        const total = parts.reduce((a, b) => a + b, 0);

        let pct = 0;
        if (this._prevCpu) {
            const dTotal = Math.max(1, total - this._prevCpu.total);
            const dIdle = Math.max(0, idle - this._prevCpu.idle);
            pct = Math.max(0, Math.min(100, ((dTotal - dIdle) / dTotal) * 100));
        }
        this._prevCpu = {total, idle};

        const tempStr = cpuTemp !== null ? `${cpuTemp.toFixed(0)}°C` : 'Temp N/A';
        this._cpuTile.update(`${pct.toFixed(1)}%`, `Temp: ${tempStr}`, pct / 100, usageColorHex(pct));
    }

    _refreshRam() {
        const meminfo = readTextFile('/proc/meminfo');
        if (!meminfo)
            return;
        let totalKb = 0;
        let availKb = 0;
        for (const line of meminfo.split('\n')) {
            if (line.startsWith('MemTotal:'))
                totalKb = parseInt(line.replace(/\D+/g, ''), 10);
            else if (line.startsWith('MemAvailable:'))
                availKb = parseInt(line.replace(/\D+/g, ''), 10);
        }
        if (totalKb <= 0)
            return;
        const usedKb = Math.max(0, totalKb - availKb);
        const pct = (usedKb / totalKb) * 100;
        const usedGb = (usedKb / (1024 * 1024)).toFixed(1);
        const totalGb = (totalKb / (1024 * 1024)).toFixed(1);
        this._ramTile.update(
            `${pct.toFixed(1)}%`,
            `${usedGb} / ${totalGb} GB`,
            pct / 100,
            usageColorHex(pct)
        );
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
        if (!this._nvidiaAvailable) {
            this._gpu1Tile.box.visible = false;
            return;
        }
        if (this._nvidiaPending)
            return;
        this._nvidiaPending = true;
        try {
            const proc = Gio.Subprocess.new(
                [
                    'nvidia-smi',
                    '--query-gpu=utilization.gpu,temperature.gpu,memory.used,memory.total',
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
                        const [u, t, mu, mt] = line.split(',').map(s => parseFloat(s.trim()));
                        if (Number.isFinite(u)) {
                            this._gpu1Tile.box.visible = true;
                            const tempStr = Number.isFinite(t) ? `${t.toFixed(0)}°C` : 'N/A';
                            const vramStr = (Number.isFinite(mu) && Number.isFinite(mt))
                                ? `${Math.round(mu)}/${Math.round(mt)} MB`
                                : 'VRAM N/A';
                            this._gpu1Tile.update(
                                `${u.toFixed(0)}%`,
                                `${vramStr} · ${tempStr}`,
                                u / 100,
                                usageColorHex(u)
                            );
                            return;
                        }
                    }
                    this._gpu1Tile.update('N/A', 'GPU sleeping', 0, '#9b59b6');
                } catch {
                    if (!this._destroyed)
                        this._gpu1Tile.update('N/A', 'Unavailable', 0, '#9b59b6');
                }
            });
        } catch {
            this._nvidiaPending = false;
            this._nvidiaAvailable = false;
            this._gpu1Tile.box.visible = false;
        }
    }

    _refreshDrmGpu(dtSecs) {
        let found = false;
        for (const entry of listDir('/sys/class/drm')) {
            if (!/^card\d+$/.test(entry))
                continue;
            const base = `/sys/class/drm/${entry}`;
            const vendor = (readTextFile(`${base}/device/vendor`) || '').toLowerCase();
            if (vendor === '0x10de')
                continue; // NVIDIA handled by nvidia-smi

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

            this._gpu2Tile.box.visible = true;
            this._gpu2Tile.titleLabel.set_text(
                this._nvidiaAvailable ? `GPU 2 · ${vendorName}` : `GPU · ${vendorName}`
            );
            const valText = usage !== null ? `${usage.toFixed(0)}%` : (clock !== null ? `${clock} MHz` : 'N/A');
            const subText = (clock !== null && maxClock !== null)
                ? `${clock} / ${maxClock} MHz`
                : clock !== null ? `${clock} MHz` : 'Integrated GPU';
            const frac = usage !== null ? usage / 100 : (clock && maxClock ? clock / maxClock : 0);
            this._gpu2Tile.update(valText, subText, frac, usageColorHex(frac * 100));
            found = true;
            break;
        }
        if (!found) {
            if (this._nvidiaAvailable) {
                this._gpu2Tile.box.visible = false;
            } else {
                this._gpu2Tile.box.visible = true;
                this._gpu2Tile.titleLabel.set_text('GPU');
                this._gpu2Tile.update('N/A', 'No GPU detected', 0, '#7f8c8d');
            }
        }
    }

    _refreshDisk(dtSecs, storageTemp) {
        const raw = readTextFile('/proc/diskstats');
        if (!raw)
            return;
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
                io: parseInt(cols[12], 10),
            });
        }

        let readMbs = 0;
        let writeMbs = 0;
        let busyPct = 0;
        if (this._prevDisk) {
            let dr = 0;
            let dw = 0;
            for (const [dev, now] of curr.entries()) {
                const prev = this._prevDisk.get(dev);
                if (!prev)
                    continue;
                dr += Math.max(0, now.r - prev.r);
                dw += Math.max(0, now.w - prev.w);
                const b = Math.max(0, Math.min(100, (Math.max(0, now.io - prev.io) / (dtSecs * 1000)) * 100));
                if (b > busyPct)
                    busyPct = b;
            }
            readMbs = (dr * 512) / (1024 * 1024 * dtSecs);
            writeMbs = (dw * 512) / (1024 * 1024 * dtSecs);
        }
        this._prevDisk = curr;

        const tempStr = storageTemp !== null ? ` · ${storageTemp.toFixed(0)}°C` : '';
        this._diskTile.update(
            `${busyPct.toFixed(0)}% Busy`,
            `R:${readMbs.toFixed(1)} W:${writeMbs.toFixed(1)} MB/s${tempStr}`,
            busyPct / 100,
            usageColorHex(busyPct)
        );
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
            const pwrRaw = readTextFile(`${base}/power_now`);
            const pwrVal = pwrRaw !== null ? Math.abs(parseInt(pwrRaw, 10)) / 1e6 : 0;
            const pwrStr = pwrVal > 0.05 ? ` · ${pwrVal.toFixed(1)}W` : '';
            const col = cap <= 20 ? '#e74c3c' : '#00bc8c';
            this._batTile.update(`${cap}%`, `${status}${pwrStr}`, cap / 100, col);
            return;
        }
        this._batTile.update('AC', 'No battery', 0, '#95a5a6');
    }

    _refreshFanAndProfile(hwmon = null) {
        const info = hwmon || this._readHwmonSummary();
        if (info.fanRpm !== null)
            this._fanRpmLabel.set_text(`${info.fanRpm} RPM`);
        else
            this._fanRpmLabel.set_text('N/A');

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
        this._fanSteps = steps;
        this._fanTicksLabel.set_text(steps.map(formatStepLabel).join('  →  '));

        let hwIdx = 0;
        if (info.pwmEnable === 0)
            hwIdx = steps.length - 1;
        else if (currentProfile !== null)
            hwIdx = Math.max(0, steps.indexOf(currentProfile));

        if (!this._sliderDragging && hwIdx !== this._hwFanIdx) {
            this._hwFanIdx = hwIdx;
            this._selectedFanIdx = hwIdx;
            const maxIdx = Math.max(1, steps.length - 1);
            this._fanSlider.value = hwIdx / maxIdx;
        } else if (!this._sliderDragging && this._selectedFanIdx === this._hwFanIdx) {
            const maxIdx = Math.max(1, steps.length - 1);
            this._fanSlider.value = hwIdx / maxIdx;
        }
        this._hwFanIdx = hwIdx;
        this._updateFanStepLabel();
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
