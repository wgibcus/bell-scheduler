class BellMicrophone extends AudioWorkletProcessor {
  constructor() {
    super();
    this.phase = 0;
    this.sum = 0;
    this.count = 0;
    this.resetChunk();
  }

  resetChunk() {
    this.pcm = new DataView(new ArrayBuffer(3200));
    this.offset = 0;
  }

  process(inputs) {
    const channel = inputs[0]?.[0];
    if (!channel) return true;
    for (const sample of channel) {
      this.phase += 16000;
      this.sum += sample;
      this.count++;
      if (this.phase < sampleRate) continue;
      this.phase -= sampleRate;
      const average = Math.max(-1, Math.min(1, this.sum / this.count));
      this.pcm.setInt16(this.offset, Math.round(average * 32767), true);
      this.offset += 2;
      this.sum = 0;
      this.count = 0;
      if (this.offset === this.pcm.byteLength) {
        this.port.postMessage(this.pcm.buffer, [this.pcm.buffer]);
        this.resetChunk();
      }
    }
    // Leave the worklet output silent. The microphone only plays on the host.
    return true;
  }
}
registerProcessor('bell-microphone', BellMicrophone);
