// Electron smoke helper. Only the worklet clock is accelerated: exercise the shipped
// processor, recorder, IPC, local recognizer and insertion in both actual windows.
const fs = require('node:fs'), path = require('node:path');
const processor = fs.readFileSync(path.join(__dirname, '../speech-worklet.js'), 'utf8');
module.exports = async function longRecording(js, until, record, finish) {
  await js(`(() => {
    const original = window.AudioWorkletNode;
    window.AudioWorkletNode = function(ctx) {
      const node = ctx.createGain(), channel = new MessageChannel();
      node.gain.value = 0; node.port = channel.port1;
      class AudioWorkletProcessor { constructor() { this.port = channel.port2; } }
      let Type; const registerProcessor = (_, type) => { Type = type; };
      ${processor}
      const worker = new Type();
      window.advanceMic = async () => {
        const block = new Float32Array(128);
        for (let i = 0; i < 125 * 16000; i += 128) {
          worker.process([[block]]);
          if (worker.credits === 0) {
            const until = Date.now() + 5000;
            while (!worker.credits && Date.now() < until) await new Promise(r => setTimeout(r, 4));
            if (!worker.credits) throw new Error('Missing audio acknowledgement.');
          }
        }
      };
      return node;
    };
    window.restoreMic = () => { window.AudioWorkletNode = original; };
  })()`);
  try {
    await js(record);
    await until('!document.querySelector("#micLevel").hidden');
    await js('advanceMic()'); await js(record);
    await until(finish);
    await until('document.querySelector("#micLevel").hidden');
  } finally { await js('restoreMic()'); }
};
