/** Audio as Rust hands it over: the mime to label it with and the bytes, base64. */
export type Speech = { mime: string; base64: string };
export type StreamChunk = { id: number; seq: number; mime: string; base64: string };

// Two paths. A one-shot (a bubble's "speak", a voice test) plays through one <audio> element.
// A streamed reply goes through Web Audio: each clip is decoded and scheduled to start right as
// the one before ends, plus a short breath, so sentences flow instead of stopping and starting.
// Clips always play in sequence order, even when a later one finishes decoding first.

/** The pause between streamed clips — about the breath a speaker takes between sentences. */
const BREATH_S = 0.14;

let player: HTMLAudioElement | null = null;
let currentUrl: string | null = null;

let context: AudioContext | null = null;
let streamId: number | null = null;
let nextSeq = 0;
let generation = 0;
let decoding = 0;
let streamEnd = 0;
let order: Promise<void> = Promise.resolve();
const pending = new Map<number, Speech>();
const sources = new Set<AudioBufferSourceNode>();

function bytesOf(speech: Speech) {
  return Uint8Array.from(atob(speech.base64), (character) => character.charCodeAt(0));
}

function releaseOneShot() {
  if (currentUrl) URL.revokeObjectURL(currentUrl);
  currentUrl = null;
  if (player) {
    player.pause();
    player.removeAttribute("src");
  }
}

function audioContext() {
  context ??= new AudioContext();
  void context.resume();
  return context;
}

/** Decodes the next clips in order and schedules each right after the last one. */
function drain() {
  while (streamId !== null && pending.has(nextSeq)) {
    const speech = pending.get(nextSeq)!;
    pending.delete(nextSeq);
    nextSeq += 1;
    const mine = generation;
    decoding += 1;
    const ctx = audioContext();
    const decoded = ctx.decodeAudioData(bytesOf(speech).buffer as ArrayBuffer);
    order = order.then(async () => {
      try {
        const buffer = await decoded;
        if (mine !== generation) return;
        const source = ctx.createBufferSource();
        source.buffer = buffer;
        source.connect(ctx.destination);
        // Start now if nothing is playing; otherwise one breath after the clip before.
        const start = streamEnd > ctx.currentTime ? streamEnd + BREATH_S : ctx.currentTime + 0.03;
        source.start(start);
        streamEnd = start + buffer.duration;
        sources.add(source);
        source.onended = () => sources.delete(source);
      } catch {
        // An undecodable clip costs that sentence, never the rest of the reply.
      } finally {
        decoding -= 1;
      }
    });
  }
}

/** Play a one-shot reply or bubble utterance, cutting off any streamed speech. */
export function playAudio(speech: Speech | null) {
  stopStream();
  if (!speech) return;
  player ??= new Audio();
  currentUrl = URL.createObjectURL(new Blob([bytesOf(speech)], { type: speech.mime }));
  player.src = currentUrl;
  void player.play().catch(() => {});
}

/** Queue one clip from a streaming reply. Clips from older replies are ignored. */
export function playStreamChunk(chunk: StreamChunk) {
  if (chunk.id !== streamId) {
    stopStream();
    streamId = chunk.id;
  }
  if (chunk.seq < nextSeq || pending.has(chunk.seq)) return;
  pending.set(chunk.seq, { mime: chunk.mime, base64: chunk.base64 });
  drain();
}

/** Stop both the streamed clips and whatever one-shot is playing. */
export function stopStream() {
  streamId = null;
  nextSeq = 0;
  generation += 1;
  pending.clear();
  sources.forEach((source) => {
    try { source.stop(); } catch { /* already ended */ }
  });
  sources.clear();
  streamEnd = 0;
  releaseOneShot();
}

/** Something is still playing or queued here (a streamed reply or a one-shot). */
export function isPlaying() {
  return sources.size > 0 || pending.size > 0 || decoding > 0
    || Boolean(player && player.src && !player.paused && !player.ended);
}
