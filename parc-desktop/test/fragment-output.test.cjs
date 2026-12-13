const test = require('node:test');
const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const { outputFragment, documentPrinter } = require('../fragment-output.cjs');

const owner = { isDestroyed: () => false };
const unused = () => assert.fail('unexpected document action');
const doc = { title: '../Quarter / Two', html: '<main>Saved</main>' };
test('an unsaved edit can cancel before reading, writing or printing', async () => {
  for (const mode of ['export', 'pdf', 'print']) {
    assert.equal(await outputFragment({ owner, mode, dirty: true, read: unused, print: unused, write: unused,
      dialog: { showSaveDialog: unused, showMessageBox: async (_win, options) => ({ response: options.cancelId }) }
    }), false);
  }
});
test('native chooser cancellation writes nothing; success writes just the saved HTML to the chosen file', async () => {
  const writeCalls = [];
  let canceled = true;
  const run = () => outputFragment({ owner, mode: 'export', dirty: true, read: async () => doc, print: unused,
    write: (...args) => writeCalls.push(args), dialog: {
      showMessageBox: async () => ({ response: 1 }),
      showSaveDialog: async (w, opts) => {
        assert.equal(w, owner); assert.ok(!opts.defaultPath.includes('/')); assert.match(opts.defaultPath, /\.html$/);
        return { canceled, filePath: '/chosen/doc.html' };
      }
    }
  });
  assert.equal(await run(), false); assert.deepEqual(writeCalls, []);
  canceled = false; assert.equal(await run(), 'export'); assert.deepEqual(writeCalls, [['/chosen/doc.html', doc.html]]);
});

test('PDF export checks the destination before rendering; a canceled save or failed render writes nothing', async () => {
  const calls = [], writes = [], bytes = Buffer.from('%PDF-test');
  let filePath, fail = false;
  const run = () => outputFragment({ owner, mode: 'pdf', read: async () => doc,
    dialog: { showMessageBox: unused, showSaveDialog: async (_win, opts) => {
      assert.match(opts.defaultPath, /^[^/]+\.pdf$/); assert.deepEqual(opts.filters[0].extensions, ['pdf']);
      return { filePath, canceled: !filePath };
    } },
    print: async (w, html, mode) => {
      assert.equal(w, owner); assert.equal(html, doc.html); assert.equal(mode, 'pdf');
      calls.push(mode); if (fail) throw new Error('Rendering failed'); return bytes;
    }, write: (...args) => writes.push(args)
  });
  assert.equal(await run(), false);
  filePath = '/chosen/doc.html'; await assert.rejects(run(), /ending in .pdf/); assert.deepEqual(calls, []);
  filePath = '/chosen/doc.PDF'; fail = true; await assert.rejects(run(), /Rendering failed/); assert.deepEqual(writes, []);
  fail = false; assert.equal(await run(), 'pdf'); assert.deepEqual(writes, [[filePath, bytes]]);
});

test('unavailable printers offer the same saved snapshot as PDF, only if accepted', async () => {
  let response = 0, reads = 0;
  const modes = [], writes = [];
  const run = () => outputFragment({ owner, mode: 'print', read: async () => ({ ...doc, html: 'snapshot ' + ++reads }),
    dialog: { showMessageBox: async () => ({ response }), showSaveDialog: async () => ({ filePath: '/chosen/doc.pdf' }) },
    print: async (_w, html, mode) => {
      modes.push([html, mode]);
      if (mode === 'print') throw new Error('Failed to enumerate printers');
      return Buffer.from('%PDF-test');
    }, write: (...args) => writes.push(args)
  });
  assert.equal(await run(), false); assert.deepEqual(writes, []);
  response = 1; assert.equal(await run(), 'pdf');
  assert.deepEqual(modes, [['snapshot 1','print'], ['snapshot 2','print'], ['snapshot 2','pdf']]); assert.equal(writes.length, 1);
});

test('ordinary print success, cancellation and other errors never open the PDF chooser', async () => {
  const run = print => outputFragment({ owner, mode: 'print', read: async () => doc, print,
    dialog: { showMessageBox: unused, showSaveDialog: unused }, write: unused });
  assert.equal(await run(async () => true), 'print');
  assert.equal(await run(async () => false), false);
  await assert.rejects(run(async () => { throw new Error('Print job failed'); }), /Print job failed/);
});

test('print uses a disposable, unprivileged window; cancellation and errors release its in-memory page', async () => {
  const owner = new EventEmitter(), pages = [];
  let handle, printed = 0, destroyed = 0, reason;
  const partition = { setPermissionRequestHandler() {}, protocol: { handle: (_scheme, fn) => { handle = fn; } } };
  class Window extends EventEmitter {
    constructor(opts) {
      super(); assert.equal(opts.parent, owner); assert.equal(opts.webPreferences.javascript, false);
      assert.equal(opts.webPreferences.sandbox, true); assert.ok(!opts.webPreferences.preload);
      this.webContents = Object.assign(new EventEmitter(), {
        setWindowOpenHandler() {}, print: (options, cb) => {
          assert.equal(options.silent, false); ++printed; cb(!reason, reason);
        }
      });
    }
    async loadURL(url) { pages.push(url); assert.equal(await handle({ url }).text(), doc.html); }
    isDestroyed() { return this.closed; }
    destroy() { this.closed = true; ++destroyed; this.emit('closed'); }
  }
  const print = documentPrinter(Window, { fromPartition: (name) => {
    assert.ok(!name.startsWith('persist:')); return partition;
  } });
  assert.equal(await print(owner, doc.html), true);
  reason = 'Print job canceled'; assert.equal(await print(owner, doc.html), false);
  reason = 'Invalid printer settings'; await assert.rejects(print(owner, doc.html), /Invalid printer settings/);
  assert.equal(printed, 3); assert.equal(destroyed, 3);
  assert.ok(pages.every(url => handle({ url }).status === 404)); assert.equal(owner.listenerCount('closed'), 0);
});
