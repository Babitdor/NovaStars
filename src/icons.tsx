import type { LucideIcon, LucideProps } from "lucide-react";

// One place for the glyph set. Every icon is decorative: the control keeps the accessible name
// its text or aria-label already had, so adding one never renames a button.
export {
  Pin, Crosshair, MessageSquare, ListChecks, Check, Scissors, Sparkles, Activity, Download, Save,
  TriangleAlert, CircleHelp, Languages, SpellCheck, AlignLeft, Copy, Replace, Volume2, VolumeX,
  ChevronDown, ChevronUp, Maximize2, ArrowUp, LoaderCircle, Eye, EyeOff, ScreenShare,
  ScreenShareOff, Crop, Type, Paperclip, Clipboard, Cpu, Cloud, Keyboard, Mic, FileText,
  ShieldCheck, MousePointerClick, Settings as SettingsIcon, AppWindow, Plus, X,
  Bell, Timer, Trash2, ArrowLeft, ArrowRight, Phone, PhoneOff, Plug, RefreshCw, Palette, SkipForward, Undo2, ExternalLink, Users,
} from "lucide-react";

// 13px, hairline stroke: the panel's copy is 11-13px, so a thicker glyph would shout.
export function Icon({ icon: Glyph, size = 13, ...rest }: LucideProps & { icon: LucideIcon }) {
  return <Glyph size={size} strokeWidth={1.75} aria-hidden="true" {...rest} />;
}
