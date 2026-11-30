// Optional: node check-dictation.cjs IMAGE LOCAL_GGML_MODEL upstream/samples/jfk.wav
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

async function main() {
  const [image, model, wav] = process.argv.slice(2).map(file => fs.realpathSync(file));
  const resources = path.join(image, 'usr/lib/parc-capture/resources');
  const { speechConfig, transcribe } = require(path.join(resources, 'app/backend.cjs'));
  // The pinned public fixture is PCM16 mono at 16 kHz, with a LIST chunk.
  // Send the same 44-byte WAV header as the recorder; never capture microphone input here.
  const sample = fs.readFileSync(wav);
  assert.equal(createHash('sha256').update(sample).digest('hex'), '59dfb9a4acb36fe2a2affc14bacbee2920ff435cb13cc314a08c13f66ba7860e');
  const data = sample.indexOf('data', 36);
  assert.ok(data >= 36);
  const audio = Buffer.concat([sample.subarray(0, 36), sample.subarray(data)]);
  audio.writeUInt32LE(audio.length - 8, 4);

  process.env.PATH = '';
  const bin = path.join(resources, 'bin');
  const config = await speechConfig({ PATH: '' }, { whisperModel: model, speechLanguages: ['en'] }, bin);
  assert.equal(config.command, path.join(bin, 'whisper-cli'));
  const words = await transcribe(audio, config);
  assert.match(words, /your country/i, 'packaged decoder should recognize the public JFK sample');
  console.log('Bundled whisper-cli transcribed the JFK sample with an empty PATH.');
}
main().catch(err => { console.error(err.message); process.exitCode = 1; });
