// Saves from the CLI, the TUI, another window or a git pull land in fragments/, schemas/ or config.yml; this tells
// the workspace which vault changed so it can refresh its list and notice when an open fragment moved on under it.
// A write made by the main workspace records the revision its writer acknowledged: parc's fingerprint of the exact
// bytes it wrote. The watcher's echo of that write is suppressed only while the file still holds those bytes, so an
// outside edit is reported even when it lands between the write and its reply, or in the same millisecond.
const { watch: fsWatch } = require('node:fs');
const fs = require('node:fs/promises');
const path = require('node:path');

const OWN_FOR = 5000;      // how long a recorded write may still explain an event
const SETTLE = 150;        // events closer together than this are one change
const INBOX_SETTLE = 350;  // a file being copied into inbox/ fires many events
const ignored = name => name && (name.startsWith('.') || name.endsWith('.tmp'));
const partial = name => name && (name.startsWith('.') || /\.(part|crdownload|tmp)$/i.test(name));

/** parc's revision of a file's bytes (parc-core `fragment::content_revision`): FNV-1a 64, as 16 hex digits. */
function contentRevision(bytes) {
  // 64-bit arithmetic in two 32-bit halves; every intermediate stays below 2^53, so it is exact.
  let hi = 0xcbf29ce4, lo = 0x84222325;
  for (let i = 0; i < bytes.length; i++) {
    lo = (lo ^ bytes[i]) >>> 0;
    // × 0x100000001b3 = × 2^40 + × 0x1b3: lo × 2^40 adds lo × 2^8 to the high half; hi × 2^40 overflows.
    const low = lo * 0x1b3;
    hi = (hi * 0x1b3 + Math.floor(low / 0x100000000) + lo * 0x100) >>> 0;
    lo = low >>> 0;
  }
  return hi.toString(16).padStart(8, '0') + lo.toString(16).padStart(8, '0');
}

/** The revision of the file now; null when it is missing, undefined when it can't be read. */
async function fileRevision(file) {
  try { return contentRevision(await fs.readFile(file)); }
  catch (err) { return err.code === 'ENOENT' ? null : undefined; }
}

/**
 * changed(vault, kind): kind 'fragments' or 'schemas' (schemas/ or config.yml), not caused by recorded own writes.
 * inbox(vault): something landed in the vault's inbox/.
 */
function vaultWatcher({ changed, inbox, watch = fsWatch }) {
  const watchers = new Map();  // vault → { close(), ensureInbox() }
  const ownWrites = new Map(); // vault → Map<relPath, { revision: string | null, at: number }>

  /**
   * Record a write this app made to `rel`. `written` is the revision the writer acknowledged, or null when the write
   * removed the file. Leave it out only when the reply names no revision: the file is then fingerprinted as it is now,
   * which can mistake an outside edit made before this call for the app's own.
   */
  async function recordOwn(vault, rel, written) {
    const revision = written === undefined ? await fileRevision(path.join(vault, rel)) : written;
    if (revision === undefined) return;
    if (!ownWrites.has(vault)) ownWrites.set(vault, new Map());
    ownWrites.get(vault).set(rel, { revision, at: Date.now() });
  }
  // True when every file in the batch is as this app's own last write of it left it.
  async function isOnlyOwn(vault, batch) {
    if (!batch.size || batch.has(null)) return false;
    const known = ownWrites.get(vault);
    if (!known?.size) return false;
    const now = Date.now();
    for (const [k, v] of known) if (now - v.at > OWN_FOR) known.delete(k);
    for (const rel of batch) {
      const entry = known.get(rel);
      if (!entry) return false;
      if (await fileRevision(path.join(vault, rel)) !== entry.revision) { known.delete(rel); return false; }
    }
    return true;
  }

  function start(p) {
    if (watchers.has(p)) return;
    const handles = [];
    let fragTimer, schemaTimer, inboxTimer, cw = null, iw = null, closed = false;
    const pendingFrags = new Set(), pendingSchemas = new Set();
    const notify = (kind, pending) => {
      const batch = new Set(pending);
      pending.clear();
      isOnlyOwn(p, batch).then(own => { if (!own && !closed) changed(p, kind); }, () => { if (!closed) changed(p, kind); });
    };
    const fragmentEvent = rel => { pendingFrags.add(rel); clearTimeout(fragTimer); fragTimer = setTimeout(() => notify('fragments', pendingFrags), SETTLE); };
    const schemaEvent = rel => { pendingSchemas.add(rel); clearTimeout(schemaTimer); schemaTimer = setTimeout(() => notify('schemas', pendingSchemas), SETTLE); };
    try {
      const fw = watch(path.join(p, 'fragments'), (_event, name) => { if (!ignored(name)) fragmentEvent(name ? `fragments/${name}` : null); });
      fw.on('error', () => close());
      handles.push(fw);
    } catch { return; } // no fragments/ yet: the next request to this vault tries again
    try {
      const sw = watch(path.join(p, 'schemas'), (_event, name) => { if (!ignored(name)) schemaEvent(name ? `schemas/${name}` : null); });
      sw.on('error', () => sw.close());
      handles.push(sw);
    } catch { /* optional */ }
    // config.yml is replaced by a rename on save, which ends a watch on the file itself: watch the new one.
    function watchConfig() {
      if (closed) return;
      try {
        cw = watch(path.join(p, 'config.yml'), event => {
          schemaEvent('config.yml');
          if (event === 'rename') { cw?.close(); cw = null; setTimeout(watchConfig, 50); }
        });
        cw.on('error', () => { cw?.close(); cw = null; });
      } catch { /* optional */ }
    }
    function ensureInbox() {
      if (closed || iw) return;
      try {
        iw = watch(path.join(p, 'inbox'), (_event, name) => {
          if (partial(name)) return;
          clearTimeout(inboxTimer);
          inboxTimer = setTimeout(() => { if (!closed) inbox(p); }, INBOX_SETTLE);
        });
        iw.on('error', () => { try { iw?.close(); } catch { /* ignore */ } iw = null; });
      } catch { /* inbox/ may not exist yet on older vaults */ }
    }
    function close() {
      closed = true;
      clearTimeout(fragTimer); clearTimeout(schemaTimer); clearTimeout(inboxTimer);
      for (const h of [...handles, cw, iw]) { try { h?.close(); } catch { /* ignore */ } }
      watchers.delete(p);
    }
    watchConfig();
    ensureInbox();
    watchers.set(p, { close, ensureInbox });
  }

  return {
    watch: start,
    watching: p => watchers.has(p),
    ensureInbox: p => watchers.get(p)?.ensureInbox(),
    recordOwn,
    close(p) { watchers.get(p)?.close(); ownWrites.delete(p); },
    closeAll() { for (const w of [...watchers.values()]) w.close(); }
  };
}

module.exports = { vaultWatcher, contentRevision, OWN_FOR };
