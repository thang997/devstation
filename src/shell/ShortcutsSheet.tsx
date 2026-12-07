import { useState, useSyncExternalStore } from "react";
import { Keyboard } from "lucide-react";
import { Modal } from "./Modal";
import { useT, type TKey } from "../store/lang";

/**
 * Bảng phím tắt CHUNG của DevStation (F1 ở mọi app trừ Editor — Editor có bảng riêng —, Ctrl+G "Phím tắt").
 * Liệt kê phím toàn cục (Shell) + quy ước danh sách/cây dùng chung (listNav/rowKey) + phím riêng hay dùng của từng app.
 * Thêm phím tắt mới ở đâu thì ghi vào đây (khoá locale `keys.*`).
 */
type Row = { keys: string; label: TKey };
const GROUPS: { title: TKey; items: Row[] }[] = [
  {
    title: "keys.gGlobal",
    items: [
      { keys: "Ctrl+G", label: "keys.launcher" },
      { keys: "Ctrl+1 … 9", label: "keys.appByOrder" },
      { keys: "Ctrl+Tab · Ctrl+PgUp/PgDn", label: "keys.switchTab" },
      { keys: "Ctrl+W", label: "keys.closeTab" },
      { keys: "Ctrl+Shift+W", label: "keys.closeApp" },
      { keys: "Ctrl+B", label: "keys.sidebar" },
      { keys: "Ctrl+`", label: "keys.outputPanel" },
      { keys: "F1", label: "keys.thisSheet" },
    ],
  },
  {
    title: "keys.gLists",
    items: [
      { keys: "↑ ↓ · Home · End", label: "keys.moveRow" },
      { keys: "Click", label: "keys.selectRow" },
      { keys: "Enter · Double-click", label: "keys.openRow" },
      { keys: "F2", label: "keys.rename" },
      { keys: "Delete", label: "keys.deleteRow" },
      { keys: "Space", label: "keys.tick" },
      { keys: "← →", label: "keys.foldUnfold" },
      { keys: "Esc", label: "keys.closeMenu" },
    ],
  },
  {
    title: "keys.gDb",
    items: [
      { keys: "Ctrl+Enter · Ctrl+R", label: "keys.dbRun" },
      { keys: "Enter · F2", label: "keys.dbEditCell" },
      { keys: "Ctrl+C", label: "keys.dbCopyCell" },
      { keys: "Delete", label: "keys.dbNull" },
      { keys: "Tab · Enter", label: "keys.dbPickSuggestion" },
    ],
  },
  {
    title: "keys.gOther",
    items: [
      { keys: "Ctrl+N", label: "keys.httpNew" },
      { keys: "Enter", label: "keys.httpSend" },
      { keys: "R", label: "keys.sshReconnect" },
      { keys: "Backspace", label: "keys.sftpUp" },
      { keys: "F1", label: "keys.editorSheet" },
    ],
  },
];

let open = false;
const subs = new Set<() => void>();
export const openShortcutsSheet = () => { open = true; subs.forEach((f) => f()); };
const close = () => { open = false; subs.forEach((f) => f()); };
const useOpen = () => useSyncExternalStore((cb) => { subs.add(cb); return () => { subs.delete(cb); }; }, () => open);

/** Bỏ dấu tiếng Việt để lọc. */
const fold = (s: string) => s.normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/đ/g, "d").replace(/Đ/g, "D").toLowerCase();

/** Đặt một lần ở Shell. */
export function ShortcutsSheetHost() {
  const isOpen = useOpen();
  const tr = useT();
  const [q, setQ] = useState("");
  if (!isOpen) return null;
  const fq = fold(q.trim());
  const groups = GROUPS.map((g) => ({
    title: tr(g.title),
    items: g.items.filter((s) => !fq || fold(tr(s.label)).includes(fq) || fold(s.keys).includes(fq)),
  })).filter((g) => g.items.length);
  return (
    <Modal title={<><Keyboard /> {tr("keys.title")}</>} width={760} onClose={() => { setQ(""); close(); }}>
      <div className="form">
        <input autoFocus placeholder={tr("keys.filter")} value={q} onChange={(e) => setQ(e.target.value)} />
        <div className="key-grid">
          {groups.map((g) => (
            <div key={g.title}>
              <h4>{g.title}</h4>
              {g.items.map((s) => (
                <div className="row" key={`${s.keys}-${s.label}`}>
                  <span>{tr(s.label)}</span>
                  <kbd>{s.keys}</kbd>
                </div>
              ))}
            </div>
          ))}
          {!groups.length && <div className="muted">{tr("keys.noMatch")}</div>}
        </div>
      </div>
    </Modal>
  );
}
