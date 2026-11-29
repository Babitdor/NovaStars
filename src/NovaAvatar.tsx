export type Emotion = "idle" | "thinking" | "working" | "listening" | "happy" | "concerned";

export function NovaAvatar({ emotion }: { emotion: Emotion }) {
  return (
    <span className={`nova-sprite emotion-${emotion}`} data-emotion={emotion} aria-hidden="true">
      <img src="/nova-emotions.png" alt="" draggable={false} />
    </span>
  );
}
