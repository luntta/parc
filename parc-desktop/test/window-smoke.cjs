// Run with node under Xvfb + a window manager. Each step cold-starts the real app in the same disposable profile.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const normal = { x: 80, y: 70, width: 850, height: 620 };

if (!process.versions.electron) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'parc-window-smoke-'));
  try {
    const file = path.join(dir, 'workspace-window.json');
    const env = { ...process.env, HOME: dir, XDG_CONFIG_HOME: dir, XDG_STATE_HOME: dir, XDG_CACHE_HOME: dir,
      PARC_MODELS_DIR: path.join(dir, 'models') };
    const launch = (step, ...args) => execFileSync(require('electron'), [__filename, dir, step, ...args],
      { env, stdio: 'inherit', timeout: 15000 });
    const read = () => JSON.parse(fs.readFileSync(file, 'utf8'));
    launch('set');
    assert.deepEqual(read(), { bounds: normal, maximized: false });
    launch('maximize');
    assert.deepEqual(read(), { bounds: normal, maximized: true });
    launch('unmaximize');
    assert.deepEqual(read(), { bounds: normal, maximized: false });
    fs.writeFileSync(file, JSON.stringify({ bounds: { ...normal, x: -30000 }, maximized: false }));
    launch('disconnected');
    const saved = { ...read(), maximized: true };
    fs.writeFileSync(file, JSON.stringify(saved));
    launch('quick', '--capture');
    assert.deepEqual(read(), saved, 'Quick Capture must not overwrite the workspace bounds');
    console.log('PASS: normal, maximized, disconnected display and independent Quick Capture launches');
  } finally { fs.rmSync(dir, { recursive: true, force: true, maxRetries: 3 }); }
} else {
  const { app, BrowserWindow, screen } = require('electron');
  const [, , dir, step] = process.argv;
  assert.ok(path.basename(dir).startsWith('parc-window-smoke-'));
  app.setPath('userData', dir);
  app.commandLine.appendSwitch('password-store', 'basic');
  app.commandLine.appendSwitch('ozone-platform', 'x11');
  require('../main.cjs');
  const waitFor = async (fn, label) => {
    for (let i = 0; i < 100; i++) { if (fn()) return; await new Promise(r => setTimeout(r, 40)); }
    throw new Error('Timed out: ' + label);
  };
  app.whenReady().then(async () => {
    const [win] = BrowserWindow.getAllWindows();
    await waitFor(() => win.isVisible(), 'window shown');
    if (step === 'set') {
      win.setBounds(normal);
    } else if (step === 'maximize') {
      assert.deepEqual(win.getBounds(), normal);
      win.maximize();
      await waitFor(() => win.isMaximized(), 'maximize');
    } else if (step === 'unmaximize') {
      await waitFor(() => win.isMaximized(), 'reopened maximized');
      win.unmaximize();
      await waitFor(() => !win.isMaximized(), 'unmaximize');
    } else if (step === 'disconnected') {
      const { x, y, width, height } = screen.getPrimaryDisplay().workArea, b = win.getBounds();
      assert.equal(b.width, normal.width); assert.equal(b.height, normal.height);
      assert.ok(b.x >= x && b.y >= y && b.x + b.width <= x + width && b.y + b.height <= y + height);
    } else if (step === 'quick') {
      assert.deepEqual(win.getSize(), [620, 440]);
      assert.equal(win.isMaximized(), false);
    }
    win.close();
  }).catch(err => { console.error(step, err); app.exit(1); });
}
