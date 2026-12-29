// GNOME keeps the list of open windows to itself. Swoop needs it to switch to a
// window by name, and to ask you before Enter sends a message in a chat app.
// This answers those questions for Swoop, and refuses every other program.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import { Extension } from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const NAME = 'io.github.swoop.Windows', PATH = '/io/github/swoop/Windows';
const INTERFACE = `<node><interface name="${NAME}">
  <method name="List"><arg type="s" direction="out"/></method>
  <method name="Focus"><arg type="t" direction="in"/><arg type="b" direction="out"/></method>
</interface></node>`;

export default class SwoopExtension extends Extension {
  enable() {
    this._known = new Map();
    this._object = Gio.DBusExportedObject.wrapJSObject(INTERFACE, this);
    this._object.export(Gio.DBus.session, PATH);
    this._name = Gio.bus_own_name_on_connection(Gio.DBus.session, NAME, Gio.BusNameOwnerFlags.NONE, null, null);
  }

  disable() {
    Gio.bus_unown_name(this._name);
    this._object.unexport();
    this._object = this._known = null;
  }

  // Swoop is the installed program: called swoop or swoopd, and owned by root.
  async _isSwoop(sender) {
    if (!this._known.has(sender)) {
      const reply = await new Promise((done, failed) => Gio.DBus.session.call(
        'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', 'GetConnectionUnixProcessID',
        new GLib.Variant('(s)', [sender]), null, Gio.DBusCallFlags.NONE, 1000, null,
        (bus, result) => { try { done(bus.call_finish(result)); } catch (e) { failed(e); } }));
      const program = GLib.file_read_link(`/proc/${reply.deepUnpack()[0]}/exe`);
      const info = Gio.File.new_for_path(program).query_info('unix::uid', Gio.FileQueryInfoFlags.NONE, null);
      this._known?.set(sender, /\/swoopd?$/.test(program) && info.get_attribute_uint32('unix::uid') === 0);
    }
    return this._known?.get(sender);
  }

  async _answer(invocation, signature, value) {
    try {
      if (!await this._isSwoop(invocation.get_sender())) throw new Error('only Swoop may ask');
      invocation.return_value(new GLib.Variant(signature, [value()]));
    } catch (e) {
      invocation.return_dbus_error(`${NAME}.Refused`, e.message);
    }
  }

  _windows() {
    return global.get_window_actors().map(a => a.meta_window).filter(w => !w.is_override_redirect() && !w.is_skip_taskbar());
  }

  ListAsync(_, invocation) {
    return this._answer(invocation, '(s)', () => {
      const here = global.workspace_manager.get_active_workspace(), [x, y] = global.get_pointer();
      const windows = this._windows().reverse().map(w => ({
        id: String(w.get_id()),
        title: w.get_title() ?? '',
        app: w.get_sandboxed_app_id() || w.get_wm_class() || '',
        focused: w.has_focus() && !Main.overview.visible,
        visible: w.located_on_workspace(here) && w.showing_on_its_workspace(),
      }));
      return JSON.stringify({ windows, pointer: [x, y] });
    });
  }

  FocusAsync([id], invocation) {
    return this._answer(invocation, '(b)', () => {
      const w = this._windows().find(w => w.get_id() === Number(id));
      if (w) {
        Main.overview.hide();
        w.activate(global.get_current_time());
      }
      return !!w;
    });
  }
}
