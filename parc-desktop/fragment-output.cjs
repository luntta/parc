// The renderer only identifies a saved revision. Native dialogs, destinations
// and the isolated print window are owned by the main process.
const { randomUUID } = require('node:crypto');
const path = require('node:path');
const { writeAtomic } = require('./files.cjs');

function documentFilename(title, extension) {
  const clean = title.replace(/[<>:"/\\|?*\x00-\x1f\x7f]/g, ' ').trim().replace(/^\.+/, '').trim();
  let stem = [...clean].slice(0, 60).join('').replace(/[ .]+$/, '') || 'Fragment';
  if (/^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|$)/i.test(stem)) stem = '_' + stem;
  return stem + '.' + extension;
}

async function outputFragment({ owner, mode, dirty, read, dialog, print, write = writeAtomic }) {
  if (!['export', 'pdf', 'print'].includes(mode)) throw new Error('Unknown document action.');
  const verb = mode === 'print' ? 'Print' : 'Export';
  if (dirty) {
    const { response } = await dialog.showMessageBox(owner, {
      type: 'question', message: verb + ' the last saved version?',
      detail: 'Your unsaved edits will stay in the editor. Save them first to include them.',
      buttons: ['Cancel', verb + ' saved version'], cancelId: 0, defaultId: 0, noLink: true
    });
    if (response !== 1) return false;
  }
  const doc = await read();
  if (owner.isDestroyed()) return false;
  if (mode === 'print') {
    try { return await print(owner, doc.html, 'print') ? 'print' : false; }
    catch (err) {
      if (owner.isDestroyed()) return false;
      if (!/failed to enumerate printers|no (?:available )?printers/i.test(err.message)) throw err;
      const { response } = await dialog.showMessageBox(owner, {
        type: 'question', message: 'Parc couldn’t list your printers.',
        detail: 'You can still save this fragment as a PDF without a printer.',
        buttons: ['Cancel', 'Save as PDF…'], cancelId: 0, defaultId: 1, noLink: true
      });
      if (response !== 1 || owner.isDestroyed()) return false;
      mode = 'pdf'; // Use the same reviewed snapshot; do not retry the print job.
    }
  }
  const pdf = mode === 'pdf', extensions = pdf ? ['pdf'] : ['html', 'htm'];
  const choice = await dialog.showSaveDialog(owner, {
    title: pdf ? 'Save fragment as PDF' : 'Export saved fragment as HTML',
    defaultPath: documentFilename(doc.title, extensions[0]),
    filters: [{ name: pdf ? 'PDF document' : 'HTML document', extensions }]
  });
  if (choice.canceled || !choice.filePath || owner.isDestroyed()) return false;
  if (!extensions.includes(path.extname(choice.filePath).slice(1).toLowerCase())) {
    throw new Error(pdf ? 'Choose a filename ending in .pdf.' : 'Choose a filename ending in .html or .htm.');
  }
  const data = pdf ? await print(owner, doc.html, 'pdf') : doc.html;
  if (data === false || owner.isDestroyed()) return false;
  await write(choice.filePath, data);
  return mode;
}

// Serve the snapshot from memory, not a local temp file or the workspace.
// Use a private, non-persistent session without the app's attachment protocol.
function documentPrinter(BrowserWindow, session) {
  const pages = new Map();
  let ses;
  return async (owner, html, mode) => {
    if (!ses) {
      ses = session.fromPartition('parc-print', { cache: false });
      ses.setPermissionRequestHandler((_wc, _permission, callback) => callback(false));
      ses.protocol.handle('parc-print', req => pages.has(req.url)
        ? new Response(pages.get(req.url), { headers: { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' } })
        : new Response(null, { status: 404 }));
    }
    const url = 'parc-print://document/' + randomUUID();
    const win = new BrowserWindow({ parent: owner, show: false, webPreferences: {
      session: ses, sandbox: true, contextIsolation: true, nodeIntegration: false, javascript: false
    } });
    const close = () => { if (!win.isDestroyed()) win.destroy(); };
    owner.once('closed', close);
    try {
      win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
      win.webContents.on('will-navigate', event => event.preventDefault());
      pages.set(url, html);
      await win.loadURL(url);
      if (win.isDestroyed()) return false;
      if (mode === 'pdf') return await win.webContents.printToPDF({ preferCSSPageSize: true });
      return await new Promise((resolve, reject) => {
        win.once('closed', () => resolve(false));
        win.webContents.print({ silent: false }, (ok, reason) => {
          if (ok) resolve(true);
          else if (/cancel/i.test(reason)) resolve(false);
          else reject(new Error(reason || 'Printing failed.'));
        });
      });
    } finally { pages.delete(url); owner.off('closed', close); close(); }
  };
}

module.exports = { outputFragment, documentPrinter };
