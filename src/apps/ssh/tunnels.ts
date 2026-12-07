import { useSyncExternalStore } from "react";
import { ssh, errText, type TunnelCfg } from "./api";
import { uid } from "./hosts";
import { t as tr } from "../../store/lang";

/** Một tunnel đã lưu (độc lập, tự chứa thông tin kết nối — giống MobaXterm). */
export interface SavedTunnel {
  id: string;
  name: string;
  host: string;
  port: number;
  user: string;
  keyPath: string;
  kind: "L" | "R" | "D";
  /** Cổng mở ở máy (với D là cổng SOCKS). */
  localPort: number;
  /** Đích (không dùng cho D). */
  remoteHost: string;
  remotePort: number;
  /** Tự mở tunnel này ngay khi chạy app. */
  autostart?: boolean;
  /** Thư mục chứa (tunnelFolders trong folders.ts); rỗng / thư mục đã xoá = ở gốc. */
  folderId?: string;
}

/** `warn`: ssh vẫn chạy nhưng lần mở kết nối gần nhất tới đích thất bại (dịch vụ đích chưa chạy) — đích sống lại là
 *  dùng được ngay. `retrying`: ssh đã thoát ngoài ý muốn, đang chờ tự nối lại. */
export type TunStatus = "stopped" | "starting" | "running" | "warn" | "retrying" | "error";
/** Tunnel đang "bật" (người dùng muốn nó chạy): nút hiện ■ Dừng. */
export const tunActive = (st: TunStatus | string | undefined) => st === "running" || st === "starting" || st === "warn" || st === "retrying";
export interface TunRuntime {
  status: TunStatus;
  msg: string;
}

const KEY = "devstation.ssh.tunnels";

function load(): SavedTunnel[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) || "[]");
    return Array.isArray(v) ? v : [];
  } catch {
    return [];
  }
}

let tunnels: SavedTunnel[] = load();
let runtime: Record<string, TunRuntime> = {};
const subs = new Set<() => void>();

function notify() {
  subs.forEach((f) => f());
}
function saveList(next: SavedTunnel[]) {
  tunnels = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(tunnels));
  } catch {
    /* hết chỗ */
  }
  notify();
}
function setRuntime(id: string, r: TunRuntime) {
  runtime = { ...runtime, [id]: r };
  notify();
}

export { uid };

// subscribe/getSnapshot cố định (tạo mới mỗi render → React đăng ký lại mỗi lần vẽ).
const subscribe = (cb: () => void) => { subs.add(cb); return () => { subs.delete(cb); }; };
const listSnap = () => tunnels;
const runtimeSnap = () => runtime;

export function useTunnels(): SavedTunnel[] {
  return useSyncExternalStore(subscribe, listSnap);
}
/** Trạng thái hiện tại của một tunnel (đọc ngoài React — test, lệnh). */
export const tunnelStatus = (id: string): TunStatus => runtime[id]?.status ?? "stopped";

export function useTunnelRuntime(): Record<string, TunRuntime> {
  return useSyncExternalStore(subscribe, runtimeSnap);
}

export function saveTunnel(t: SavedTunnel) {
  const i = tunnels.findIndex((x) => x.id === t.id);
  saveList(i >= 0 ? tunnels.map((x) => (x.id === t.id ? t : x)) : [...tunnels, t]);
}
/** Ghi lại cả danh sách (kéo-thả sắp thứ tự / chuyển thư mục). */
export function setTunnels(next: SavedTunnel[]) {
  saveList(next);
}
export function removeTunnel(id: string) {
  void stopTunnel(id);
  saveList(tunnels.filter((x) => x.id !== id));
}

/** pid tiến trình ssh hiện tại của mỗi tunnel — bỏ qua sự kiện muộn của tiến trình cũ (vừa giết để mở lại). */
const pidOf: Record<string, number | undefined> = {};
/** Tự nối lại: hẹn giờ + số lần thử liên tiếp + lúc mở lần gần nhất (chạy được > 30s thì đếm lại từ đầu). */
const retry: Record<string, { timer?: ReturnType<typeof setTimeout>; attempt: number; startedAt: number; lastErr: string } | undefined> = {};
/** Hẹn giờ trả trạng thái `warn` về `running` (ssh không báo gì khi kết nối tới đích thành công trở lại). */
const warnTimer: Record<string, ReturnType<typeof setTimeout> | undefined> = {};
/** Lỗi không tự hết khi thử lại (sai key, sai host key, sai tên máy…) → không tự nối lại, chờ người dùng sửa. */
const FATAL = /permission denied|host key verification|could not resolve|no such identity|invalid format|bad configuration|address already in use|cổng local/i;
/** Lỗi mở kênh tới đích khi ssh vẫn chạy (dịch vụ đích tắt / từ chối) — chỉ là cảnh báo. */
const CHANNEL_FAIL = /channel \d+: open failed|connect failed|administratively prohibited/i;

function clearRetry(id: string) {
  const r = retry[id];
  if (r?.timer) clearTimeout(r.timer);
  retry[id] = undefined;
  if (warnTimer[id]) { clearTimeout(warnTimer[id]); warnTimer[id] = undefined; }
}

/**
 * Mở tunnel. LUÔN mở mới: giết tiến trình ssh cũ của cùng id trước (nếu còn) — trước đây tunnel lỗi mà tiến trình cũ
 * còn sống (đích từng tắt / server mất kết nối chưa quá hạn ServerAlive) thì bấm ▶ chỉ "giữ cái cũ", phải tắt app SSH
 * mở lại mới nối được. `auto`: lần tự nối lại (giữ bộ đếm thử lại); người dùng bấm thì đếm lại từ đầu.
 */
export async function startTunnel(id: string, auto = false) {
  const t = tunnels.find((x) => x.id === id);
  if (!t) return;
  const prev = retry[id];
  if (!auto) clearRetry(id);
  else if (prev?.timer) { clearTimeout(prev.timer); prev.timer = undefined; }
  setRuntime(id, { status: "starting", msg: tr("ssh.opening") });
  const cfg: TunnelCfg = {
    id: t.id, host: t.host, port: t.port, user: t.user, keyPath: t.keyPath,
    kind: t.kind, localPort: t.localPort, remoteHost: t.remoteHost, remotePort: t.remotePort,
  };
  try {
    pidOf[id] = undefined;
    await ssh.tunnelClose(id).catch(() => {});
    const pid = await ssh.tunnelOpen(cfg);
    // Người dùng bấm Dừng trong lúc đang mở → tắt luôn tiến trình vừa mở.
    if (runtime[id]?.status === "stopped") { await ssh.tunnelClose(id).catch(() => {}); return; }
    pidOf[id] = typeof pid === "number" ? pid : undefined;
    retry[id] = { attempt: auto ? prev?.attempt ?? 0 : 0, startedAt: Date.now(), lastErr: "" };
    // Không có lỗi tức thì → coi như đang chạy; event ssh-tunnel sẽ cập nhật nếu có vấn đề.
    setRuntime(id, { status: "running", msg: tunnelDesc(t) });
  } catch (e) {
    const msg = errText(e);
    if (auto && !FATAL.test(msg)) return scheduleRetry(id, msg);
    setRuntime(id, { status: "error", msg });
  }
}

/** Hẹn tự nối lại: 3s, 6s, 12s… tối đa 60s. */
function scheduleRetry(id: string, reason: string) {
  const r = retry[id] ?? { attempt: 0, startedAt: 0, lastErr: "" };
  // Chạy ổn được một lúc rồi mới rớt → đếm lại từ đầu (không phải đợi 60s cho lần rớt mạng thường).
  const attempt = Date.now() - r.startedAt > 30_000 ? 1 : r.attempt + 1;
  const secs = Math.min(60, 3 * 2 ** (attempt - 1));
  const timer = setTimeout(() => { if (runtime[id]?.status === "retrying") void startTunnel(id, true); }, secs * 1000);
  retry[id] = { ...r, attempt, timer, lastErr: reason };
  setRuntime(id, { status: "retrying", msg: tr("ssh.tunnelRetrying", { secs, n: attempt, reason: reason || tr("ssh.sshExitedCheckKeyPort") }) });
}

/** Mỗi cửa sổ có state JS riêng → khi app SSH mở trong cửa sổ khác, hỏi Rust tunnel nào đang chạy
 *  (vd. do cửa sổ chính autostart) để hiện đúng trạng thái thay vì "stopped". */
export async function syncRunningTunnels() {
  try {
    const ids = await ssh.tunnelRunning();
    for (const id of ids) {
      const t = tunnels.find((x) => x.id === id);
      if (t && runtime[id]?.status !== "running") setRuntime(id, { status: "running", msg: tunnelDesc(t) });
    }
  } catch { /* bỏ qua */ }
}

let autostarted = false;
/** Mở các tunnel được đánh dấu autostart — gọi một lần khi mở app SSH (trong cửa sổ SSH). */
export function startAutostartTunnels() {
  if (autostarted) return;
  autostarted = true;
  for (const t of tunnels) {
    if (t.autostart) void startTunnel(t.id);
  }
}

export async function stopTunnel(id: string) {
  clearRetry(id);
  pidOf[id] = undefined;
  setRuntime(id, { status: "stopped", msg: "" });
  try {
    await ssh.tunnelClose(id);
  } catch {
    /* kệ */
  }
}

/** Cập nhật từ event `ssh-tunnel` (stderr của ssh, kèm pid): dòng lỗi hoặc tiến trình thoát. */
export function onTunnelEvent(id: string, ev: { pid?: number; line?: string; closed?: boolean }) {
  const cur = runtime[id];
  if (!cur || cur.status === "stopped") return; // đã chủ động đóng
  // Sự kiện của tiến trình cũ (đã giết để mở lại / đã thay) → bỏ qua.
  if (ev.pid != null && pidOf[id] != null && ev.pid !== pidOf[id]) return;
  if (ev.pid != null && pidOf[id] == null && cur.status !== "starting") pidOf[id] = ev.pid; // cửa sổ mở sau (syncRunningTunnels)
  const r = retry[id];
  if (ev.closed) {
    pidOf[id] = undefined;
    const reason = r?.lastErr || "";
    // ssh thoát trong khi ta muốn nó chạy: lỗi cố định (sai key…) → báo lỗi; còn lại (mất mạng, server khởi động lại) → tự nối lại.
    if (FATAL.test(reason)) { clearRetry(id); setRuntime(id, { status: "error", msg: reason }); }
    else scheduleRetry(id, reason);
    return;
  }
  if (!ev.line) return;
  const line = ev.line.trim();
  if (CHANNEL_FAIL.test(line)) {
    // Đích (dịch vụ sau tunnel) chưa nhận kết nối — ssh vẫn chạy, đích sống lại là dùng được ngay.
    setRuntime(id, { status: "warn", msg: line });
    if (warnTimer[id]) clearTimeout(warnTimer[id]);
    warnTimer[id] = setTimeout(() => {
      const t = tunnels.find((x) => x.id === id);
      if (runtime[id]?.status === "warn" && t) setRuntime(id, { status: "running", msg: tunnelDesc(t) });
    }, 30_000);
    return;
  }
  if (/denied|refused|failed|cannot|error|address already|timed out|could not|closed by|reset by/i.test(line)) {
    if (r) r.lastErr = line;
    else retry[id] = { attempt: 0, startedAt: Date.now(), lastErr: line };
    if (cur.status !== "retrying") setRuntime(id, { status: cur.status === "starting" ? "starting" : "warn", msg: line });
  }
}

export function tunnelDesc(t: SavedTunnel): string {
  if (t.kind === "D") return `SOCKS :${t.localPort}`;
  const arrow = t.kind === "L" ? "→" : "←";
  return `:${t.localPort} ${arrow} ${t.remoteHost}:${t.remotePort}`;
}

export const newTunnel = (folderId = ""): SavedTunnel => ({
  id: uid("t"), name: tr("ssh.newTunnel"), host: "", port: 22, user: "", keyPath: "",
  kind: "L", localPort: 8080, remoteHost: "localhost", remotePort: 80, folderId,
});
