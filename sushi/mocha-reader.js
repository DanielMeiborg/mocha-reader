// Mocha Reader preview for GNOME Files (Sushi, press space on a PDF).
// The reflowing is done by the mocha-reader binary (`mocha-reader --emit file.pdf`); this file only
// shows what it streams. Installed to ~/.local/share/sushi/plugins-1/.

import Adw from 'gi://Adw';
import Gdk from 'gi://Gdk';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';
import Pango from 'gi://Pango';

import {Renderer} from 'resource:///org/gnome/NautilusPreviewer/plugin-api-1.js';

Gio._promisify(Gio.DataInputStream.prototype, 'read_line_async', 'read_line_finish');
Gio._promisify(Gio.OutputStream.prototype, 'write_all_async', 'write_all_finish');

const BIN = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'mocha-reader']);
const FONTS = [
    '"Atkinson Hyperlegible Next", "Atkinson Hyperlegible", sans-serif',
    '"Adwaita Sans", "Inter", sans-serif',
    '"Source Sans 3", sans-serif',
    '"Lexend", sans-serif',
    '"Literata", Georgia, serif',
];

const readSettings = () => {
    try {
        const path = GLib.build_filenamev([GLib.get_user_config_dir(), 'mocha-reader', 'settings.json']);
        const [, bytes] = GLib.file_get_contents(path);
        return JSON.parse(new TextDecoder().decode(bytes));
    } catch {
        return {};
    }
};

let cssInstalled = false;
const installCss = (font, size) => {
    if (cssInstalled)
        return;
    cssInstalled = true;
    const css = new Gtk.CssProvider();
    css.load_from_string(`
        textview.ctp-preview, textview.ctp-preview > text { background-color: #1e1e2e; color: #cdd6f4; }
        .ctp-toc, .ctp-toc row { background-color: #181825; color: #cdd6f4; }
        .ctp-toc row:hover { background-color: #313244; }
        .ctp-toc row:selected { background-color: #45475a; color: #cdd6f4; }
        .ctp-toc label.l0 { font-weight: 650; font-size: 1.12em; color: #b4befe; }
        .ctp-toc label.l1 { font-size: 1.04em; }
        .ctp-toc label.l2 { font-size: 0.98em; color: #bac2de; }
        .ctp-handle { background: transparent; }
        .ctp-handle:hover { background-color: #45475a; }
        .ctp-bar { background-color: #181825; color: #cdd6f4; }
        .ctp-side { background-color: #181825; }
        textview.ctp-preview > text > selection { background-color: #45475a; color: #cdd6f4; }
        textview.ctp-preview { font-family: ${font}; font-size: ${size}px; }
        scrolledwindow.ctp-preview { background-color: #1e1e2e; }
    `);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
};

export const Klass = class MochaPdfRenderer extends Adw.Bin {
    static {
        GObject.registerClass({GTypeName: 'MochaPdfRenderer', Implements: [Renderer]}, this);
    }

    constructor(file, fileInfo, constructProperties = {}) {
        super(constructProperties);
        this._file = file;
        this._figs = [];
        this._heads = [];
        this._pages = 0;
        this._queued = false;

        const settings = readSettings();
        // Space opens the reader straight away (set "direct": false in settings.json to get this
        // preview instead).
        if (settings.direct ?? true) {
            this._toolbar = new Gtk.Box({visible: false});
            this.child = new Gtk.Box();
            try {
                Gio.Subprocess.new([BIN, file.get_path()], Gio.SubprocessFlags.NONE);
            } catch (e) {
                console.error(`mocha-reader preview: ${e}`);
            }
            // Never mark ready: that is what makes the previewer show its window. Instead dismiss the
            // (still hidden) window at once; closing it also cancels the previewer's 200 ms present timer.
            GLib.idle_add(GLib.PRIORITY_HIGH, () => {
                const app = Gio.Application.get_default();
                const win = app?.get_windows?.()[0];
                if (win)
                    win.emit('close-request');
                return GLib.SOURCE_REMOVE;
            });
            return;
        }
        const size = Math.max(12, Math.min(32, (settings.size ?? 19) - 2));
        this._size = size;
        installCss(FONTS[settings.font ?? 0] ?? FONTS[0], size);

        this._buffer = new Gtk.TextBuffer();
        this._makeTags(size);
        this._view = new Gtk.TextView({
            buffer: this._buffer, editable: false, cursor_visible: false,
            wrap_mode: Gtk.WrapMode.WORD_CHAR,
            top_margin: 28, bottom_margin: 120, left_margin: 32, right_margin: 32,
        });
        this._view.add_css_class('ctp-preview');
        this._scroller = new Gtk.ScrolledWindow({child: this._view, hscrollbar_policy: Gtk.PolicyType.NEVER});
        this._scroller.add_css_class('ctp-preview');
        this._toc = new Gtk.ListBox({selection_mode: Gtk.SelectionMode.SINGLE});
        this._toc.add_css_class('ctp-toc');
        this._toc.add_css_class('navigation-sidebar');
        this._toc.connect('row-activated', (_l, row) => this._goTo(row._page));
        this._tocRows = [];
        const tocScroll = new Gtk.ScrolledWindow({child: this._toc, hscrollbar_policy: Gtk.PolicyType.NEVER, vexpand: true});
        // Bookmarks sit above the contents.
        this._marks = new Gtk.ListBox({selection_mode: Gtk.SelectionMode.NONE});
        this._marks.add_css_class('ctp-toc');
        this._marks.add_css_class('navigation-sidebar');
        this._marks.set_placeholder(new Gtk.Label({label: 'No bookmarks yet (Ctrl+D)', xalign: 0, margin_start: 12, margin_bottom: 6, css_classes: ['dim-label']}));
        this._marks.connect('row-activated', (_l, row) => this._goTo(row._page));
        const marksAdd = new Gtk.Button({icon_name: 'list-add-symbolic', tooltip_text: 'Bookmark this page (Ctrl+D)', css_classes: ['flat', 'circular']});
        marksAdd.connect('clicked', () => this._toggleMark());
        const marksHead = new Gtk.Box({margin_start: 12, margin_end: 4});
        marksHead.append(new Gtk.Label({label: 'Bookmarks', xalign: 0, hexpand: true, css_classes: ['heading']}));
        marksHead.append(marksAdd);
        const inner = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL});
        inner.add_css_class('ctp-side');
        inner.append(marksHead);
        inner.append(this._marks);
        inner.append(new Gtk.Label({label: 'Contents', xalign: 0, margin_start: 12, margin_top: 8, margin_bottom: 2, css_classes: ['heading']}));
        inner.append(tocScroll);
        // The sidebar lies over the text (which isn't affected by it); a scrolled window pins its
        // width, and a handle on its edge makes it wider or narrower.
        const outer = new Gtk.ScrolledWindow({
            child: inner, hscrollbar_policy: Gtk.PolicyType.NEVER, vscrollbar_policy: Gtk.PolicyType.NEVER,
            propagate_natural_width: false, min_content_width: 300,
        });
        outer.set_size_request(300, -1);
        const handle = new Gtk.Box({width_request: 8, cursor: Gdk.Cursor.new_from_name('col-resize', null)});
        handle.add_css_class('ctp-handle');
        const side = new Gtk.Box({halign: Gtk.Align.START, hexpand: false, visible: false});
        side.append(outer);
        side.append(handle);
        this._side = side;
        let dragging = false;
        // (a drag gesture, not a click: a click gives up as soon as the pointer moves away)
        const press = new Gtk.GestureDrag();
        press.connect('drag-begin', () => { dragging = true; });
        press.connect('drag-end', () => { dragging = false; });
        handle.add_controller(press);
        const motion = new Gtk.EventControllerMotion({propagation_phase: Gtk.PropagationPhase.CAPTURE});
        motion.connect('motion', (_c, x) => {
            if (dragging) {
                const w = Math.max(180, Math.min(640, Math.round(x) - 4));
                outer.min_content_width = w;
                outer.set_size_request(w, -1);
            }
        });
        this._split = new Gtk.Overlay({vexpand: true, child: this._scroller});
        this._split.add_overlay(side);
        this._split.add_controller(motion);
        this._scroller.vadjustment.connect('value-changed', () => this._onScroll());
        // Keep lines at a readable length (also when the window changes size, e.g. full
        // screen); not during allocation, that breaks the layout pass.
        this._lastWidth = 0;
        this._scroller.add_tick_callback(() => {
            // (once the width has settled: laying the text out again takes a while)
            const w = this._scroller.get_width();
            const now = GLib.get_monotonic_time();
            if (w !== this._lastWidth) {
                this._lastWidth = w;
                this._settleAt = this._marginKey === undefined ? now : now + 150000;
            } else if (this._settleAt && now >= this._settleAt) {
                this._settleAt = 0;
                this._updateMargins();
            }
            return GLib.SOURCE_CONTINUE;
        });

        this._pageLabel = new Gtk.Label({css_classes: ['numeric']});
        this._tocBtn = new Gtk.ToggleButton({
            icon_name: 'sidebar-show-symbolic', tooltip_text: 'Contents and bookmarks (F9)', css_classes: ['circular', 'flat'],
        });
        this._tocBtn.connect('toggled', b => {
            this._side.visible = b.active;
            GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                this._updateMargins();
                return GLib.SOURCE_REMOVE;
            });
        });
        const open = new Gtk.Button({
            child: new Adw.ButtonContent({icon_name: 'tab-new-symbolic', label: 'Open in Reader'}),
            tooltip_text: 'Open this PDF in Mocha Reader, with tabs (Ctrl+O)', css_classes: ['flat'],
        });
        open.connect('clicked', () => this._openInReader());
        // The controls are a bar at the top of the preview.
        const bar = new Gtk.Box({spacing: 8, margin_start: 8, margin_end: 8, margin_top: 6, margin_bottom: 6});
        bar.add_css_class('ctp-bar');
        this._pageLabel.hexpand = true;
        this._pageLabel.xalign = 0.5;
        bar.append(this._tocBtn);
        bar.append(this._pageLabel);
        bar.append(open);
        const column = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL});
        column.append(bar);
        column.append(new Gtk.Separator());
        column.append(this._split);
        this.child = column;
        this._toolbar = new Gtk.Box({visible: false});

        // Keyboard: F9 contents, Ctrl+D bookmark this page, Ctrl+O open in the reader.
        const keys = new Gtk.ShortcutController({scope: Gtk.ShortcutScope.GLOBAL});
        const bind = (accel, fn) => keys.add_shortcut(new Gtk.Shortcut({
            trigger: Gtk.ShortcutTrigger.parse_string(accel),
            action: Gtk.CallbackAction.new(() => { fn(); return true; }),
        }));
        bind('F9', () => { if (this._tocBtn.sensitive) this._tocBtn.active = !this._tocBtn.active; });
        bind('<Control>d', () => this._toggleMark());
        bind('<Control>o', () => this._openInReader());
        this.add_controller(keys);

        this._refreshMarks();
        this._start().catch(e => this.markFailed(e instanceof GLib.Error ? e : new GLib.Error(Gio.IOErrorEnum, Gio.IOErrorEnum.FAILED, String(e))));
        this.markInitialized();
    }

    get toolbar() {
        return this._toolbar;
    }

    stop() {
        this._proc?.force_exit();
        this._proc = null;
    }

    _makeTags(size) {
        const px = em => Math.round(em * size);
        const tags = {
            p: {line_height: 1.6, pixels_below_lines: px(0.85)},
            quote: {line_height: 1.6, pixels_below_lines: px(0.85)},
            h1: {scale: 1.6, weight: 650, foreground: '#cba6f7', pixels_above_lines: px(1.4), pixels_below_lines: px(0.5)},
            h2: {scale: 1.3, weight: 650, foreground: '#b4befe', pixels_above_lines: px(1.2), pixels_below_lines: px(0.45)},
            h3: {scale: 1.1, weight: 650, foreground: '#b4befe', pixels_above_lines: px(1.0), pixels_below_lines: px(0.4)},
            cap: {scale: 0.88, foreground: '#a6adc8', line_height: 1.5, pixels_below_lines: px(1.2)},
            fn: {scale: 0.85, foreground: '#9399b2', line_height: 1.5, pixels_below_lines: px(0.5)},
            pg: {scale: 0.72, family: 'JetBrains Mono', foreground: '#6c7086', pixels_above_lines: px(1.4), pixels_below_lines: px(0.8)},
            fig: {justification: Gtk.Justification.CENTER, pixels_above_lines: px(0.7), pixels_below_lines: px(0.5)},
            ex: {line_height: 1.5, pixels_below_lines: px(0.45)},
            exnum: {foreground: '#9399b2'},
            code: {family: 'JetBrains Mono', scale: 0.84, line_height: 1.35, paragraph_background: '#181825', wrap_mode: Gtk.WrapMode.CHAR},
            gap: {scale: 0.45},
            toc0: {line_height: 1.35, pixels_below_lines: px(0.18)},
            toc1: {line_height: 1.35, pixels_below_lines: px(0.18)},
            toc2: {line_height: 1.35, pixels_below_lines: px(0.18)},
            toc3: {line_height: 1.35, pixels_below_lines: px(0.18)},
            tocb: {weight: 650, foreground: '#b4befe', pixels_above_lines: px(0.55)},
            tocnum: {foreground: '#7f849c'},
        };
        for (const [name, props] of Object.entries(tags))
            this._buffer.tag_table.add(new Gtk.TextTag({name, ...props}));
    }

    // Tag margins replace the view's, so they're kept relative to it.
    _updateMargins() {
        const width = this._scroller.get_width();
        if (width <= 0)
            return;
        const em = e => Math.round(e * this._size);
        // The sidebar lies over the text, so it is simply centred.
        const m = Math.max(24, Math.round((width - this._size * 34) / 2));
        const right = m;
        const key = `${m}/${right}/${width}`;
        if (key === this._marginKey)
            return;
        this._marginKey = key;
        if (this._view.left_margin !== m || this._view.right_margin !== right) {
            this._view.left_margin = m;
            this._view.right_margin = right;
        }
        const tag = name => this._buffer.tag_table.lookup(name);
        tag('quote').left_margin = m + em(1.8);
        tag('ex').left_margin = m + em(2.6);
        tag('ex').indent = -em(2.6);
        tag('code').left_margin = m + em(0.9);
        tag('code').right_margin = m + em(0.4);
        const col = Math.max(200, width - m - right);
        for (let d = 0; d < 4; d++) {
            const t = tag(`toc${d}`);
            t.left_margin = m + em(1.3 * d);
            const tabs = Pango.TabArray.new(1, true);
            tabs.set_tab(0, Pango.TabAlign.RIGHT, col - 2 - em(1.3 * d));
            t.tabs = tabs;
        }
    }

    _contentWidth() {
        const w = this._scroller.get_width() - 48;
        return w > 100 ? Math.min(w, this._size * 34) : this._size * 34;
    }

    async _start() {
        const path = this._file.get_path();
        if (!path)
            throw new GLib.Error(Gio.IOErrorEnum, Gio.IOErrorEnum.NOT_SUPPORTED, 'Only local files can be previewed');
        this._proc = Gio.Subprocess.new([BIN, '--emit', path],
            Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDIN_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        this._stdin = this._proc.get_stdin_pipe();
        const stream = new Gio.DataInputStream({base_stream: this._proc.get_stdout_pipe(), close_base_stream: true});
        const decoder = new TextDecoder();
        for (;;) {
            const [line] = await stream.read_line_async(GLib.PRIORITY_DEFAULT, this.cancellable);
            if (line === null)
                break;
            this._handle(JSON.parse(decoder.decode(line)));
        }
    }

    _handle(msg) {
        switch (msg.t) {
        case 'meta':
            this._pages = msg.pages;
            break;
        case 'outline':
            this._buildToc(msg.items);
            break;
        case 'page':
            this._insertPage(msg);
            if (msg.n === 1 || !this._ready) {
                this._ready = true;
                this._updatePageLabel(1);
                this.markReady();
            }
            break;
        case 'fig':
            this._setFigure(msg);
            break;
        case 'error':
            throw new GLib.Error(Gio.IOErrorEnum, Gio.IOErrorEnum.FAILED, msg.message);
        }
    }

    _insertPage(msg) {
        const buf = this._buffer;
        const end = () => buf.get_end_iter();
        const tag = name => buf.tag_table.lookup(name);
        this._heads.push(buf.create_mark(null, end(), true));
        const headAt = end().get_offset();
        buf.insert(end(), `p. ${msg.n}\n`, -1);
        buf.apply_tag(tag('pg'), buf.get_iter_at_offset(headAt), end());
        const body = msg.body > 3 ? msg.body : 10;
        const insert = (text, ...names) => {
            const at = end().get_offset();
            buf.insert(end(), text, -1);
            for (const n of names)
                buf.apply_tag(tag(n), buf.get_iter_at_offset(at), end());
        };
        const markup = (m, ...names) => {
            // Bold and italic stand out: heavier, and tinted.
            m = m.replace(/<b>/g, '<span weight="800" foreground="#f5e0dc">').replace(/<i>/g, '<span style="italic" foreground="#f5c2e7">')
                .replace(/<\/[bi]>/g, '</span>');
            const at = end().get_offset();
            buf.insert_markup(end(), m, -1);
            for (const n of names)
                buf.apply_tag(tag(n), buf.get_iter_at_offset(at), end());
        };
        for (const b of msg.b) {
            const from = end().get_offset();
            if (b.k === 'fig') {
                const anchor = buf.create_child_anchor(end());
                const pic = new Gtk.Picture({can_shrink: true, content_fit: Gtk.ContentFit.CONTAIN});
                const w = Math.max(10, b.x1 - b.x0);
                const s = Math.min(this._figScale(body), this._contentWidth() / w);
                pic.set_size_request(Math.round(w * s * 0.85), Math.round((b.top - b.bot + 4) * s));
                this._view.add_child_at_anchor(pic, anchor);
                buf.insert(end(), '\n', -1);
                buf.apply_tag(tag('fig'), buf.get_iter_at_offset(from), end());
                this._figs.push({anchor, pic, page: msg.n, b, body, state: 0});
            } else if (b.k === 'code') {
                insert('\n', 'gap');
                markup(`${b.m.replace(/^\n+|\n+$/g, '')}\n`, 'code');
                insert('\n', 'gap');
            } else if (b.k.startsWith('toc')) {
                const names = b.bold ? [b.k, 'tocb'] : [b.k];
                markup(b.m.trim(), ...names);
                if (b.num) {
                    insert('\t', ...names);
                    insert(b.num, ...names, 'tocnum');
                }
                insert('\n', ...names);
            } else {
                let m = b.m.trim();
                if (b.k === 'ex') {
                    const num = m.match(/^\(\d[\d.]*[a-z]?\)\s*/);
                    if (num) {
                        insert(num[0].trim(), 'exnum');
                        insert('\t');
                        m = m.slice(num[0].length);
                    }
                }
                markup(m);
                buf.insert(end(), '\n', -1);
                buf.apply_tag(tag(b.k), buf.get_iter_at_offset(from), end());
            }
        }
        this._queueFigs();
    }

    _figScale(body) {
        return Math.max(0.6, Math.min(2.6, this._size / body));
    }

    _onScroll() {
        const adj = this._scroller.vadjustment;
        const [iter] = this._view.get_line_at_y(adj.value + adj.page_size * 0.3);
        const off = iter.get_offset();
        let lo = 0, hi = this._heads.length;
        while (lo + 1 < hi) {
            const mid = (lo + hi) >> 1;
            if (this._buffer.get_iter_at_mark(this._heads[mid]).get_offset() <= off)
                lo = mid;
            else
                hi = mid;
        }
        this._updatePageLabel(lo + 1);
        this._queueFigs();
    }

    _buildToc(items) {
        if (!items.length)
            return;
        for (const it of items) {
            const label = new Gtk.Label({
                label: it.title, xalign: 0, ellipsize: Pango.EllipsizeMode.END, tooltip_text: it.title,
                margin_start: 12 * it.level + 6, margin_top: 3, margin_bottom: 3,
            });
            label.add_css_class(`l${Math.min(it.level, 2)}`);
            const row = new Gtk.ListBoxRow({child: label});
            row._page = it.page;
            this._toc.append(row);
            this._tocRows.push(row);
        }
        // Open by default (unless the window is too narrow for it).
        if (this._scroller.get_width() === 0 || this._scroller.get_width() >= 760)
            this._tocBtn.active = true;
    }

    _followToc(n) {
        let cur = -1;
        this._tocRows.forEach((r, i) => {
            if (r._page <= n)
                cur = i;
        });
        if (cur >= 0 && this._toc.get_selected_row() !== this._tocRows[cur])
            this._toc.select_row(this._tocRows[cur]);
    }

    // Scroll so page `n` starts at the top; heights are estimates until the text has been laid out,
    // so it is aimed at again a few times.
    _goTo(n) {
        const mark = this._heads[Math.min(n, this._heads.length) - 1];
        if (!mark)
            return;
        let tries = 0;
        const aim = () => {
            const rect = this._view.get_iter_location(this._buffer.get_iter_at_mark(mark));
            this._scroller.vadjustment.value = Math.max(0, rect.y - 12);
            return ++tries < 4 ? GLib.SOURCE_CONTINUE : GLib.SOURCE_REMOVE;
        };
        aim();
        GLib.timeout_add(GLib.PRIORITY_DEFAULT, 120, aim);
        if (this._scroller.get_width() < 560)
            this._tocBtn.active = false;
    }

    // ---- bookmarks (shared with the reader: ~/.config/mocha-reader/bookmarks.json) ----
    _marksFile() {
        return GLib.build_filenamev([GLib.get_user_config_dir(), 'mocha-reader', 'bookmarks.json']);
    }

    _loadMarks() {
        try {
            const [, bytes] = GLib.file_get_contents(this._marksFile());
            return JSON.parse(new TextDecoder().decode(bytes));
        } catch {
            return {};
        }
    }

    _saveMarks(all) {
        const path = this._marksFile();
        GLib.mkdir_with_parents(GLib.path_get_dirname(path), 0o755);
        GLib.file_set_contents(path, JSON.stringify(all, null, 2));
    }

    _sectionAt(n) {
        let cur = null;
        for (const r of this._tocRows) {
            if (r._page <= n)
                cur = r;
        }
        return cur ? cur.get_child().label : '';
    }

    _toggleMark() {
        const key = this._file.get_path();
        const all = this._loadMarks();
        const marks = all[key] ?? [];
        const cur = this._page ?? 1;
        const list = (marks.some(m => m.page === cur) ? marks.filter(m => m.page !== cur) : [...marks, {page: cur, label: this._sectionAt(cur)}])
            .sort((a, b) => a.page - b.page);
        if (list.length)
            all[key] = list;
        else
            delete all[key];
        this._saveMarks(all);
        this._refreshMarks();
    }

    _refreshMarks() {
        let row;
        while ((row = this._marks.get_row_at_index(0)))
            this._marks.remove(row);
        for (const m of this._loadMarks()[this._file.get_path()] ?? []) {
            const line = new Gtk.Box({spacing: 2});
            const text = m.label ? `${m.label} · p. ${m.page}` : `Page ${m.page}`;
            line.append(new Gtk.Label({label: text, xalign: 0, hexpand: true, ellipsize: Pango.EllipsizeMode.END, tooltip_text: text, css_classes: ['l1']}));
            const del = new Gtk.Button({icon_name: 'window-close-symbolic', css_classes: ['flat', 'circular'], tooltip_text: 'Remove bookmark', valign: Gtk.Align.CENTER});
            del.connect('clicked', () => {
                const all = this._loadMarks();
                const key = this._file.get_path();
                const list = (all[key] ?? []).filter(b => b.page !== m.page);
                if (list.length)
                    all[key] = list;
                else
                    delete all[key];
                this._saveMarks(all);
                this._refreshMarks();
            });
            line.append(del);
            const r = new Gtk.ListBoxRow({child: line});
            r._page = m.page;
            this._marks.append(r);
        }
    }

    _updatePageLabel(n) {
        this._page = n;
        this._followToc(n);
        this._pageLabel.label = this._pages ? `${n} of ${this._pages}` : '';
    }

    _queueFigs() {
        if (this._queued)
            return;
        this._queued = true;
        GLib.timeout_add(GLib.PRIORITY_DEFAULT, 80, () => {
            this._queued = false;
            this._requestFigs();
            return GLib.SOURCE_REMOVE;
        });
    }

    // Ask for the figures near the screen (they're in document order).
    _requestFigs() {
        if (!this._proc)
            return;
        const adj = this._scroller.vadjustment;
        const lo = adj.value - adj.page_size, hi = adj.value + 2 * adj.page_size;
        const dev = Math.max(1, this.get_scale_factor());
        let cmds = '';
        for (const [id, f] of this._figs.entries()) {
            const rect = this._view.get_iter_location(this._buffer.get_iter_at_child_anchor(f.anchor));
            if (rect.y > hi)
                break;
            if (f.state === 0 && rect.y + rect.height >= lo) {
                f.state = 1;
                const {top, bot, x0, x1} = f.b;
                cmds += `fig ${id} ${f.page} ${top} ${bot} ${x0} ${x1} ${this._figScale(f.body)} ${Math.round(this._contentWidth())} ${dev}\n`;
            }
        }
        if (cmds)
            this._stdin.write_all_async(new TextEncoder().encode(cmds), GLib.PRIORITY_DEFAULT, null).catch(() => {});
    }

    _setFigure(msg) {
        const f = this._figs[Number(msg.id)];
        if (!f)
            return;
        if (!msg.path) {
            f.pic.visible = false;
            return;
        }
        try {
            const [, data] = GLib.file_get_contents(msg.path);
            Gio.File.new_for_path(msg.path).delete(null);
            const dev = Math.max(1, this.get_scale_factor());
            const tex = Gdk.MemoryTexture.new(msg.w, msg.h, Gdk.MemoryFormat.B8G8R8A8_PREMULTIPLIED, new GLib.Bytes(data), msg.stride);
            f.pic.set_size_request(Math.round(msg.w / dev), Math.round(msg.h / dev));
            f.pic.paintable = tex;
            f.state = 2;
        } catch (e) {
            console.error(`mocha-reader preview: ${e}`);
        }
    }

    _openInReader() {
        try {
            Gio.Subprocess.new([BIN, this._file.get_path()], Gio.SubprocessFlags.NONE);
            // The reader takes over: close the preview.
            this.get_root()?.close();
        } catch (e) {
            console.error(`mocha-reader preview: ${e}`);
        }
    }
};

export const contentTypes = ['application/pdf'];
