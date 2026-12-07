import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// localStorage giả (môi trường node) — tunnels.ts / lang.ts đọc lúc nạp module.
const store = new Map<string, string>();
vi.stubGlobal("localStorage", {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
  removeItem: (k: string) => void store.delete(k),
});

// Lệnh Rust giả: mỗi lần mở trả pid mới; ghi lại thứ tự gọi để kiểm "đóng cũ rồi mới mở".
let nextPid = 100;
const calls: string[] = [];
let openFail: string | null = null;
vi.mock("./api", () => ({
  errText: (e: unknown) => String(e instanceof Error ? e.message : e),
  ssh: {
    tunnelOpen: vi.fn(async () => {
      calls.push("open");
      if (openFail) throw new Error(openFail);
      return ++nextPid;
    }),
    tunnelClose: vi.fn(async () => { calls.push("close"); }),
    tunnelRunning: vi.fn(async () => []),
  },
}));

const T = await import("./tunnels");
beforeEach(() => {
  vi.useFakeTimers();
  calls.length = 0;
  openFail = null;
  T.setTunnels([{ id: "t1", name: "db", host: "h", port: 22, user: "u", keyPath: "", kind: "L", localPort: 3307, remoteHost: "10.0.0.1", remotePort: 3306 }]);
});
afterEach(async () => {
  await T.stopTunnel("t1");
  vi.useRealTimers();
});

describe("tunActive", () => {
  it("bật = running / starting / warn / retrying", () => {
    expect(["running", "starting", "warn", "retrying"].every((s) => T.tunActive(s))).toBe(true);
    expect(T.tunActive("error")).toBe(false);
    expect(T.tunActive("stopped")).toBe(false);
    expect(T.tunActive(undefined)).toBe(false);
  });
});

describe("startTunnel / onTunnelEvent", () => {
  it("bấm mở luôn đóng tiến trình cũ trước rồi mới mở mới", async () => {
    await T.startTunnel("t1");
    expect(calls).toEqual(["close", "open"]);
    expect(T.tunnelStatus("t1")).toBe("running");
    calls.length = 0;
    await T.startTunnel("t1");
    expect(calls).toEqual(["close", "open"]);
  });

  it("sự kiện 'closed' của tiến trình CŨ (vừa giết để mở lại) bị bỏ qua", async () => {
    await T.startTunnel("t1"); // pid 101…
    const oldPid = nextPid;
    await T.startTunnel("t1"); // pid mới
    T.onTunnelEvent("t1", { pid: oldPid, closed: true });
    expect(T.tunnelStatus("t1")).toBe("running");
  });

  it("ssh thoát ngoài ý muốn → tự nối lại sau 3s, lần sau 6s", async () => {
    await T.startTunnel("t1");
    T.onTunnelEvent("t1", { pid: nextPid, line: "Connection closed by 1.2.3.4 port 22" });
    T.onTunnelEvent("t1", { pid: nextPid, closed: true });
    expect(T.tunnelStatus("t1")).toBe("retrying");
    calls.length = 0;
    await vi.advanceTimersByTimeAsync(2900);
    expect(calls).toEqual([]);
    await vi.advanceTimersByTimeAsync(200);
    expect(calls).toEqual(["close", "open"]);
    expect(T.tunnelStatus("t1")).toBe("running");
    // rớt tiếp ngay (chưa chạy được 30s) → lần 2 chờ 6s
    T.onTunnelEvent("t1", { pid: nextPid, closed: true });
    calls.length = 0;
    await vi.advanceTimersByTimeAsync(5900);
    expect(calls).toEqual([]);
    await vi.advanceTimersByTimeAsync(200);
    expect(calls).toEqual(["close", "open"]);
  });

  it("lỗi cố định (sai key) → báo lỗi, KHÔNG tự nối lại", async () => {
    await T.startTunnel("t1");
    T.onTunnelEvent("t1", { pid: nextPid, line: "user@h: Permission denied (publickey)." });
    T.onTunnelEvent("t1", { pid: nextPid, closed: true });
    expect(T.tunnelStatus("t1")).toBe("error");
    calls.length = 0;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(calls).toEqual([]);
  });

  it("đích chưa nhận kết nối (channel open failed) → chỉ cảnh báo, 30s sau về running", async () => {
    await T.startTunnel("t1");
    T.onTunnelEvent("t1", { pid: nextPid, line: "channel 2: open failed: connect failed: Connection refused" });
    expect(T.tunnelStatus("t1")).toBe("warn");
    expect(T.tunActive(T.tunnelStatus("t1"))).toBe(true);
    await vi.advanceTimersByTimeAsync(30_100);
    expect(T.tunnelStatus("t1")).toBe("running");
  });

  it("bấm Dừng khi đang chờ tự nối lại → huỷ hẹn giờ", async () => {
    await T.startTunnel("t1");
    T.onTunnelEvent("t1", { pid: nextPid, closed: true });
    await T.stopTunnel("t1");
    calls.length = 0;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(calls).toEqual([]);
    expect(T.tunnelStatus("t1")).toBe("stopped");
  });

  it("lần tự nối lại mở thất bại (server vẫn chết) → hẹn lần sau, không dừng hẳn", async () => {
    await T.startTunnel("t1");
    T.onTunnelEvent("t1", { pid: nextPid, closed: true });
    openFail = "ssh: connect to host h port 22: Connection timed out";
    await vi.advanceTimersByTimeAsync(3100);
    expect(T.tunnelStatus("t1")).toBe("retrying");
  });
});
