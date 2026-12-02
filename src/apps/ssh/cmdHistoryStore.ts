import { useSyncExternalStore } from "react";

/**
 * Lịch sử lệnh SSH theo host (`user@host:port`, tab exec thêm `#container`) + ghi chú "lệnh này làm gì".
 * - NHẬT KÝ từng lần chạy (giống lệnh `history`): mỗi lần chạy một mục, mới nhất trước, tối đa MAX_PER_HOST.
 *   Rust phát `ssh-cmd` {cmd, ts, code, exact}: `exact` = do chính bash báo qua hook (đúng như `history`, giờ bắt đầu
 *   chạy + mã thoát — xem src-tauri/src/shellhook.rs); không thì đoán theo phím lúc Enter (shell con, zsh, container).
 * - Ghi chú gắn theo NỘI DUNG lệnh của host (áp dụng cho cả lịch sử trên server), xoá lệnh khỏi lịch sử không xoá ghi chú.
 * Lưu localStorage (ghi trễ), đồng bộ giữa các cửa sổ qua sự kiện `storage`.
 */
export interface CmdEntry {
  cmd: string;
  /** Lúc chạy (ms epoch). */
  ts: number;
  /** Mã thoát (chỉ khi shell báo). */
  code?: number | null;
  /** Lấy từ shell (true) hay đoán theo phím (false / không có — gồm dữ liệu cũ). */
  exact?: boolean;
  /** Dữ liệu cũ (trước khi lưu từng lần chạy): số lần đã chạy gộp lại. */
  n?: number;
}

const KEY_H = "devstation.ssh.cmdHistory";
const KEY_N = "devstation.ssh.cmdNotes";
const MAX_PER_HOST = 3000;

type Hist = Record<string, CmdEntry[]>;
type Notes = Record<string, Record<string, string>>;

const read = <T,>(k: string): T => {
  try { return (JSON.parse(localStorage.getItem(k) || "{}") as T) || ({} as T); } catch { return {} as T; }
};

let hist: Hist = read<Hist>(KEY_H);
let notes: Notes = read<Notes>(KEY_N);
const subs = new Set<() => void>();
const emit = () => subs.forEach((f) => f());
let saveTimer: ReturnType<typeof setTimeout> | undefined;
function save() {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    saveTimer = undefined;
    try {
      localStorage.setItem(KEY_H, JSON.stringify(hist));
      localStorage.setItem(KEY_N, JSON.stringify(notes));
    } catch { /* đầy bộ nhớ → bỏ qua */ }
  }, 300);
}
window.addEventListener("storage", (e) => {
  if (e.key === KEY_H) { hist = read<Hist>(KEY_H); emit(); }
  else if (e.key === KEY_N) { notes = read<Notes>(KEY_N); emit(); }
});

const subscribe = (f: () => void) => { subs.add(f); return () => { subs.delete(f); }; };
const EMPTY_H: CmdEntry[] = [];
const EMPTY_N: Record<string, string> = {};

export function useCmdHistory(host: string): CmdEntry[] {
  return useSyncExternalStore(subscribe, () => hist[host] ?? EMPTY_H);
}
export function useCmdNotes(host: string): Record<string, string> {
  return useSyncExternalStore(subscribe, () => notes[host] ?? EMPTY_N);
}

/** Ghi một lần chạy. Giữ thứ tự theo thời gian (mục thật của shell có giờ BẮT ĐẦU chạy, có thể đến sau mục đoán). */
export function addCommand(host: string, e: { cmd: string; ts?: number; code?: number | null; exact?: boolean }) {
  const c = e.cmd.trim();
  if (!c) return;
  const entry: CmdEntry = { cmd: c, ts: e.ts || Date.now(), code: e.code ?? null, exact: !!e.exact };
  const list = hist[host] ?? [];
  let i = 0;
  while (i < list.length && list[i].ts > entry.ts) i++;
  const next = [...list.slice(0, i), entry, ...list.slice(i)].slice(0, MAX_PER_HOST);
  hist = { ...hist, [host]: next };
  save();
  emit();
}

/** Xoá một lần chạy (theo lệnh + thời điểm) — hoặc mọi lần chạy của lệnh nếu không có `ts`. */
export function removeCommand(host: string, cmd: string, ts?: number) {
  const list = hist[host];
  if (!list) return;
  hist = { ...hist, [host]: list.filter((e) => e.cmd !== cmd || (ts != null && e.ts !== ts)) };
  save();
  emit();
}

export function clearCommands(host: string) {
  const { [host]: _, ...rest } = hist;
  hist = rest;
  save();
  emit();
}

/** Đặt / xoá (chuỗi rỗng) ghi chú cho một lệnh. */
export function setNote(host: string, cmd: string, note: string) {
  const cur = { ...(notes[host] ?? {}) };
  const v = note.trim();
  if (v) cur[cmd] = v;
  else delete cur[cmd];
  notes = { ...notes, [host]: cur };
  save();
  emit();
}

/** Gộp lệnh trùng (kiểu cũ): mỗi lệnh một dòng, lần chạy gần nhất + số lần. Danh sách vào mới nhất trước. */
export function groupRuns(list: CmdEntry[]): CmdEntry[] {
  const by = new Map<string, CmdEntry>();
  for (const e of list) {
    const g = by.get(e.cmd);
    if (g) g.n = (g.n ?? 1) + (e.n ?? 1);
    else by.set(e.cmd, { ...e, n: e.n ?? 1 });
  }
  return [...by.values()];
}
