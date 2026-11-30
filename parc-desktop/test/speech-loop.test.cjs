const test = require('node:test'), assert = require('node:assert/strict'), vm = require('node:vm');
const fs = require('node:fs'), path = require('node:path');
const { EventEmitter } = require('node:events');
const { warmSpeech } = require('../warm-speech.cjs');
const { cleanSettings, DEFAULTS } = require('../settings.cjs');

function recorder(post) {
  let Type;
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../speech-worklet.js'), 'utf8'), {
    AudioWorkletProcessor: class { constructor() { this.port = { postMessage: post }; } },
    registerProcessor: (_name, ctor) => { Type = ctor; }
  });
  return new Type();
}
const send = (r, data) => r.port.onmessage({ data });
test('140 seconds of PCM: bounded ordered chunks (no missing or repeated samples at quiet cuts); stalled decoder stops', () => {
  const sample = new Float32Array(128), chunks = [];
  const r = recorder(msg => { if (msg.pcm) { chunks.push(msg.pcm.length); assert.ok(msg.pcm.length <= 30 * 16000); send(r, 'ack'); } });
  for (let i = 0; i < 140 * 16000; i += sample.length) r.process([[sample]]);
  send(r, 'stop');
  assert.equal(chunks.reduce((a, b) => a + b, 0), 140 * 16000); assert.ok(chunks.length >= 5);
  const slow = [], stalled = recorder(msg => slow.push(msg));
  for (let i = 0; i < 100 * 16000 && !stalled.done; i += sample.length) stalled.process([[sample]]);
  assert.equal(slow.length, 3); assert.equal(slow[2], 'overrun');
});

test('selected device is local, removal retries only the default, denial never retries; quiet vs signal', async () => {
  const { microphone, signalLabel, joinWords } = await import('../speech.js');
  const saved = cleanSettings(DEFAULTS, { microphone: 'one' }), restarted = cleanSettings(DEFAULTS, JSON.parse(JSON.stringify(saved)));
  assert.equal(DEFAULTS.microphone, '');
  const seen = [], devices = { getUserMedia: async opts => { seen.push(opts); return 'stream'; } };
  assert.deepEqual(await microphone(devices, restarted.microphone), { stream: 'stream' });
  assert.deepEqual(seen[0].audio, { deviceId: { exact: 'one' } });
  devices.getUserMedia = async opts => { if (opts.audio !== true) throw new DOMException('gone', 'NotFoundError'); return 'default'; };
  assert.deepEqual(await microphone(devices, 'one'), { stream: 'default', fallback: true });
  let calls = 0;
  await assert.rejects(microphone({ getUserMedia() { ++calls; throw new DOMException('denied', 'NotAllowedError'); } }, 'one'), /denied/);
  assert.equal(calls, 1); assert.equal(signalLabel([0, 0]), 'Mic: quiet'); assert.equal(signalLabel([.08, -.08]), 'Mic: signal');
  assert.equal(joinWords('We went home.', 'went home early.', true), 'We went home. early.');
  assert.equal(joinWords('Repeat', 'repeat', false), 'Repeat repeat', 'do not remove intentional repetitions at quiet cuts');
});

test('private speech worker reuses model, restarts on change/idle, falls back on failure and cancels without fallback', async () => {
  const { encodeWav } = await import('../wav.mjs');
  const wav = encodeWav(new Float32Array(1600)), config = { model: __filename, command: 'whisper-cli', language: 'fi' };
  let spawned = 0, killed = 0, fallbacks = 0, mode = 'ok';
  const launch = () => {
    ++spawned;
    const c = new EventEmitter(); c.stdout = new EventEmitter(); c.stdin = new EventEmitter();
    c.kill = () => { ++killed; };
    c.stdin.write = buf => {
      if (buf.length === 4 || mode === 'hang') return;
      setImmediate(() => { if (mode === 'fail') c.emit('exit', 1); else c.stdout.emit('data', Buffer.from([2, 0, 0, 0, 111, 107])); });
    };
    return c;
  };
  const worker = warmSpeech({ worker: __filename, launch, idleMs: 15, fallback: () => { ++fallbacks; return 'fallback'; } });
  try {
    assert.equal(await worker.decode(wav, config), 'ok'); assert.equal(await worker.decode(wav, config), 'ok'); assert.equal(spawned, 1);
    assert.equal(await worker.decode(wav, { ...config, language: 'en' }), 'ok'); assert.equal(spawned, 2); assert.equal(killed, 1);
    await new Promise(r => setTimeout(r, 35)); assert.equal(killed, 2);
    mode = 'fail'; assert.equal(await worker.decode(wav, config), 'fallback');
    mode = 'hang'; const abort = new AbortController(), pending = worker.decode(wav, config, abort.signal);
    abort.abort(); await assert.rejects(pending); assert.equal(fallbacks, 1);
  } finally { worker.close(); }
  assert.equal(killed, spawned);
});

test('Stop before a late reply, Escape during decode, and a failed chunk leave the selection untouched', async t => {
  const { dictation } = await import('../speech.js');
  const level = {}, inserted = [], states = [], messages = [];
  let port, tracks = 0, closed = 0, failure, release;
  const stub = (key, value) => {
    const before = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => before ? Object.defineProperty(globalThis, key, before) : delete globalThis[key]);
  };
  stub('document', { getElementById: () => level }); stub('window', { addEventListener() {} });
  stub('navigator', { mediaDevices: { async getUserMedia() {
    const track = { stop() { ++tracks; } };
    return { getAudioTracks: () => [track], getTracks: () => [track] };
  } } });
  stub('AudioContext', class {
    audioWorklet = { async addModule() {} }; createMediaStreamSource() { return { connect() {} }; }
    createAnalyser() { return { getFloatTimeDomainData() {} }; } async resume() {} async close() { ++closed; }
  });
  stub('AudioWorkletNode', class { port = port = { close() {}, postMessage() {} }; connect() {} });
  const api = { async speechReady() {}, async discardSpeech() {}, async transcribe() {
    if (failure) throw new Error('Chunk failed');
    return new Promise(r => { release = r; });
  } };
  const voice = dictation(api, v => states.push(v), v => messages.push(String(v)), v => inserted.push(v));
  await voice.start(); assert.equal(states.at(-1), 'recording');
  port.onmessage({ data: { pcm: new Float32Array(1600) } }); await Promise.resolve();
  voice.stop(); assert.ok(tracks); assert.equal(level.hidden, true);
  port.onmessage({ data: 'end' }); voice.stop(true); release('late');
  await new Promise(r => setImmediate(r)); assert.deepEqual(inserted, []); assert.equal(states.at(-1), 'idle');
  failure = true; await voice.start();
  port.onmessage({ data: { pcm: new Float32Array(1600) } }); await new Promise(r => setImmediate(r));
  assert.deepEqual(inserted, []); assert.equal(states.at(-1), 'idle'); assert.equal(closed, 2);
  assert.match(messages.at(-1), /Chunk failed/);
});
