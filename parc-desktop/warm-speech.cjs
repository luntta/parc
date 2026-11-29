// One private pipe to libwhisper, one decode in flight. Never start a network service.
const { spawn } = require('node:child_process');
const path = require('node:path');
const fs = require('node:fs');
const { transcribe, checkWav } = require('./backend.cjs');

function warmSpeech({ worker = path.join(__dirname, 'native', 'parc-speech-worker'), launch = spawn,
  fallback = (wav, config, signal) => transcribe(wav, config, undefined, signal), idleMs = 60000 } = {}) {
  let child, key, waiting, timer, running = false;
  function close(reason = new Error('Speech worker stopped.')) {
    clearTimeout(timer);
    const old = child; child = null; key = null;
    old?.kill('SIGKILL'); waiting?.reject(reason); waiting = null;
  }
  function start(config, nextKey) {
    close();
    const c = child = launch(worker, [config.model, config.language], { cwd: path.dirname(worker), stdio: ['pipe', 'pipe', 'ignore'] });
    key = nextKey;
    const fail = () => { if (child === c) close(); };
    c.on('error', fail); c.on('exit', fail); c.stdin.on('error', fail);
    let buf = Buffer.alloc(0);
    c.stdout.on('data', chunk => {
      if (child !== c) return;
      buf = Buffer.concat([buf, chunk]);
      if (buf.length < 4) return;
      const n = buf.readUInt32LE();
      if (!waiting || n > 1048576 || buf.length > n + 4) return fail();
      if (buf.length < n + 4) return;
      const done = waiting; waiting = null; done.resolve(buf.toString('utf8', 4).trim()); buf = Buffer.alloc(0);
    });
  }
  async function decode(audio, config, signal) {
    checkWav(audio);
    if (running) throw new Error('Transcription already running.');
    signal?.throwIfAborted();
    running = true;
    const cancel = () => close(new Error('Recording discarded.'));
    try {
      // A user-selected custom CLI must still be honored.
      if (config.command !== 'whisper-cli' || !fs.existsSync(worker)) return await fallback(audio, config, signal);
      const next = JSON.stringify([config.model, config.language, fs.statSync(config.model).mtimeMs]);
      let words;
      try {
        if (next !== key || !child) start(config, next);
        clearTimeout(timer); timer = setTimeout(() => close(new Error('Speech worker timed out.')), 180000);
        signal?.addEventListener('abort', cancel, { once: true });
        words = await new Promise((resolve, reject) => {
          waiting = { resolve, reject };
          const data = Buffer.from(audio.buffer, audio.byteOffset + 44, audio.length - 44), header = Buffer.alloc(4);
          header.writeUInt32LE(data.length); child.stdin.write(header); child.stdin.write(data);
        });
        clearTimeout(timer); timer = setTimeout(close, idleMs); timer.unref();
      } catch (err) {
        close(); signal?.throwIfAborted(); return await fallback(audio, config, signal);
      }
      return words;
    } finally { signal?.removeEventListener('abort', cancel); running = false; }
  }
  return { decode, close };
}
module.exports = { warmSpeech };
