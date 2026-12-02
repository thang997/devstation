import { useEffect, useRef, useState, type DragEvent } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { CircleCheck, CircleSlash, Copy, Download, FileVideo, FolderOpen, RefreshCw, TriangleAlert, X } from "lucide-react";
import { copyText } from "../../shell/clipboard";
import { Spinner } from "../../shell/Loading";
import { t, useT } from "../../store/lang";

/* Phần dùng chung của tool Video → Audio và Speech → Text: dò ffmpeg, chọn / kéo-thả file (chép vào thư mục tạm),
   đọc thông tin (media_probe), giải mã ra WAV bằng WebView khi không có ffmpeg, thanh tiến trình, danh sách đã lưu. */

export interface FfmpegInfo { path: string; version: string }
export interface AudioStream { codec: string; desc: string; lang: string }
export interface Probe {
  duration: number | null;
  streams: AudioStream[];
  hasVideo: boolean;
  width: number | null;
  height: number | null;
  mp4Aac: boolean;
  sampleRate: number | null;
  channels: number | null;
  error: string | null;
  size: number;
}
export interface Src { path: string; name: string; size: number; staged: boolean }
export interface Busy { label: string; ratio: number | null }
export interface Done { path: string; ms: number }

export const VIDEO_EXT = ["mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "ts", "mts", "m2ts", "3gp", "mpg", "mpeg", "ogv", "mp3", "m4a", "wav", "aac", "flac", "ogg", "opus", "wma"];
/** Không ffmpeg: giải mã trong WebView tối đa chừng này (bộ nhớ PCM float32 của WebView). */
export const MAX_DECODE_S = 3600;
const MAX_DECODE_BYTES = 600 * 1024 * 1024;
export const CHUNK = 8 * 1024 * 1024;

export function fmtSize(n: number): string {
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export function fmtDur(s: number): string {
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), sec = Math.floor(s % 60);
  const mm = String(m).padStart(2, "0"), ss = String(sec).padStart(2, "0");
  return h ? `${h}:${mm}:${ss}` : `${m}:${ss}`;
}

export function baseName(p: string): string {
  return p.split(/[\\/]/).pop() ?? p;
}

export function isCancel(e: unknown): boolean {
  return (e instanceof Error ? e.message : String(e)) === "__CANCELLED__";
}

/** Mã lỗi chung của media.rs / stt.rs → câu dễ hiểu. */
export function errText(e: unknown): string {
  const s = e instanceof Error ? e.message : String(e);
  if (s === "__CANCELLED__") return t("vtrans.axCancelled");
  if (s === "__NO_AUDIO__") return t("vtrans.axNoAudio");
  if (s === "__NEED_FFMPEG__") return t("vtrans.axNeedFfmpeg");
  if (s === "__NO_AAC__") return t("vtrans.axNoAac");
  if (s.startsWith("__NO_ENCODER__:")) return t("vtrans.axNoEncoder", { detail: s.slice(15) });
  if (s.startsWith("__TOO_LARGE__")) return t("vtrans.axTooLarge");
  return s;
}

/** Ghi byte thô vào file qua IPC (body Raw, không base64). */
export function writeBytes(path: string, data: Uint8Array | ArrayBuffer, append: boolean) {
  return invoke("media_write", data, { headers: { "x-path": encodeURIComponent(path), "x-append": append ? "1" : "0" } });
}

/** Header WAV PCM 16-bit. */
export function wavHeader(frames: number, ch: number, rate: number): Uint8Array {
  const dataLen = frames * ch * 2;
  const b = new ArrayBuffer(44), v = new DataView(b);
  const str = (o: number, s: string) => { for (let i = 0; i < s.length; i++) v.setUint8(o + i, s.charCodeAt(i)); };
  str(0, "RIFF"); v.setUint32(4, 36 + dataLen, true); str(8, "WAVE");
  str(12, "fmt "); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, ch, true);
  v.setUint32(24, rate, true); v.setUint32(28, rate * ch * 2, true); v.setUint16(32, ch * 2, true); v.setUint16(34, 16, true);
  str(36, "data"); v.setUint32(40, dataLen, true);
  return new Uint8Array(b);
}

export interface DecodeCtx {
  stop: () => boolean;
  setJob: (id: string) => void;
  onRatio: (ratio: number | null, label: string) => void;
}

/**
 * Không ffmpeg: giải mã âm thanh bằng WebView2 ra file WAV TẠM (trả đường dẫn; người gọi chuyển / xoá).
 * MP4 có AAC → tách m4a tạm trước (Rust, nhẹ) rồi mới giải mã; còn lại đọc cả file. `rate` = undefined → giữ tần số
 * gốc; `mono` → trộn các kênh thành một (nhận dạng giọng nói cần 16 kHz mono).
 */
export async function decodeToWav(src: Src, probe: Probe, opts: { rate?: number; mono?: boolean; stream?: number }, ctx: DecodeCtx): Promise<string> {
  if ((probe.duration ?? 0) > MAX_DECODE_S) throw new Error(t("vtrans.axTooLong", { max: fmtDur(MAX_DECODE_S) }));
  let readPath = src.path;
  let tmp = "";
  let wav = "";
  try {
    if (probe.mp4Aac) {
      tmp = await invoke<string>("media_temp_path", { name: "audio.m4a" });
      const ch = new Channel<number>();
      ch.onmessage = (r) => ctx.onRatio(r * 0.3, t("vtrans.axExtracting"));
      const id = `dec-${Date.now()}`;
      ctx.setJob(id);
      await invoke("media_extract", { id, input: src.path, output: tmp, format: "copy", kbps: 192, stream: opts.stream ?? 0, duration: probe.duration, onProgress: ch });
      ctx.setJob("");
      readPath = tmp;
    }
    ctx.onRatio(null, t("vtrans.axDecoding"));
    const bytes = await invoke<ArrayBuffer>("media_read", { path: readPath, max: MAX_DECODE_BYTES });
    if (ctx.stop()) throw new Error("__CANCELLED__");
    const ac = new OfflineAudioContext(1, 1, opts.rate ?? (probe.sampleRate || 48000));
    let audio: AudioBuffer;
    try {
      audio = await ac.decodeAudioData(bytes);
    } catch {
      throw new Error(t("vtrans.axDecodeFail"));
    }
    const srcCh = Math.min(audio.numberOfChannels, 8), frames = audio.length;
    const data = Array.from({ length: srcCh }, (_, i) => audio.getChannelData(i));
    const chs = opts.mono ? 1 : srcCh;
    wav = await invoke<string>("media_temp_path", { name: "out.wav" });
    await writeBytes(wav, wavHeader(frames, chs, audio.sampleRate), false);
    const step = Math.floor(CHUNK / (chs * 2));
    for (let f0 = 0; f0 < frames; f0 += step) {
      if (ctx.stop()) throw new Error("__CANCELLED__");
      const n = Math.min(step, frames - f0);
      const pcm = new Int16Array(n * chs);
      for (let i = 0; i < n; i++) {
        if (opts.mono) {
          let sum = 0;
          for (let c = 0; c < srcCh; c++) sum += data[c][f0 + i];
          const s = Math.max(-1, Math.min(1, sum / srcCh));
          pcm[i] = s < 0 ? s * 0x8000 : s * 0x7fff;
        } else {
          for (let c = 0; c < chs; c++) {
            const s = Math.max(-1, Math.min(1, data[c][f0 + i]));
            pcm[i * chs + c] = s < 0 ? s * 0x8000 : s * 0x7fff;
          }
        }
      }
      await writeBytes(wav, pcm.buffer, true);
      ctx.onRatio(0.3 + 0.7 * ((f0 + n) / frames), t("vtrans.axWriting"));
    }
    if (ctx.stop()) throw new Error("__CANCELLED__");
    const out = wav;
    wav = "";
    return out;
  } finally {
    if (wav) void invoke("media_remove", { path: wav });
    if (tmp) void invoke("media_remove", { path: tmp });
  }
}

/** State + thao tác chọn file nguồn dùng chung. Rời tool → huỷ lượt đang chạy + xoá file kéo-thả đã chép. */
export function useMediaSource() {
  const tr = useT();
  const [ff, setFf] = useState<FfmpegInfo | null | undefined>(undefined); // undefined = đang dò
  const [src, setSrc] = useState<Src | null>(null);
  const [probe, setProbe] = useState<Probe | null>(null);
  const [probing, setProbing] = useState(false);
  const [busy, setBusy] = useState<Busy | null>(null);
  const [err, setErr] = useState("");
  const [cancelled, setCancelled] = useState(false);
  const [over, setOver] = useState(false);
  const jobId = useRef("");
  const stopRef = useRef(false);
  const staged = useRef<string[]>([]);
  /** Gọi khi chọn / kéo-thả xong một file nguồn mới (đường dẫn file đó). */
  const onLoaded = useRef<((path: string) => void) | null>(null);

  const detect = () => {
    setFf(undefined);
    invoke<FfmpegInfo | null>("media_ffmpeg").then(setFf, () => setFf(null));
  };
  useEffect(detect, []);
  useEffect(() => () => {
    stopRef.current = true;
    if (jobId.current) {
      void invoke("media_cancel", { id: jobId.current });
      void invoke("stt_cancel", { id: jobId.current });
    }
    for (const p of staged.current) void invoke("media_remove", { path: p });
  }, []);

  /** Bắt đầu một lượt chạy (xoá lỗi / trạng thái huỷ cũ). */
  const begin = () => {
    setErr("");
    setCancelled(false);
    stopRef.current = false;
  };

  const loadPath = async (path: string, name: string, size: number, isStaged: boolean) => {
    for (const p of staged.current) if (p !== path) void invoke("media_remove", { path: p });
    staged.current = staged.current.filter((p) => p === path);
    setSrc({ path, name, size, staged: isStaged });
    setProbe(null);
    setErr("");
    setCancelled(false);
    setProbing(true);
    onLoaded.current?.(path);
    try {
      const pr = await invoke<Probe>("media_probe", { path });
      setProbe(pr);
      if (!size) setSrc((s) => (s && s.path === path ? { ...s, size: pr.size } : s));
    } catch (e) {
      setErr(errText(e));
    } finally {
      setProbing(false);
    }
  };

  const choose = async () => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const p = await open({ multiple: false, filters: [{ name: "Video / Audio", extensions: VIDEO_EXT }, { name: "*", extensions: ["*"] }] });
    if (typeof p !== "string") return;
    void loadPath(p, baseName(p), 0, false);
  };

  /** File kéo-thả (HTML5, không có đường dẫn) → chép vào thư mục tạm theo khúc 8 MB. */
  const dropFile = async (f: File) => {
    if (busy) return;
    begin();
    const tmp = await invoke<string>("media_temp_path", { name: f.name });
    staged.current.push(tmp);
    setBusy({ label: tr("vtrans.axCopying", { name: f.name }), ratio: 0 });
    try {
      for (let off = 0; off < f.size || off === 0; off += CHUNK) {
        if (stopRef.current) return;
        const buf = await f.slice(off, off + CHUNK).arrayBuffer();
        await writeBytes(tmp, buf, off > 0);
        setBusy({ label: tr("vtrans.axCopying", { name: f.name }), ratio: f.size ? Math.min(1, (off + CHUNK) / f.size) : 1 });
        if (f.size === 0) break;
      }
    } catch (e) {
      setBusy(null);
      setErr(errText(e));
      return;
    }
    setBusy(null);
    void loadPath(tmp, f.name, f.size, true);
  };

  const cancel = () => {
    stopRef.current = true;
    if (jobId.current) {
      void invoke("media_cancel", { id: jobId.current });
      void invoke("stt_cancel", { id: jobId.current });
    }
  };

  const dropProps = {
    onDragOver: (e: DragEvent) => {
      if (!e.dataTransfer.types.includes("Files")) return;
      e.preventDefault();
      setOver(true);
    },
    onDragLeave: (e: DragEvent) => {
      if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false);
    },
    onDrop: (e: DragEvent) => {
      const f = e.dataTransfer.files[0];
      if (!f) return;
      e.preventDefault();
      setOver(false);
      void dropFile(f);
    },
  };

  /** Hộp thoại lưu: mặc định cạnh file gốc (file kéo-thả: chỉ tên). */
  const saveAs = async (ext: string, suffix = "") => {
    if (!src) return null;
    const { save } = await import("@tauri-apps/plugin-dialog");
    const stem = src.name.replace(/\.[^.\\/]+$/, "");
    const dir = src.staged ? "" : src.path.slice(0, src.path.length - baseName(src.path).length);
    const out = await save({ defaultPath: `${dir}${stem}${suffix}.${ext}`, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] });
    return typeof out === "string" ? out : null;
  };

  const decodeCtx = (onRatio: DecodeCtx["onRatio"]): DecodeCtx => ({
    stop: () => stopRef.current,
    setJob: (id) => { jobId.current = id; },
    onRatio,
  });

  return {
    ff, hasFf: !!ff, detect, src, probe, probing, busy, setBusy, err, setErr, cancelled, setCancelled, over,
    jobId, stopRef, onLoaded, begin, choose, cancel, dropProps, saveAs, decodeCtx,
  };
}

/**
 * Nút "Tải tự động" một công cụ còn thiếu (`ffmpeg` / `ytdlp`): gói tải của app (src-tauri/src/stt.rs — kiểm SHA-256,
 * tải tiếp khi rớt mạng; máy đã có công cụ thì app vẫn dùng bản của máy). Xong gọi `onDone` (dò lại).
 */
export function ToolDownload({ id, onDone }: { id: "ffmpeg" | "ytdlp"; onDone: () => void }) {
  const tr = useT();
  const [pack, setPack] = useState<{ supported: boolean; installed: boolean; size: number } | null>(null);
  const [prog, setProg] = useState<[number, number] | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    invoke<Record<string, { supported: boolean; installed: boolean; size: number }>>("media_tool_packs").then((r) => setPack(r[id] ?? null), () => setPack(null));
  }, [id]);
  if (!pack?.supported || pack.installed) return null;
  const run = async () => {
    setErr("");
    const ch = new Channel<[number, number]>();
    ch.onmessage = (p) => setProg(p);
    setProg([0, pack.size]);
    try {
      await invoke("stt_download", { id: `tool-${id}-${Date.now()}`, packId: id, onProgress: ch });
      setPack({ ...pack, installed: true });
      onDone();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setProg(null);
    }
  };
  return (
    <>
      <button className="primary" disabled={!!prog} onClick={() => void run()} title={tr(id === "ffmpeg" ? "vtrans.toolFfmpegHint" : "vtrans.toolYtdlpHint")}>
        {prog ? <Spinner /> : <Download />}
        {prog ? tr("vtrans.toolDownloading", { done: fmtSize(prog[0]), total: fmtSize(prog[1]) }) : tr("vtrans.toolDownload", { size: fmtSize(pack.size) })}
      </button>
      {err && <span className="error-text small">{err}</span>}
    </>
  );
}

export function FfmpegStatus({ ff, detect, missingText }: { ff: FfmpegInfo | null | undefined; detect: () => void; missingText: string }) {
  const tr = useT();
  return (
    <div className={`ax-ff${ff ? " ok" : ""}`}>
      {ff === undefined ? (
        <><Spinner /> {tr("vtrans.axFfChecking")}</>
      ) : ff ? (
        <><CircleCheck /> <span>{tr("vtrans.axFfFound", { version: ff.version })}</span><span className="muted mono ax-ff-path" title={ff.path}>{ff.path}</span></>
      ) : (
        <div className="ax-ff-missing">
          <div><TriangleAlert /> {missingText}</div>
          <div className="ax-ff-cmd">
            <ToolDownload id="ffmpeg" onDone={detect} />
            <code className="mono">winget install Gyan.FFmpeg</code>
            <button onClick={() => copyText("winget install Gyan.FFmpeg")}><Copy />Copy</button>
            <button onClick={detect}><RefreshCw />{tr("vtrans.axFfRecheck")}</button>
          </div>
        </div>
      )}
    </div>
  );
}

/** Nút chọn file + gợi ý kéo-thả + thẻ thông tin file đang chọn. `extra` = chữ thêm vào dòng thông tin. */
export function SourceBox({ m, extra }: { m: ReturnType<typeof useMediaSource>; extra?: string }) {
  const tr = useT();
  const { src, probe, probing, busy } = m;
  return (
    <>
      <div className="ax-src">
        <button onClick={m.choose} disabled={!!busy}><FolderOpen />{tr("vtrans.axChoose")}</button>
        <span className="muted">{tr("vtrans.axDropHint")}</span>
      </div>
      {src && (
        <div className="ax-file">
          <FileVideo />
          <div className="ax-file-main">
            <div className="ax-file-name" title={src.staged ? src.name : src.path}>{src.name}</div>
            <div className="muted ax-file-meta">
              {src.size > 0 && <span>{fmtSize(src.size)}</span>}
              {probe?.duration != null && <span>{fmtDur(probe.duration)}</span>}
              {probe?.width && probe.height ? <span>{probe.width}×{probe.height}</span> : null}
              {probing && <span><Spinner /> {tr("vtrans.axProbing")}</span>}
              {extra && <span>{extra}</span>}
            </div>
          </div>
        </div>
      )}
    </>
  );
}

/** Thanh tiến trình + nút Huỷ (hiện khi `busy`). */
export function BusyRow({ busy, onCancel }: { busy: Busy | null; onCancel: () => void }) {
  const tr = useT();
  if (!busy) return null;
  return (
    <>
      <div className="ax-progress">
        <div className="ax-progress-label"><Spinner /> {busy.label}{busy.ratio != null && ` ${Math.round(busy.ratio * 100)}%`}</div>
        <div className={`update-bar${busy.ratio == null ? " indeterminate" : ""}`}><div style={{ width: `${Math.round((busy.ratio ?? 1) * 100)}%` }} /></div>
      </div>
      <button className="danger" onClick={onCancel}><X />{tr("vtrans.axCancel")}</button>
    </>
  );
}

export function StatusLines({ err, cancelled }: { err: string; cancelled: boolean }) {
  const tr = useT();
  return (
    <>
      {err && <div className="error-box"><TriangleAlert /> {err}</div>}
      {cancelled && <div className="muted ax-cancelled"><CircleSlash /> {tr("vtrans.axCancelled")}</div>}
    </>
  );
}

export function DoneList({ done, onError }: { done: Done[]; onError: (e: string) => void }) {
  const tr = useT();
  if (!done.length) return null;
  return (
    <div className="ax-done">
      {done.map((d) => (
        <div key={d.path + d.ms} className="ax-done-row">
          <CircleCheck className="ok" />
          <span className="ax-done-path" title={d.path}>{d.path}</span>
          {d.ms > 0 && <span className="muted">{(d.ms / 1000).toFixed(1)}s</span>}
          <button onClick={() => invoke("media_reveal", { path: d.path }).catch((e) => onError(errText(e)))}><FolderOpen />{tr("vtrans.axReveal")}</button>
          <button onClick={() => copyText(d.path)}><Copy />Copy</button>
        </div>
      ))}
    </div>
  );
}
