import { invoke, isTauri } from "@tauri-apps/api/core";
import { confirmDialog } from "./confirm";
import { t } from "../store/lang";

/**
 * Xuất / nhập toàn bộ cấu hình (localStorage) ra file JSON — để chuyển dữ liệu
 * giữa bản dev (origin localhost:1430) và bản cài (tauri.localhost), hoặc sang máy khác.
 * Gồm: kết nối DB/Redis, SSH host/folder/tunnel, HTTP collection + biến, repo Git, query đã lưu,
 * theme/ngôn ngữ, kích thước khung… KHÔNG gồm mật khẩu (nằm trong keyring của hệ điều hành).
 */

interface ConfigFile {
  app: "DevStation";
  format: 1;
  exportedAt: string;
  data: Record<string, string>;
}

const stamp = () => new Date().toISOString().slice(0, 10).replace(/-/g, "");

/** Trả về đường dẫn đã lưu, hoặc null nếu huỷ. */
export async function exportConfig(): Promise<string | null> {
  if (!isTauri()) throw new Error(t("shell.onlyAvailableInsideTheApp"));
  const data: Record<string, string> = {};
  for (let i = 0; i < localStorage.length; i++) {
    const k = localStorage.key(i);
    if (k != null) data[k] = localStorage.getItem(k) ?? "";
  }
  const file: ConfigFile = { app: "DevStation", format: 1, exportedAt: new Date().toISOString(), data };
  // Rust tự mở hộp thoại lưu rồi ghi (perms.rs) — màn hình chung KHÔNG có quyền ghi file tuỳ ý.
  return invoke<string | null>("config_export", {
    content: JSON.stringify(file, null, 2),
    fileName: `devstation-config-${stamp()}.json`,
    title: t("shell.exportDevstationConfig"),
  });
}

/** Nhập file cấu hình → ghi đè các mục trùng khoá rồi tải lại app. Trả về false nếu huỷ. */
export async function importConfig(): Promise<boolean> {
  if (!isTauri()) throw new Error(t("shell.onlyAvailableInsideTheApp"));
  // Rust tự mở hộp thoại chọn file rồi đọc (perms.rs) — màn hình chung KHÔNG có quyền đọc file tuỳ ý.
  const text = await invoke<string | null>("config_import", { title: t("shell.importDevstationConfig") });
  if (text == null) return false;
  let file: ConfigFile;
  try { file = JSON.parse(text); } catch { throw new Error(t("shell.notAValidJsonFile")); }
  if (file?.app !== "DevStation" || typeof file.data !== "object" || !file.data) {
    throw new Error(t("shell.thisIsNotADevstationConfig"));
  }
  const keys = Object.keys(file.data);
  const ok = await confirmDialog({
    title: t("shell.importConfig"),
    confirmLabel: t("shell.import"),
    danger: false,
    message: t("shell.importConfigEntriesExportedExistingEntries", { keysLength: keys.length, p: file.exportedAt.slice(0, 16).replace("T", " ") }),
  });
  if (!ok) return false;
  for (const k of keys) localStorage.setItem(k, String(file.data[k]));
  location.reload();
  return true;
}
