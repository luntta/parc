import { encodeWav, SAMPLE_RATE } from './wav.mjs';

export function joinWords(before, next, overlap) {
  let words = next.trim().split(/\s+/);
  if (before && overlap) {
    const norm = s => s.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
    const tail = before.slice(-512).trim().split(/\s+/).slice(-12).map(norm);
    for (let n = Math.min(tail.length, words.length); n > 0; --n) {
      if (words.slice(0, n).every((w, i) => norm(w) === tail[tail.length - n + i])) { words = words.slice(n); break; }
    }
  }
  return [before, words.join(' ')].filter(Boolean).join(' ');
}

export async function microphone(devices, id) {
  const get = audio => devices.getUserMedia({ audio, video: false });
  if (id) {
    try { return { stream: await get({ deviceId: { exact: id } }) }; }
    catch (err) { if (!['NotFoundError', 'OverconstrainedError'].includes(err.name)) throw err; }
  }
  return { stream: await get(true), fallback: !!id };
}
export const signalLabel = samples => {
  let sum = 0;
  for (const sample of samples) sum += sample * sample;
  const rms = Math.sqrt(sum / samples.length);
  return rms < .005 ? 'Mic: quiet' : rms < .1 ? 'Mic: signal' : 'Mic: strong signal';
};

// One session owns the stream, audio graph, decode queue and insertion. Stop releases the
// microphone immediately; Cancel also invalidates late IPC replies (including after Stop).
export function dictation(api, phase, status, append) {
  let current;
  const meter = document.getElementById('micLevel');
  function releaseMic(s) {
    clearInterval(s.meter); meter.hidden = true;
    s.stream?.getTracks().forEach(t => { t.onended = null; t.stop(); });
  }
  function done(s, message) {
    if (s !== current) return;
    current = null; releaseMic(s); clearTimeout(s.flush);
    s.node?.port.close(); s.ctx?.close().catch(() => {});
    api.discardSpeech(s.id).catch(() => {});
    status(message); phase('idle');
  }
  function stop(cancel = false) {
    const s = current; if (!s) return;
    if (cancel) return done(s, 'Recording discarded.');
    if (!s.node || s.stopping) return;
    s.stopping = true; s.node.port.postMessage('stop'); releaseMic(s);
    phase('transcribing'); status('Finishing the transcript on this device…');
    s.flush = setTimeout(() => done(s, new Error('Could not finish the recording. Nothing inserted.')), 4000);
  }
  async function start() {
    if (current) return;
    const s = current = { id: crypto.randomUUID(), queue: Promise.resolve(), words: '' };
    phase('starting'); status('Checking local dictation…');
    try {
      const ready = await api.speechReady();
      if (s !== current) return;
      const { stream, fallback } = await microphone(navigator.mediaDevices, ready?.microphone);
      s.stream = stream;
      if (s !== current) { stream.getTracks().forEach(t => t.stop()); return; }
      for (const track of stream.getAudioTracks()) track.onended = () => done(s, new Error('Microphone disconnected. Nothing inserted.'));
      const ctx = s.ctx = new AudioContext({ sampleRate: SAMPLE_RATE });
      await ctx.audioWorklet.addModule('speech-worklet.js');
      if (current !== s) return;
      const source = ctx.createMediaStreamSource(stream), analyser = ctx.createAnalyser();
      analyser.fftSize = 512; source.connect(analyser);
      const node = s.node = new AudioWorkletNode(ctx, 'parc-chunks', { channelCount: 1, channelCountMode: 'explicit' });
      source.connect(node); node.connect(ctx.destination); // processor outputs silence
      node.onprocessorerror = () => done(s, new Error('Audio capture failed. Nothing inserted.'));
      node.port.onmessage = ({ data }) => {
        if (s !== current) return;
        if (data === 'overrun') return done(s, new Error('Transcription could not keep up. Nothing inserted; try a smaller model.'));
        if (data === 'end') {
          clearTimeout(s.flush); s.ctx.close().catch(() => {}); s.ctx = null;
          s.queue.then(() => {
            if (s !== current) return;
            if (!s.words.trim()) return done(s, new Error('No speech detected. Nothing inserted.'));
            append(s.words); done(s, 'Review the transcript before saving.');
          }).catch(err => done(s, err));
          return;
        }
        s.queue = s.queue.then(async () => {
          if (s !== current) return;
          const text = await api.transcribe(encodeWav(data.pcm), s.id);
          if (s !== current) return;
          s.words = joinWords(s.words, text, data.overlap);
          if (s.words.length > 1000000) throw new Error('Transcript exceeds the fragment size limit. Nothing inserted.');
          node.port.postMessage('ack');
        }).catch(err => done(s, err));
      };
      await ctx.resume();
      if (s !== current) return;
      const samples = new Float32Array(analyser.fftSize);
      const level = () => { analyser.getFloatTimeDomainData(samples); meter.textContent = signalLabel(samples); };
      level(); meter.hidden = false; s.meter = setInterval(level, 180);
      phase('recording'); status(fallback ? 'Saved microphone unavailable. Recording with the system default.' : 'Recording. Press Escape to discard it.');
    } catch (err) {
      done(s, err.name === 'NotAllowedError' ? 'Microphone access denied. Check system settings, or type your note.' : err);
    }
  }
  window.addEventListener('pagehide', () => stop(true));
  return { start, stop };
}
