export type Recording = { stop: () => Promise<string>; discard: () => void };
// onSilence(heard): a pause after speech (heard true), or giveUpMs of nothing at all (false).
type VoiceOptions = { onSilence?: (heard: boolean) => void; deviceId?: string; giveUpMs?: number };

export async function recordVoice(options: VoiceOptions = {}): Promise<Recording> {
  // `ideal`, not `exact`: an unplugged mic falls back to the default instead of failing.
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, ...(options.deviceId ? { deviceId: { ideal: options.deviceId } } : {}) },
    video: false,
  });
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
    let closed = false;
    let quietMs = 0;
    let silenceNotified = false;
    let heard = false;
    const startedAt = performance.now();
    // Give the microphone a moment to settle after a tap, then a continuous pause ends a
    // hands-free take. Push-to-talk never uses this callback.
    const silenceReadyAt = performance.now() + 800;
    node.port.onmessage = ({ data }: MessageEvent<Float32Array>) => {
      if (closed) return;
      if (data.length > 0) {
        const energy = data.reduce((sum, sample) => sum + sample * sample, 0);
        const rms = Math.sqrt(energy / data.length);
        const blockMs = data.length / (audio?.sampleRate ?? 16000) * 1000;
        if (rms >= 0.012 && performance.now() >= silenceReadyAt) heard = true;
        if (rms >= 0.012 || performance.now() < silenceReadyAt) quietMs = 0;
        else quietMs += blockMs;
        const gaveUp = !heard && options.giveUpMs !== undefined && performance.now() - startedAt >= options.giveUpMs;
        if (((heard && quietMs >= 1200) || gaveUp) && !silenceNotified) {
          silenceNotified = true;
          options.onSilence?.(heard);
        }
      }
      for (const sample of data) {
        if (length === samples.length) break;
        samples[length++] = Math.round(Math.min(1, Math.max(-1, sample)) * 32767);
      }
    };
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
        return wavBase64(samples.subarray(0, length));
      },
    };
  } catch (error) {
    stream.getTracks().forEach((track) => track.stop());
    void audio?.close();
    throw error;
  }
}

/** 16 kHz mono PCM16 → base64 WAV, the shape transcribe_voice and wake_check take. */
export function wavBase64(samples: Int16Array): Promise<string> {
  const buffer = new ArrayBuffer(44 + samples.length * 2);
  const view = new DataView(buffer);
  const text = (offset: number, value: string) => {
    for (let i = 0; i < value.length; i++) view.setUint8(offset + i, value.charCodeAt(i));
  };
  text(0, "RIFF"); view.setUint32(4, buffer.byteLength - 8, true);
  text(8, "WAVEfmt "); view.setUint32(16, 16, true);
  view.setUint16(20, 1, true); view.setUint16(22, 1, true);
  view.setUint32(24, 16000, true); view.setUint32(28, 32000, true);
  view.setUint16(32, 2, true); view.setUint16(34, 16, true);
  text(36, "data"); view.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i++) view.setInt16(44 + i * 2, samples[i], true);
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(new Blob([buffer], { type: "audio/wav" }));
  });
}

/**
 * Always-on listening for the wake word: cuts the mic into speech segments (a little audio before
 * the voice starts, up to 3 s, ended by 0.6 s of quiet) and hands each to onSegment as a WAV.
 * While paused() is true, audio is dropped: Nova never hears itself or a take in progress.
 * ponytail: energy-gated, so a noisy room transcribes more segments; a VAD model if CPU matters.
 */
export async function listenSegments(onSegment: (wav: string) => void, paused: () => boolean, deviceId = ""): Promise<() => void> {
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, ...(deviceId ? { deviceId: { ideal: deviceId } } : {}) },
    video: false,
  });
  const audio = new AudioContext({ sampleRate: 16000 });
  await audio.audioWorklet.addModule("/voice-worklet.js");
  const node = new AudioWorkletNode(audio, "nova-samples");
  const silence = audio.createGain();
  silence.gain.value = 0;
  audio.createMediaStreamSource(stream).connect(node).connect(silence).connect(audio.destination);
  const pre: number[] = [];
  let segment: number[] | null = null;
  let quietMs = 0;
  node.port.onmessage = ({ data }: MessageEvent<Float32Array>) => {
    if (paused()) { segment = null; pre.length = 0; return; }
    const rms = Math.sqrt(data.reduce((sum, x) => sum + x * x, 0) / Math.max(1, data.length));
    const blockMs = data.length / 16;
    const pcm = Array.from(data, (x) => Math.round(Math.min(1, Math.max(-1, x)) * 32767));
    if (!segment) {
      pre.push(...pcm);
      if (pre.length > 4800) pre.splice(0, pre.length - 4800);
      if (rms >= 0.02) { segment = [...pre]; pre.length = 0; quietMs = 0; }
      return;
    }
    segment.push(...pcm);
    quietMs = rms >= 0.012 ? 0 : quietMs + blockMs;
    if (quietMs >= 600 || segment.length >= 48000) {
      const done = segment;
      segment = null;
      if (done.length >= 8000) void wavBase64(Int16Array.from(done)).then(onSegment);
    }
  };
  await audio.resume();
  return () => {
    node.port.onmessage = null;
    stream.getTracks().forEach((track) => track.stop());
    void audio.close();
  };
}
