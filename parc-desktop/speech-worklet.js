// Runs on the audio rendering thread. Web Audio delivers mono at the AudioContext's 16 kHz.
// Prefer a quiet cut in the final two seconds. For continuous speech retain 0.75 s of
// overlap; the receiver reconciles only these boundaries. Credits bound even a stalled UI.
class ChunkRecorder extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(16000 * 30); this.used = 0; this.credits = 2; this.overlap = false;
    this.port.onmessage = ({ data }) => {
      if (data === 'ack') ++this.credits;
      if (data === 'stop' && !this.done) {
        if (this.used) this.send(this.used);
        this.done = true; this.port.postMessage('end');
      }
    };
  }
  send(end) {
    if (!this.credits) { this.done = true; this.port.postMessage('overrun'); return; }
    --this.credits;
    const pcm = this.buf.slice(0, end);
    this.port.postMessage({ pcm, overlap: this.overlap }, [pcm.buffer]);
  }
  process(inputs) {
    if (this.done) return false;
    const input = inputs[0]?.[0];
    if (!input?.length) return true;
    let offset = 0;
    while (offset < input.length) {
      const n = Math.min(this.buf.length - this.used, input.length - offset);
      this.buf.set(input.subarray(offset, offset + n), this.used); this.used += n; offset += n;
      if (this.used !== this.buf.length) continue;
      let cut = this.used, best = 0.006 ** 2;
      for (let i = this.used - 32000; i <= this.used - 1600; i += 800) {
        let energy = 0;
        for (let k = i; k < i + 1600; ++k) energy += this.buf[k] ** 2;
        if (energy / 1600 <= best) { best = energy / 1600; cut = i + 800; }
      }
      this.send(cut);
      if (this.done) return false;
      this.overlap = cut === this.used;
      const next = cut - (this.overlap ? 12000 : 0);
      this.buf.copyWithin(0, next, this.used); this.used -= next;
    }
    return true;
  }
}
registerProcessor('parc-chunks', ChunkRecorder);
