// Integrate samples over each 16 kHz output interval, carrying the partial
// interval across AudioWorklet render blocks. Send 20 ms of mono PCM at once.
class Capture extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ratio = sampleRate / 16000;
    this.left = this.ratio;
    this.sum = 0;
    this.block = new DataView(new ArrayBuffer(640));
    this.offset = 0;
  }
  process([input]) {
    for (const sample of input[0] || []) {
      let remaining = 1;
      while (remaining > 1e-10) {
        const take = Math.min(remaining, this.left);
        this.sum += sample * take;
        this.left -= take;
        remaining -= take;
        if (this.left > 1e-10) continue;
        const amplitude = Math.max(-1, Math.min(1, this.sum / this.ratio));
        this.block.setInt16(this.offset, Math.round(amplitude * 32767), true);
        this.offset += 2;
        this.sum = 0;
        this.left = this.ratio;
        if (this.offset === this.block.byteLength) {
          this.port.postMessage(this.block.buffer, [this.block.buffer]);
          this.block = new DataView(new ArrayBuffer(640));
          this.offset = 0;
        }
      }
    }
    return true;
  }
}
registerProcessor("roomkit-capture", Capture);
