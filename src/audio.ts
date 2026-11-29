/** Audio as Rust hands it over: the mime to label it with and the bytes, base64. */
export type Speech = { mime: string; base64: string };
export type StreamChunk = { id: number; seq: number; mime: string; base64: string };

// One element is the whole playback path. A one-shot replaces a stream; a stream queues sentence
// chunks so a slow synth never talks over the sentence before it.
let player: HTMLAudioElement | null = null;
let currentUrl: string | null = null;
let streamId: number | null = null;
let nextSeq = 0;
let playing = false;
let playbackToken = 0;
const pending = new Map<number, Speech>();

function ensurePlayer() {
  if (player) return player;
  player = new Audio();
  player.onended = () => {
    if (streamId === null || !playing) return;
    playing = false;
    playbackToken += 1;
    drain();
  };
  player.onerror = () => {
    if (streamId === null || !playing) return;
    playing = false;
    playbackToken += 1;
    drain();
  };
  return player;
}

function releaseCurrent() {
  if (currentUrl) URL.revokeObjectURL(currentUrl);
  currentUrl = null;
  if (player) player.removeAttribute("src");
}

function startAudio(speech: Speech, token: number): Promise<void> {
  const bytes = Uint8Array.from(atob(speech.base64), (character) => character.charCodeAt(0));
  const url = URL.createObjectURL(new Blob([bytes], { type: speech.mime }));
  const audio = ensurePlayer();
  releaseCurrent();
  currentUrl = url;
  audio.src = url;
  return audio.play().catch((error) => {
    // A stopped or replaced stream must not advance the newer queue when its old play rejects.
    if (token === playbackToken && streamId !== null) throw error;
  });
}

function drain() {
  if (playing || streamId === null) return;
  const speech = pending.get(nextSeq);
  if (!speech) return;
  pending.delete(nextSeq);
  nextSeq += 1;
  playing = true;
  const token = ++playbackToken;
  void startAudio(speech, token).catch(() => {
    if (token !== playbackToken || streamId === null) return;
    playing = false;
    drain();
  });
}

/** Play a one-shot reply or bubble utterance, cutting off any streamed speech. */
export function playAudio(speech: Speech | null) {
  stopStream();
  if (!speech) return;
  const token = ++playbackToken;
  void startAudio(speech, token).catch(() => {});
}

/** Queue one sentence from a streaming reply. Chunks from older replies are ignored. */
export function playStreamChunk(chunk: StreamChunk) {
  if (chunk.id !== streamId) {
    stopStream();
    streamId = chunk.id;
    nextSeq = 0;
  }
  if (chunk.seq < nextSeq || pending.has(chunk.seq)) return;
  pending.set(chunk.seq, { mime: chunk.mime, base64: chunk.base64 });
  drain();
}

/** Stop both the sentence queue and whatever is currently playing. */
export function stopStream() {
  streamId = null;
  nextSeq = 0;
  playing = false;
  playbackToken += 1;
  pending.clear();
  player?.pause();
  releaseCurrent();
}

/** Something is still playing or queued here (a streamed reply or a one-shot). */
export function isPlaying() {
  return playing || pending.size > 0 || Boolean(player && player.src && !player.paused && !player.ended);
}
