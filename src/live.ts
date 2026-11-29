// A Gemini Live call: speech to speech over one WebSocket with the user's own Gemini key. Mic audio
// goes up as 16 kHz PCM, Nova's voice comes back as 24 kHz PCM, and Gemini's own voice activity
// detection decides when you stopped and when you cut in (barge-in). Anything needing tools — notes,
// reminders, the screen, cards — goes to Nova's full agent through one function, `nova_agent`.

export type LiveState = "connecting" | "listening" | "thinking" | "speaking" | "closed";
export type LiveEvents = {
  state: (state: LiveState) => void;
  caption: (who: "you" | "nova", text: string) => void;
  error: (message: string) => void;
};
type Options = {
  key: string;
  model: string;
  voice: string;
  system: string;
  deviceId?: string;
  runAgent: (request: string) => Promise<string>;
  on: LiveEvents;
};

const ENDPOINT = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContent";

function toBase64(bytes: Uint8Array) {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

export async function startLive({ key, model, voice, system, deviceId, runAgent, on }: Options): Promise<{ stop: () => void }> {
  if (!key.trim()) throw new Error("Add a Gemini API key for Live calls in Setup → Speaking.");
  on.state("connecting");
  const socket = new WebSocket(`${ENDPOINT}?key=${encodeURIComponent(key.trim())}`);
  const out = new AudioContext({ sampleRate: 24000 });
  const playing = new Set<AudioBufferSourceNode>();
  let playAt = 0;
  let stopped = false;
  let micStop = () => {};
  let heard = "", said = "";

  const stop = () => {
    if (stopped) return;
    stopped = true;
    micStop();
    playing.forEach((source) => { try { source.stop(); } catch { /* already ended */ } });
    try { socket.close(); } catch { /* closing anyway */ }
    void out.close();
    on.state("closed");
  };
  const send = (message: unknown) => { if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(message)); };

  const play = (base64: string) => {
    const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
    const pcm = new Int16Array(bytes.buffer, 0, bytes.length >> 1);
    const buffer = out.createBuffer(1, pcm.length, 24000);
    const channel = buffer.getChannelData(0);
    for (let i = 0; i < pcm.length; i++) channel[i] = pcm[i] / 32768;
    const source = out.createBufferSource();
    source.buffer = buffer;
    source.connect(out.destination);
    playAt = Math.max(playAt, out.currentTime + 0.03);
    source.start(playAt);
    playAt += buffer.duration;
    playing.add(source);
    source.onended = () => {
      playing.delete(source);
      if (!playing.size && !stopped) on.state("listening");
    };
    on.state("speaking");
  };
  const cutIn = () => {
    playing.forEach((source) => { try { source.stop(); } catch { /* ended */ } });
    playing.clear();
    playAt = 0;
    said = "";
    on.state("listening");
  };

  const startMic = async () => {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, ...(deviceId ? { deviceId: { ideal: deviceId } } : {}) },
      video: false,
    });
    const mic = new AudioContext({ sampleRate: 16000 });
    await mic.audioWorklet.addModule("/voice-worklet.js");
    const node = new AudioWorkletNode(mic, "nova-samples");
    const mute = mic.createGain();
    mute.gain.value = 0;
    mic.createMediaStreamSource(stream).connect(node).connect(mute).connect(mic.destination);
    let chunk: number[] = [];
    node.port.onmessage = ({ data }: MessageEvent<Float32Array>) => {
      for (const x of data) chunk.push(Math.round(Math.min(1, Math.max(-1, x)) * 32767));
      if (chunk.length >= 1600) { // 100 ms
        const pcm = Int16Array.from(chunk);
        chunk = [];
        send({ realtimeInput: { audio: { data: toBase64(new Uint8Array(pcm.buffer)), mimeType: "audio/pcm;rate=16000" } } });
      }
    };
    await mic.resume();
    micStop = () => { node.port.onmessage = null; stream.getTracks().forEach((t) => t.stop()); void mic.close(); };
  };

  socket.onopen = () => send({
    setup: {
      model: `models/${model.trim() || "gemini-3.8-live"}`,
      generationConfig: {
        responseModalities: ["AUDIO"],
        ...(voice.trim() ? { speechConfig: { voiceConfig: { prebuiltVoiceConfig: { voiceName: voice.trim() } } } } : {}),
      },
      systemInstruction: { parts: [{ text: system }] },
      tools: [{
        functionDeclarations: [{
          name: "nova_agent",
          description: "Nova's full agent with tools: the user's notes and memory, reminders and focus, the screen and apps, the web, cards and background agents. Pass the whole request in plain words.",
          parameters: { type: "OBJECT", properties: { request: { type: "STRING" } }, required: ["request"] },
        }],
      }],
      inputAudioTranscription: {},
      outputAudioTranscription: {},
    },
  });
  socket.onmessage = async (event) => {
    const text = typeof event.data === "string" ? event.data : await (event.data as Blob).text();
    let message: any;
    try { message = JSON.parse(text); } catch { return; }
    if (message.setupComplete) {
      try { await startMic(); on.state("listening"); } catch (error) { on.error(String(error)); stop(); }
      return;
    }
    if (message.toolCall) {
      on.state("thinking");
      const calls: { id: string; name: string; args: { request?: string } }[] = message.toolCall.functionCalls ?? [];
      const functionResponses = await Promise.all(calls.map(async (call) => {
        let result: string;
        try { result = await runAgent(String(call.args?.request ?? "")); } catch (error) { result = `It failed: ${error}`; }
        return { id: call.id, name: call.name, response: { result } };
      }));
      send({ toolResponse: { functionResponses } });
      return;
    }
    const content = message.serverContent;
    if (!content) return;
    if (content.interrupted) cutIn();
    if (content.inputTranscription?.text) { heard += content.inputTranscription.text; on.caption("you", heard); }
    if (content.outputTranscription?.text) { said += content.outputTranscription.text; on.caption("nova", said); }
    for (const part of content.modelTurn?.parts ?? []) {
      if (part.inlineData?.data && /^audio\//.test(part.inlineData.mimeType ?? "")) play(part.inlineData.data);
    }
    if (content.turnComplete) { heard = ""; said = ""; }
  };
  socket.onerror = () => on.error("The Live connection failed. Check the Gemini key and model in Setup → Speaking.");
  socket.onclose = (event) => {
    if (!stopped && event.code !== 1000) on.error(event.reason || `The Live call closed (${event.code}).`);
    stop();
  };
  return { stop };
}
