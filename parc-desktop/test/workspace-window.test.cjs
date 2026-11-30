const test = require('node:test');
const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { canPlaceWindow, workspaceWindow, zoomShortcut, zoomWorkspace } = require('../workspace-window.cjs');

test('workspace zoom uses the platform modifier and the typed character, not the physical US key', () => {
  for (const [platform, modifier] of [['linux', 'control'], ['darwin', 'meta']]) {
    const key = (key, extra = {}) => zoomShortcut({ type: 'keyDown', key, [modifier]: true, ...extra }, platform);
    assert.equal(key('+', { shift: true, code: 'Equal' }), 'in');
    assert.equal(key('+', { code: 'NumpadAdd' }), 'in');
    assert.equal(key('='), 'in');
    assert.equal(key('-'), 'out');
    assert.equal(key('0', { shift: true }), 'reset');
    for (const extra of [{ type: 'keyUp' }, { [modifier]: false }, { isComposing: true }, { alt: true }, { control: true, meta: true }]) {
      assert.equal(key('+', extra), undefined);
    }
    assert.equal(key(')', { shift: true, code: 'Digit0' }), undefined);
  }
});

test('zoom steps are bounded, reversible, and reset to actual size', () => {
  const contents = { zoomFactor: 1 };
  zoomWorkspace(contents, 'in'); assert.equal(contents.zoomFactor, 1.2);
  zoomWorkspace(contents, 'out'); assert.equal(contents.zoomFactor, 1);
  for (let i = 0; i < 25; i++) zoomWorkspace(contents, 'out');
  assert.equal(contents.zoomFactor, 0.25);
  for (let i = 0; i < 25; i++) zoomWorkspace(contents, 'in');
  assert.equal(contents.zoomFactor, 5);
  assert.throws(() => zoomWorkspace(contents, 0), /Unknown/);
  zoomWorkspace(contents, 'reset'); assert.equal(contents.zoomFactor, 1);
});

const primary = { x: 0, y: 24, width: 1440, height: 876 };
const left = { x: -1920, y: 0, width: 1920, height: 1080 };
const minimum = { minWidth: 640, minHeight: 480 };
function profile(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'parc-window-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'workspace-window.json');
  return {
    file,
    seed: (bounds, maximized = false) => fs.writeFileSync(file, JSON.stringify({ bounds, maximized })),
    read: () => JSON.parse(fs.readFileSync(file, 'utf8')),
    launch(areas = [primary, left], canPlace = true) {
      const geometry = workspaceWindow(file, {
        getPrimaryDisplay: () => ({ workArea: areas[0] }),
        getAllDisplays: () => areas.map(workArea => ({ workArea }))
      }, canPlace);
      const { x, y, width, height } = geometry.options;
      const win = Object.assign(new EventEmitter(), {
        options: geometry.options, normal: { x: x ?? 0, y: y ?? 0, width, height }, calls: [],
        getNormalBounds() { return this.normal; },
        isMaximized() { return this.max === true; },
        isMinimized() { return this.min === true; },
        isFullScreen() { return this.full === true; },
        maximize() { this.max = true; this.calls.push('maximize'); this.emit('maximize'); },
        show() { this.calls.push('show'); },
        close() { this.emit('close'); this.emit('closed'); }
      });
      geometry.attach(win);
      win.emit('ready-to-show');
      return win;
    }
  };
}

test('a fresh workspace restores normal bounds, including a display left of the primary', t => {
  const p = profile(t), win = p.launch();
  assert.deepEqual(win.options, { width: 1200, height: 800, ...minimum });
  assert.deepEqual(win.calls, ['show']);
  win.normal = { x: -1790, y: 75, width: 950, height: 720 };
  win.emit('resize'); win.close(); // close flushes even in the debounce interval
  assert.deepEqual(p.read(), { bounds: win.normal, maximized: false });
  assert.deepEqual(p.launch().options, { ...win.normal, ...minimum });
});

test('a maximized launch retains normal bounds for unmaximize; minimized and fullscreen are not restored', t => {
  const p = profile(t), normal = { x: 42, y: 80, width: 900, height: 600 };
  p.seed(normal, true);
  const win = p.launch();
  assert.deepEqual(win.options, { ...normal, ...minimum });
  assert.deepEqual(win.calls, ['maximize', 'show']);
  win.normal = { ...primary }; // X11 can return the maximized frame instead of the restore rectangle
  win.close();
  assert.deepEqual(p.read(), { bounds: normal, maximized: true });
  const minimized = p.launch();
  minimized.min = true; minimized.max = false; minimized.close();
  assert.deepEqual(p.read(), { bounds: normal, maximized: true });
  const restored = p.launch();
  restored.max = false; restored.emit('unmaximize'); restored.full = true; restored.close();
  assert.deepEqual(p.read(), { bounds: normal, maximized: false });
  assert.deepEqual(p.launch().calls, ['show']);
});

test('an unplugged display falls back to the primary; a partially visible window stays on its display', t => {
  const p = profile(t);
  p.seed({ x: -1800, y: 30, width: 1000, height: 700 }, true);
  const win = p.launch([primary]);
  assert.deepEqual(win.options, { x: 220, y: 112, width: 1000, height: 700, ...minimum });
  assert.deepEqual(win.calls, ['maximize', 'show']);
  win.close();
  p.seed({ x: -2040, y: 950, width: 1000, height: 700 });
  assert.deepEqual(p.launch().options, { x: -1920, y: 380, width: 1000, height: 700, ...minimum });
  const small = { x: 100, y: 24, width: 550, height: 435 };
  assert.deepEqual(p.launch([small]).options, { ...small, minWidth: 550, minHeight: 435 });
});

test('maximizing just after a move keeps the new normal rectangle without waiting for a disk write', t => {
  const p = profile(t), win = p.launch();
  const moved = { x: 100, y: 80, width: 700, height: 550 };
  win.normal = moved; win.emit('resize'); win.maximize();
  win.normal = { ...primary }; win.emit('resize'); win.close();
  assert.deepEqual(p.read(), { bounds: moved, maximized: true });
});

test('native Wayland leaves placement to the compositor rather than recording synthetic (0, 0)', t => {
  const wayland = { XDG_SESSION_TYPE: 'wayland', WAYLAND_DISPLAY: 'wayland-1' };
  assert.equal(canPlaceWindow('linux', wayland, 'auto'), false);
  assert.equal(canPlaceWindow('linux', {}, 'wayland'), false);
  assert.equal(canPlaceWindow('linux', wayland, 'x11'), true);
  assert.equal(canPlaceWindow('linux', { XDG_SESSION_TYPE: 'x11' }, ''), true);
  assert.equal(canPlaceWindow('darwin', {}, ''), true);
  const p = profile(t);
  p.seed({ x: -1800, y: 50, width: 820, height: 640 }, true);
  const win = p.launch([primary, left], false);
  assert.deepEqual(win.options, { width: 820, height: 640, ...minimum });
  assert.deepEqual(win.calls, ['maximize', 'show']);
  win.close();
  assert.deepEqual(p.read(), { bounds: { width: 820, height: 640 }, maximized: true });
});

test('bad profile data does not prevent launch; a move is checkpointed before close', async t => {
  const p = profile(t);
  for (const contents of ['{', 'null', '{"bounds":{"width":-1,"height":"oops","x":0,"y":0},"maximized":"yes"}']) {
    fs.writeFileSync(p.file, contents);
    const win = p.launch();
    assert.deepEqual(win.options, { width: 1200, height: 800, ...minimum });
    assert.deepEqual(win.calls, ['show']);
  }
  const win = p.launch();
  win.normal.x = 123; win.emit('move');
  await new Promise(r => setTimeout(r, 300));
  assert.deepEqual(p.read(), { bounds: win.normal, maximized: false });
  win.close();
});
