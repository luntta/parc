// Usage: node bench/speech.cjs <ggml-model> <16kHz mono PCM16 WAV> [language]
const fs = require('node:fs');
const { transcribe, checkWav } = require('../backend.cjs');
const { warmSpeech } = require('../warm-speech.cjs');
(async () => {
  const [model, wav, language = 'en'] = process.argv.slice(2), config = { model, command: 'whisper-cli', language };
  const worker = warmSpeech({ fallback: () => { throw new Error('Warm worker unavailable; build it with make -C native first.'); } });
  const audio = checkWav(fs.readFileSync(wav));
  try {
    for (const [label, run] of [['CLI', () => transcribe(audio, config)], ['worker cold', () => worker.decode(audio, config)], ['worker warm', () => worker.decode(audio, config)]]) {
      const start = performance.now(); const words = await run();
      console.log(label, Math.round(performance.now() - start), 'ms', words.length, 'characters');
    }
  } finally { worker.close(); }
})().catch(e => { console.error(e.message); process.exitCode = 1; });
