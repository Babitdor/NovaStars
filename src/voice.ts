export type Recording = { stop: () => Promise<string>; discard: () => void };

export async function recordVoice(): Promise<Recording> {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 }, video: false });
  let audio: AudioContext | undefined;
  try {
    audio = new AudioContext({ sampleRate: 16000 });
    await audio.audioWorklet.addModule("/voice-worklet.js");
    const node = new AudioWorkletNode(audio, "nova-samples");
    const source = audio.createMediaStreamSource(stream);
    const silence = audio.createGain();
    silence.gain.value = 0;
    source.connect(node).connect(silence).connect(audio.destination);
    await audio.resume();
    const samples = new Int16Array(16000 * 30);
    let length = 0;
    node.port.onmessage = ({ data }: MessageEvent<Float32Array>) => {
      for (const sample of data) {
        if (length === samples.length) break;
        samples[length++] = Math.round(Math.min(1, Math.max(-1, sample)) * 32767);
      }
    };
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      clearTimeout(timer);
      stream.getTracks().forEach((track) => track.stop());
      void audio?.close();
    };
    const timer = window.setTimeout(close, 30000);
    return {
      discard: close,
      stop: async () => {
        close();
        const buffer = new ArrayBuffer(44 + length * 2);
        const view = new DataView(buffer);
        const text = (offset: number, value: string) => {
          for (let i = 0; i < value.length; i++) view.setUint8(offset + i, value.charCodeAt(i));
        };
        text(0, "RIFF"); view.setUint32(4, buffer.byteLength - 8, true);
        text(8, "WAVEfmt "); view.setUint32(16, 16, true);
        view.setUint16(20, 1, true); view.setUint16(22, 1, true);
        view.setUint32(24, 16000, true); view.setUint32(28, 32000, true);
        view.setUint16(32, 2, true); view.setUint16(34, 16, true);
        text(36, "data"); view.setUint32(40, length * 2, true);
        for (let i = 0; i < length; i++) view.setInt16(44 + i * 2, samples[i], true);
        return new Promise<string>((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => resolve(String(reader.result).split(",")[1]);
          reader.onerror = () => reject(reader.error);
          reader.readAsDataURL(new Blob([buffer], { type: "audio/wav" }));
        });
      },
    };
  } catch (error) {
    stream.getTracks().forEach((track) => track.stop());
    void audio?.close();
    throw error;
  }
}
