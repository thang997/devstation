import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { AppIcon } from "../../shell/AppIcon";
import { Channel, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Bot, Captions, Check, Circle, CircleCheck, Clock, Copy, Download, Film, FolderOpen, Languages, Link2, Play, Radar, RefreshCw, Save, Settings2, ShieldCheck, Trash2, TriangleAlert, Upload, X } from "lucide-react";
import { copyText } from "../../shell/clipboard";
import { confirmDialog } from "../../shell/confirm";
import { Picker } from "../../shell/Picker";
import { Loading, Spinner } from "../../shell/Loading";
import { t, useT } from "../../store/lang";
import { useWorkbench } from "../../store/workbench";
import { aiEndpoint, aiModel, providerOf, readAiEntries, type AiEntry } from "../../store/ai";
import { launchApp } from "../../shell/windows";
import { ToolDownload } from "./mediaShared";
import { baseName, BusyRow, decodeToWav, DoneList, errText, FfmpegStatus, fmtDur, fmtSize, isCancel, SourceBox, StatusLines, useMediaSource, type Done, type FfmpegInfo, type Probe, type Src } from "./mediaShared";
import { blockHtml, buildCues, iso3, parseLrc, parseSubFile, splitLongCues, splitBlockHtml, splitProportional, toAss, toSrt, toTxt, translationBlocks, unescHtml, type Cue, type SubPick, type SubPos, type Word } from "./subs";

/* App "Video Translate" (stt.rs + media.rs): link (yt-dlp) hoặc file → phụ đề có sẵn của video (nếu có) hoặc nhận dạng
   giọng nói OFFLINE bằng Vosk (English / 日本語) → dịch (dịch vụ của app Web Translate) → in cứng / phụ đề rời (ffmpeg). */

type Lang = "en" | "ja";
type Mode = "link" | "file";
type Burn = "hard" | "soft";
interface PackInfo { id: string; installed: boolean; size: number }
interface SttStatus { supported: boolean; packs: PackInfo[] }
type SttEvent = { kind: "progress"; ratio: number } | { kind: "words"; words: Word[] };
type DlEvent = { kind: "progress"; done: number; total: number; part: number } | { kind: "merge" };
interface UrlInfo { title: string; duration: number | null; site: string; width: number | null; height: number | null; subs: string[]; autoSubs: string[]; direct: boolean; impersonate?: boolean; track?: string | null; artist?: string | null }
/** Bộ nhận dạng giọng nói: Whisper qua API (Groq — gửi âm thanh đi), Whisper trên máy (whisper.cpp, offline, chậm), Vosk (nhanh, kém). */
type Asr = "cloud" | "whisper" | "vosk";
interface Lyrics { artist: string; track: string; duration: number; lrc: string }
interface WSeg { start: number; end: number; text: string }
/** Gói của Whisper trên máy (bộ chạy + mô hình). */
const WHISPER_PACKS = ["whisper", "whisper-turbo"];
/** Luồng video bắt được trong cửa sổ "Bắt video" (sniff.rs). */
interface Stream { url: string; kind: "hls" | "dash" | "file"; mime: string; size: number | null; duration: number | null; variants: number | null; height: number | null; drm: boolean; referer: string | null; origin: string | null; ua: string | null }
interface SniffState { label: string; page: string; title: string; streams: Stream[]; closed: boolean }
interface SniffEvent { label: string; title: string; streams: Stream[]; closed: boolean }
/** Luồng đã chọn để tải thay cho yt-dlp. */
interface Captured { label: string; page: string; title: string; stream: Stream }
/** Mã lỗi yt-dlp nên gợi ý "Bắt video trong trình duyệt". */
const SNIFF_CODES = ["__UNSUPPORTED_URL__", "__FORBIDDEN__", "__NO_FORMAT__", "__NEED_LOGIN__", "__UNAVAILABLE__", "__NETWORK__"];
/** Luồng nên chọn lên đầu: playlist master (nhiều chất lượng) → HLS có thời lượng → DASH → file lớn. */
function streamRank(s: Stream): number {
  if (s.drm) return 9;
  if (s.kind === "hls") return s.variants ? 0 : s.duration ? 1 : 2;
  if (s.kind === "dash") return 3;
  return 4;
}
function hostOf(u: string): string {
  try { return new URL(u).host; } catch { return u; }
}
/** URL gọn để hiện: host + đuôi đường dẫn. */
function shortUrl(u: string): string {
  try {
    const x = new URL(u);
    const p = x.pathname.length > 48 ? `…${x.pathname.slice(-46)}` : x.pathname;
    return x.host + p;
  } catch { return u.slice(0, 80); }
}
interface Downloaded { dir: string; video: string; subs: string | null }
type StepKey = "download" | "subs" | "lyrics" | "ocr" | "stt" | "translate" | "burn";
const STEP_ORDER: StepKey[] = ["download", "subs", "lyrics", "ocr", "stt", "translate", "burn"];
/** Lời thoại lấy từ đâu: giọng nói (Vosk) hoặc phụ đề in sẵn trên hình (OCR của Windows). */
type TextSrc = "voice" | "ocr";
/** Thời lượng dạng 12.3s / 4m 05s / 1h 02m. */
function fmtElapsed(ms: number): string {
  const sec = ms / 1000;
  if (sec < 60) return `${sec.toFixed(1)}s`;
  const m = Math.floor(sec / 60), ss = Math.floor(sec % 60);
  if (m < 60) return `${m}m ${String(ss).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}
/** Đồng hồ chạy (tự vẽ lại mỗi nửa giây — component nhỏ, không vẽ lại cả trang). `end` có thì đứng yên. */
function Elapsed({ start, end }: { start: number; end?: number }) {
  const [now, setNow] = useState(() => performance.now());
  useEffect(() => {
    if (end != null) return;
    const h = window.setInterval(() => setNow(performance.now()), 500);
    return () => window.clearInterval(h);
  }, [end]);
  return <>{fmtElapsed(Math.max(0, (end ?? now) - start))}</>;
}
type StepState = "todo" | "run" | "done" | "skip";

const SPOKEN: { id: Lang; label: string }[] = [
  { id: "en", label: "English" },
  { id: "ja", label: "日本語" },
];
const TARGETS: { id: string; label: string }[] = [
  { id: "vi", label: "Tiếng Việt" },
  { id: "en", label: "English" },
  { id: "ja", label: "日本語" },
  { id: "zh-CN", label: "中文 简体" },
  { id: "zh-TW", label: "中文 繁體" },
  { id: "ko", label: "한국어" },
  { id: "fr", label: "Français" },
  { id: "de", label: "Deutsch" },
  { id: "es", label: "Español" },
  { id: "ru", label: "Русский" },
  { id: "th", label: "ไทย" },
];
const COOKIE_BROWSERS = [
  { id: "firefox", label: "Firefox" },
  { id: "chrome", label: "Chrome" },
  { id: "edge", label: "Edge" },
  { id: "brave", label: "Brave" },
];
/** yt-dlp đặt version theo ngày (2026.10.26). Cũ hơn chừng này ngày → nhắc cập nhật (YouTube đổi chống bot liên tục). */
const YTDLP_STALE_DAYS = 30;
function ytdlpAgeDays(version: string): number | null {
  const m = /^(\d{4})\.(\d{2})\.(\d{2})/.exec(version);
  if (!m) return null;
  const d = Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return Math.floor((Date.now() - d) / 86_400_000);
}
type Quality = "accurate" | "fast";
/** Tên mô hình theo mã gói: "ja-fast" → "日本語 (Fast)". */
const modelName = (id: string) => id.startsWith("whisper") ? "Whisper large-v3-turbo" : (id.endsWith("-fast") ? t("vtrans.modelNameFast", { lang: langName(id.slice(0, -5)) }) : t("vtrans.modelNameAccurate", { lang: langName(id) }));
const langName = (id: string) => SPOKEN.find((l) => l.id === id)?.label ?? TARGETS.find((l) => l.id === id)?.label ?? id;
/** Kết quả một lần dịch phía Rust: DeepL nếu có key, hết hạn mức / lỗi thì Google miễn phí. */
type TrUsed = "deepl" | "google" | "ai";
interface TrOut { texts: string[]; used: TrUsed; fallback: string | null }
/** Thứ tự dịch vụ: lượt dùng dịch vụ "thấp" nhất trong các lô → ghi lượt đó (người dùng cần biết bản dịch kém hơn). */
const TR_RANK: Record<TrUsed, number> = { ai: -1, deepl: 0, google: 1 };
interface DeeplUsage { hasKey: boolean; count: number | null; limit: number | null; quotaOut: boolean; error: string | null }
/** Dịch vụ đã dùng cho một lượt (hiện ở đầu kết quả + cảnh báo khi phải chuyển sang Google). */
interface TrInfo { used: TrUsed; fallback: string | null; /** Tên mục AI (khi dịch bằng AI, hoặc AI lỗi rồi chuyển). */ ai?: string; /** AI lỗi giữa chừng → câu lỗi. */ aiFail?: string }
const usedName = (u: TrUsed, ai?: string) => (u === "ai" ? ai ?? "AI" : u === "deepl" ? "DeepL" : t("vtrans.svcGoogleFree"));
/** Tên hiển thị một mục AI: "Groq · llama-3.3-70b-versatile". */
const aiName = (e: AiEntry) => `${e.label || providerOf(e.provider).name} · ${aiModel(e)}`;
/** Số câu mỗi lần gửi AI (đủ ngữ cảnh, không quá dài để model trả thiếu dòng). */
const AI_BATCH = 40;

/**
 * Dịch bằng model AI người dùng cấu hình ở Settings (key trong keyring): gửi từng lô câu liền nhau kèm ~12 cặp câu
 * đã dịch ngay trước làm ngữ cảnh → model hiểu ai nói với ai, giữ xưng hô (con/bố…) và tên riêng nhất quán cả tập.
 * Lô nào lỗi (hết hạn mức, key sai, trả sai định dạng) → phần còn lại dịch bằng DeepL / Google như cũ + cảnh báo.
 */
async function translateCuesAi(list: Cue[], from: string, to: string, e: AiEntry, onRatio: (r: number) => void, stopped: () => boolean): Promise<{ cues: Cue[]; info: TrInfo }> {
  const { base, auth } = aiEndpoint(e);
  const name = aiName(e);
  const out = list.map((c) => ({ ...c }));
  for (let i = 0; i < list.length; i += AI_BATCH) {
    if (stopped()) throw new Error("__CANCELLED__");
    const lines = list.slice(i, i + AI_BATCH).map((c) => c.text);
    const context = out.slice(Math.max(0, i - 12), i).map((c) => ({ src: c.text, tr: c.trans ?? "" }));
    try {
      const r = await invoke<string[]>("ai_translate", { id: e.id, baseUrl: base, auth, model: aiModel(e), from, to, lines, context });
      r.forEach((tx, k) => { out[i + k].trans = tx; });
    } catch (err) {
      if (isCancel(err) || stopped()) throw err;
      const rest = await translateCues(list.slice(i), from, to, (rr) => onRatio((i + rr * (list.length - i)) / list.length), stopped);
      rest.cues.forEach((c, k) => { out[i + k].trans = c.trans; });
      return { cues: out, info: { used: rest.info.used, fallback: null, ai: name, aiFail: vtErr(err).split("\n")[0] } };
    }
    onRatio(Math.min(1, (i + AI_BATCH) / list.length));
  }
  return { cues: out, info: { used: "ai", fallback: null, ai: name } };
}
const fmtNum = (n: number) => n.toLocaleString("vi-VN");
const ls = (k: string, d: string) => localStorage.getItem(`devstation.vtrans.${k}`) ?? d;
const lsSet = (k: string, v: string) => localStorage.setItem(`devstation.vtrans.${k}`, v);

/** Phụ đề có sẵn cho ngôn ngữ nói: ưu tiên người đăng làm, rồi tự động (YouTube "en-orig" / "en"). */
function pickSubs(info: UrlInfo | null, lang: Lang): { code: string; auto: boolean } | null {
  if (!info) return null;
  const hit = (list: string[]) => list.find((c) => c === lang || c === `${lang}-orig`) ?? list.find((c) => c.startsWith(`${lang}-`));
  const m = hit(info.subs);
  if (m) return { code: m, auto: false };
  const a = info.autoSubs.find((c) => c === `${lang}-orig`) ?? hit(info.autoSubs);
  return a ? { code: a, auto: true } : null;
}

/**
 * Dịch phụ đề THEO ĐOẠN (không theo từng câu rời): gom câu liền nhau thành đoạn (`translationBlocks`), gửi mỗi đoạn dạng
 * HTML với từng câu bọc `<a i=k>` → dịch vụ thấy đủ ngữ cảnh mà vẫn giữ thẻ → tách lại đúng câu. Dịch vụ gộp mất thẻ
 * → chia bản dịch cả đoạn theo tỉ lệ độ dài câu gốc. Trước đây dịch từng câu rời (câu bị cắt giữa ý) → bản dịch rời rạc.
 */
async function translateCues(list: Cue[], from: string, to: string, onRatio: (r: number) => void, stopped: () => boolean): Promise<{ cues: Cue[]; info: TrInfo }> {
  const blocks = translationBlocks(list);
  const htmls = blocks.map((b) => blockHtml(list, b));
  const res: string[] = [];
  // Lô nào phải chuyển sang Google thì cả lượt ghi là Google (+ lý do) — người dùng cần biết bản dịch kém hơn.
  let info: TrInfo = { used: "deepl", fallback: null };
  for (let i = 0; i < htmls.length; i += 40) {
    if (stopped()) throw new Error("__CANCELLED__");
    const r = await invoke<TrOut>("stt_translate", { texts: htmls.slice(i, i + 40), from, to, html: true });
    res.push(...r.texts);
    if (TR_RANK[r.used] >= TR_RANK[info.used]) info = { used: r.used, fallback: info.fallback ?? r.fallback };
    onRatio(Math.min(1, (i + 40) / htmls.length));
  }
  const out = list.map((c) => ({ ...c }));
  blocks.forEach((b, bi) => {
    const translated = res[bi] ?? "";
    const parts = splitBlockHtml(translated, b.length);
    const whole = unescHtml(translated).replace(/\s+/g, " ").trim();
    const fill = parts.every((p) => p) ? (parts as string[]) : splitProportional(whole, b.map((ci) => list[ci].text.length), to);
    b.forEach((ci, k) => { out[ci].trans = fill[k] || ""; });
  });
  return { cues: out, info };
}

/** Tên file an toàn từ tiêu đề video. */
function safeName(s: string): string {
  return s.replace(/[\\/:*?"<>|\u0000-\u001f]+/g, " ").replace(/\s+/g, " ").trim().slice(0, 120) || "video";
}

/** Mã lỗi (phần trước dòng đầu tiên): Rust trả "<MÃ>\n<dòng lỗi gốc của yt-dlp>". */
function errCode(e: unknown): string {
  return (e instanceof Error ? e.message : String(e)).split("\n")[0];
}
/** Lỗi này nên mở ô "Cookie đăng nhập" (trang cần phiên đăng nhập / chặn trình tải). */
const COOKIE_CODES = ["__BOT_CHECK__", "__NEED_LOGIN__", "__FORBIDDEN__", "__RATE_LIMIT__", "__NO_FORMAT__"];
const wantsCookies = (code: string) => COOKIE_CODES.includes(code) || code.startsWith("__COOKIE_FAIL__");

function vtErr(e: unknown): string {
  const full = e instanceof Error ? e.message : String(e);
  const nl = full.indexOf("\n");
  const s = nl < 0 ? full : full.slice(0, nl);
  const raw = nl < 0 ? "" : full.slice(nl + 1).trim();
  /** Câu dễ hiểu + dòng lỗi gốc (để chẩn đoán / tra cứu). */
  const withRaw = (msg: string) => (raw ? `${msg}\n${t("vtrans.errDetail", { detail: raw })}` : msg);
  const map: Record<string, string> = {
    __BAD_HASH__: t("vtrans.sttBadHash"),
    __UNSUPPORTED__: t("vtrans.sttUnsupported"),
    __NEED_RUNTIME__: t("vtrans.sttNeedDownload"),
    __NEED_YTDLP__: t("vtrans.needYtdlp"),
    __BAD_URL__: t("vtrans.badUrl"),
    __UNSUPPORTED_URL__: t("vtrans.unsupportedUrl"),
    __NEED_LOGIN__: t("vtrans.needLogin"),
    __DRM__: t("vtrans.drm"),
    __UNAVAILABLE__: t("vtrans.unavailable"),
    __TIMEOUT__: t("vtrans.timeout"),
    __BOT_CHECK__: t("vtrans.botCheck"),
    __FORBIDDEN__: t("vtrans.forbidden"),
    __RATE_LIMIT__: t("vtrans.rateLimit"),
    __GEO__: t("vtrans.geo"),
    __LIVE__: t("vtrans.live"),
    __NO_FORMAT__: t("vtrans.noFormat"),
    __NETWORK__: t("vtrans.network"),
    __SERVER_ERROR__: t("vtrans.serverError"),
    __STREAM_EXPIRED__: t("vtrans.streamExpired"),
  };
  if (s === "__AI_QUOTA__") return withRaw(t("vtrans.aiQuota"));
  if (s === "__AI_BAD__") return withRaw(t("vtrans.aiBad"));
  if (s === "__NO_KEY__") return t("vtrans.aiNoKey");
  if (s.startsWith("__OCR_NO_LANG__:")) return t("vtrans.ocrNoLang", { lang: s.slice(16) });
  if (s.startsWith("__COOKIE_FAIL__:")) return t("vtrans.cookieFail", { detail: s.slice(16) });
  if (map[s]) return withRaw(map[s]);
  if (s.startsWith("__NEED_MODEL__")) return t("vtrans.sttNeedDownload");
  return errText(e);
}

/** ←/→ trong nhóm nút chọn (segmented) = chọn mục kề bên (một điểm dừng Tab cho cả nhóm, như radio group). */
function segKeys(e: KeyboardEvent<HTMLDivElement>) {
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
  const btns = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"));
  const i = btns.findIndex((b) => b === document.activeElement);
  if (i < 0) return;
  e.preventDefault();
  const next = btns[(i + (e.key === "ArrowRight" ? 1 : btns.length - 1)) % btns.length];
  next.focus();
  next.click();
}

/** Nhóm nút chọn: mục đang chọn là điểm dừng Tab duy nhất. */
function Seg<T extends string>({ items, value, onPick, disabled, label }: { items: { id: T; label: ReactNode; title?: string }[]; value: T; onPick: (v: T) => void; disabled?: boolean; label: string }) {
  return (
    <div className="ax-seg" role="radiogroup" aria-label={label} onKeyDown={segKeys}>
      {items.map((it) => (
        <button key={it.id} role="radio" aria-checked={value === it.id} tabIndex={value === it.id ? 0 : -1} className={value === it.id ? "on" : ""} disabled={disabled} title={it.title} onClick={() => onPick(it.id)}>
          {it.label}
        </button>
      ))}
    </div>
  );
}

export function VideoTranslateView() {
  const tr = useT();
  const m = useMediaSource();
  const { hasFf, busy, setBusy, jobId, stopRef } = m;
  const [mode, setMode] = useState<Mode>(() => (ls("mode", "link") as Mode));
  const [url, setUrl] = useState("");
  const [info, setInfo] = useState<UrlInfo | null>(null);
  const [infoBusy, setInfoBusy] = useState(false);
  const [infoErr, setInfoErr] = useState("");
  /** Mã lỗi của lần đọc link gần nhất (gợi ý bắt video khi yt-dlp không đọc được trang). */
  const [infoCode, setInfoCode] = useState("");
  const [sniff, setSniff] = useState<SniffState | null>(null);
  const sniffRef = useRef<SniffState | null>(null);
  sniffRef.current = sniff;
  const [captured, setCaptured] = useState<Captured | null>(null);
  // Luồng bắt được trong cửa sổ trang — nghe THEO CỬA SỔ (Rust emit_to đúng cửa sổ đã mở trang).
  useEffect(() => {
    const un = getCurrentWebviewWindow().listen<SniffEvent>("sniff-media", (e) => {
      const cur = sniffRef.current;
      if (!cur || e.payload.label !== cur.label) return;
      setSniff({ ...cur, title: e.payload.title || cur.title, streams: e.payload.streams, closed: e.payload.closed });
    });
    return () => { void un.then((f) => f()); };
  }, []);
  const [yt, setYt] = useState<FfmpegInfo | null | undefined>(undefined);
  const [status, setStatus] = useState<SttStatus | null>(null);
  const [lang, setLang] = useState<Lang>(() => ls("lang", "en") as Lang);
  const [target, setTarget] = useState(() => ls("to", "vi"));
  /** Mô hình nhận dạng: bản lớn (chính xác, chậm, nhiều RAM) hoặc bản small (nhanh). */
  const [quality, setQuality] = useState<Quality>(() => (ls("quality", "accurate") === "fast" ? "fast" : "accurate"));
  const modelId = quality === "fast" ? `${lang}-fast` : lang;
  const [pick, setPick] = useState<SubPick>(() => ls("pick", "trans") as SubPick);
  const [burnMode, setBurnMode] = useState<Burn>(() => ls("burn", "hard") as Burn);
  const [subPos, setSubPos] = useState<SubPos>(() => ls("pos", "bottom") as SubPos);
  const [useSubs, setUseSubs] = useState(() => ls("useSubs", "1") === "1");
  const [textSrc, setTextSrc] = useState<TextSrc>(() => (ls("textSrc", "voice") === "ocr" ? "ocr" : "voice"));
  /** Phụ đề gốc in sẵn nằm ở dải dưới hay trên khung hình. */
  /** Dịch bằng: "auto" (chưa chọn) = mục AI đầu tiên nếu có; "" = DeepL / Google; còn lại = id mục AI ở Settings. */
  const [engine, setEngine] = useState(() => ls("engine", "auto"));
  /** Mục AI dùng được (có model + đã lưu key). Đọc lại khi cửa sổ được focus (vừa thêm key ở cửa sổ Settings). */
  const [aiList, setAiList] = useState<AiEntry[]>([]);
  useEffect(() => {
    const load = () => {
      const all = readAiEntries().filter((e) => aiModel(e));
      if (!all.length) { setAiList([]); return; }
      invoke<boolean[]>("ai_key_has", { ids: all.map((e) => e.id) }).then((h) => setAiList(all.filter((_, i) => h[i])), () => setAiList([]));
    };
    load();
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, []);
  /** Bộ nhận dạng đã chọn ("" = tự chọn: có key Groq → Whisper Groq, không → Whisper trên máy). */
  const [asr, setAsr] = useState<Asr | "">(() => ls("asr", "") as Asr | "");
  const groqEntry = aiList.find((e) => e.provider === "groq") ?? null;
  const asrEff: Asr = asr === "cloud" ? (groqEntry ? "cloud" : "whisper") : asr || (groqEntry ? "cloud" : "whisper");
  /** Bài hát: tìm lời gốc có mốc thời gian trên LRCLIB trước khi nhận dạng giọng. */
  const [useLyrics, setUseLyrics] = useState(() => ls("lyrics", "1") === "1");
  const [lyricsInfo, setLyricsInfo] = useState("");
  const aiSel = (engine === "auto" ? aiList[0] : aiList.find((e) => e.id === engine)) ?? null;
  const [ocrRegion, setOcrRegion] = useState<SubPos>(() => ls("ocrRegion", "bottom") as SubPos);
  /** Mốc thời gian từng bước + cả lượt (performance.now) để hiện thời gian chạy. */
  const [stepT, setStepT] = useState<Partial<Record<StepKey, { s: number; e?: number }>>>({});
  const [runT, setRunT] = useState<{ s: number; e?: number } | null>(null);
  const [keepOrig, setKeepOrig] = useState(() => ls("keepOrig", "0") === "1");
  /** Trình duyệt lấy cookie đăng nhập (YouTube bắt xác nhận không phải bot). "" = không dùng. */
  const [cookies, setCookies] = useState(() => ls("cookies", ""));
  const [needCookies, setNeedCookies] = useState(false);
  /** Trình duyệt có trên máy (lọc danh sách cookie). */
  const [browsers, setBrowsers] = useState<string[]>([]);
  /** Vừa tự chọn Firefox khi YouTube bắt xác nhận bot. */
  const [autoCookie, setAutoCookie] = useState(false);
  const [steps, setSteps] = useState<Partial<Record<StepKey, StepState>>>({});
  const [live, setLive] = useState<Word[]>([]);
  const [cues, setCues] = useState<Cue[] | null>(null);
  const [cueLang, setCueLang] = useState<{ orig: string; trans: string; from: "subs" | "vosk" | "ocr" | "lyrics" | "whisper" }>({ orig: "en", trans: "", from: "vosk" });
  const [warn, setWarn] = useState("");
  /** Hạn mức DeepL + ô nhập key (key dùng chung app Web Translate). */
  const [deepl, setDeepl] = useState<DeeplUsage | null>(null);
  const [trInfo, setTrInfo] = useState<TrInfo | null>(null);
  /** Video kết quả của lượt gần nhất (hiện đầu tiên, có nút Mở video). */
  const [last, setLast] = useState<(Done & { kind: Burn }) | null>(null);
  const [done, setDone] = useState<Done[]>([]);
  /** Video đã có trên máy cho lượt hiện tại (file chọn / bản tải về) — để xuất lại không phải tải lại. */
  const cur = useRef<{ video: string; probe: Probe; name: string; title: string; dir?: string } | null>(null);
  /** Kết quả hiện tại đã được lưu ra file nào chưa (chưa → hỏi trước khi bỏ). */
  const saved = useRef(true);

  const refreshStatus = () => invoke<SttStatus>("stt_status").then(setStatus, () => setStatus(null));
  const [ytUpd, setYtUpd] = useState(false);
  const [ytUpdMsg, setYtUpdMsg] = useState("");
  /** Cập nhật yt-dlp do app tải (yt-dlp -U) rồi dò lại phiên bản. */
  const updateYt = async () => {
    setYtUpd(true);
    setYtUpdMsg("");
    try { setYtUpdMsg(await invoke<string>("media_ytdlp_update")); } catch (e) { setYtUpdMsg(errText(e)); }
    finally { setYtUpd(false); detectYt(); }
  };
  const detectYt = () => { setYt(undefined); invoke<FfmpegInfo | null>("media_ytdlp").then(setYt, () => setYt(null)); };
  const refreshDeepl = () => invoke<DeeplUsage>("webtr_deepl_usage").then(setDeepl, () => setDeepl(null));
  useEffect(() => { void refreshDeepl(); }, []);
  const forgetDeeplKey = async () => {
    if (!(await confirmDialog({ title: tr("vtrans.deeplForgetTitle"), message: tr("vtrans.deeplForgetConfirm"), confirmLabel: tr("vtrans.deeplForget"), danger: true }))) return;
    await invoke("webtr_forget_key", { provider: "deepl" }).catch(() => {});
    void refreshDeepl();
  };
  useEffect(() => { void refreshStatus(); detectYt(); invoke<string[]>("media_browsers").then(setBrowsers, () => setBrowsers([])); }, []);
  /** YouTube bắt xác nhận bot / cần đăng nhập → hiện ô cookie; chưa chọn trình duyệt mà máy có Firefox thì chọn sẵn Firefox. */
  const onLoginNeeded = () => {
    setNeedCookies(true);
    if (!cookies && browsers.includes("firefox")) {
      setCookies("firefox");
      lsSet("cookies", "firefox");
      setAutoCookie(true);
    }
  };
  const dropTemp = () => {
    if (cur.current?.dir) void invoke("media_remove", { path: cur.current.dir });
    cur.current = null;
  };
  // Đóng app: bỏ thư mục tải tạm (mô hình Vosk chạy trong tiến trình con, tự thoát sau mỗi lượt).
  useEffect(() => () => { dropTemp(); }, []);
  // Chọn / kéo-thả file → sang chế độ file. KHÔNG xoá kết quả cũ: chỉ lượt "Bắt đầu" kế tiếp mới thay nó.
  /** Nguồn (link / đường dẫn file) của kết quả đang hiện — sang nguồn khác thì dọn phần của video trước. */
  const resultSrc = useRef("");
  /** Dọn mọi thứ của video trước (bước, thẻ kết quả, phụ đề, cảnh báo, lỗi, thư mục tải tạm); giữ danh sách "File đã lưu". */
  const clearResult = () => {
    setCues(null);
    setLive([]);
    setLast(null);
    setSteps({});
    setStepT({});
    setRunT(null);
    setWarn("");
    setTrInfo(null);
    m.setErr("");
    m.setCancelled(false);
    dropTemp();
    resultSrc.current = "";
    saved.current = true;
  };
  /**
   * Sang nguồn mới (dán link khác / chọn file khác): kết quả cũ chưa lưu ra file nào thì hỏi trước; trả false = giữ lại.
   * Trước đây kết quả video cũ nằm lại khi đã sang link mới → lẫn lộn.
   */
  const switchSource = async (src: string): Promise<boolean> => {
    if (!resultSrc.current || resultSrc.current === src) return true;
    if (cues && !saved.current && !(await confirmDialog({ title: tr("vtrans.discardTitle"), message: tr("vtrans.discardConfirm"), confirmLabel: tr("vtrans.discardOk") }))) return false;
    clearResult();
    return true;
  };
  m.onLoaded.current = (path) => { setMode("file"); lsSet("mode", "file"); void switchSource(path); };
  const record = (d: Done) => { saved.current = true; setDone((x) => [d, ...x].slice(0, 20)); };

  /** Đọc thông tin link; trả về để `run` dùng ngay (state chưa kịp cập nhật). */
  const loadInfo = async (u = url): Promise<UrlInfo | null> => {
    const v = u.trim();
    if (!v) return null;
    if (!(await switchSource(v))) return null;
    setInfo(null);
    setInfoErr("");
    setInfoCode("");
    setCaptured(null);
    setInfoBusy(true);
    try {
      const inf = await invoke<UrlInfo>("media_url_info", { url: v, cookies: cookies || null });
      setInfo(inf);
      return inf;
    } catch (e) {
      if (wantsCookies(errCode(e))) onLoginNeeded();
      setInfoCode(errCode(e));
      setInfoErr(vtErr(e));
      return null;
    } finally {
      setInfoBusy(false);
    }
  };

  const setStep = (k: StepKey, s: StepState) => {
    setSteps((p) => ({ ...p, [k]: s }));
    const now = performance.now();
    if (s === "run") setStepT((p) => ({ ...p, [k]: { s: now } }));
    else if (s === "done") setStepT((p) => (p[k] ? { ...p, [k]: { s: p[k]!.s, e: now } } : p));
  };
  const pack = (id: string) => status?.packs.find((p) => p.id === id);
  const subsAvail = mode === "link" ? pickSubs(info, lang) : null;
  const willVosk = textSrc === "voice" && !(useSubs && subsAvail);
  const sttPacks = asrEff === "vosk" ? ["runtime", modelId] : asrEff === "whisper" ? WHISPER_PACKS : [];
  const missingSize = willVosk ? sttPacks.map(pack).filter((p): p is PackInfo => !!p && !p.installed).reduce((n, p) => n + p.size, 0) : 0;
  const to = target && target !== lang ? target : "";
  const effPick: SubPick = to ? pick : "orig";
  const fileUsable = !!m.probe && (m.probe.streams.length > 0 || (!hasFf && m.probe.error === "__NEED_FFMPEG__"));
  /** Lý do chưa bấm Bắt đầu được (hiện cạnh nút). */
  const blockReason = busy || infoBusy ? "" : textSrc === "ocr" && !hasFf ? tr("vtrans.ocrNeedFfmpeg") : willVosk && asrEff !== "vosk" && !hasFf ? tr("vtrans.whisperNeedFfmpeg") : mode === "link" ? (url.trim() ? "" : tr("vtrans.needUrl")) : !m.src ? tr("vtrans.needFile") : m.probing || fileUsable ? "" : tr("vtrans.axNoAudio");
  const ready = !busy && !infoBusy && !blockReason && (mode === "link" || fileUsable);

  /** Tải gói Vosk (bộ chạy + mô hình `lang`) còn thiếu — hỏi trạng thái mới nhất, không dùng state cũ. */
  const ensurePacks = async (ids: string[]) => {
    const st = await invoke<SttStatus>("stt_status");
    if (!st.supported) throw new Error("__UNSUPPORTED__");
    const need = ids.map((id) => st.packs.find((x) => x.id === id)).filter((x): x is PackInfo => !!x && !x.installed);
    for (const p of need) {
      const label = p.id === "runtime" ? tr("vtrans.sttDlRuntime") : p.id === "whisper" ? tr("vtrans.whisperDlRuntime") : tr("vtrans.sttDlModel", { lang: modelName(p.id) });
      const ch = new Channel<[number, number]>();
      ch.onmessage = ([d, total]) => setBusy({ label: `${label} ${fmtSize(d)} / ${fmtSize(total)}`, ratio: total ? d / total : null });
      setBusy({ label, ratio: 0 });
      jobId.current = `vt-dl-${Date.now()}`;
      await invoke("stt_download", { id: jobId.current, packId: p.id, onProgress: ch });
      jobId.current = "";
      if (stopRef.current) throw new Error("__CANCELLED__");
    }
    if (need.length) void refreshStatus();
  };

  /** Ghép phụ đề vào video → `out`. */
  const burnTo = async (out: string, kind: Burn, list: Cue[], langs: { orig: string; trans: string }, p: SubPick) => {
    const c = cur.current;
    if (!c) throw new Error(tr("vtrans.noSource"));
    const track = (which: "orig" | "trans") => ({
      content: toSrt(list, which),
      lang: iso3(which === "orig" ? langs.orig : langs.trans),
      title: langName(which === "orig" ? langs.orig : langs.trans),
    });
    const tracks = p === "orig" ? [track("orig")] : p === "trans" ? [track("trans")] : [track("trans"), track("orig")];
    const ass = kind === "hard" ? toAss(list, { width: c.probe.width ?? 0, height: c.probe.height ?? 0, origLang: langs.orig, transLang: langs.trans || langs.orig, pick: p, position: subPos }) : null;
    const ch = new Channel<number>();
    const label = kind === "hard" ? tr("vtrans.sttBurning") : tr("vtrans.sttMuxing");
    ch.onmessage = (r) => setBusy({ label, ratio: r });
    setBusy({ label, ratio: c.probe.duration ? 0 : null });
    jobId.current = `vt-sub-${Date.now()}`;
    await invoke("media_subtitle", { id: jobId.current, input: c.video, output: out, mode: kind, tracks, ass, duration: c.probe.duration, onProgress: ch });
    jobId.current = "";
  };

  const askOut = async (kind: Burn, title: string, srcName: string) => {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const ext = kind === "hard" || /\.(mp4|m4v|mov)$/i.test(srcName) ? "mp4" : "mkv";
    const dir = mode === "file" && m.src && !m.src.staged ? m.src.path.slice(0, m.src.path.length - baseName(m.src.path).length) : "";
    const out = await save({ defaultPath: `${dir}${safeName(title)}.${to || lang}${kind === "soft" ? ".subs" : ""}.${ext}`, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] });
    return typeof out === "string" ? out : null;
  };

  /** Chạy hết: (đọc link) → (tải) → phụ đề có sẵn / Vosk → dịch → ghép. Hỏi chỗ lưu TRƯỚC để người dùng đi làm việc khác. */
  const run = async (capArg?: Captured) => {
    if (!ready) return;
    if (cues && !saved.current && !(await confirmDialog({ title: tr("vtrans.discardTitle"), message: tr("vtrans.discardConfirm"), confirmLabel: tr("vtrans.start") }))) return;
    clearResult(); // đã hỏi (nếu cần) → dọn kết quả cũ ngay, bước đọc link sau đó khỏi hỏi lại
    m.begin();
    setWarn("");
    // Link chưa đọc thông tin → đọc luôn (một nút cho cả luồng).
    // Luồng bắt được trong trình duyệt (cho đúng trang đang nhập) → tải luồng đó thay cho yt-dlp.
    const cap = mode === "link" ? capArg ?? (captured && captured.page === url.trim() ? captured : null) : null;
    let inf = info;
    if (cap) inf = { title: cap.title, duration: cap.stream.duration, site: "capture", width: null, height: null, subs: [], autoSubs: [], direct: false };
    else if (mode === "link" && !inf) {
      inf = await loadInfo();
      if (!inf) return;
    }
    if (mode === "file" && (!m.src || !m.probe)) return;
    const title = mode === "link" ? inf!.title : m.src!.name.replace(/\.[^.]+$/, "");
    const ocr = textSrc === "ocr";
    const sub = mode === "link" && useSubs && !ocr ? pickSubs(inf, lang) : null;
    const out = hasFf ? await askOut(burnMode, title, mode === "link" ? ".mp4" : m.src!.name) : null;
    if (hasFf && !out) return;
    setCues(null);
    setLive([]);
    setLast(null);
    setTrInfo(null);
    dropTemp();
    resultSrc.current = mode === "link" ? url.trim() : m.src!.path;
    const plan: Partial<Record<StepKey, StepState>> = { translate: to ? "todo" : "skip", burn: hasFf ? "todo" : "skip" };
    if (mode === "link") plan.download = "todo";
    if (ocr) plan.ocr = "todo";
    else if (sub) plan.subs = "todo";
    else { if (useLyrics) plan.lyrics = "todo"; plan.stt = "todo"; }
    setLyricsInfo("");
    setSteps(plan);
    setStepT({});
    const t0 = performance.now();
    setRunT({ s: t0 });
    let wav = "";
    try {
      // 1. Nguồn
      let subsFile: string | null = null;
      if (mode === "link") {
        setStep("download", "run");
        const ch = new Channel<DlEvent>();
        ch.onmessage = (ev) => {
          if (ev.kind === "merge") setBusy({ label: tr("vtrans.merging"), ratio: null });
          else setBusy({ label: `${tr("vtrans.downloading")}${ev.part > 1 ? ` (${ev.part})` : ""} ${fmtSize(ev.done)}${ev.total ? ` / ${fmtSize(ev.total)}` : ""}`, ratio: ev.total ? ev.done / ev.total : null });
        };
        setBusy({ label: tr("vtrans.downloading"), ratio: null });
        jobId.current = `vt-get-${Date.now()}`;
        const sch = new Channel<number>();
        sch.onmessage = (r) => setBusy({ label: tr("vtrans.downloadingStream"), ratio: r > 0 ? r : null });
        if (cap) setBusy({ label: tr("vtrans.downloadingStream"), ratio: null });
        const dl = cap
          ? await invoke<Downloaded>("media_download_stream", { id: jobId.current, label: cap.label, stream: cap.stream, duration: cap.stream.duration, onProgress: sch })
          : await invoke<Downloaded>("media_download", { id: jobId.current, url: url.trim(), subLang: sub?.code ?? null, subAuto: !!sub?.auto, cookies: cookies || null, impersonate: !!inf?.impersonate, onProgress: ch });
        jobId.current = "";
        // Tải xong luồng bắt được → đóng cửa sổ trang (đỡ RAM, trang xem phim hay chạy quảng cáo nền).
        if (cap) { void invoke("sniff_close", { label: cap.label }); setSniff(null); }
        const probe = await invoke<Probe>("media_probe", { path: dl.video });
        cur.current = { video: dl.video, probe, name: `${safeName(title)}.mp4`, title, dir: dl.dir };
        subsFile = dl.subs;
        setStep("download", "done");
      } else {
        cur.current = { video: m.src!.path, probe: m.probe!, name: m.src!.name, title };
      }
      const c = cur.current!;

      // 2. Phụ đề có sẵn hoặc nhận dạng
      let list: Cue[] = [];
      let from: "subs" | "vosk" | "ocr" | "lyrics" | "whisper" = "vosk";
      if (ocr) {
        setStep("ocr", "run");
        const och = new Channel<{ kind: "progress"; ratio: number }>();
        och.onmessage = (ev) => setBusy({ label: tr("vtrans.ocrReading"), ratio: ev.ratio });
        setBusy({ label: tr("vtrans.ocrReading"), ratio: null });
        jobId.current = `vt-ocr-${Date.now()}`;
        list = await invoke<Cue[]>("ocr_subs", { id: jobId.current, input: c.video, lang, region: ocrRegion, width: c.probe.width ?? null, height: c.probe.height ?? null, duration: c.probe.duration, onEvent: och });
        jobId.current = "";
        if (!list.length) throw new Error(tr("vtrans.ocrNone"));
        from = "ocr";
        setStep("ocr", "done");
      }
      if (subsFile) {
        setStep("subs", "run");
        setBusy({ label: tr("vtrans.readingSubs"), ratio: null });
        try {
          list = parseSubFile(subsFile, await invoke<string>("media_read_text", { path: subsFile }), lang);
          from = "subs";
        } catch {
          list = [];
        }
        setStep("subs", list.length ? "done" : "skip");
      } else if (plan.subs) {
        setStep("subs", "skip"); // xin phụ đề mà trang không trả → dùng Vosk
      }
      // Bài hát: lời gốc có mốc từ LRCLIB (chỉ gửi tên bài / nghệ sĩ / tiêu đề) — chính xác hơn mọi bộ nhận dạng.
      if (!list.length && !ocr && plan.lyrics) {
        setStep("lyrics", "run");
        setBusy({ label: tr("vtrans.lyricsFinding"), ratio: null });
        const li = mode === "link" ? inf : null;
        const ly = await invoke<Lyrics | null>("lyrics_find", { title, artist: li?.artist ?? null, track: li?.track ?? null, duration: c.probe.duration, lang }).catch(() => null);
        if (ly) {
          list = parseLrc(ly.lrc);
          from = "lyrics";
          setLyricsInfo(`${ly.artist} – ${ly.track}`);
        }
        setStep("lyrics", list.length ? "done" : "skip");
        if (list.length) setStep("stt", "skip");
      }
      if (!list.length && !ocr && asrEff !== "vosk") {
        setStep("stt", "run");
        const wch = new Channel<{ kind: "progress"; ratio: number }>();
        const wl = asrEff === "cloud" ? tr("vtrans.whisperCloudRunning", { name: groqEntry ? aiName(groqEntry).split(" · ")[0] : "Groq" }) : tr("vtrans.whisperRunning");
        wch.onmessage = (ev) => setBusy({ label: wl, ratio: ev.ratio });
        if (asrEff === "whisper") await ensurePacks(WHISPER_PACKS);
        setBusy({ label: wl, ratio: null });
        jobId.current = `vt-stt-${Date.now()}`;
        const segs = asrEff === "cloud" && groqEntry
          ? await invoke<WSeg[]>("stt_whisper_cloud", { id: jobId.current, entry: groqEntry.id, baseUrl: aiEndpoint(groqEntry).base, model: null, input: c.video, lang, onEvent: wch })
          : await invoke<WSeg[]>("stt_whisper_local", { id: jobId.current, input: c.video, lang, duration: c.probe.duration, onEvent: wch });
        jobId.current = "";
        list = splitLongCues(segs, lang);
        from = "whisper";
        setStep("stt", "done");
      }
      if (!list.length && !ocr) {
        setStep("stt", "run");
        await ensurePacks(["runtime", modelId]);
        if (!hasFf) {
          const src: Src = { path: c.video, name: c.name, size: 0, staged: true };
          wav = await decodeToWav(src, c.probe, { rate: 16000, mono: true }, m.decodeCtx((ratio, label) => setBusy({ label, ratio })));
        }
        const ch = new Channel<SttEvent>();
        ch.onmessage = (ev) => {
          if (ev.kind === "progress") setBusy({ label: tr("vtrans.sttRecognizing"), ratio: ev.ratio });
          else setLive((l) => [...l, ...ev.words]);
        };
        setBusy({ label: tr("vtrans.sttLoadingModel"), ratio: null });
        jobId.current = `vt-stt-${Date.now()}`;
        const words = await invoke<Word[]>("stt_transcribe", { id: jobId.current, input: c.video, lang, model: quality, wav: wav || null, duration: c.probe.duration, onEvent: ch });
        jobId.current = "";
        list = buildCues(words, lang);
        setStep("stt", "done");
      }
      if (!list.length) throw new Error(tr("vtrans.noSpeech"));

      // 3. Dịch
      let translated = false;
      if (to) {
        setStep("translate", "run");
        setBusy({ label: tr("vtrans.sttTranslating"), ratio: 0 });
        try {
          const onR = (r: number) => setBusy({ label: aiSel ? tr("vtrans.aiTranslating", { name: aiName(aiSel) }) : tr("vtrans.sttTranslating"), ratio: r });
          const tres = aiSel ? await translateCuesAi(list, lang, to, aiSel, onR, () => stopRef.current) : await translateCues(list, lang, to, onR, () => stopRef.current);
          list = tres.cues;
          setTrInfo(tres.info);
          if (tres.info.aiFail) setWarn(tr("vtrans.aiFailUsed", { ai: tres.info.ai ?? "AI", error: tres.info.aiFail, by: usedName(tres.info.used) }));
          else if (tres.info.fallback) {
            const by = usedName(tres.info.used);
            setWarn(tres.info.fallback === "quota" ? tr("vtrans.quotaUsed", { by }) : tr("vtrans.failUsed", { by, error: tres.info.fallback }));
          }
          void refreshDeepl();
          translated = true;
          setStep("translate", "done");
        } catch (e) {
          if (isCancel(e)) throw e;
          setWarn(tr("vtrans.sttTranslateFail", { error: errText(e) }));
          setStep("translate", "skip");
        }
      }
      const langs = { orig: lang, trans: translated ? to : "", from };
      setCues(list);
      setCueLang(langs);
      saved.current = false;

      // 4. Ghép
      if (out) {
        setStep("burn", "run");
        await burnTo(out, burnMode, list, langs, translated ? effPick : "orig");
        setStep("burn", "done");
        const ms = Math.round(performance.now() - t0);
        setLast({ path: out, ms, kind: burnMode });
        setRunT((r) => (r ? { ...r, e: t0 + ms } : r));
        record({ path: out, ms });
        useWorkbench.getState().log(`✓ Video Translate → ${out} (${(ms / 1000).toFixed(1)}s)`);
      } else {
        setRunT((r) => (r ? { ...r, e: performance.now() } : r));
        setWarn(tr("vtrans.sttNeedFfmpegVideo"));
      }
      // Giữ bản gốc tải về (chuyển khỏi thư mục tạm, cạnh file kết quả).
      if (mode === "link" && keepOrig && out && cur.current?.dir) {
        const dst = out.replace(/\.[^.\\/]+$/, "") + ".original" + (cur.current.video.match(/\.[^.\\/]+$/)?.[0] ?? ".mp4");
        await invoke("media_move", { from: cur.current.video, to: dst });
        cur.current.video = dst;
        record({ path: dst, ms: 0 });
      }
    } catch (e) {
      setRunT((r) => (r ? { ...r, e: performance.now() } : r));
      setSteps((p) => Object.fromEntries(Object.entries(p).map(([k, v]) => [k, v === "run" ? "todo" : v])) as typeof p);
      if (wantsCookies(errCode(e))) onLoginNeeded();
      if (isCancel(e)) m.setCancelled(true);
      else m.setErr(vtErr(e));
    } finally {
      jobId.current = "";
      if (wav) void invoke("media_remove", { path: wav });
      setBusy(null);
    }
  };

  /** Xuất lại với kiểu / nội dung khác (dùng video đã có, không tải lại). */
  const reexport = async (kind: Burn) => {
    const c = cur.current;
    if (!cues || busy || !c) return;
    const out = await askOut(kind, c.title, c.video);
    if (!out) return;
    m.begin();
    const t0 = performance.now();
    try {
      await burnTo(out, kind, cues, cueLang, cueLang.trans ? effPick : "orig");
      const ms = Math.round(performance.now() - t0);
      setLast({ path: out, ms, kind });
      record({ path: out, ms });
    } catch (e) {
      if (isCancel(e)) m.setCancelled(true);
      else m.setErr(vtErr(e));
    } finally {
      jobId.current = "";
      setBusy(null);
    }
  };

  const saveText = async (kind: "txt" | "srt") => {
    if (!cues) return;
    const p = cueLang.trans ? effPick : "orig";
    const { save } = await import("@tauri-apps/plugin-dialog");
    const base = safeName(cur.current?.title ?? "video");
    const out = await save({ defaultPath: `${base}.${p === "orig" ? cueLang.orig : p === "trans" ? cueLang.trans : `${cueLang.orig}-${cueLang.trans}`}.${kind}`, filters: [{ name: kind.toUpperCase(), extensions: [kind] }] });
    if (typeof out !== "string") return;
    try {
      await invoke("write_text_file", { path: out, content: kind === "srt" ? toSrt(cues, p) : toTxt(cues, p) });
      record({ path: out, ms: 0 });
    } catch (e) {
      m.setErr(errText(e));
    }
  };

  const removePack = async (id: string) => {
    if (id === "whisper-turbo") void invoke("stt_remove", { packId: "whisper" }).catch(() => {});
    if (!(await confirmDialog({ title: tr("vtrans.sttRemoveTitle"), message: tr("vtrans.sttRemoveConfirm", { lang: modelName(id) }), confirmLabel: tr("vtrans.sttRemove"), danger: true }))) return;
    try { await invoke("stt_remove", { packId: id }); } catch (e) { m.setErr(errText(e)); }
    void refreshStatus();
  };

  const resultPick: SubPick = cueLang.trans ? effPick : "orig";
  /** Mở trang trong cửa sổ trình duyệt của app để bắt luồng video (trang yt-dlp không đọc được). */
  const openSniff = async () => {
    const page = url.trim();
    if (!page || busy) return;
    if (sniff && !sniff.closed) void invoke("sniff_close", { label: sniff.label });
    setCaptured(null);
    try {
      const label = await invoke<string>("sniff_open", { url: page });
      setSniff({ label, page, title: "", streams: [], closed: false });
    } catch (e) {
      setInfoErr(vtErr(e));
    }
  };
  const closeSniff = () => {
    if (sniff && !sniff.closed) void invoke("sniff_close", { label: sniff.label });
    setSniff(null);
  };
  /** Chọn luồng → chạy cả luồng ngay (link luồng của nhiều trang chỉ sống vài phút). */
  const pickStream = (st: Stream) => {
    if (!sniff || busy) return;
    // Playlist master không có thời lượng → lấy của playlist con đã bắt (để hiện %).
    const dur = st.duration ?? Math.max(0, ...sniff.streams.filter((x) => x.kind === "hls" && x.duration).map((x) => x.duration!));
    const cap: Captured = { label: sniff.label, page: sniff.page, title: sniff.title || hostOf(sniff.page), stream: { ...st, duration: dur || null } };
    setCaptured(cap);
    setInfoErr("");
    setInfoCode("");
    void run(cap);
  };
  // Dài nhất lên đầu: quảng cáo / trailer phát trước phim cũng là luồng HLS nhưng chỉ vài chục giây (đã gặp: bắt nhầm luồng ngắn).
  const [showShort, setShowShort] = useState(false);
  const sortedStreams = useMemo(() => (sniff ? [...sniff.streams].sort((a, b) => Number(a.drm) - Number(b.drm) || (b.duration ?? 0) - (a.duration ?? 0) || streamRank(a) - streamRank(b) || (b.size ?? 0) - (a.size ?? 0)) : []), [sniff]);
  /**
   * Ẩn luồng QUẢNG CÁO / trailer: đã có luồng dài ≥ 2 phút thì luồng có thời lượng < 30% luồng dài nhất (hoặc < 90s)
   * là quảng cáo chèn trước phim → ẩn (nút "Hiện n luồng ngắn" để xem lại nếu cần).
   */
  const longest = sortedStreams.reduce((m, x) => Math.max(m, x.duration ?? 0), 0);
  const isShort = (st: Stream) => longest >= 120 && st.duration != null && (st.duration < longest * 0.3 || st.duration < 90);
  const shortCount = sortedStreams.filter(isShort).length;
  const shownStreams = showShort ? sortedStreams : sortedStreams.filter((x) => !isShort(x));
  const describe = (st: Stream) =>
    [
      st.height ? `${st.height}p` : "",
      st.variants ? tr("vtrans.sniffVariants", { n: st.variants }) : "",
      st.duration ? fmtDur(st.duration) : "",
      st.size ? fmtSize(st.size) : "",
    ].filter(Boolean).join(" · ");

  const text = useMemo(() => (cues ? toTxt(cues, resultPick) : live.map((w) => w.w).join(lang === "ja" ? "" : " ")), [cues, resultPick, live, lang]);
  const STEP_LABEL: Record<StepKey, string> = {
    download: tr("vtrans.stepDownload"),
    subs: tr("vtrans.stepSubs"),
    ocr: tr("vtrans.stepOcr"),
    lyrics: tr("vtrans.stepLyrics"),
    stt: asrEff === "cloud" ? tr("vtrans.stepWhisperCloud") : asrEff === "whisper" ? tr("vtrans.stepWhisper") : tr("vtrans.stepStt"),
    translate: tr("vtrans.stepTranslate"),
    burn: burnMode === "hard" ? tr("vtrans.stepBurnHard") : tr("vtrans.stepBurnSoft"),
  };
  const installedModels = status?.packs.filter((p) => p.id !== "runtime" && p.id !== "whisper" && p.installed) ?? [];
  const fileProbeErr = mode === "file" && m.probe?.error && !(m.probe.error === "__NEED_FFMPEG__" && !hasFf) ? errText(m.probe.error) : "";
  const pickMode = (v: Mode) => { setMode(v); lsSet("mode", v); };

  return (
    <div
      className="vt"
      onKeyDown={(e) => {
        if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready) { e.preventDefault(); void run(); }
      }}
    >
      <div className={`vt-box${m.over ? " file-drop" : ""}`} {...m.dropProps}>
        <h2><AppIcon id="vtrans" /> Video Translate</h2>
        <p className="muted small">{tr("vtrans.intro")}</p>
        {m.ff === null && <FfmpegStatus ff={m.ff} detect={m.detect} missingText={tr("vtrans.ffMissing")} />}

        {/* ── Nguồn ── */}
        <Seg<Mode>
          label={tr("vtrans.source")}
          value={mode}
          disabled={!!busy}
          onPick={pickMode}
          items={[{ id: "link", label: <><Link2 />{tr("vtrans.fromLink")}</> }, { id: "file", label: <><Upload />{tr("vtrans.fromFile")}</> }]}
        />
        {mode === "link" ? (
          <>
            {yt === null && (
              <div className="ax-ff-missing">
                <div><TriangleAlert /> {tr("vtrans.ytMissing")}</div>
                <div className="ax-ff-cmd">
                  <ToolDownload id="ytdlp" onDone={detectYt} />
                  <code className="mono">winget install yt-dlp.yt-dlp</code>
                  <button onClick={() => copyText("winget install yt-dlp.yt-dlp")}><Copy />Copy</button>
                  <button onClick={detectYt}><RefreshCw />{tr("vtrans.axFfRecheck")}</button>
                </div>
              </div>
            )}
            <div className="vt-url">
              <input
                className="grow"
                value={url}
                aria-label={tr("vtrans.urlLabel")}
                placeholder={tr("vtrans.urlPlaceholder")}
                spellCheck={false}
                disabled={!!busy}
                onChange={(e) => { setUrl(e.target.value); setInfo(null); setInfoErr(""); setInfoCode(""); setCaptured(null); }}
                onKeyDown={(e) => { if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) void loadInfo(); }}
                onPaste={(e) => { const v = e.clipboardData.getData("text").trim(); if (/^https?:\/\//.test(v)) { e.preventDefault(); setUrl(v); void loadInfo(v); } }}
              />
              <button onClick={() => loadInfo()} disabled={!url.trim() || infoBusy || !!busy}>{infoBusy ? <Spinner /> : <RefreshCw />}{tr("vtrans.getInfo")}</button>
              <button onClick={() => void openSniff()} disabled={!url.trim() || !!busy} title={tr("vtrans.sniffHint")}><Radar />{tr("vtrans.sniffOpen")}</button>
            </div>
            {infoErr && <div className="error-box">{infoErr}</div>}
            {infoErr && SNIFF_CODES.includes(infoCode) && !sniff && (
              <div className="webtr-msg">
                <Radar />
                <span>{tr("vtrans.sniffSuggest")} <button className="link-btn" onClick={() => void openSniff()}>{tr("vtrans.sniffOpen")}</button></span>
              </div>
            )}
            {sniff && (
              <div className="vt-sniff" role="region" aria-label={tr("vtrans.sniffOpen")}>
                <div className="vt-sniff-head">
                  <Radar />
                  <span className="vt-grow">
                    {sniff.closed && !sniff.streams.length ? tr("vtrans.sniffClosedEmpty") : sniff.streams.length ? tr("vtrans.sniffFound", { n: shownStreams.length }) : tr("vtrans.sniffWaiting")}
                    {sniff.title && <span className="muted"> · {sniff.title}</span>}
                  </span>
                  <button className="icon-btn" title={tr("vtrans.sniffClose")} aria-label={tr("vtrans.sniffClose")} onClick={closeSniff}><X /></button>
                </div>
                {!sniff.streams.length && !sniff.closed && <Loading variant="row" label={tr("vtrans.sniffNone")} />}
                {shownStreams.map((st, i) => (
                  <div className="vt-sniff-row" key={st.url}>
                    <span className="vt-sniff-kind">{st.kind === "file" ? (st.url.split(/[?#]/)[0].split(".").pop() ?? "file").slice(0, 4).toUpperCase() : st.kind.toUpperCase()}</span>
                    <span className="vt-sniff-info">
                      <span>{describe(st) || tr("vtrans.sniffUnknown")}{i === 0 && !st.drm && <span className="vt-sniff-rec"> · {tr("vtrans.sniffRecommended")}</span>}{st.drm && <span className="vt-sniff-drm"> · {tr("vtrans.sniffDrm")}</span>}</span>
                      <span className="muted vt-sniff-url" title={st.url}>{shortUrl(st.url)}</span>
                    </span>
                    <button disabled={!!busy || st.drm} onClick={() => pickStream(st)}><Download />{tr("vtrans.sniffUse")}</button>
                  </div>
                ))}
                {shortCount > 0 && (
                  <div className="vt-sniff-note">
                    <button className="link-btn" onClick={() => setShowShort((v) => !v)}>{showShort ? tr("vtrans.sniffHideShort", { n: shortCount }) : tr("vtrans.sniffShowShort", { n: shortCount })}</button>
                  </div>
                )}
                {!sniff.closed && <div className="vt-sniff-note muted">{tr("vtrans.sniffNote")}</div>}
              </div>
            )}
            {(needCookies || cookies) && (
              <div className="vt-row">
                <div className="field">
                  <span className="field-cap">{tr("vtrans.cookies")}</span>
                  <div className="vt-inline">
                    <Picker
                      label={cookies ? COOKIE_BROWSERS.find((b) => b.id === cookies)?.label ?? cookies : tr("vtrans.cookiesNone")}
                      items={[
                        { id: "", label: tr("vtrans.cookiesNone"), selected: !cookies },
                        ...COOKIE_BROWSERS.filter((b) => browsers.length === 0 || browsers.includes(b.id) || b.id === cookies).map((b) => ({
                          id: b.id,
                          label: b.label,
                          hint: b.id === "firefox" ? tr("vtrans.cookiesBest") : tr("vtrans.cookiesChromium"),
                          selected: b.id === cookies,
                        })),
                      ]}
                      onPick={(id) => { setCookies(id); lsSet("cookies", id); setAutoCookie(false); }}
                      disabled={!!busy}
                    />
                    <button onClick={() => loadInfo()} disabled={!url.trim() || infoBusy || !!busy}><RefreshCw />{tr("vtrans.retry")}</button>
                  </div>
                </div>
                <div className="webtr-msg vt-grow">{autoCookie ? tr("vtrans.cookiesAuto") : cookies && cookies !== "firefox" ? tr("vtrans.cookiesChromiumWarn") : tr("vtrans.cookiesHint")}</div>
              </div>
            )}
            {yt && (ytdlpAgeDays(yt.version) ?? 0) > YTDLP_STALE_DAYS && (
              <div className="webtr-msg webtr-warn vt-update">
                <TriangleAlert />
                <span>{tr("vtrans.ytOld", { version: yt.version })}</span>
                {/* yt-dlp do app tải → tự cập nhật (yt-dlp -U); bản cài trên máy → lệnh winget như cũ. */}
                {/[\\/]DevStation[\\/]vosk[\\/]yt-dlp[\\/]/i.test(yt.path) ? (
                  <>
                    <button disabled={ytUpd} onClick={() => void updateYt()}>{ytUpd ? <Spinner /> : <RefreshCw />}{tr("vtrans.ytUpdate")}</button>
                    {ytUpdMsg && <span className="small">{ytUpdMsg}</span>}
                  </>
                ) : (
                  <>
                    <code className="mono">winget upgrade yt-dlp.yt-dlp</code>
                    <button onClick={() => copyText("winget upgrade yt-dlp.yt-dlp")}><Copy />Copy</button>
                  </>
                )}
                <button onClick={detectYt}><RefreshCw />{tr("vtrans.axFfRecheck")}</button>
              </div>
            )}
            {info && (
              <div className="ax-file">
                <Film />
                <div className="ax-file-main">
                  <div className="ax-file-name" title={info.title}>{info.title}</div>
                  <div className="muted ax-file-meta">
                    {info.site && <span>{info.site}</span>}
                    {info.duration != null && <span>{fmtDur(info.duration)}</span>}
                    {info.width && info.height ? <span>{info.width}×{info.height}</span> : null}
                    <span>{subsAvail ? tr(subsAvail.auto ? "vtrans.hasAutoSubs" : "vtrans.hasSubs", { lang: langName(lang) }) : tr("vtrans.noSubs", { lang: langName(lang) })}</span>
                  </div>
                </div>
              </div>
            )}
          </>
        ) : (
          <SourceBox m={m} />
        )}
        {fileProbeErr && <div className="error-box">{fileProbeErr}</div>}

        {/* ── Nhận dạng & dịch ── */}
        <div className="vt-row">
          <div className="field">
            <span className="field-cap">{tr("vtrans.textSrc")}</span>
            <Seg<TextSrc>
              label={tr("vtrans.textSrc")}
              value={textSrc}
              disabled={!!busy}
              onPick={(v) => {
                setTextSrc(v);
                lsSet("textSrc", v);
                // Phụ đề dịch in cứng không đè lên phụ đề gốc: đặt sẵn vị trí phía còn lại.
                if (v === "ocr" && subPos === ocrRegion) { const p: SubPos = ocrRegion === "bottom" ? "top" : "bottom"; setSubPos(p); lsSet("pos", p); }
              }}
              items={[
                { id: "voice", label: tr("vtrans.textSrcVoice"), title: tr("vtrans.textSrcVoiceHint") },
                { id: "ocr", label: tr("vtrans.textSrcOcr"), title: tr("vtrans.textSrcOcrHint") },
              ]}
            />
          </div>
          {textSrc === "ocr" && (
            <div className="field">
              <span className="field-cap">{tr("vtrans.ocrRegion")}</span>
              <Seg<SubPos>
                label={tr("vtrans.ocrRegion")}
                value={ocrRegion}
                disabled={!!busy}
                onPick={(v) => {
                  setOcrRegion(v);
                  lsSet("ocrRegion", v);
                  if (subPos === v) { const p: SubPos = v === "bottom" ? "top" : "bottom"; setSubPos(p); lsSet("pos", p); }
                }}
                items={[{ id: "bottom", label: tr("vtrans.ocrBottom") }, { id: "top", label: tr("vtrans.ocrTop") }]}
              />
            </div>
          )}
        </div>
        {textSrc === "ocr" && <div className="webtr-msg">{tr("vtrans.ocrHint")}</div>}
        {textSrc === "voice" && (
          <>
            <div className="vt-row">
              <div className="field">
                <span className="field-cap">{tr("vtrans.asr")}</span>
                <Seg<Asr>
                  label={tr("vtrans.asr")}
                  value={asrEff}
                  disabled={!!busy}
                  onPick={(v) => { setAsr(v); lsSet("asr", v); }}
                  items={[
                    ...(groqEntry ? [{ id: "cloud" as Asr, label: tr("vtrans.asrCloud"), title: tr("vtrans.asrCloudHint") }] : []),
                    { id: "whisper", label: tr("vtrans.asrWhisper"), title: tr("vtrans.asrWhisperHint") },
                    { id: "vosk", label: tr("vtrans.asrVosk"), title: tr("vtrans.asrVoskHint") },
                  ]}
                />
              </div>
            </div>
            {asrEff === "cloud" && <div className="webtr-msg webtr-warn"><TriangleAlert />{tr("vtrans.asrCloudNote", { name: groqEntry ? aiName(groqEntry).split(" · ")[0] : "Groq" })}</div>}
            {asrEff === "whisper" && <div className="webtr-msg">{tr("vtrans.asrWhisperNote")}</div>}
            {asrEff === "vosk" && <div className="webtr-msg">{tr("vtrans.asrVoskNote")}</div>}
            {!groqEntry && (
              <div className="webtr-msg">
                <Bot />
                <span>{tr("vtrans.asrGroqHint")}</span>
                <button className="link-btn" onClick={() => void launchApp("settings")}><Settings2 />{tr("vtrans.aiOpenSettings")}</button>
              </div>
            )}
            <div className="vt-checks">
              {/* Trang có phụ đề RỜI (CC của YouTube…) thì dùng luôn; bài hát thì lời gốc LRCLIB — đều khỏi nhận dạng. */}
              {mode === "link" && <label className="tool-check" title={tr("vtrans.useSubsHint")}><input type="checkbox" checked={useSubs} disabled={!!busy} onChange={(e) => { setUseSubs(e.target.checked); lsSet("useSubs", e.target.checked ? "1" : "0"); }} />{tr("vtrans.useSubs")}</label>}
              <label className="tool-check" title={tr("vtrans.useLyricsHint")}><input type="checkbox" checked={useLyrics} disabled={!!busy} onChange={(e) => { setUseLyrics(e.target.checked); lsSet("lyrics", e.target.checked ? "1" : "0"); }} />{tr("vtrans.useLyrics")}</label>
            </div>
          </>
        )}
        <div className="vt-row">
          <div className="field">
            <span className="field-cap">{textSrc === "ocr" ? tr("vtrans.ocrLang") : tr("vtrans.sttSpoken")}</span>
            <Seg<Lang> label={textSrc === "ocr" ? tr("vtrans.ocrLang") : tr("vtrans.sttSpoken")} value={lang} disabled={!!busy} onPick={(v) => { setLang(v); lsSet("lang", v); }} items={SPOKEN} />
          </div>
          {textSrc === "voice" && asrEff === "vosk" && <div className="field">
            <span className="field-cap">{tr("vtrans.model")}</span>
            <Seg<Quality>
              label={tr("vtrans.model")}
              value={quality}
              disabled={!!busy}
              onPick={(v) => { setQuality(v); lsSet("quality", v); }}
              items={[
                { id: "accurate", label: tr("vtrans.modelAccurate"), title: tr("vtrans.modelAccurateHint") },
                { id: "fast", label: tr("vtrans.modelFast"), title: tr("vtrans.modelFastHint") },
              ]}
            />
          </div>}
          <div className="field">
            <span className="field-cap">{tr("vtrans.sttTranslateTo")}</span>
            <div className="picker-field">
              <Picker
                label={target ? langName(target) : tr("vtrans.sttNoTranslate")}
                items={[{ id: "", label: tr("vtrans.sttNoTranslate"), selected: !target }, ...TARGETS.map((l) => ({ id: l.id, label: l.label, selected: l.id === target }))]}
                onPick={(id) => { setTarget(id); lsSet("to", id); }}
                disabled={!!busy}
              />
            </div>
          </div>
          {to && aiList.length > 0 && (
            <div className="field">
              <span className="field-cap">{tr("vtrans.engine")}</span>
              <div className="picker-field">
                <Picker
                  label={aiSel ? aiName(aiSel) : tr("vtrans.engineFree")}
                  items={[{ id: "", label: tr("vtrans.engineFree"), selected: !aiSel }, ...aiList.map((e) => ({ id: e.id, label: aiName(e), selected: e.id === aiSel?.id }))]}
                  onPick={(id) => { setEngine(id); lsSet("engine", id); }}
                  disabled={!!busy}
                />
              </div>
            </div>
          )}
        </div>
        {to && !aiList.length && (
          <div className="webtr-msg">
            <Bot />
            <span>{tr("vtrans.aiHint")}</span>
            <button className="link-btn" onClick={() => void launchApp("settings")}><Settings2 />{tr("vtrans.aiOpenSettings")}</button>
          </div>
        )}
        {to && aiSel && <div className="webtr-msg"><Bot />{tr("vtrans.aiChain", { name: aiName(aiSel) })}</div>}
        {target && target === lang && <div className="webtr-msg webtr-warn"><TriangleAlert />{tr("vtrans.sameLang")}</div>}
        {/* Dịch vụ dịch: có key DeepL → DeepL, hết hạn mức / lỗi tự sang Google miễn phí; không có key → Google miễn phí thẳng. */}
        {to && deepl && !aiSel && (
          deepl.hasKey ? (
            <div className="webtr-msg vt-chain">
              <Languages />
              <span className="vt-chain-label">{tr("vtrans.chain")}</span>
              <span className={`vt-svc${deepl.quotaOut || deepl.error ? " out" : ""}`} title={deepl.error === "__BAD_KEY__" ? tr("vtrans.deeplBadKey") : undefined}>
                DeepL · {deepl.error === "__BAD_KEY__" ? tr("vtrans.svcBadKey") : deepl.quotaOut ? tr("vtrans.svcOut") : deepl.count != null && deepl.limit != null ? tr("vtrans.svcLeft", { n: fmtNum(Math.max(0, deepl.limit - deepl.count)) }) : "✓"}
                <button className="icon-btn" title={tr("vtrans.deeplForget")} aria-label={tr("vtrans.deeplForget")} disabled={!!busy} onClick={forgetDeeplKey}><Trash2 /></button>
              </span>
              <span className="muted">→</span>
              <span className="vt-svc">{tr("vtrans.svcGoogleFree")}</span>
            </div>
          ) : (
            <div className="webtr-msg vt-chain">
              <Languages />
              <span>{tr("vtrans.googleFreeOnly")}</span>
              <button className="link-btn" onClick={() => void launchApp("settings")}><Settings2 />{tr("vtrans.addDeeplInSettings")}</button>
            </div>
          )
        )}

        {/* ── Kết quả ── */}
        <div className="vt-row">
          <div className="field">
            <span className="field-cap">{tr("vtrans.output")}</span>
            <Seg<Burn>
              label={tr("vtrans.output")}
              value={burnMode}
              disabled={!!busy}
              onPick={(v) => { setBurnMode(v); lsSet("burn", v); }}
              items={[{ id: "hard", label: tr("vtrans.sttHard"), title: tr("vtrans.sttHardHint") }, { id: "soft", label: tr("vtrans.sttSoft"), title: tr("vtrans.sttSoftHint") }]}
            />
          </div>
          {burnMode === "hard" && (
            <div className="field">
              <span className="field-cap">{tr("vtrans.position")}</span>
              <Seg<SubPos>
                label={tr("vtrans.position")}
                value={subPos}
                disabled={!!busy}
                onPick={(v) => { setSubPos(v); lsSet("pos", v); }}
                items={[{ id: "bottom", label: tr("vtrans.posBottom") }, { id: "top", label: tr("vtrans.posTop"), title: tr("vtrans.posTopHint") }]}
              />
            </div>
          )}
          {to && (
            <div className="field">
              <span className="field-cap">{tr("vtrans.subtitles")}</span>
              <Seg<SubPick>
                label={tr("vtrans.subtitles")}
                value={pick}
                disabled={!!busy}
                onPick={(v) => { setPick(v); lsSet("pick", v); }}
                items={[{ id: "trans", label: tr("vtrans.sttPickTrans") }, { id: "orig", label: tr("vtrans.sttPickOrig") }, { id: "both", label: tr("vtrans.sttPickBoth") }]}
              />
            </div>
          )}
        </div>
        <div className="webtr-msg">{burnMode === "hard" ? tr("vtrans.sttHardHint") : tr("vtrans.sttSoftHint")}</div>
        {mode === "link" && (
          <div className="vt-checks">
            <label className="tool-check"><input type="checkbox" checked={keepOrig} disabled={!!busy} onChange={(e) => { setKeepOrig(e.target.checked); lsSet("keepOrig", e.target.checked ? "1" : "0"); }} />{tr("vtrans.keepOrig")}</label>
          </div>
        )}
        {willVosk && missingSize > 0 && <div className="webtr-msg"><Download />{tr("vtrans.sttFirstDownload", { size: fmtSize(missingSize) })}</div>}
        {willVosk && asrEff !== "cloud" && status && !status.supported && <div className="error-box">{tr("vtrans.sttUnsupported")}</div>}

        {/* ── Chạy ── */}
        <div className="ax-actions">
          <button className="primary" disabled={!ready} title="Ctrl+Enter" onClick={() => void run()}><Play />{tr("vtrans.start")}</button>
          {busy ? <BusyRow busy={busy} onCancel={m.cancel} /> : blockReason && <span className="muted small">{blockReason}</span>}
        </div>
        {Object.keys(steps).length > 0 && (
          <ol className="vt-steps" aria-live="polite">
            {STEP_ORDER.filter((k) => steps[k] && steps[k] !== "skip").map((k) => (
              <li key={k} className={`vt-step ${steps[k]}`}>
                {steps[k] === "done" ? <Check /> : steps[k] === "run" ? <Spinner /> : <Circle />}
                <span>{STEP_LABEL[k]}</span>
                {stepT[k] && steps[k] !== "todo" && <span className="vt-step-time"><Elapsed start={stepT[k]!.s} end={stepT[k]!.e} /></span>}
                {steps[k] === "done" && <span className="sr-only">✓</span>}
              </li>
            ))}
            {runT && (
              <li className="vt-step vt-step-total">
                <Clock />
                <span>{tr("vtrans.totalTime")}</span>
                <span className="vt-step-time"><Elapsed start={runT.s} end={runT.e} /></span>
              </li>
            )}
          </ol>
        )}
        <div aria-live="polite">
          <StatusLines err={m.err} cancelled={m.cancelled} />
          {warn && <div className="webtr-msg webtr-warn"><TriangleAlert />{warn}</div>}
        </div>

        {/* ── Video kết quả: thứ người dùng cần nhất → đứng đầu ── */}
        {last && !busy && (
          <div className="vt-result" aria-live="polite">
            <CircleCheck className="ok" />
            <div className="vt-result-main">
              <div className="vt-result-title">{last.kind === "hard" ? tr("vtrans.resultHard") : tr("vtrans.resultSoft")}</div>
              <div className="muted small ellipsis" title={last.path}>{baseName(last.path)} · {tr("vtrans.tookTime", { time: fmtElapsed(last.ms) })}</div>
              {last.kind === "soft" && <div className="small vt-result-note">{tr("vtrans.resultSoftNote")}</div>}
            </div>
            {last.kind === "soft" && cues && cur.current && <button onClick={() => reexport("hard")}><Captions />{tr("vtrans.burnThis")}</button>}
            <button className="primary-outline" onClick={() => invoke("media_open", { path: last.path }).catch((e) => m.setErr(errText(e)))}><Play />{tr("vtrans.openVideo")}</button>
            <button onClick={() => invoke("media_reveal", { path: last.path }).catch((e) => m.setErr(errText(e)))}><FolderOpen />{tr("vtrans.axReveal")}</button>
            <button onClick={() => copyText(last.path)}><Copy />{tr("vtrans.copyPath")}</button>
          </div>
        )}

        {(cues || live.length > 0) && (
          <div className="stt-result">
            <div className="stt-result-head">
              {cues ? <span>{tr("vtrans.sttResult", { n: cues.length })} · {cueLang.from === "subs" ? tr("vtrans.fromSubs") : cueLang.from === "ocr" ? tr("vtrans.fromOcr") : cueLang.from === "lyrics" ? tr("vtrans.fromLyrics", { song: lyricsInfo }) : cueLang.from === "whisper" ? tr("vtrans.fromWhisper") : tr("vtrans.fromSpeech")}{trInfo && cueLang.trans ? ` · ${tr("vtrans.translatedBy", { by: usedName(trInfo.used, trInfo.ai) })}` : ""}</span> : <span className="muted">{tr("vtrans.sttLive")}</span>}
            </div>
            <textarea className="io stt-text" readOnly value={text} aria-label={tr("vtrans.transcript")} />
            {cues && (
              <div className="stt-actions">
                <button onClick={() => copyText(text)}><Copy />Copy</button>
                <button onClick={() => saveText("txt")}><Save />{tr("vtrans.sttSaveTxt")}</button>
                <button onClick={() => saveText("srt")}><Download />{tr("vtrans.sttSaveSrt")}</button>
                {hasFf && cur.current && (
                  <>
                    <span className="stt-sep" />
                    <span className="muted stt-hint">{tr("vtrans.reexport")}</span>
                    <button disabled={!!busy} onClick={() => reexport("hard")}><Captions />{tr("vtrans.sttHard")}</button>
                    <button disabled={!!busy} onClick={() => reexport("soft")}><Film />{tr("vtrans.sttSoft")}</button>
                  </>
                )}
              </div>
            )}
          </div>
        )}

        {done.length > 1 && <span className="field-cap">{tr("vtrans.savedFiles")}</span>}
        {done.length > 1 && <DoneList done={done} onError={m.setErr} />}

        {/* ── Ghi chú cuối ── */}
        {installedModels.length > 0 && (
          <div className="webtr-msg vt-models">
            <span>{tr("vtrans.models")}</span>
            {installedModels.map((p) => (
              <span key={p.id} className="vt-model">
                {modelName(p.id)}
                <button className="icon-btn danger" title={tr("vtrans.removeModel", { lang: modelName(p.id) })} aria-label={tr("vtrans.removeModel", { lang: modelName(p.id) })} disabled={!!busy} onClick={() => removePack(p.id)}><Trash2 /></button>
              </span>
            ))}
          </div>
        )}
        <div className="webtr-msg"><ShieldCheck />{tr("vtrans.sttPrivacy")}</div>
      </div>
    </div>
  );
}
