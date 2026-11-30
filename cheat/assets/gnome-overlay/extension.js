import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const OVERLAY_ID = 'org.deadlocked.Overlay';
const INTERFACE = `<node>
  <interface name="org.deadlocked.Overlay">
    <method name="GetVersion"><arg type="u" direction="out"/></method>
  </interface>
</node>`;

export default class DeadlockedOverlay extends Extension {
    enable() {
        this._signals = [];
        this._windows = new Map();
        this._syncLater = 0;
        this._lastFocus = global.display.focus_window;
        this._connect(global.display, 'window-created', (_display, window) => this._watch(window));
        this._connect(global.display, 'restacked', () => this._queueSync());
        this._connect(global.display, 'notify::focus-window', () => {
            const focus = global.display.focus_window;
            if (focus && focus.get_wm_class() !== OVERLAY_ID)
                this._lastFocus = focus;
            this._queueSync();
        });
        this._connect(Main.layoutManager, 'monitors-changed', () => this._queueSync());
        this._connect(Main.overview, 'showing', () => this._queueSync());
        this._connect(Main.overview, 'hidden', () => this._queueSync());
        this._connect(global.workspace_manager, 'active-workspace-changed', () => this._queueSync());
        this._connect(Main.sessionMode, 'updated', () => this._queueSync());
        for (const actor of global.get_window_actors())
            this._watch(actor.meta_window);
        this._dbus = Gio.DBusExportedObject.wrapJSObject(INTERFACE, this);
        this._dbus.export(Gio.DBus.session, '/org/deadlocked/Overlay');
    }

    GetVersion() {
        return 1;
    }

    _connect(object, signal, callback) {
        this._signals.push([object, object.connect(signal, callback)]);
    }

    _watch(window) {
        if (this._windows.has(window))
            return;
        const entry = {signals: [], overlay: false};
        this._windows.set(window, entry);
        for (const signal of ['notify::wm-class', 'notify::title', 'position-changed',
            'size-changed', 'notify::minimized', 'notify::fullscreen', 'workspace-changed']) {
            entry.signals.push(window.connect(signal, () => this._queueSync()));
        }
        entry.signals.push(window.connect('unmanaged', () => {
            for (const id of entry.signals)
                window.disconnect(id);
            this._windows.delete(window);
            if (this._lastFocus === window)
                this._lastFocus = null;
            this._queueSync();
        }));
        this._queueSync();
    }

    _queueSync() {
        if (this._syncLater)
            return;
        this._syncLater = global.compositor.get_laters().add(Meta.LaterType.BEFORE_REDRAW, () => {
            this._syncLater = 0;
            this._sync();
            return false;
        });
    }

    _isGame(window) {
        const app = (window.get_wm_class() ?? '').toLowerCase();
        return app === 'cs2' || app === 'steam_app_730';
    }

    _sync() {
        const windows = [...this._windows.keys()];
        const focus = global.display.focus_window;
        const game = windows.find(window => this._isGame(window) && window === focus)
            ?? windows.find(window => this._isGame(window) && window.showing_on_its_workspace());
        const gameActor = game?.get_compositor_private();
        const visible = gameActor && !game.minimized && game.showing_on_its_workspace()
            && (focus === game || focus?.get_wm_class() === OVERLAY_ID)
            && !Main.overview.visible && !Main.sessionMode.isLocked;

        if (focus?.get_wm_class() === OVERLAY_ID && this._lastFocus)
            this._lastFocus.activate(global.get_current_time());

        for (const [window, entry] of this._windows) {
            if (window.get_wm_class() !== OVERLAY_ID)
                continue;
            const actor = window.get_compositor_private();
            if (!actor)
                continue;
            if (!entry.overlay) {
                entry.overlay = true;
                entry.originalType = window.get_window_type();
                entry.originalAbove = window.is_above();
                entry.originalFullscreen = window.is_fullscreen();
                window.set_type(Meta.WindowType.DOCK);
                window.hide_from_window_list();
                window.make_above();
            }
            actor.visible = Boolean(visible);
            if (!visible)
                continue;
            if (game.is_fullscreen() && window.get_monitor() !== game.get_monitor())
                window.move_to_monitor(game.get_monitor());
            if (window.is_fullscreen() !== game.is_fullscreen()) {
                if (game.is_fullscreen())
                    window.make_fullscreen();
                else
                    window.unmake_fullscreen();
            }
            const rect = game.get_client_content_rect();
            const current = window.get_frame_rect();
            if (current.x !== rect.x || current.y !== rect.y
                || current.width !== rect.width || current.height !== rect.height) {
                window.move_resize_frame(false, rect.x, rect.y, rect.width, rect.height);
            }
            if (window.get_workspace() !== game.get_workspace())
                window.change_workspace(game.get_workspace());
            const parent = actor.get_parent();
            if (parent && gameActor.get_parent() === parent) {
                const children = parent.get_children();
                if (children.indexOf(actor) !== children.indexOf(gameActor) + 1)
                    parent.set_child_above_sibling(actor, gameActor);
            }
            if (focus === window)
                game.activate(global.get_current_time());
        }
    }

    disable() {
        if (this._syncLater) {
            global.compositor.get_laters().remove(this._syncLater);
            this._syncLater = 0;
        }
        for (const [object, id] of this._signals)
            object.disconnect(id);
        this._signals = [];
        for (const [window, entry] of this._windows) {
            for (const id of entry.signals)
                window.disconnect(id);
            if (entry.overlay) {
                if (!entry.originalFullscreen)
                    window.unmake_fullscreen();
                window.set_type(entry.originalType);
                window.show_in_window_list();
                if (!entry.originalAbove)
                    window.unmake_above();
                const actor = window.get_compositor_private();
                if (actor)
                    actor.show();
            }
        }
        this._windows.clear();
        this._lastFocus = null;
        this._dbus.unexport();
        this._dbus = null;
    }
}
