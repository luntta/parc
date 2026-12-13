const { sweepVaults, inboxSweeper } = require('./inbox-report.cjs');
const { app, BrowserWindow, ipcMain, session, systemPreferences, dialog, nativeTheme, clipboard, globalShortcut, net, shell, safeStorage, protocol, screen } = require('electron');
const path = require('node:path');
const os = require('node:os');
const fs = require('node:fs/promises');
const { readFileSync } = require('node:fs');
const { pathToFileURL, fileURLToPath } = require('node:url');
const { randomUUID, randomBytes } = require('node:crypto');
const { archive, binary, defaultWhisper, speechConfig } = require('./backend.cjs');
const { outputFragment, documentPrinter } = require('./fragment-output.cjs');
const { draftStore } = require('./drafts.cjs');
const { warmSpeech } = require('./warm-speech.cjs');
const agent = require('./agent.cjs');
const copilot = require('./copilot.cjs');
const models = require('./models.cjs');
const { LANGUAGES } = require('./languages.cjs');
const { cleanSettings, DEFAULTS } = require('./settings.cjs');
const { omarchyTheme } = require('./omarchy.cjs');
const { writeJson } = require('./files.cjs');
const { attachmentFile, safeFile, ULID_RE } = require('./attachment-file.cjs');
const { positionStore } = require('./positions.cjs');
const { vaultWatcher } = require('./vault-watch.cjs');
const { canPlaceWindow, workspaceWindow, zoomShortcut, zoomWorkspace } = require('./workspace-window.cjs');

// Narrow scheme for raster image previews inside opened vaults' attachments/ directories (never arbitrary files).
protocol.registerSchemesAsPrivileged([
  { scheme: 'parc-print', privileges: { standard: true, secure: true } },
  { scheme: 'parc-attach', privileges: { standard: true, secure: true, supportFetchAPI: false } }
]);
const IMAGE_MIME = { '.png': 'image/png', '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg', '.gif': 'image/gif', '.webp': 'image/webp', '.avif': 'image/avif' };

const page = pathToFileURL(path.join(__dirname, 'index.html')).href;
const capturePage = pathToFileURL(path.join(__dirname, 'capture.html')).href;
const QUICK = '--capture'; // `electron . --capture` opens the quick capture window, in the running app if there is one
const webPreferences = { preload: path.join(__dirname, 'preload.cjs'), nodeIntegration: false, contextIsolation: true, sandbox: true };
const canvas = () => nativeTheme.shouldUseDarkColors ? '#000000' : '#ffffff';
// Wayland compositors hand out global shortcuts through the desktop portal, and native Wayland enables real window transparency.
if (process.platform === 'linux') {
  app.commandLine.appendSwitch('enable-features', 'GlobalShortcutsPortal');
  if (process.env.WAYLAND_DISPLAY && !app.commandLine.hasSwitch('ozone-platform') && !app.commandLine.hasSwitch('ozone-platform-hint')) {
    app.commandLine.appendSwitch('ozone-platform-hint', 'auto');
  }
}
// Chromium picks the keyring by the desktop's name, and on one it doesn't know (Hyprland, sway, i3…) keeps secrets
// under a fixed key even when a Secret Service (gnome-keyring, KeePassXC) is running. Ask for libsecret there; with no
// Secret Service it still falls back. A --password-store given on the command line wins.
if (process.platform === 'linux' && !app.commandLine.hasSwitch('password-store')
  && !/gnome|cinnamon|deepin|pantheon|xfce|ukui|unity|kde/i.test(process.env.XDG_CURRENT_DESKTOP || '')) {
  app.commandLine.appendSwitch('password-store', 'gnome-libsecret');
}

let window, captureWindow;
let transparentWindows = false, activeCanvas = null, refreshDesktopTheme = () => {};
const windowBackground = () => transparentWindows ? '#00000000' : (activeCanvas || canvas());
function guard(win) {
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', event => event.preventDefault());
}
function openWindow() {
  const geometry = workspaceWindow(path.join(app.getPath('userData'), 'workspace-window.json'), screen,
    canPlaceWindow(process.platform, process.env, app.commandLine.getSwitchValue('ozone-platform')));
  // Shown on first paint, on the theme's canvas colour (or frameless + transparent on Wayland/Omarchy so
  // Chromium's NativeWindowViews allocates an ARGB Wayland surface for Transparent/Glassy modes).
  window = new BrowserWindow({ ...geometry.options,
    title: 'parc Capture', autoHideMenuBar: true, show: false,
    frame: !transparentWindows, transparent: transparentWindows, backgroundColor: windowBackground(), webPreferences });
  guard(window);
  const contents = window.webContents;
  contents.on('before-input-event', (event, input) => {
    const zoom = zoomShortcut(input, process.platform);
    if (zoom) {
      event.preventDefault(); // before CodeMirror or the View menu can also handle the keystroke
      zoomWorkspace(contents, zoom);
      return;
    }
    // Ctrl+W (⌘W) closes a tab, not the window: let the page handle it instead of the menu.
    contents.setIgnoreMenuShortcuts(input.type === 'keyDown' && (input.control || input.meta) && !input.alt && input.key.toLowerCase() === 'w');
  });
  // Drafts survive a restart; only work that cannot be resumed holds the window open.
  window.webContents.on('will-prevent-unload', event => {
    const choice = dialog.showMessageBoxSync(window, { message: 'Leave this workspace?', detail: 'Some work is still in progress or could not be saved locally. Leaving may lose changes.', buttons: ['Stay', 'Leave'], defaultId: 0, cancelId: 0 });
    if (choice === 1) event.preventDefault();
  });
  window.on('focus', () => refreshDesktopTheme());
  geometry.attach(window);
  window.on('closed', () => { window = undefined; });
  window.loadURL(page);
}
// A small window over whatever you were doing: type, save, gone.
function openCapture() {
  if (captureWindow) { captureWindow.show(); captureWindow.focus(); return; }
  captureWindow = new BrowserWindow({ width: 620, height: 440, minWidth: 420, minHeight: 300, title: 'Quick capture',
    alwaysOnTop: true, autoHideMenuBar: true, show: false,
    frame: !transparentWindows, transparent: transparentWindows, backgroundColor: windowBackground(), webPreferences });
  guard(captureWindow);
  captureWindow.on('focus', () => refreshDesktopTheme());
  captureWindow.once('ready-to-show', () => { captureWindow?.show(); captureWindow?.focus(); });
  captureWindow.on('closed', () => { captureWindow = undefined; });
  captureWindow.loadURL(capturePage);
}

// One app per user data directory: a second launch passes its arguments to the first and exits.
if (!app.requestSingleInstanceLock()) app.quit();
else app.whenReady().then(() => {
  const vault = path.join(app.getPath('userData'), 'prototype', '.parc');
  const registry = path.join(app.getPath('userData'), 'vaults.json');
  const settingsFile = path.join(app.getPath('userData'), 'settings.json');
  const home = path.join(os.homedir(), '.parc'); // parc's global vault
  const stores = new Map([[vault, archive(vault)]]);
  let init, globalVault = null;
  const modelDir = path.join(app.getPath('userData'), 'models');
  let settings = { ...DEFAULTS }, shortcut = { active: false };
  // Read before the first window, so a saved theme (and Omarchy palette) is the one it paints in.
  try { settings = clean(JSON.parse(readFileSync(settingsFile, 'utf8'))); }
  catch { /* none yet, or unreadable: defaults */ }
  let activeTheme = settings.theme;
  const omarchy = omarchyTheme({ onChange: () => applyTheme(activeTheme) });
  omarchy.start();
  transparentWindows = process.platform === 'linux' && !!process.env.WAYLAND_DISPLAY
    && omarchy.available() && process.env.PARC_NO_TRANSPARENT !== '1';
  refreshDesktopTheme = () => omarchy.refreshDesktop().catch(() => {});
  applyTheme();
  async function initialize() {
    await stores.get(vault).init();
    globalVault = await fs.realpath(home).catch(() => null);
    let paths = [];
    try { paths = JSON.parse(await fs.readFile(registry, 'utf8')); }
    catch (err) { if (err.code !== 'ENOENT') throw err; }
    for (const p of paths) if (!stores.has(p)) stores.set(p, archive(p));
    for (const p of stores.keys()) {
      watcher.watch(p);
      sweeper.background(p);
    }
  }
  const ready = () => init ||= initialize().catch(err => { init = undefined; throw err; });
  const label = p => p === vault ? 'Prototype' : p === globalVault ? 'Global' : path.basename(path.dirname(p));
  // Opaque per-session tokens for opened vaults so parc-attach:// URLs never expose local paths.
  const tokenToVault = new Map(), vaultToToken = new Map();
  function tokenFor(p) {
    if (!vaultToToken.has(p)) { const t = randomBytes(8).toString('hex'); vaultToToken.set(p, t); tokenToVault.set(t, p); }
    return vaultToToken.get(p);
  }
  function dropToken(p) { const t = vaultToToken.get(p); if (t) { vaultToToken.delete(p); tokenToVault.delete(t); } }
  const resolveAttachmentFile = (vaultPath, id, filename) => stores.has(vaultPath) ? attachmentFile(vaultPath, id, filename) : null;
  // The workspace page's CSP lets CodeMirror's <style> in by a nonce. The file says 'nonce-parc-editor'; each load
  // gets a fresh one in its place, so markup that found its way into the page couldn't know it. Every other file:
  // request goes on as it would have.
  protocol.handle('file', async req => {
    if (req.url !== page) return net.fetch(req, { bypassCustomProtocolHandlers: true });
    const html = await fs.readFile(fileURLToPath(page), 'utf8');
    const nonce = randomBytes(18).toString('base64url');
    return new Response(html.replace("'nonce-parc-editor'", `'nonce-${nonce}'`), { headers: { 'content-type': 'text/html; charset=utf-8' } });
  });
  protocol.handle('parc-attach', async req => {
    try {
      const url = new URL(req.url);
      const vaultPath = tokenToVault.get(url.hostname);
      const parts = url.pathname.split('/').filter(Boolean);
      if (!vaultPath || parts.length !== 2) return new Response('Not found', { status: 404 });
      const id = parts[0], filename = decodeURIComponent(parts[1]);
      const mime = IMAGE_MIME[path.extname(filename).toLowerCase()];
      if (!mime) return new Response('Forbidden', { status: 403 });
      const found = await resolveAttachmentFile(vaultPath, id, filename);
      if (!found || found.size > 20 * 1024 * 1024) return new Response('Not found', { status: 404 });
      const bytes = await fs.readFile(found.file);
      return new Response(bytes, { headers: { 'content-type': mime, 'cache-control': 'private, max-age=60' } });
    } catch { return new Response('Not found', { status: 404 }); }
  });
  function vaults() {
    const entries = [...stores.keys()].map(p => ({ path: p, name: label(p), token: tokenFor(p), removable: p !== vault }));
    return entries.map(v => entries.some(other => other !== v && other.name === v.name) ? { ...v, name: path.dirname(v.path) } : v);
  }
  const saveRegistry = () => writeJson(registry, [...stores.keys()].filter(x => x !== vault));
  // Vaults the app can offer by name. Only parc's own global vault: the machine is never scanned.
  async function suggestions() {
    if (!globalVault || stores.has(globalVault)) return [];
    const ok = await fs.stat(path.join(globalVault, 'config.yml')).then(s => s.isFile(), () => false);
    return ok ? [{ path: globalVault, name: 'Global', hint: '~/.parc' }] : [];
  }
  const store = p => {
    if (!stores.has(p)) throw new Error('Choose an opened vault');
    watcher.watch(p); // a no-op once watched; picks up a vault whose fragments/ appeared after launch
    return stores.get(p);
  };
  const trusted = wc => !!wc && ((wc === window?.webContents && wc.getURL() === page) || (wc === captureWindow?.webContents && wc.getURL() === capturePage));

  // ── Settings: the theme, dictation (model, whisper-cli, languages) and the quick capture shortcut, kept beside the vault registry ──
  function clean(input) { return cleanSettings(settings, input); } // hoisted: the settings file is read above
  // System follows Omarchy when present (or the desktop's dark/light setting otherwise).
  // Light and Dark override it for every window, prefers-color-scheme included.
  function effectiveOmarchy(theme = activeTheme) {
    return theme === 'system' ? omarchy.current() : null;
  }
  function omarchyPayload(om) {
    return om ? { name: om.name, mode: om.mode, opacity: om.opacity, glass: om.glass, rounding: om.rounding, tokens: om.tokens } : null;
  }
  function pushSystemTheme(theme = activeTheme) {
    const payload = omarchyPayload(effectiveOmarchy(theme));
    for (const w of BrowserWindow.getAllWindows()) {
      if (!w.isDestroyed()) w.webContents.send('system-theme', payload);
    }
  }
  function applyTheme(theme = settings.theme) {
    activeTheme = theme;
    const om = effectiveOmarchy(theme);
    activeCanvas = om ? om.canvas : null;
    nativeTheme.themeSource = om ? om.mode : theme;
    if (!transparentWindows) {
      const bg = windowBackground();
      for (const w of BrowserWindow.getAllWindows()) if (!w.isDestroyed()) w.setBackgroundColor(bg);
    }
    pushSystemTheme(theme);
  }
  nativeTheme.on('updated', () => {
    if (transparentWindows) return;
    const bg = windowBackground();
    for (const w of BrowserWindow.getAllWindows()) if (!w.isDestroyed()) w.setBackgroundColor(bg);
  });
  // On Wayland, Electron asks the desktop portal for the shortcut and reports success whether or not the
  // portal agrees. Hyprland's refuses an app it can't match to an installed .desktop file, so all we know is
  // that we asked.
  const viaPortal = process.platform === 'linux' && !!process.env.WAYLAND_DISPLAY;
  function applyShortcut() {
    globalShortcut.unregisterAll();
    if (!settings.quickCaptureShortcut) return (shortcut = { active: false });
    try {
      return (shortcut = globalShortcut.register(settings.quickCaptureShortcut, openCapture)
        ? (viaPortal ? { active: false, asked: true } : { active: true })
        : { active: false, error: 'Couldn’t register it: another app may use it, or this desktop doesn’t let apps register shortcuts.' });
    } catch { return (shortcut = { active: false, error: 'That isn’t a shortcut Electron understands, e.g. CommandOrControl+Shift+Space.' }); }
  }
  // Bind this in the desktop's own shortcut settings where apps can't register one (many Wayland compositors).
  const captureCommand = [process.execPath, ...(app.isPackaged ? [] : [app.getAppPath()]), QUICK].map(a => /\s/.test(a) ? `"${a}"` : a).join(' ');
  const omarchySummary = () => {
    const om = omarchy.current();
    return om ? { name: om.name, mode: om.mode, opacity: om.opacity, glass: om.glass, rounding: om.rounding } : null;
  };
  const settingsView = () => ({ ...settings, whisperDefault: defaultWhisper(), shortcut, captureCommand, omarchy: omarchySummary() });

  // Outside changes to an opened vault, told to the workspace (vault-watch.cjs), and its inbox/, swept as files land.
  const tell = (p, event) => window?.webContents.send('vault-changed', { vault: p, ...event });
  const watcher = vaultWatcher({ changed: (p, kind) => tell(p, { kind }), inbox: p => sweeper.background(p) });
  const sweeper = inboxSweeper({ sweep: p => store(p).inboxSweep(), isOpen: p => stores.has(p), after: p => watcher.ensureInbox(p), tell });
  const recognizer = warmSpeech();
  let decoding;
  app.on('will-quit', () => {
    decoding?.controller.abort(); recognizer.close();
    globalShortcut.unregisterAll();
    omarchy.close();
    sweeper.closeAll();
    watcher.closeAll();
    for (const s of stores.values()) s.close();
    for (const s of toolServers.values()) s.close();
    copilotRuntime.stop();
  });

  session.defaultSession.setPermissionRequestHandler((wc, permission, callback, details) => {
    callback(trusted(wc) && permission === 'media' && details.mediaTypes?.join() === 'audio');
  });
  session.defaultSession.setPermissionCheckHandler((wc, permission, _origin, details) =>
    trusted(wc) && permission === 'media' && details.mediaType === 'audio');

  // Handlers get the window that asked, so dialogs open over it.
  function handle(name, handler) {
    ipcMain.handle(name, (event, ...args) => {
      if (!trusted(event.sender) || event.senderFrame !== event.sender.mainFrame) throw new Error('Untrusted frame');
      return handler.call(BrowserWindow.fromWebContents(event.sender), ...args);
    });
  }
  // A write from the main workspace records the files it changed, so the watcher's echo of it isn't reported back
  // as a change made outside. touched(result, ...args) lists [file, written] for each, the file relative to the vault
  // (the first argument). written is the revision the writer acknowledged, null for a removed file, or left out when
  // the reply names none (vault-watch.cjs then fingerprints the file as it is when the reply arrives).
  function handleWrite(name, handler, touched) {
    handle(name, async function (...args) {
      const res = await handler.apply(this, args);
      if (this === window) for (const [rel, written] of touched(res, ...args)) await watcher.recordOwn(args[0], rel, written);
      return res;
    });
  }
  const fragmentFile = id => `fragments/${id}.md`;
  const acknowledged = revision => typeof revision === 'string' ? revision : undefined;
  const savedFragment = res => !res?.conflict && res?.id ? [[fragmentFile(res.id), acknowledged(res.revision)]] : [];
  const deletedFragment = (res, _p, id) => res?.deleted ? [[fragmentFile(id), null]] : [];
  handle('vaults', async () => { await ready(); return vaults(); });
  handle('suggested-vaults', async () => { await ready(); return suggestions(); });
  // Both entry points pass here before registration, watching or sweeping. Confirm
  // even for a fresh destination: a folder can change between selection and init.
  async function admitVault(owner, target, create = false) {
    let p;
    try { p = await fs.realpath(target); }
    catch (err) {
      if (!create || err.code !== 'ENOENT') throw new Error('No .parc vault in that folder.');
      p = target;
    }
    const existed = await fs.stat(path.join(p, 'config.yml')).then(s => s.isFile(), err => {
      if (err.code === 'ENOENT') return false;
      throw err;
    });
    if (!existed && !create) throw new Error('Not a parc vault');
    if (!stores.has(p)) {
      const answer = await dialog.showMessageBox(owner, { type: 'question',
        message: existed ? 'Open this trusted vault?' : 'Create a trusted vault here?',
        detail: `${p}\nSaving fragments may run this vault’s local hooks.`,
        buttons: ['Cancel', existed ? 'Open vault' : 'Create vault'], cancelId: 0, defaultId: 0 });
      if (answer.response !== 1) return null;
      const next = archive(p);
      if (!existed) await next.init();
      if (!(await fs.stat(path.join(p, 'config.yml'))).isFile()) throw new Error('Not a parc vault');
      stores.set(p, next);
      try { await saveRegistry(); } catch (err) { stores.delete(p); throw err; }
      watcher.watch(p);
      sweeper.background(p);
    }
    return { path: p, vaults: vaults(), existed };
  }
  // With no argument, asks for a folder. A suggested vault can be opened by path; nothing else can.
  handle('open-vault', async function (suggested) {
    await ready();
    let folder;
    if (suggested != null) {
      if (!(await suggestions()).some(s => s.path === suggested)) throw new Error('That vault is not available.');
      folder = suggested;
    } else {
      const choice = await dialog.showOpenDialog(this, { title: 'Open a trusted parc vault or its parent folder', properties: ['openDirectory', 'showHiddenFiles'] });
      if (choice.canceled) return null;
      folder = choice.filePaths[0];
    }
    return admitVault(this, path.basename(folder) === '.parc' ? folder : path.join(folder, '.parc'));
  });
  // Create a new .parc vault inside a user-picked folder (or open it if one already exists there).
  handle('create-vault', async function () {
    await ready();
    const choice = await dialog.showOpenDialog(this, {
      title: 'Choose a folder for the new parc vault',
      properties: ['openDirectory', 'createDirectory', 'showHiddenFiles']
    });
    if (choice.canceled) return null;
    const folder = await fs.realpath(choice.filePaths[0]);
    const target = path.basename(folder) === '.parc' ? folder : path.join(folder, '.parc');
    return admitVault(this, target, true);
  });
  // Remove an opened vault from the app's registry without deleting any files on disk.
  handle('close-vault', async function (p) {
    await ready();
    if (!stores.has(p) || p === vault) throw new Error('This vault cannot be removed.');
    const { response } = await dialog.showMessageBox(this, {
      message: `Remove “${label(p)}” from parc Capture?`,
      detail: `${p}\nIts files on disk stay untouched. You can open it again any time.`,
      buttons: ['Cancel', 'Remove'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { closed: false, vaults: vaults() };
    watcher.close(p);
    sweeper.close(p);
    stores.get(p)?.close();
    stores.delete(p);
    toolServers.get(p)?.close();
    toolServers.delete(p);
    dropToken(p);
    await saveRegistry();
    return { closed: true, vaults: vaults() };
  });
  // Leaving unsaved work: 'save', 'discard' or 'cancel'. Save is offered only when the draft can be saved.
  handle('confirm-link-target', async function (p, title) {
    store(p); // only a registered vault can be named
    if (typeof title !== 'string' || !title.trim() || title.length > 200) throw new Error('Invalid fragment title.');
    const { response } = await dialog.showMessageBox(this, {
      message: `Create “${title}” in ${label(p)}?`, detail: 'This creates a fragment now. The link stays in your draft until you save it.',
      buttons: ['Cancel', 'Create fragment'], defaultId: 0, cancelId: 0
    });
    return response === 1;
  });
  handle('discard', async function ({ title = '', canSave = false } = {}) {
    const name = String(title).trim().slice(0, 80);
    const buttons = canSave ? ['Cancel', 'Don’t save', 'Save'] : ['Keep editing', 'Discard'];
    const { response } = await dialog.showMessageBox(this, {
      message: name ? `Save changes to “${name}”?` : 'Save this draft?',
      detail: canSave ? 'Your changes are lost if you don’t save them.' : 'Choose where to save it before leaving, or discard it.',
      buttons, cancelId: 0, defaultId: canSave ? 2 : 0
    });
    return ['cancel', 'discard', 'save'][response];
  });
  // The open fragment was saved elsewhere since it was loaded: 'overwrite', 'reload' or 'cancel'.
  handle('conflict', async function ({ title = '' } = {}) {
    const name = String(title).trim().slice(0, 80) || 'This fragment';
    const { response } = await dialog.showMessageBox(this, {
      type: 'warning', message: `“${name}” changed outside parc Capture`,
      detail: 'It was saved by another app since you opened it. Overwrite keeps your version (the other one stays in its history); Reload discards your changes.',
      buttons: ['Cancel', 'Reload theirs', 'Overwrite'], cancelId: 0, defaultId: 0
    });
    return ['cancel', 'reload', 'overwrite'][response];
  });
  handle('list', (p, query) => query ? store(p).search(query) : store(p).list());
  handle('rows', (p, ids) => store(p).rows(ids));
  handle('note', (p, id) => store(p).get(id));
  handle('grep', (p, pattern) => store(p).grep(pattern));
  handle('recall', (p, seed) => store(p).recall(seed));
  handleWrite('save', (p, data) => store(p).save(data), savedFragment);
  handleWrite('update', (p, id, changes, expected) => store(p).update(id, changes, expected), savedFragment);
  handleWrite('promote', (p, id, type, expected, fields) => store(p).promote(id, type, expected, fields), savedFragment);
  handle('inbox-attachments', p => store(p).inboxAttachments());
  handle('attachments', (p, id) => store(p).attachments(id));
  handleWrite('pick-attachment', async function (p, id) {
    const choice = await dialog.showOpenDialog(this, { title: 'Attach files to fragment', properties: ['openFile', 'multiSelections'] });
    if (choice.canceled || !choice.filePaths.length) return null;
    const attached = [], errors = [];
    let last = null;
    for (const filePath of choice.filePaths) {
      try {
        last = await store(p).attach(id, filePath);
        attached.push(last.filename);
      } catch (err) { errors.push(`${path.basename(filePath)}: ${err.message}`); }
    }
    return { id: last?.id ?? null, attached, errors, attachments: last?.attachments ?? null, revision: last?.revision ?? null };
  }, savedFragment);
  handleWrite('attach-bytes', async function (p, id, { name = 'attachment.bin', bytes } = {}) {
    if (!(bytes instanceof Uint8Array) || !bytes.byteLength || bytes.byteLength > 25 * 1024 * 1024) {
      throw new Error('Attachments must be between 1 byte and 25 MB.');
    }
    const clean = path.basename(String(name || 'attachment.bin')).replace(/[/\\\0<>:"|?*\x00-\x1f]/g, '_').trim() || 'attachment.bin';
    const existing = new Set((await store(p).attachments(id)).map(a => a.filename));
    const ext = path.extname(clean), stem = clean.slice(0, clean.length - ext.length) || 'attachment';
    let finalName = clean;
    for (let n = 2; existing.has(finalName) && n < 1000; n++) finalName = `${stem}-${n}${ext}`;
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'parc-attach-'));
    const tmpFile = path.join(dir, finalName);
    try {
      await fs.writeFile(tmpFile, bytes, { mode: 0o600 });
      return await store(p).attach(id, tmpFile);
    } finally { await fs.rm(dir, { recursive: true, force: true }); }
  }, savedFragment);
  handleWrite('detach', async function (p, id, filename) {
    if (!safeFile(filename)) throw new Error('Invalid attachment filename');
    const { response } = await dialog.showMessageBox(this, {
      message: `Remove attachment “${filename.slice(0, 80)}”?`,
      detail: 'The attached file is deleted from this fragment’s attachments folder.',
      buttons: ['Cancel', 'Remove'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { detached: false };
    return store(p).detach(id, filename);
  }, savedFragment);
  handle('open-attachment', async (p, id, filename) => {
    const found = await resolveAttachmentFile(p, id, filename);
    if (!found) throw new Error('Attachment not found.');
    const err = await shell.openPath(found.file);
    if (err) throw new Error(err);
  });
  handle('attachment-text', (p, id, filename, opts) => store(p).attachmentText(id, filename, opts));
  handle('attachment-locate', (p, id, filename, quote, partHint) => store(p).attachmentLocate(id, filename, quote, partHint));
  // Binary bytes for the built-in PDF viewer only (parc-attach:// stays raster images only).
  const MAX_VIEWER_BYTES = 50 * 1024 * 1024;
  handle('attachment-bytes', async (p, id, filename) => {
    const found = await resolveAttachmentFile(p, id, filename);
    if (!found) throw new Error('Attachment not found.');
    if (found.size > MAX_VIEWER_BYTES) throw new Error('This file is larger than 50 MB. Open it with the system viewer instead.');
    const buf = await fs.readFile(found.file);
    return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
  });
  handleWrite('move-attachment', (p, fromId, toId, filename) => store(p).moveAttachment(fromId, toId, filename),
    (res, _p, fromId, toId) => [[fragmentFile(fromId), acknowledged(res?.from_revision)], [fragmentFile(toId), acknowledged(res?.to_revision)]]);
  handleWrite('link-fragments', (p, idA, idB) => store(p).link(idA, idB), (_res, _p, idA, idB) => [[fragmentFile(idA)], [fragmentFile(idB)]]);
  handle('inbox-sweep', async p => {
    await ready();
    if (p) return sweeper.run(p);
    return sweepVaults([...stores.keys()], sweeper.run, label);
  });
  handle('inbox-path', async p => {
    await ready();
    if (!stores.has(p)) throw new Error('Choose an opened vault');
    return path.join(p, 'inbox');
  });
  handle('open-inbox-folder', async p => {
    await ready();
    if (!stores.has(p)) throw new Error('Choose an opened vault');
    await sweeper.run(p);
    const dir = path.join(p, 'inbox');
    const stat = await fs.lstat(dir).catch(() => null);
    if (!stat || stat.isSymbolicLink() || !stat.isDirectory()) throw new Error('Inbox folder is not available.');
    const err = await shell.openPath(dir);
    if (err) throw new Error(err);
  });
  // Reading positions: kept per computer in userData, never inside the vault (positions.cjs).
  const positions = positionStore(path.join(app.getPath('userData'), 'reading-positions.json'));
  handle('reading-positions', async () => { await ready(); return positions.list(p => stores.has(p)); });
  handle('set-reading-position', async (p, id, pos) => {
    await ready();
    if (!stores.has(p)) throw new Error('Invalid reading position target');
    await positions.set(p, id, pos);
  });
  // Narrow external link opener for PDF / Markdown viewer links: only http, https, mailto.
  handle('open-external', async raw => {
    let url;
    try { url = new URL(String(raw || '')); } catch { throw new Error('Invalid link address.'); }
    if (!['http:', 'https:', 'mailto:'].includes(url.protocol)) throw new Error('Only web and email links can be opened.');
    await shell.openExternal(url.toString());
  });
  handleWrite('archive', (p, id, archived, expected) => store(p).archive(id, archived, expected), savedFragment);
  // Asks first; resolves { deleted } so the workspace can offer Undo.
  handleWrite('delete', async function (p, id, title = '') {
    const name = String(title).trim().slice(0, 80) || 'this fragment';
    const { response } = await dialog.showMessageBox(this, {
      message: `Move “${name}” to the trash?`, detail: 'It leaves the vault’s lists and searches. Undo brings it back, or restore it from Trash.',
      buttons: ['Cancel', 'Move to trash'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { deleted: false };
    await store(p).remove(id);
    return { deleted: true };
  }, deletedFragment);
  // One-key discard in Inbox: skips the dialog ONLY for a `source` fragment with no body notes.
  handleWrite('delete-quiet', async function (p, id, title = '', { onlyIfEmpty = false } = {}) {
    const frag = await store(p).get(id);
    if (onlyIfEmpty && (frag.type !== 'source' || frag.attachments?.length || (await store(p).attachments(id)).length)) {
      return { deleted: false };
    }
    const hasNotes = !!(frag.body || '').trim();
    if (frag.type !== 'source' || hasNotes) {
      const name = String(title || frag.title || '').trim().slice(0, 80) || 'this fragment';
      const { response } = await dialog.showMessageBox(this, {
        message: `Move “${name}” to the trash?`,
        detail: hasNotes
          ? 'This source has notes written on it. Undo brings it back, or restore it from Trash.'
          : 'It leaves the vault’s lists and searches. Undo brings it back, or restore it from Trash.',
        buttons: ['Cancel', 'Move to trash'], cancelId: 0, defaultId: 0
      });
      if (response !== 1) return { deleted: false };
    }
    await store(p).remove(id);
    return { deleted: true };
  }, deletedFragment);
  // Unlike Inbox's quiet discard, arbitrary reviewed fragments require one
  // native confirmation for this exact set. There is no unconfirmed bulk delete.
  handle('trash-reviewed', async function (items) {
    if (!Array.isArray(items) || !items.length || items.length > 200 ||
        items.some(r => !r || typeof r.id !== 'string' || typeof r.revision !== 'string' || !/^[0-9A-HJKMNP-TV-Z]{26}$/.test(r.id) || !/^[0-9a-f]{16}$/.test(r.revision) || typeof r.vault !== 'string'))
      throw new Error('Invalid reviewed selection');
    for (const r of items) store(r.vault);
    const { response } = await dialog.showMessageBox(this, {
      type: 'warning', message: `Move ${items.length} selected fragment${items.length === 1 ? '' : 's'} to the trash?`,
      detail: `Vaults: ${[...new Set(items.map(r => label(r.vault)))].join(', ')}. Restore individual fragments from Trash.`,
      buttons: ['Cancel', 'Move to trash'], defaultId: 0, cancelId: 0
    });
    if (response !== 1) return null;
    const results = [];
    for (const r of items) {
      try {
        const res = await store(r.vault).remove(r.id, r.revision);
        results.push(res);
        if (this === window && res.deleted) await watcher.recordOwn(r.vault, fragmentFile(r.id), null).catch(() => {});
      } catch (err) { results.push({ error: err.message }); }
    }
    return results;
  });
  handle('trash-list', p => store(p).trashList());
  handle('trash-purge', async function (p, id = null, title = '') {
    const single = id != null;
    const name = String(title).trim().slice(0, 80) || 'this fragment';
    const { response } = await dialog.showMessageBox(this, {
      type: 'warning',
      message: single ? `Delete “${name}” permanently?` : `Empty trash in ${label(p)}?`,
      detail: 'This cannot be undone.',
      buttons: ['Cancel', single ? 'Delete permanently' : 'Empty trash'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { purged: false };
    const res = await store(p).trashPurge(id);
    return { purged: true, ...res };
  });
  handleWrite('untrash', (p, id) => store(p).untrash(id), savedFragment);
  handle('doctor', p => store(p).doctor());
  handle('reindex', p => store(p).reindex());
  handle('history', (p, id) => store(p).history(id));
  handle('version', (p, id, timestamp) => store(p).version(id, timestamp));
  handleWrite('restore-version', (p, id, timestamp) => store(p).restoreVersion(id, timestamp), (_res, _p, id) => [[fragmentFile(id)]]);
  handle('schemas', p => store(p).schemas());
  handle('vault-settings', p => store(p).vaultSettings());
  handleWrite('update-vault-settings', (p, changes) => store(p).updateVaultSettings(changes), () => [['config.yml']]);
  handle('schema-usage', (p, type) => store(p).schemaUsage(type));
  handle('builtin-schema', (p, type) => store(p).builtinSchema(type));
  handleWrite('save-schema', (p, data) => store(p).saveSchema(data), res => res?.schema?.name ? [[`schemas/${res.schema.name}.yml`]] : []);
  // Asks first; resolves { deleted }. The server refuses a type that still has fragments.
  handleWrite('delete-schema', async function (p, type) {
    const name = String(type).slice(0, 64);
    const { response } = await dialog.showMessageBox(this, {
      message: `Delete the type “${name}”?`, detail: 'No fragment uses it. Its schema file is removed from the vault; a new type can take its name later.',
      buttons: ['Cancel', 'Delete type'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { deleted: false };
    return store(p).deleteSchema(type);
  }, (res, _p, type) => res?.deleted ? [[`schemas/${type}.yml`, null]] : []);

  // ── Drafts: unsaved tab text kept on disk (userData/drafts/) instead of bloating localStorage ──
  const drafts = draftStore(path.join(app.getPath('userData'), 'drafts'));
  handle('save-draft', (id, draft) => drafts.save(id, draft));
  handle('load-draft', id => drafts.load(id));
  handle('delete-draft', id => drafts.remove(id));
  handle('recoverable-drafts', () => drafts.recoverable());
  // Synchronous flush on beforeunload so a reload or quit never loses keystrokes still in the debounce window.
  ipcMain.on('flush-drafts', (event, entries) => {
    if (!trusted(event.sender) || event.senderFrame !== event.sender.mainFrame) { event.returnValue = false; return; }
    let ok = Array.isArray(entries);
    if (ok) for (const entry of entries) {
      try {
        if (entry.draft == null) drafts.removeSync(entry.id);
        else drafts.saveSync(entry.id, entry.draft);
      } catch { ok = false; } // an oversized/unwritable draft must not prevent flushing other tabs
    }
    event.returnValue = ok;
  });
  const printDocument = documentPrinter(BrowserWindow, session);
  handle('fragment-output', function (mode, vault, id, revision, dirty) {
    if (this !== window) throw new Error('Open the fragment in the workspace first.');
    const db = store(vault);
    return outputFragment({ owner: this, mode, dirty, read: () => db.savedDocument(id, revision), dialog, print: printDocument });
  });
  handle('link-context', (p, id) => store(p).linkContext(id));
  handle('links', p => store(p).links());
  // Up to a whole fragment's worth; more is refused rather than cut short without a word.
  handle('copy-text', text => {
    const value = String(text);
    if (value.length > 1_000_000) throw new Error('That is too long to copy (one million characters at most).');
    clipboard.writeText(value);
  });
  handle('open-capture', () => openCapture());
  handle('workspace-zoom', function (direction) {
    if (this !== window) throw new Error('Workspace window required');
    zoomWorkspace(this.webContents, direction);
  });
  // Renderer-initiated navigation is blocked; retry only the registered workspace's current page.
  handle('retry-workspace', function () {
    if (this === window) this.webContents.reload();
  });
  handle('settings', async () => { await ready(); return settingsView(); });
  const persist = () => writeJson(settingsFile, settings, { pretty: true });
  handle('save-settings', async input => {
    await ready();
    settings = clean(input);
    await persist();
    applyTheme();
    applyShortcut();
    return settingsView();
  });
  // Settings shows a theme as soon as it is picked. Called with nothing, it puts the saved one back (closed without Save).
  handle('preview-theme', theme => applyTheme(theme === undefined ? settings.theme : clean({ theme }).theme));
  handle('system-theme', () => omarchyPayload(effectiveOmarchy()));
  // The dictation language picked next to Dictate: one setting, saved at once.
  handle('set-speech-language', async code => {
    await ready();
    settings = clean({ speechLanguage: code });
    await persist();
  });

  // ── Speech models: the catalog, with what is installed, in use and downloading ──
  // One download at a time. Only an explicit Download reaches the network, and only models.SOURCE.
  let download = null;
  async function modelView(languages = settings.speechLanguages) {
    const list = await Promise.all(models.MODELS.map(async m => {
      const file = path.join(modelDir, m.file);
      return {
        id: m.id, label: m.label, note: m.note, size: m.size, english: m.english, path: file,
        installed: await models.installed(m, modelDir),
        downloading: download?.id === m.id ? { received: download.received, size: m.size } : null
      };
    }));
    return { models: list, recommended: models.recommended(languages), dir: modelDir };
  }
  const catalogModel = id => {
    const model = models.MODELS.find(m => m.id === id);
    if (!model) throw new Error('Unknown model.');
    return model;
  };
  handle('speech-models', async languages => {
    await ready();
    return modelView(Array.isArray(languages) ? languages.filter(c => LANGUAGES.includes(c)) : undefined);
  });
  handle('download-model', async id => {
    await ready();
    const model = catalogModel(id);
    if (download) throw new Error('Another model is downloading. Wait for it, or cancel it.');
    const controller = new AbortController();
    download = { id, controller, received: 0 };
    const notify = data => window?.webContents.send('model-progress', { id, size: model.size, ...data });
    let last = 0;
    try {
      const file = await models.download(model, {
        dir: modelDir, signal: controller.signal, fetch: (url, init) => net.fetch(url, init),
        onProgress: received => {
          download.received = received;
          if (Date.now() - last > 200) { last = Date.now(); notify({ received }); }
        }
      });
      // The first model downloaded is the one dictation uses.
      if (!settings.whisperModel || !(await fs.stat(settings.whisperModel).catch(() => null))) {
        settings = clean({ whisperModel: file });
        await persist();
      }
      return { path: file, inUse: settings.whisperModel === file };
    } catch (err) {
      if (controller.signal.aborted) return { cancelled: true };
      throw err;
    } finally {
      download = null;
      notify({ done: true });
    }
  });
  handle('cancel-download', () => { download?.controller.abort(); });
  handle('delete-model', async function (id) {
    await ready();
    const model = catalogModel(id);
    if (download?.id === id) throw new Error('Cancel the download first.');
    const { response } = await dialog.showMessageBox(this, {
      message: `Delete the “${model.label}” speech model?`, detail: `This frees ${Math.round(model.size / 1e6)} MB. You can download it again later.`,
      buttons: ['Cancel', 'Delete'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { deleted: false };
    const file = await models.remove(model, modelDir);
    if (settings.whisperModel === file) { settings = clean({ whisperModel: '' }); await persist(); }
    return { deleted: true, path: file };
  });
  // ── The meaning model recall uses. parc-server names its files (pinned URL, size, SHA-256) and the folder it reads
  // them from, so the CLI and every vault's server find what is downloaded here. Only an explicit Download reaches
  // the network, only huggingface.co, and a file is kept only if its hash matches. ──
  let meaningDownload = null;
  const HUGGING_FACE = 'https://huggingface.co/';
  async function meaningView() {
    const known = (await Promise.all([...stores.values()].map(s => s.meaningStatus().catch(() => null)))).filter(Boolean);
    if (!known.length) throw new Error('Recall isn’t available: parc-server didn’t answer.');
    const [{ model, dir, installed, loaded, error }] = known;
    const coverage = known.reduce((sum, s) => ({ embedded: sum.embedded + s.coverage.embedded, total: sum.total + s.coverage.total }),
      { embedded: 0, total: 0 });
    return {
      label: model.label, size: model.size, license: model.license, repo: model.repo, dir, installed, loaded, error, coverage,
      downloading: meaningDownload ? { received: meaningDownload.received, size: model.size } : null
    };
  }
  handle('meaning-model', async () => { await ready(); return meaningView(); });
  handle('download-meaning-model', async () => {
    await ready();
    if (meaningDownload) throw new Error('The meaning model is already downloading.');
    const [status] = (await Promise.all([...stores.values()].map(s => s.meaningStatus().catch(() => null)))).filter(Boolean);
    if (!status?.dir) throw new Error('This computer has no folder for models (no home folder).');
    const files = status.model.files;
    if (!files.every(f => typeof f.url === 'string' && f.url.startsWith(HUGGING_FACE) && /^[a-f0-9]{64}$/.test(f.sha256)
      && /^[\w.-]+$/.test(f.name) && Number.isSafeInteger(f.size) && f.size > 0)) throw new Error('Unexpected model files.');
    const controller = new AbortController(), total = status.model.size;
    meaningDownload = { controller, received: 0 };
    const notify = data => window?.webContents.send('meaning-progress', { size: total, ...data });
    let last = 0, before = 0;
    try {
      for (const f of files) {
        await models.download({ file: f.name, size: f.size, sha256: f.sha256, url: f.url }, {
          dir: status.dir, signal: controller.signal, fetch: (url, init) => net.fetch(url, init),
          onProgress: received => {
            meaningDownload.received = before + received;
            if (Date.now() - last > 200) { last = Date.now(); notify({ received: meaningDownload.received }); }
          }
        });
        before += f.size;
      }
      // Any request wakes a vault's server to read its notes with the new model.
      return { installed: true, view: await meaningView() };
    } catch (err) {
      if (controller.signal.aborted) return { cancelled: true };
      throw err;
    } finally {
      meaningDownload = null;
      notify({ done: true });
    }
  });
  handle('cancel-meaning-download', () => { meaningDownload?.controller.abort(); });
  handle('delete-meaning-model', async function () {
    await ready();
    if (meaningDownload) throw new Error('Cancel the download first.');
    const [status] = (await Promise.all([...stores.values()].map(s => s.meaningStatus().catch(() => null)))).filter(Boolean);
    if (!status?.dir) return { deleted: false };
    const { response } = await dialog.showMessageBox(this, {
      message: `Delete the “${status.model.label}” meaning model?`,
      detail: `This frees ${Math.round(status.model.size / 1e6)} MB. Recall goes back to shared words, tags and links once parc restarts. You can download it again later.`,
      buttons: ['Cancel', 'Delete'], cancelId: 0, defaultId: 0
    });
    if (response !== 1) return { deleted: false };
    for (const f of status.model.files) await models.remove({ file: f.name }, status.dir);
    return { deleted: true };
  });
  handle('pick-file', async function (kind) {
    const model = kind === 'model';
    const choice = await dialog.showOpenDialog(this, {
      title: model ? 'Choose a whisper.cpp speech model' : 'Choose the whisper-cli program',
      properties: ['openFile', 'showHiddenFiles'],
      filters: model ? [{ name: 'whisper.cpp models', extensions: ['bin', 'gguf'] }, { name: 'All files', extensions: ['*'] }] : []
    });
    return choice.canceled ? null : choice.filePaths[0];
  });
  handle('speech-status', async () => {
    await ready();
    const languages = settings.speechLanguages;
    try {
      const { language, warning, model } = await speechConfig(process.env, settings);
      return { ready: true, language, languages, warning, model };
    } catch (err) { return { ready: false, problem: err.message, languages }; }
  });
  handle('speech-ready', async () => {
    await ready();
    await speechConfig(process.env, settings);
    if (process.platform === 'darwin' && !await systemPreferences.askForMediaAccess('microphone')) {
      throw new Error('Allow Electron microphone access in System Settings → Privacy & Security.');
    }
    return { microphone: settings.microphone };
  });
  handle('transcribe', async function (audio, recording) {
    if (decoding) throw new Error('Transcription already running.');
    const owner = this, controller = new AbortController(), cancel = () => controller.abort();
    decoding = { owner, recording, controller };
    owner?.once('closed', cancel);
    try { return await recognizer.decode(audio, await speechConfig(process.env, settings), controller.signal); }
    finally { owner?.off('closed', cancel); decoding = null; }
  });
  handle('speech-discard', function (recording) {
    if (decoding?.owner === this && decoding.recording === recording) decoding.controller.abort();
  });

  // ── Agent: Sign in with ChatGPT and the model loop (agent.cjs) ──
  // Only Continue with ChatGPT and a question asked in the Agent view reach the network. The credential is sealed
  // with the system keyring; where there is none (safeStorage falls back to a fixed key), it isn't written at all.
  const agentFile = path.join(app.getPath('userData'), 'agent.json');      // this installation's device ID and model
  const credentialFile = path.join(app.getPath('userData'), 'chatgpt.bin'); // the sealed sign-in
  const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  let agentPrefs = null;
  const savePrefs = () => writeJson(agentFile, agentPrefs, { pretty: true });
  async function prefs() {
    if (agentPrefs) return agentPrefs;
    try { agentPrefs = JSON.parse(await fs.readFile(agentFile, 'utf8')); } catch { agentPrefs = {}; }
    if (!agentPrefs || typeof agentPrefs !== 'object') agentPrefs = {};
    if (typeof agentPrefs.deviceId !== 'string' || !UUID.test(agentPrefs.deviceId)) { agentPrefs.deviceId = randomUUID(); await savePrefs(); }
    return agentPrefs;
  }
  const keyring = {
    available: async () => await safeStorage.isAsyncEncryptionAvailable()
      && !(process.platform === 'linux' && ['basic_text', 'unknown'].includes(safeStorage.getSelectedStorageBackend())),
    seal: text => safeStorage.encryptStringAsync(text),
    unseal: async data => (await safeStorage.decryptStringAsync(data)).result
  };
  const auth = agent.chatgpt({
    file: credentialFile,
    keyring,
    deviceId: () => agentPrefs.deviceId,
    open: url => {
      if (!url.startsWith(`${agent.ENDPOINTS.authorize}?`)) throw new Error('Unexpected sign-in address.');
      return shell.openExternal(url);
    },
    fetch: (url, init) => net.fetch(url, init)
  });
  const toolServers = new Map();
  const toolServer = p => {
    if (!toolServers.has(p)) toolServers.set(p, agent.mcpServer(binary('parc-server'), ['--vault', p, '--mcp', '--read-only']));
    return toolServers.get(p);
  };
  // GitHub Copilot: sign-in with GitHub (device flow), and Copilot's runtime with its data in parc's user data.
  // GitHub's code page: opened at sign-in, and again from the Agent view; only ever a page on GitHub's own host.
  let devicePage = null;
  const openDevicePage = url => {
    const u = new URL(url);
    const github = new URL(copilot.GITHUB.device);
    if (u.protocol !== github.protocol || u.host !== github.host) throw new Error('Unexpected sign-in address.');
    devicePage = u.toString();
    return shell.openExternal(devicePage);
  };
  const gitHub = copilot.github({
    file: path.join(app.getPath('userData'), 'github.bin'), keyring, fetch: (url, init) => net.fetch(url, init), open: openDevicePage
  });
  const copilotRuntime = copilot.copilotRuntime({
    auth: gitHub, sdk: () => require('@microsoft/copilot-sdk'),
    home: path.join(app.getPath('userData'), 'copilot'), work: path.join(app.getPath('userData'), 'copilot', 'work')
  });
  const PROVIDERS = ['chatgpt', 'copilot'];
  const readPage = (p, id, file, part) => store(p).attachmentText(id, file, { from: part, to: part, readyOnly: true });
  const bot = agent.harness({
    attachment: readPage,
    auth, server: toolServer, read: (p, id) => store(p).get(id), fetch: (url, init) => net.fetch(url, init),
    settings: { load: prefs, save: async changes => { Object.assign(await prefs(), changes); await savePrefs(); } },
    store: agent.chatStore(path.join(app.getPath('userData'), 'chats')), // saved chats, on this computer only
    copilot: copilotRuntime
  });
  const chatsChanged = () => window?.webContents.send('agent-chats-changed');
  // Errors the Agent view acts on (signed out, cancelled) come back as values: a thrown error loses its fields.
  const outcome = err => ({ error: err.message, signedOut: !!err.signedOut, cancelled: !!err.cancelled });
  const chatId = id => { if (typeof id !== 'string' || !/^[A-Za-z0-9_-]{1,64}$/.test(id)) throw new Error('Invalid chat'); return id; };
  const provider = p => { if (!PROVIDERS.includes(p)) throw new Error('Unknown provider'); return p; };
  // Both accounts, and the provider new chats start on.
  handle('agent-status', async () => {
    const [chatgpt, copilot] = await Promise.all([auth.status(), gitHub.status()]);
    return { chatgpt, copilot, provider: PROVIDERS.includes((await prefs()).provider) ? agentPrefs.provider : 'chatgpt' };
  });
  handle('agent-set-provider', async p => { (await prefs()).provider = provider(p); await savePrefs(); });
  // The code to type at GitHub goes to the window as soon as GitHub gives it; the call resolves once signed in.
  handle('copilot-sign-in', async function () {
    const sender = this?.webContents;
    try {
      const s = await gitHub.signIn(code => { if (!sender?.isDestroyed()) sender.send('copilot-code', code); });
      this?.focus();
      return s;
    } catch (err) { this?.focus(); return outcome(err); }
  });
  handle('copilot-cancel-sign-in', () => gitHub.cancel());
  handle('copilot-open', () => devicePage && shell.openExternal(devicePage));
  handle('copilot-sign-out', async () => { await copilotRuntime.signedOut(); return gitHub.signOut(); });
  handle('agent-sign-in', async function () {
    await prefs();
    try { const s = await auth.signIn(); this?.focus(); return s; } catch (err) { this?.focus(); return outcome(err); }
  });
  handle('agent-cancel-sign-in', () => auth.cancel());
  handle('agent-sign-out', async () => { bot.signedOut(); return auth.signOut(); });
  handle('agent-models', async (force, p = 'chatgpt') => {
    provider(p);
    try { return { models: await bot.models(force === true, p), model: await bot.model(p) }; } catch (err) { return outcome(err); }
  });
  handle('agent-set-model', (id, p = 'chatgpt') => bot.setModel(String(id), provider(p)));
  // One question. vaults: the opened vaults in view, for a new chat (a saved chat keeps its own); subject: { vault, id }
  // of the fragment the user has open, or null.
  handle('agent-ask', async function (chat, { text, vaults: paths, subject, pins, connection, provider: wanted = 'chatgpt' } = {}) {
    chatId(chat);
    const on = (await bot.providerOf(chat)) || provider(wanted);
    if (typeof text !== 'string' || !text.trim() || text.length > 20000) throw new Error('Ask in up to 20,000 characters.');
    paths = (await bot.vaultsOf(chat)) || paths;
    if (!Array.isArray(paths) || !paths.length || paths.length > 32) throw new Error('Choose the vaults to ask about.');
    const gone = paths.find(p => !stores.has(p));
    if (gone) return { error: `This chat searches ${gone}, which isn’t open in parc any more. Open that vault to go on.` };
    // Display names can be full machine paths when two folders have the same name.
    // Use a stable scope ordinal to disambiguate those in a provider request instead.
    const scope = paths.map((p, i) => { store(p); const name = label(p); return { path: p,
      name: paths.some(q => q !== p && label(q) === name) ? `Vault ${i + 1}: ${name}` : name }; });
    if (subject != null) {
      if (!scope.some(v => v.path === subject.vault) || typeof subject.id !== 'string' || !/^[0-9A-HJKMNP-TV-Z]{26}$/.test(subject.id)) throw new Error('Invalid fragment');
      subject = { vault: subject.vault, id: subject.id };
    }
    const sender = this?.webContents;
    try {
      const summary = await bot.ask(chat, { text: text.trim(), vaults: scope, subject: subject || null, pins, connection: connection === true, provider: on }, event => { if (!sender?.isDestroyed()) sender.send('agent-event', { chat, ...event }); });
      chatsChanged();
      return { ok: true, chat: summary };
    } catch (err) { return outcome(err); }
  });
  handle('agent-review', (id, index, p) => { store(p); return bot.review(chatId(id), index, p, readPage); });
  handle('agent-accept', (id, index, p) => { store(p); return bot.accept(chatId(id), index, p, readPage, (v, note) => store(v).save(note)); });
  handle('agent-stop', chat => bot.stop(chatId(chat)));
  handle('agent-forget', chat => bot.forget(chatId(chat)));
  handle('agent-analyze', async function ({ vault: vp, id, filename = null } = {}) {
    await ready();
    if (!stores.has(vp) || !ULID_RE.test(id)) throw new Error('Invalid fragment');
    const [cg, gh, p] = await Promise.all([auth.status(), gitHub.status(), prefs()]);
    const pref = PROVIDERS.includes(p.provider) ? p.provider : 'chatgpt';
    const on = (pref === 'copilot' && gh.signedIn) ? 'copilot' : cg.signedIn ? 'chatgpt' : gh.signedIn ? 'copilot' : null;
    if (!on) return { error: 'Sign in with ChatGPT or GitHub Copilot in the Agent view first.', signedOut: true };
    const named = vaults().find(v => v.path === vp);
    try {
      return await bot.analyze({ vault: { path: vp, name: named?.name || label(vp) }, id, filename, provider: on });
    } catch (err) { return outcome(err); }
  });
  handle('agent-analyze-stop', key => bot.stopAnalyze(String(key || '')));
  handle('agent-chats', () => bot.chats());
  handle('agent-chat', id => bot.chat(chatId(id)));
  handle('agent-delete-chat', async id => { await bot.remove(chatId(id)); chatsChanged(); });
  handle('agent-restore-chat', async id => { await bot.restore(chatId(id)); chatsChanged(); });
  // The workspace starts (or reloads) with no chats: whatever main still holds belongs to a page that is gone.
  handle('agent-reset', () => bot.reset());

  ready().then(applyShortcut, () => {});
  if (process.argv.includes(QUICK)) openCapture(); else openWindow();
  app.on('second-instance', (_event, argv) => {
    if (argv.includes(QUICK)) return openCapture();
    if (!window) return openWindow();
    if (window.isMinimized()) window.restore();
    window.focus();
  });
  app.on('activate', () => { if (!window) openWindow(); });
});
app.on('window-all-closed', () => { if (process.platform !== 'darwin') app.quit(); });
