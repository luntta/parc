const { readFileSync } = require('node:fs');
const { writeAtomicSync } = require('./files.cjs');

// Native Wayland doesn't expose global window coordinates. Explicit X11 (including XWayland) does.
function canPlaceWindow(platform, env, ozone) {
  if (platform !== 'linux' || ozone === 'x11') return true;
  return ozone !== 'wayland' && !env.WAYLAND_DISPLAY && env.XDG_SESSION_TYPE !== 'wayland';
}

const validSize = b => Number.isSafeInteger(b?.width) && b.width > 0 && Number.isSafeInteger(b.height) && b.height > 0;
const validPosition = b => Number.isSafeInteger(b?.x) && Number.isSafeInteger(b.y);
const clamp = (n, min, max) => Math.max(min, Math.min(n, max));
function overlap(a, b) {
  const width = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
  const height = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
  return Math.max(0, width) * Math.max(0, height);
}

function workspaceWindow(file, screen, canPlace) {
  let saved;
  try { saved = JSON.parse(readFileSync(file, 'utf8')); } catch { /* first launch or unreadable state */ }
  const normal = validSize(saved?.bounds) ? saved.bounds : { width: 1200, height: 800 };
  const positioned = canPlace && validPosition(normal);
  let area = screen.getPrimaryDisplay().workArea;
  let best = 0;
  if (positioned) {
    for (const { workArea } of screen.getAllDisplays()) {
      const score = overlap(normal, workArea);
      if (score > best) { area = workArea; best = score; }
    }
  }
  const minWidth = Math.min(640, area.width), minHeight = Math.min(480, area.height);
  const width = clamp(normal.width, minWidth, area.width), height = clamp(normal.height, minHeight, area.height);
  const options = { width, height, minWidth, minHeight };
  if (positioned) {
    // If the old display is gone, center on the primary one; keep the whole window in its work area.
    options.x = best ? clamp(normal.x, area.x, area.x + area.width - width) : area.x + Math.floor((area.width - width) / 2);
    options.y = best ? clamp(normal.y, area.y, area.y + area.height - height) : area.y + Math.floor((area.height - height) / 2);
  }

  function attach(win) {
    const bounds = { width, height };
    if (positioned) { bounds.x = options.x; bounds.y = options.y; }
    let maximized = saved?.maximized === true, timer, lastWrite;
    win.once('ready-to-show', () => {
      function remember() {
        if (win.isMinimized() || win.isFullScreen()) return;
        maximized = win.isMaximized();
        // Some X11 window managers briefly report maximized dimensions even in getNormalBounds().
        // Keep the last normal rectangle instead of measuring the maximized window at quit.
        if (maximized) return;
        const b = win.getNormalBounds();
        if (!validSize(b)) return;
        bounds.width = b.width; bounds.height = b.height;
        if (canPlace && validPosition(b)) { bounds.x = b.x; bounds.y = b.y; }
      }
      function flush() {
        clearTimeout(timer);
        remember();
        const data = JSON.stringify({ bounds, maximized });
        if (data !== lastWrite) {
          try { writeAtomicSync(file, data); lastWrite = data; } catch { /* geometry is best effort */ }
        }
      }
      const later = () => { clearTimeout(timer); timer = setTimeout(flush, 250); };
      // Measure a drag before a subsequent maximize. Only the write to disk needs to be debounced.
      for (const event of ['move', 'resize']) win.on(event, () => { remember(); later(); });
      for (const event of ['restore', 'leave-full-screen']) win.on(event, later);
      win.on('maximize', () => { maximized = true; later(); });
      win.on('unmaximize', () => { maximized = false; later(); });
      win.on('close', flush); // quit can arrive before the last move/resize has settled
      win.once('closed', () => clearTimeout(timer));
      if (maximized) win.maximize();
      win.show();
    });
  }
  return { options, attach };
}

function zoomShortcut(input, platform) {
  if (input.type !== 'keyDown' || input.isComposing || input.alt) return;
  if (platform === 'darwin' ? !input.meta || input.control : !input.control || input.meta) return;
  // Use the character, not its US key position. "+" and "0" need Shift on some layouts.
  switch (input.key) {
    case '+': case '=': return 'in';
    case '-': return 'out';
    case '0': return 'reset';
  }
}

function zoomWorkspace(contents, direction) {
  // Match Electron's View menu: one zoom level is a factor of 1.2. Reset is always actual size.
  switch (direction) {
    case 'in': contents.zoomFactor = Math.min(5, contents.zoomFactor * 1.2); break;
    case 'out': contents.zoomFactor = Math.max(0.25, contents.zoomFactor / 1.2); break;
    case 'reset': contents.zoomFactor = 1; break;
    default: throw new Error('Unknown workspace zoom command');
  }
}

module.exports = { canPlaceWindow, workspaceWindow, zoomShortcut, zoomWorkspace };
