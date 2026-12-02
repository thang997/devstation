import { confirmDialog } from "../../shell/confirm";
import "./git.css";
import { Swap } from "../../shell/Swap";
import { copyText } from "../../shell/clipboard";
import { createContext, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type { AppModule, Tab } from "../types";
import { useWorkbench } from "../../store/workbench";
import { getLang, t, useT, rich } from "../../store/lang";
import { TabbedLayout } from "../../shell/TabbedLayout";
import { Picker } from "../../shell/Picker";
import { ContextMenu, type CtxItem } from "../../shell/ContextMenu";
import { Modal } from "../../shell/Modal";
import { Splitter, useSplitSize } from "../../shell/Resizable";
import { Loading } from "../../shell/Loading";
import { rowKey } from "../../shell/listNav";
import { git, errText, type Branch, type Commit, type FileChange, type GitAccount, type RemoteOp, type Status } from "./api";
import { CommitView, FileDiff } from "./DiffParts";
import { Archive, ArchiveRestore, ArrowDownToLine, ArrowUpFromLine, Check, Cloud, CloudDownload, Copy, Download, ExternalLink, EyeOff, FolderGit2, FolderOpen, GitBranch, GitBranchPlus, GitCommitHorizontal, GitMerge, History, LogIn, LogOut, Minus, Pencil, Plus, RefreshCw, RotateCcw, Save, Search, Settings, Trash2, TriangleAlert, Undo2, X } from "lucide-react";
import { refreshAllSummaries, repoName, setSummaryFrom, useRepos, type Repo } from "./repos";
import { initTrace, toggleTrace, traceDone, traceOn, traceStep } from "./trace";
import { openRepoSettings, RepoSettingsHost } from "./RepoSettings";

function openRepo(r: Repo) {
  useWorkbench.getState().openTab({ id: `git:${r.path}`, appId: "git", title: r.name, payload: { path: r.path } });
}

/** Chọn thư mục: là repo thì thêm luôn, không phải thì quét các repo con bên trong. */
async function addRepos(): Promise<string> {
  const dir = await openDialog({ directory: true, title: t("git.pickARepoOrAFolder") });
  if (typeof dir !== "string") return "";
  let paths: string[];
  try {
    paths = [await git.root(dir)];
  } catch {
    paths = await git.findRepos(dir);
  }
  if (!paths.length) return t("git.noGitRepoFoundInThis");
  const n = useRepos.getState().add(paths);
  void refreshAllSummaries();
  // Chọn đúng MỘT repo → mở nó luôn, kể cả khi đã có sẵn trong danh sách (dùng đúng mục đã lưu).
  if (paths.length === 1) {
    const keyOf = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
    const existing = useRepos.getState().repos.find((r) => keyOf(r.path) === keyOf(paths[0]));
    openRepo(existing ?? { path: paths[0], name: repoName(paths[0]) });
    return "";
  }
  return n ? "" : t("git.theseReposAreAlreadyInThe");
}

/* Các thao tác cần nhập thêm (tài khoản, clone) mở dạng MODAL, không phải tab.
   Mỗi cái một cờ nhỏ dùng chung cho mọi nơi gọi (sidebar, màn trống, lệnh Ctrl+G). */
function makeToggle() {
  let open = false;
  const subs = new Set<() => void>();
  return {
    open: () => { open = true; subs.forEach((f) => f()); },
    close: () => { open = false; subs.forEach((f) => f()); },
    use: () => useSyncExternalStore((cb) => { subs.add(cb); return () => { subs.delete(cb); }; }, () => open),
  };
}
const accountModal = makeToggle();
const cloneModal = makeToggle();
const openAccount = accountModal.open;
const closeAccount = accountModal.close;
const useAccountOpen = accountModal.use;
const openClone = cloneModal.open;
const closeClone = cloneModal.close;
const useCloneOpen = cloneModal.use;

/* ── Repo switcher (dropdown kiểu GitHub Desktop) ── */

/** Nút "Current Repository ▾": chọn repo, thêm, clone, tài khoản — thay cho sidebar cũ. */
function RepoSwitcher({ currentPath }: { currentPath: string | null }) {
  const tr = useT();
  const repos = useRepos((s) => s.repos);
  const summaries = useRepos((s) => s.summaries);
  const current = repos.find((r) => r.path === currentPath);

  return (
    <Picker
      onOpen={() => void refreshAllSummaries()}
      title={tr("git.switchAddRepository")}
      filterPlaceholder={tr("git.filterRepository")}
      label={<><span className="branch-glyph"><FolderGit2 /></span> {current?.name ?? tr("git.pickRepository")}</>}
      items={[
        ...repos.map((r) => {
          const s = summaries[r.path];
          const hint = s?.error
            ? tr("git.error")
            : s
              ? `${s.branch ?? "detached"}${s.ahead ? ` ↑${s.ahead}` : ""}${s.behind ? ` ↓${s.behind}` : ""}${s.changes ? ` •${s.changes}` : ""}`
              : undefined;
          return { id: r.path, label: r.name, group: "Repository", icon: <FolderGit2 />, hint, selected: r.path === currentPath, removable: true };
        }),
        ...(currentPath ? [{ id: "\u0000settings", label: tr("git.repoSettings"), group: tr("git.actions"), icon: <Settings /> }] : []),
        { id: "\u0000add", label: tr("git.addExistingRepo"), group: tr("git.actions"), icon: <Plus /> },
        { id: "\u0000clone", label: tr("git.cloneFromUrl"), group: tr("git.actions"), icon: <Download /> },
        { id: "\u0000account", label: tr("git.gitAccount"), group: tr("git.actions"), icon: <Settings /> },
      ]}
      onPick={(id) => {
        if (id === "\u0000settings") return currentPath ? openRepoSettings(currentPath) : undefined;
        if (id === "\u0000add") return void addRepos().catch(() => {});
        if (id === "\u0000clone") return openClone();
        if (id === "\u0000account") return openAccount();
        const r = repos.find((x) => x.path === id);
        if (r) openRepo(r);
      }}
      onRemove={(id) => {
        useRepos.getState().remove(id);
        useWorkbench.getState().closeTab(`git:${id}`);
      }}
    />
  );
}

/* ── Một repo ──────────────────────────────────── */

type Selected = { type: "file"; file: FileChange; staged: boolean } | { type: "commit"; commit: Commit } | null;

/** Thao tác với một commit từ menu chuột phải trong Lịch sử (giống GitHub Desktop). */
type CommitAction =
  | { kind: "reword"; c: Commit; draft: string }
  | { kind: "branch"; c: Commit; name: string }
  | { kind: "revert"; c: Commit }
  | { kind: "reset"; c: Commit }
  | { kind: "checkout"; c: Commit };

/** Một lần chuyển nhánh đã tính sẵn (branch + cờ create/track) để có thể thử lại kèm mang theo thay đổi. */
type SwitchTarget = { branch: string; create: boolean; track: boolean; label: string };

/** Thao tác với một nhánh từ menu chuột phải (đổi tên / xoá). */
type BranchAction =
  | { kind: "rename"; b: Branch; name: string }
  | { kind: "delete"; b: Branch; force: boolean };

/** Phạm vi bỏ qua khi thêm vào .gitignore. */
type IgnoreScope = "file" | "parent" | "ext";

/** Mẫu .gitignore khớp với lệnh Rust `git_ignore` (cùng quy tắc). */
function ignorePattern(p: string, scope: IgnoreScope) {
  if (scope === "ext") {
    const ext = p.includes(".") ? p.split(".").pop()! : "";
    return ext ? `*.${ext}` : "";
  }
  if (scope === "parent") {
    const i = p.lastIndexOf("/");
    return i < 0 ? "" : `/${p.slice(0, i)}/`;
  }
  return `/${p}`;
}

let jobSeq = 0;

/** Hàm ổn định cho CommitView (memo) — không tạo closure mới mỗi lần vẽ. */
const copyHash = (h: string) => void copyText(h);

/** Giá trị nhỏ ngoài React: dòng tiến trình git-progress đổi liên tục → chỉ nhãn tiến trình vẽ lại, không phải cả RepoView. */
function makeValue<T>(init: T) {
  let v = init;
  const subs = new Set<() => void>();
  return {
    set: (x: T) => { if (x !== v) { v = x; subs.forEach((f) => f()); } },
    use: () => useSyncExternalStore((cb) => { subs.add(cb); return () => { subs.delete(cb); }; }, () => v),
  };
}
type ValueStore<T> = ReturnType<typeof makeValue<T>>;

function BusyLabel({ busy, progress }: { busy: string; progress: ValueStore<string> }) {
  const p = progress.use();
  return <Loading variant="inline" className="small progress-text" label={p || busy} />;
}

/** Hành động của ô commit — truyền qua ref ổn định để `CommitBox` (memo) không vẽ lại theo RepoView. */
interface CommitBoxApi {
  commit: (msg: string) => void;
  undo: () => void;
  /** CommitBox gán hàm đặt message vào đây (RepoView dùng khi commit xong / bỏ commit). */
  setMessage: (s: string) => void;
}

/** Ô message + nút Commit: state message nằm ở đây → gõ phím chỉ vẽ lại khối này. */
const CommitBox = memo(function CommitBox({ api, suggestedMsg, branch, ready, checkedCount, showUndo, canUndo, undoShort }: {
  api: { current: CommitBoxApi };
  suggestedMsg: string;
  branch: string | null;
  /** Đủ điều kiện commit (không bận, có file tick, không conflict) — chưa xét message. */
  ready: boolean;
  checkedCount: number;
  showUndo: boolean;
  canUndo: boolean;
  undoShort: string | undefined;
}) {
  const tr = useT();
  const [message, setMessage] = useState("");
  api.current.setMessage = setMessage;
  const effectiveMsg = message.trim() || suggestedMsg;
  const canCommit = ready && effectiveMsg !== "";
  const commit = () => { if (canCommit) api.current.commit(effectiveMsg); };
  return (
    <>
      <textarea
        className="commit-msg"
        placeholder={suggestedMsg || `${tr("git.commitMessagePlaceholder")}${branch ? ` — ${tr("git.to2")} ${branch}` : ""}`}
        value={message}
        onChange={(e) => setMessage(e.target.value)}
        onKeyDown={(e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); commit(); } }}
      />
      <div className="toolbar commit-actions">
        {/* Chỉ hiện khi có commit chưa push để bỏ — không có thì giữ chỗ trống cho Commit. */}
        {showUndo && (
          <button
            disabled={!canUndo}
            onClick={() => api.current.undo()}
            title={tr("git.undoLastCommitKeepChangesIn")}
          >
            <Undo2 /><span className="ellipsis">{tr("git.undoCommit2")} {undoShort}</span>
          </button>
        )}
        <button className="primary grow" disabled={!canCommit} onClick={commit}>
          <GitCommitHorizontal /><span className="ellipsis">Commit{checkedCount ? ` ${checkedCount} ${tr("git.files")}` : ""}</span>
        </button>
      </div>
    </>
  );
});

function RepoView({ tab }: { tab: Tab }) {
  const tr = useT();
  const path = String(tab.payload.path);
  const log = useWorkbench((s) => s.log);
  const [status, setStatus] = useState<Status | null>(null);
  const [branches, setBranches] = useState<Branch[]>([]);
  const [history, setHistory] = useState<Commit[]>([]);
  /** Số commit đang nạp trong History (tăng HISTORY_PAGE mỗi lần "Load more"); ref để refresh không đổi identity. */
  const histLimit = useRef(HISTORY_PAGE);
  const [histMore, setHistMore] = useState(false);
  /** Lượt nạp lịch sử đầu tiên đã xong (repo lớn: `git log` về sau status vài giây → trước đó hiện Loading, không phải danh sách trống). */
  const [histLoaded, setHistLoaded] = useState(false);
  const [selected, setSelected] = useState<Selected>(null);
  const [diff, setDiff] = useState("");
  /** Ô commit (message nằm trong CommitBox). */
  const boxApi = useRef<CommitBoxApi>({ commit: () => {}, undo: () => {}, setMessage: () => {} });
  const setMessage = (s: string) => boxApi.current.setMessage(s);
  /** Commit cuối đã push → không cho bỏ commit (phải force push mới đẩy được). */
  const [headPushed, setHeadPushed] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const progress = useMemo(() => makeValue(""), []);
  const setProgress = progress.set;
  const [error, setError] = useState("");
  /** Xác nhận bỏ TẤT CẢ thay đổi (reset --hard + clean). */
  /** Kiểu GitHub Desktop: các file người dùng BỎ tick (không commit). File không nằm đây = có tick. */
  const [unchecked, setUnchecked] = useState<Set<string>>(new Set());
  /** Bề rộng cột Thay đổi và chiều cao khung Lịch sử — kéo được, nhớ lại. */
  const [changesW, setChangesW] = useSplitSize("git.changes", 280, 200, 600);
  const [historyH, setHistoryH] = useSplitSize("git.history", 200, 80, 560);
  /** Menu chuột phải trên một file. */
  const [menu, setMenu] = useState<{ file: FileChange; staged: boolean; x: number; y: number } | null>(null);
  /** Bỏ qua file đang được theo dõi: cần hỏi lại vì phải bỏ track. */
  const [newBranch, setNewBranch] = useState<string | null>(null);
  /** Mở modal chọn nhánh để merge vào nhánh hiện tại. */
  const [mergeOpen, setMergeOpen] = useState(false);
  /** Menu chuột phải trên một commit trong Lịch sử. */
  const [commitMenu, setCommitMenu] = useState<{ c: Commit; x: number; y: number } | null>(null);
  /** Hộp xác nhận / nhập liệu cho thao tác với commit (revert, reset, tạo nhánh, sửa message…). */
  const [commitAction, setCommitAction] = useState<CommitAction | null>(null);
  /** Menu chuột phải trên một nhánh (trong dropdown đổi nhánh). */
  const [branchMenu, setBranchMenu] = useState<{ b: Branch; x: number; y: number } | null>(null);
  /** Hộp đổi tên / xoá nhánh. */
  const [branchAction, setBranchAction] = useState<BranchAction | null>(null);
  /** Hàm đóng dropdown nhánh (để đóng khi đã chọn thao tác từ menu chuột phải). */
  const closeBranchPicker = useRef<(() => void) | null>(null);
  /** Chuyển nhánh bị chặn do còn thay đổi chưa commit → hỏi có mang theo không. */
  const [switchDirty, setSwitchDirty] = useState<SwitchTarget | null>(null);

  /** Lượt nạp đang chạy + cờ "chạy lại sau khi xong" — gộp các lần gọi trùng (mount + focus cửa sổ, StrictMode). */
  const inflight = useRef<Promise<void> | null>(null);
  const again = useRef(false);
  const load = useCallback(async () => {
    // Bốn lệnh chạy song song phía Rust (lệnh đọc không xếp hàng); phần nào xong hiện phần đó —
    // danh sách Changes không phải chờ History/nhánh.
    const fail = (e: unknown) => setError(errText(e));
    const limit = histLimit.current;
    const t0 = performance.now();
    await Promise.all([
      traceStep(path, "status", git.status(path)).then((s) => { setStatus(s); setSummaryFrom(path, s); }, fail),
      traceStep(path, "branches", git.branches(path)).then(setBranches, fail),
      traceStep(path, `log -n${limit}`, git.log(path, limit)).then((h) => { setHistory(h); setHistMore(h.length >= limit); }, fail).finally(() => setHistLoaded(true)),
      traceStep(path, "headPushed", git.headPushed(path)).then(setHeadPushed, fail),
    ]);
    traceDone(path, "refresh", t0);
  }, [path]);
  /** Nạp lại status/nhánh/lịch sử. Đang có lượt chạy: `force` (sau một thao tác ghi) → chạy thêm MỘT lượt khi lượt
   * hiện tại xong (lượt đó có thể đã đọc trước khi thao tác ghi xong); không `force` (focus, mount) → dùng chung lượt đang chạy. */
  const refresh = useCallback((force = false): Promise<void> => {
    if (inflight.current) {
      if (force) again.current = true;
      return inflight.current;
    }
    const p = (async () => {
      do { again.current = false; await load(); } while (again.current);
    })().finally(() => { inflight.current = null; });
    inflight.current = p;
    return p;
  }, [load]);

  /** Cuộn tới cuối History → nạp TRANG kế (`--skip`), nối vào danh sách. Đang nạp thì bỏ qua lần gọi trùng. */
  const histLoading = useRef(false);
  const loadMoreHistory = useCallback(async () => {
    if (histLoading.current) return;
    histLoading.current = true;
    const skip = histLimit.current;
    try {
      const page = await traceStep(path, `log --skip=${skip}`, git.log(path, HISTORY_PAGE, skip));
      histLimit.current = skip + HISTORY_PAGE;
      setHistory((prev) => {
        // Có commit mới chen vào giữa hai lần nạp → trang sau lặp vài commit; bỏ trùng theo hash.
        const seen = new Set(prev.map((c) => c.hash));
        return [...prev, ...page.filter((c) => !seen.has(c.hash))];
      });
      setHistMore(page.length >= HISTORY_PAGE);
    } catch (e) {
      setError(errText(e));
    } finally {
      histLoading.current = false;
    }
  }, [path]);

  useEffect(() => {
    void refresh();
    // Quay lại app (vd. vừa sửa code trong VS Code) → đọc lại status.
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh]);

  // Khi danh sách file thay đổi, dọn các path đã biến mất khỏi tập "bỏ tick".
  useEffect(() => {
    const paths = new Set((status?.files ?? []).map((f) => f.path));
    setUnchecked((prev) => {
      let changed = false;
      const next = new Set<string>();
      for (const p of prev) (paths.has(p) ? next.add(p) : (changed = true));
      return changed ? next : prev;
    });
  }, [status]);

  // Nạp diff cho mục đang chọn; file biến mất khỏi danh sách thì bỏ chọn.
  // Chỉ xoá diff (hiện Loading) khi đổi mục chọn — làm mới status (focus cửa sổ) thì giữ diff cũ tới khi có bản mới,
  // tránh dựng lại toàn bộ khung diff lớn mỗi lần quay lại app.
  const prevSel = useRef<Selected>(null);
  useEffect(() => {
    if (prevSel.current !== selected) { prevSel.current = selected; setDiff(""); }
    if (!selected) return;
    let alive = true;
    const p =
      selected.type === "commit"
        ? traceStep(path, `show ${selected.commit.short}`, git.show(path, selected.commit.hash))
        : traceStep(path, `diff ${selected.file.path}`, git.fileDiff(path, selected.file.path, selected.file.kind === "untracked"));
    p.then((d) => alive && setDiff(d || tr("git.noTextualDifference"))).catch((e) => alive && setDiff(`⚠ ${errText(e)}`));
    return () => { alive = false; };
  }, [selected, path, status]);

  /** Bọc một thao tác: hiện trạng thái bận, ghi log, báo lỗi tại chỗ, xong thì làm mới. */
  const run = async (label: string, fn: () => Promise<unknown>) => {
    setBusy(label);
    setError("");
    try {
      const out = await fn();
      log(`[${repoName(path)}] ${label}${typeof out === "string" && out ? `\n${out}` : " ✓"}`);
    } catch (e) {
      setError(errText(e));
      log(`[${repoName(path)}] ${label} ✗ ${errText(e)}`);
    } finally {
      setBusy(null);
      setProgress("");
      await refresh(true);
    }
  };

  const remote = (op: RemoteOp, label: string) =>
    run(label, async () => {
      const job = `j${++jobSeq}`;
      const un = await listen<{ job: string; line: string; done: boolean }>("git-progress", (ev) => {
        if (ev.payload.job === job) setProgress(ev.payload.line);
      });
      try {
        return await git.remote(path, op, job);
      } finally {
        un();
      }
    });

  const files = status?.files ?? [];
  const conflicts = files.filter((f) => f.kind === "conflict");
  /** Kiểu GitHub Desktop: một danh sách, tick file nào thì file đó vào commit (mặc định tick hết). */
  const committable = files.filter((f) => f.kind !== "conflict");
  const checkedFiles = committable.filter((f) => !unchecked.has(f.path));
  const checkState: "all" | "none" | "some" =
    committable.length === 0 || checkedFiles.length === committable.length
      ? "all"
      : checkedFiles.length === 0
        ? "none"
        : "some";
  // Chỉ đúng 1 file thay đổi: gợi ý "Update <tên file>" làm PLACEHOLDER (như GitHub Desktop) — ô vẫn trống,
  // nếu không gõ gì thì commit dùng luôn gợi ý này.
  const soloName = committable.length === 1 ? committable[0].path.split("/").pop()! : null;
  const suggestedMsg = soloName ? `Update ${soloName}` : "";
  /** Đủ điều kiện commit trừ message (CommitBox xét thêm message). */
  const commitReady = !busy && checkedFiles.length > 0 && conflicts.length === 0;

  const toggleCheck = (f: FileChange) =>
    setUnchecked((prev) => {
      const next = new Set(prev);
      next.has(f.path) ? next.delete(f.path) : next.add(f.path);
      return next;
    });
  /** Tick/bỏ tick tất cả: đang tick hết thì bỏ hết, ngược lại tick hết. */
  const toggleCheckAll = () =>
    setUnchecked(checkState === "all" ? new Set(committable.map((f) => f.path)) : new Set());
  /** Hành động của dòng file — ref ổn định để `FileRow` (memo) chỉ vẽ lại dòng có dữ liệu đổi. */
  /** ↑/↓/Home/End/PageUp/PageDown trong danh sách file (đã ảo hoá → dòng ngoài vùng nhìn không có trong DOM, phải
   *  đi theo chỉ số trên danh sách gộp Conflicts + Changes rồi cuộn tới / focus lại dòng). */
  const fileKeyNav = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if ((e.target as HTMLElement).closest("input, textarea, button")) return;
    const box = e.currentTarget;
    const all: { f: FileChange; group: string; i: number }[] = [
      ...conflicts.map((f, i) => ({ f, group: "conflicts", i })),
      ...committable.map((f, i) => ({ f, group: "changes", i })),
    ];
    if (!all.length) return;
    const rowH = box.querySelector<HTMLElement>(".file-row")?.offsetHeight || 24;
    const page = Math.max(1, Math.floor(box.clientHeight / rowH) - 1);
    const curPath = selected?.type === "file" ? selected.file.path : null;
    const cur = curPath ? all.findIndex((x) => x.f.path === curPath) : -1;
    const step: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page };
    let n: number;
    if (e.key === "Home") n = 0;
    else if (e.key === "End") n = all.length - 1;
    else if (e.key in step) n = cur < 0 ? (step[e.key] > 0 ? 0 : all.length - 1) : cur + step[e.key];
    else return;
    e.preventDefault();
    n = Math.max(0, Math.min(all.length - 1, n));
    if (n === cur) return;
    const it = all[n];
    const body = box.querySelector<HTMLElement>(`[data-group="${it.group}"] .file-group-body`);
    if (n === 0) box.scrollTop = 0; // về đầu: thấy cả banner merge + tiêu đề nhóm
    else if (body) {
      const top = body.offsetTop + it.i * rowH;
      if (top < box.scrollTop) box.scrollTop = top;
      else if (top + rowH > box.scrollTop + box.clientHeight) box.scrollTop = top + rowH - box.clientHeight;
    }
    fileApi.current.select(it.f, false);
    // Dòng đích có thể chưa được vẽ (nhảy xa: scroll → đọc vùng nhìn ở khung sau → vẽ lại) → thử focus vài khung hình.
    let tries = 0;
    const focus = () => {
      const row = box.querySelector<HTMLElement>(`[data-group="${it.group}"] .file-row[data-i="${it.i}"]`);
      if (row) row.focus({ preventScroll: true });
      else if (++tries < 15) requestAnimationFrame(focus);
    };
    requestAnimationFrame(focus);
  };
  const fileApi = useRef<FileRowApi>(null!);
  fileApi.current = {
    select: (f, staged) => setSelected({ type: "file", file: f, staged }),
    menu: (f, staged, e) => setMenu({ file: f, staged, x: e.clientX, y: e.clientY }),
    toggle: toggleCheck,
    action: (f, kind) => (kind === "resolve" ? void run(`stage ${f.path}`, () => git.stage(path, [f.path])) : askDiscard([f])),
  };
  /** Chỉ có ý nghĩa khi commit gần nhất chưa push; đã push thì ẩn nút luôn. */
  const showUndo = history.length > 0 && !headPushed;
  const canUndo = !busy && showUndo;

  const commit = (msg: string) =>
    commitReady &&
    run("commit", async () => {
      // Đưa index về đúng tập file đã tick: stage file tick, unstage file bỏ tick, rồi commit.
      const toStage = checkedFiles.map((f) => f.path);
      const toUnstage = committable.filter((f) => unchecked.has(f.path)).map((f) => f.path);
      if (toUnstage.length) await git.unstage(path, toUnstage);
      if (toStage.length) await git.stage(path, toStage);
      const out = await git.commit(path, msg);
      setMessage("");
      return out;
    });
  boxApi.current.commit = (msg) => void commit(msg);
  /** Xác nhận dùng chung (confirmDialog) thay cho các khung đỏ inline trước đây. */
  const askDiscard = (list: FileChange[]) =>
    void confirmDialog({ message: tr("git.discardChangesInFilesNewFiles", { confirmDiscardLength: list.length }), confirmLabel: tr("git.discardChanges2") })
      .then((ok) => ok && doDiscard(list));
  const askDiscardAll = () =>
    void confirmDialog({ message: tr("git.discardAllUncommittedChangesEveryModified"), confirmLabel: tr("git.discardAll") }).then((ok) => ok && doDiscardAll());
  const askUndo = (c: Commit) =>
    void confirmDialog({ message: `${tr("git.undoCommit3")} ${c.short} “${c.subject}”? ${tr("git.theCommitLeavesTheBranchIts")}`, confirmLabel: tr("git.undoCommit2"), danger: false })
      .then((ok) => ok && undoCommit(c));
  boxApi.current.undo = () => { if (history[0]) askUndo(history[0]); };

  const doDiscardAll = () => {
    void run(tr("git.discardAllChanges"), async () => {
      await git.discardAll(path);
      setSelected(null);
      return tr("git.revertedEveryFileToHeadAnd");
    });
  };

  /** Bỏ commit cuối (chỉ khi chưa push): thay đổi về Staged, message cũ điền lại để sửa. */
  const undoCommit = (c: Commit) => {
    void run(tr("git.undoCommit"), async () => {
      const msg = await git.undoCommit(path);
      setMessage(msg);
      setSelected(null);
      return tr("git.undidCommitChangesAreStillStaged", { short: c.short });
    });
  };

  const doDiscard = (list: FileChange[]) => {
    void run(tr("git.discardChangesInFileS", { listLength: list.length }), () =>
      git.discard(path, list.filter((f) => f.kind !== "untracked").map((f) => f.path), list.filter((f) => f.kind === "untracked").map((f) => f.path)),
    );
  };

  const switchTo = (name: string) => {
    const b = branches.find((x) => x.name === name);
    if (!b || b.current) return;
    if (!b.remote) return void doSwitch({ branch: name, create: false, track: false, label: tr("git.switchTo", { name }) });
    // Nhánh remote: đã có nhánh local cùng tên thì chuyển sang đó, chưa có thì tạo nhánh theo dõi.
    const local = name.slice(name.indexOf("/") + 1);
    if (branches.some((x) => !x.remote && x.name === local))
      return void doSwitch({ branch: local, create: false, track: false, label: tr("git.switchTo2", { local }) });
    void doSwitch({ branch: name, create: false, track: true, label: `checkout ${name}` });
  };

  /** Chuyển nhánh; nếu git từ chối vì còn thay đổi chưa commit thì mở hộp hỏi mang theo (không báo lỗi đỏ). */
  const doSwitch = async (t: SwitchTarget) => {
    setBusy(t.label);
    setError("");
    try {
      await git.switchBranch(path, t.branch, t.create, t.track);
      log(`[${repoName(path)}] ${t.label} ✓`);
    } catch (e) {
      if (errText(e).startsWith("__DIRTY__")) {
        setSwitchDirty(t); // còn thay đổi chưa commit → hỏi mang theo / huỷ
      } else {
        setError(errText(e));
        log(`[${repoName(path)}] ${t.label} ✗ ${errText(e)}`);
      }
    } finally {
      setBusy(null);
      await refresh(true);
    }
  };

  /** Chuyển nhánh kèm mang theo thay đổi chưa commit (stash → switch → pop phía Rust). */
  const doSwitchBring = (t: SwitchTarget) => {
    setSwitchDirty(null);
    void run(`${t.label} ${tr("git.bringChangesAlong")}`, () => git.switchBringChanges(path, t.branch, t.create, t.track));
  };

  const selectCommit = useCallback((c: Commit) => setSelected({ type: "commit", commit: c }), []);
  const onCommitMenu = useCallback((c: Commit, e: React.MouseEvent) => {
    e.preventDefault();
    setCommitMenu({ c, x: e.clientX, y: e.clientY });
  }, []);

  /** Mở hộp sửa message: điền sẵn message hiện tại của commit. */
  const openReword = async (c: Commit) => {
    try {
      setCommitAction({ kind: "reword", c, draft: await git.commitMessage(path, c.hash) });
    } catch (e) {
      setError(errText(e));
    }
  };
  const doReword = (c: Commit, msg: string) => {
    setCommitAction(null);
    void run(tr("git.editMessage", { short: c.short }), async () => { await git.rewordHead(path, msg); return tr("git.updatedCommitMessage", { short: c.short }); });
  };
  const doBranchAt = (c: Commit, name: string) => {
    setCommitAction(null);
    void run(tr("git.createBranchFrom", { p: name.trim(), short: c.short }), () => git.branchAt(path, name, c.hash));
  };
  const doRevert = (c: Commit) => {
    setCommitAction(null);
    void run(`revert ${c.short}`, () => git.revert(path, c.hash));
  };
  const doReset = (c: Commit, hard: boolean) => {
    setCommitAction(null);
    void run(`reset ${hard ? "--hard" : "--soft"} ${tr("git.to")} ${c.short}`, async () => {
      await git.resetTo(path, c.hash, hard);
      setSelected(null);
      return hard ? tr("git.resetAndClearedAllChangesBack") : tr("git.resetChangesFromLaterCommitsAre");
    });
  };
  const doCheckout = (c: Commit) => {
    setCommitAction(null);
    void run(`checkout ${c.short}`, async () => { await git.checkoutCommit(path, c.hash); setSelected(null); });
  };

  /** Các mục của menu chuột phải trên một commit. */
  const commitMenuItems = (c: Commit): CtxItem[] => {
    const copy = (t: string) => void copyText(t);
    const isHead = history[0]?.hash === c.hash;
    return [
      // Sửa message = amend, chỉ áp dụng cho commit mới nhất và chưa push.
      ...(isHead && !headPushed ? [{ id: "reword", icon: <Pencil />, label: tr("git.editThisCommitMessage"), action: () => void openReword(c) }] : []),
      { id: "branch", icon: <GitBranchPlus />, label: tr("git.createBranchFromThisCommit"), action: () => setCommitAction({ kind: "branch", c, name: "" }) },
      { id: "revert", icon: <RotateCcw />, label: tr("git.revertThisCommit"), action: () => setCommitAction({ kind: "revert", c }) },
      { id: "reset", icon: <History />, label: tr("git.resetBranchToThisCommit"), danger: true, action: () => setCommitAction({ kind: "reset", c }) },
      { id: "checkout", icon: <GitCommitHorizontal />, label: tr("git.checkoutThisCommitDetached"), action: () => setCommitAction({ kind: "checkout", c }) },
      { id: "s1", sep: true },
      { id: "copySha", icon: <Copy />, label: tr("git.copyFullSha"), action: () => copy(c.hash) },
      { id: "copySubject", icon: <Copy />, label: tr("git.copySubject"), action: () => copy(c.subject) },
      { id: "openRemote", icon: <ExternalLink />, label: tr("git.openOnRemoteBrowser"), action: () => void git.openCommitRemote(path, c.hash).catch((e) => setError(errText(e))) },
    ];
  };

  /** Bỏ qua file: chưa track thì chỉ thêm .gitignore, đã track thì hỏi trước khi bỏ theo dõi. */
  const applyIgnore = (f: FileChange, scope: IgnoreScope) => {
    const pattern = ignorePattern(f.path, scope);
    if (!pattern) return setError(tr("git.couldnTBuildAnIgnorePattern"));
    if (f.kind === "untracked") return doIgnore(f, scope, false);
    void confirmDialog({
      message: `${f.path} ${tr("git.isTrackedByGitIgnoringWith")} ${pattern} ${tr("git.addsToGitignoreAnd")} ${tr("git.untracks")} ${tr("git.thisFileFileStaysOnDisk")}`,
      confirmLabel: tr("git.ignoreUntrack"),
    }).then((ok) => ok && doIgnore(f, scope, true));
  };
  const doIgnore = (f: FileChange, scope: IgnoreScope, untrack: boolean) => {
    void run(tr("git.ignore", { path: f.path }), async () => {
      const p = await git.ignore(path, f.path, scope, untrack);
      return tr(untrack ? "git.addedToGitignoreUntracked" : "git.addedToGitignore", { p });
    });
  };

  /** Các mục của menu chuột phải trên một file. */
  const fileMenu = (m: { file: FileChange; staged: boolean }): CtxItem[] => {
    const f = m.file;
    const ext = f.path.includes(".") ? f.path.split(".").pop()! : "";
    const copy = (text: string) => void copyText(text);
    return [
      m.staged
        ? { id: "unstage", icon: <Minus />, label: "Unstage", action: () => void run(`unstage ${f.path}`, () => git.unstage(path, [f.path])) }
        : {
            id: "stage",
            icon: <Plus />,
            label: f.kind === "conflict" ? tr("git.markResolved") : "Stage",
            action: () => void run(`stage ${f.path}`, () => git.stage(path, [f.path])),
          },
      ...(f.kind === "conflict"
        ? [
            { id: "ours", icon: <ArrowUpFromLine />, label: tr("git.useOurs"), action: () => void run(`resolve --ours ${f.path}`, () => git.resolveSide(path, [f.path], "ours")) },
            { id: "theirs", icon: <ArrowDownToLine />, label: tr("git.useTheirs"), action: () => void run(`resolve --theirs ${f.path}`, () => git.resolveSide(path, [f.path], "theirs")) },
          ]
        : []),
      ...(m.staged
        ? []
        : [{ id: "discard", icon: <Undo2 />, label: tr("git.discardChanges"), danger: true, action: () => askDiscard([f]) }]),
      { id: "s1", sep: true },
      { id: "copyRel", icon: <Copy />, label: tr("git.copyRelativePath"), action: () => copy(f.path) },
      { id: "copyAbs", icon: <Copy />, label: tr("git.copyFullPath"), action: () => copy(`${path}/${f.path}`) },
      { id: "reveal", icon: <FolderOpen />, label: tr("git.revealInExplorer"), action: () => void git.reveal(path, f.path).catch((e) => setError(errText(e))) },
      { id: "s2", sep: true },
      { id: "igFile", icon: <EyeOff />, label: tr("git.ignoreThisFileGitignore"), action: () => applyIgnore(f, "file") },
      { id: "igParent", icon: <EyeOff />, label: tr("git.ignoreParentFolder"), disabled: !f.path.includes("/"), action: () => applyIgnore(f, "parent") },
      { id: "igExt", icon: <EyeOff />, label: ext ? tr("git.ignoreAllExtFiles", { ext }) : tr("git.ignoreAllSameExtFiles"), disabled: !ext, action: () => applyIgnore(f, "ext") },
    ];
  };

  // Lọc + sắp nhánh chỉ khi danh sách nhánh đổi (không phải mỗi lần RepoView vẽ lại).
  const { localBranches, remoteBranches, branchItems } = useMemo(() => {
    const byRecent = (a: Branch, b: Branch) => b.time - a.time;
    const localBranches = branches.filter((b) => !b.remote).sort(byRecent);
    const remoteBranches = branches.filter((b) => b.remote).sort(byRecent);
    const branchItems = [
      ...localBranches.map((b) => ({
        id: b.name,
        label: b.name,
        group: "Local",
        icon: <GitBranch />,
        hint: b.time ? ago(b.time) : undefined,
        selected: b.current,
      })),
      ...remoteBranches.map((b) => ({ id: b.name, label: b.name, group: "Remote", icon: <Cloud />, hint: b.time ? ago(b.time) : undefined })),
      { id: "\u0000new", label: "New branch…", group: "Other", icon: <Plus /> },
    ];
    return { localBranches, remoteBranches, branchItems };
  }, [branches, tr]); // tr đổi theo ngôn ngữ → chữ "x phút trước" cập nhật khi chuyển EN/VI
  const pushOp: RemoteOp = status?.upstream ? "push" : "push-upstream";

  const doMerge = (b: string) => {
    setMergeOpen(false);
    void run(`merge ${b}`, () => git.merge(path, b));
  };

  const doRenameBranch = (b: Branch, name: string) => {
    setBranchAction(null);
    void run(tr("git.renameBranch", { name: b.name, name2: name }), () => git.renameBranch(path, b.name, name));
  };
  const doDeleteBranch = (b: Branch, force: boolean) => {
    setBranchAction(null);
    void run(tr("git.deleteBranch", { name: b.name }), async () => {
      try {
        return await git.deleteBranch(path, b.name, b.remote, force);
      } catch (e) {
        // Nhánh local chưa merge: Rust gắn tiền tố __UNMERGED__ → mở lại hộp với tuỳ chọn xoá ép.
        if (errText(e).startsWith("__UNMERGED__")) {
          setBranchAction({ kind: "delete", b, force: true });
          throw new Error(tr("git.branchIsnTMergedAnywhereIts", { name: b.name }));
        }
        throw e;
      }
    });
  };

  /** Menu chuột phải trên một nhánh trong dropdown (giống GitHub Desktop). */
  const branchMenuItems = (b: Branch): CtxItem[] => [
    { id: "switch", icon: <GitBranch />, label: tr("git.switchToThisBranch"), disabled: b.current, action: () => switchTo(b.name) },
    { id: "merge", icon: <GitMerge />, label: tr("git.mergeIntoCurrentBranch", { name: b.name }), disabled: b.current, action: () => doMerge(b.name) },
    { id: "s1", sep: true },
    ...(b.remote
      ? []
      : [{ id: "rename", icon: <Pencil />, label: tr("git.renameBranch2"), action: () => setBranchAction({ kind: "rename", b, name: b.name }) }]),
    {
      id: "delete",
      icon: <Trash2 />,
      label: b.remote ? tr("git.deleteRemoteBranch") : tr("git.deleteBranch2"),
      danger: true,
      disabled: b.current,
      action: () => setBranchAction({ kind: "delete", b, force: false }),
    },
    { id: "s2", sep: true },
    { id: "copy", icon: <Copy />, label: tr("git.copyBranchName"), action: () => void copyText(b.name) },
  ];

  return (
    <div className="view">
      <div className="toolbar">
        <RepoSwitcher currentPath={path} />
        <button className="icon-btn" title={tr("git.repoSettings")} onClick={() => openRepoSettings(path)}><Settings /></button>
        <span className="tb-sep" />
        {newBranch === null ? (
          <Picker
            title={tr("git.switchBranch")}
            disabled={!!busy}
            filterPlaceholder={tr("git.filterBranches")}
            label={<><span className="branch-glyph"><GitBranch /></span> {status?.branch ?? `(detached ${status?.head ?? ""})`}</>}
            items={branchItems}
            onPick={(id) => (id === "\u0000new" ? setNewBranch("") : switchTo(id))}
            onItemContextMenu={(id, e, close) => {
              const b = branches.find((x) => x.name === id);
              if (b) {
                closeBranchPicker.current = close;
                setBranchMenu({ b, x: e.clientX, y: e.clientY });
              }
            }}
          />
        ) : (
          <>
            <input
              autoFocus
              placeholder={tr("git.newBranchNameFromCurrentHead")}
              value={newBranch}
              onChange={(e) => setNewBranch(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setNewBranch(null);
                if (e.key === "Enter" && newBranch.trim()) {
                  const n = newBranch.trim();
                  setNewBranch(null);
                  void run(`${tr("git.createBranch")} ${n}`, () => git.switchBranch(path, n, true));
                }
              }}
            />
            <button onClick={() => setNewBranch(null)}><X />{tr("git.cancel")}</button>
          </>
        )}
        <button
          disabled={!!busy || branches.filter((b) => !b.current).length === 0}
          onClick={() => setMergeOpen(true)}
          title={tr("git.mergeAnotherBranchIntoTheCurrent")}
        >
          <GitMerge /> Merge
        </button>
        <span className="muted small ellipsis" title={path}>
          {status?.upstream ? `→ ${status.upstream}` : status ? tr("git.noUpstream") : ""}
        </span>
        <span className="grow" />
        {busy && <BusyLabel busy={busy} progress={progress} />}
        <button className="icon-btn" disabled={!!busy} onClick={() => void refresh(true)} title={tr("git.reloadStatus")}><RefreshCw /></button>
        {/* Nhóm remote tách riêng khỏi các nút khác để không bấm nhầm; mỗi nút chỉ bật khi có việc để làm. */}
        <div className="remote-actions">
          <button
            disabled={!!busy}
            onClick={() => remote("fetch", "fetch")}
            title={tr("git.fetchDownloadNewCommitsFromRemote")}
          >
            <CloudDownload /> Fetch
          </button>
          <button
            disabled={!!busy || !status?.behind}
            onClick={() => remote("pull", "pull")}
            title={status?.behind ? tr("git.pullFetchCommitsFromRemoteInto", { behind: status.behind }) : tr("git.noCommitsOnRemoteToPull")}
          >
            <ArrowDownToLine /> Pull{status?.behind ? ` ${status.behind}` : ""}
          </button>
          <button
            disabled={!!busy || (!!status?.upstream && !status.ahead)}
            onClick={() => remote(pushOp, pushOp === "push" ? "push" : "publish")}
            title={
              !status?.upstream
                ? tr("git.publishThisBranchIsnTOn")
                : status.ahead
                  ? tr("git.pushPushCommitsTo", { ahead: status.ahead, upstream: status.upstream })
                  : tr("git.noCommitsToPush")
            }
          >
            <ArrowUpFromLine /> {status?.upstream ? `Push${status.ahead ? ` ${status.ahead}` : ""}` : "Publish"}
          </button>
        </div>
        <button disabled={!!busy || !files.length} onClick={() => run("stash", () => git.stash(path, false))} title={tr("git.stashShelveAllChangesInclNew")}><Archive />Stash</button>
        <button disabled={!!busy || !status?.stashCount} onClick={() => run("stash pop", () => git.stash(path, true))} title={status?.stashCount ? tr("git.popRestoreStashedChanges") : tr("git.noStashToPop")}><ArchiveRestore />Pop{status?.stashCount ? ` (${status.stashCount})` : ""}</button>
      </div>

      {error && <div className="error-box pre"><TriangleAlert /> {error}</div>}
      {commitAction && (
        <div className="inline-panel commit-action">
          {commitAction.kind === "reword" && (
            <>
              <div>{tr("git.editMessageOfCommit")} <b>{commitAction.c.short}</b> {tr("git.amendOnlyForTheLatestUnpushed")}</div>
              <textarea
                autoFocus
                value={commitAction.draft}
                onChange={(e) => setCommitAction({ ...commitAction, draft: e.target.value })}
              />
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setCommitAction(null)}><X />{tr("git.cancel")}</button>
                <button className="primary" disabled={!commitAction.draft.trim()} onClick={() => doReword(commitAction.c, commitAction.draft)}><Save />{tr("git.saveMessage")}</button>
              </div>
            </>
          )}
          {commitAction.kind === "branch" && (
            <>
              <div>{tr("git.createANewBranchFromCommit")} <b>{commitAction.c.short}</b> “{commitAction.c.subject}” {tr("git.andSwitchToIt")}</div>
              <input
                autoFocus
                placeholder={tr("git.newBranchName")}
                value={commitAction.name}
                onChange={(e) => setCommitAction({ ...commitAction, name: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === "Escape") setCommitAction(null);
                  if (e.key === "Enter" && commitAction.name.trim()) doBranchAt(commitAction.c, commitAction.name);
                }}
              />
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setCommitAction(null)}><X />{tr("git.cancel")}</button>
                <button className="primary" disabled={!commitAction.name.trim()} onClick={() => doBranchAt(commitAction.c, commitAction.name)}><GitBranch />{tr("git.createSwitchBranch")}</button>
              </div>
            </>
          )}
          {commitAction.kind === "revert" && (
            <>
              <div>{tr("git.revertCommit")} <b>{commitAction.c.short}</b> “{commitAction.c.subject}”? {tr("git.createsANewCommitThatUndoes")}</div>
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setCommitAction(null)}><X />{tr("git.cancel")}</button>
                <button className="primary" onClick={() => doRevert(commitAction.c)}><RotateCcw />Revert</button>
              </div>
            </>
          )}
          {commitAction.kind === "checkout" && (
            <>
              <div>{tr("git.checkoutCommit")} <b>{commitAction.c.short}</b> {tr("git.in")} <b>detached HEAD</b> {tr("git.notOnAnyBranchViewOnly")}</div>
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setCommitAction(null)}><X />{tr("git.cancel")}</button>
                <button className="primary" onClick={() => doCheckout(commitAction.c)}><GitBranch />Checkout</button>
              </div>
            </>
          )}
          {commitAction.kind === "reset" && (
            <>
              <div>
                {tr("git.resetBranch")} <b>{status?.branch ?? ""}</b> {tr("git.toCommit")} <b>{commitAction.c.short}</b> “{commitAction.c.subject}”.
                {tr("git.allCommitsAfterItAreRemoved")}
              </div>
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setCommitAction(null)}><X />{tr("git.cancel")}</button>
                <button className="primary" title={tr("git.keepAllChangesInStagedTo")} onClick={() => doReset(commitAction.c, false)}><History />{tr("git.keepChangesSoft")}</button>
                <button className="danger" title={tr("git.wipeAllChangesResetWorkingTree")} onClick={() => doReset(commitAction.c, true)}><History />{tr("git.wipeAllHard")}</button>
              </div>
            </>
          )}
        </div>
      )}

      <div className="split">
        <div className="pane narrow changes" style={{ width: changesW, flex: "0 0 auto" }}>
          <FileScrollBox onKeyDown={fileKeyNav}>
            {status?.merging && (
              <div className={`merge-banner${conflicts.length ? " bad" : ""}`}>
                <GitMerge />
                <span className="grow">{conflicts.length ? tr("git.mergingConflicts", { n: conflicts.length }) : tr("git.mergingResolved")}</span>
                <button disabled={!!busy} onClick={() => void (async () => {
                  if (!(await confirmDialog({ message: tr("git.abortMergeConfirm"), confirmLabel: tr("git.abortMerge") }))) return;
                  void run("merge --abort", () => git.mergeAbort(path));
                })()}><X /> {tr("git.abortMerge")}</button>
              </div>
            )}
            {conflicts.length > 0 && (
              <FileGroup group="conflicts" title={`Conflicts (${conflicts.length})`} files={conflicts} selected={selected} staged={false}
                action="resolve" api={fileApi}
              />
            )}
            {committable.length > 0 && (
              <FileGroup
                group="changes"
                title={`Changes (${checkedFiles.length}/${committable.length})`}
                files={committable}
                selected={selected}
                staged={false}
                headerLead={
                  <input
                    type="checkbox"
                    className="file-check"
                    title={tr("git.selectDeselectAll")}
                    aria-label={tr("git.selectDeselectAll")}
                    checked={checkState === "all"}
                    ref={(el) => { if (el) el.indeterminate = checkState === "some"; }}
                    onChange={toggleCheckAll}
                  />
                }
                headerAction={
                  <>
                    <button className="icon-btn danger" title={tr("git.discardAllChangesResetToHead")} onClick={askDiscardAll}><Undo2 /></button>
                    <button className="icon-btn" title={tr("git.stashAllChanges")} onClick={() => run(tr("git.stashAll"), () => git.stash(path, false))}><Archive /></button>
                  </>
                }
                unchecked={unchecked}
                action="discard"
                api={fileApi}
              />
            )}
            {status && !files.length && <div className="muted small pad">{tr("git.noChanges")}</div>}
          </FileScrollBox>
          <CommitBox
            api={boxApi}
            suggestedMsg={suggestedMsg}
            branch={status?.branch ?? null}
            ready={commitReady}
            checkedCount={checkedFiles.length}
            showUndo={showUndo}
            canUndo={canUndo}
            undoShort={history[0]?.short}
          />
        </div>
        <Splitter axis="x" live="prev" min={200} max={600} onResize={(d) => setChangesW((w) => w + d)} onReset={() => setChangesW(280)} />
        <div className="pane">
          {selected?.type !== "commit" && (
            <div className="pane-title ellipsis">
              {selected?.type === "file" ? <>{selected.file.orig ? `${selected.file.orig} → ` : ""}{selected.file.path}</> : "Diff"}
            </div>
          )}
          {!selected ? <div className="empty">{tr("git.pickAFileOrCommitTo")}</div>
            : !diff ? <Loading />
            : selected.type === "commit" ? <CommitView text={diff} commit={selected.commit} onCopy={copyHash} />
            : <FileDiff text={diff} />}
        </div>
      </div>

      <Splitter axis="y" live="next" min={80} max={560} onResize={(d) => setHistoryH((h) => h - d)} onReset={() => setHistoryH(200)} />
      <div className="pane history" style={{ height: historyH, flex: "0 0 auto" }}>
        <div className="pane-title">History{histLoaded ? ` (${history.length}${histMore ? "+" : ""})` : ""}</div>
        <HistoryList
          history={history}
          loaded={histLoaded}
          selectedHash={selected?.type === "commit" ? selected.commit.hash : null}
          onSelect={selectCommit}
          onMenu={onCommitMenu}
          onMore={histMore ? loadMoreHistory : undefined}
        />
      </div>

      {menu && <ContextMenu x={menu.x} y={menu.y} items={fileMenu(menu)} onClose={() => setMenu(null)} />}
      {commitMenu && <ContextMenu x={commitMenu.x} y={commitMenu.y} items={commitMenuItems(commitMenu.c)} onClose={() => setCommitMenu(null)} />}
      {branchMenu && (
        <ContextMenu
          x={branchMenu.x}
          y={branchMenu.y}
          items={branchMenuItems(branchMenu.b)}
          onClose={() => { setBranchMenu(null); closeBranchPicker.current?.(); closeBranchPicker.current = null; }}
        />
      )}
      {branchAction && (
        <Modal
          title={branchAction.kind === "rename" ? tr("git.renameBranch3") : tr("git.deleteBranch3", { name: branchAction.b.name })}
          width={460}
          onClose={() => setBranchAction(null)}
        >
          {branchAction.kind === "rename" ? (
            <div className="form account-form">
              <div className="muted small">{rich(tr("git.renameLocalBranchRich"), { name: <b>{branchAction.b.name}</b> })}</div>
              <input
                autoFocus
                value={branchAction.name}
                onChange={(e) => setBranchAction({ ...branchAction, name: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === "Escape") setBranchAction(null);
                  if (e.key === "Enter" && branchAction.name.trim() && branchAction.name.trim() !== branchAction.b.name)
                    doRenameBranch(branchAction.b, branchAction.name.trim());
                }}
              />
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setBranchAction(null)}><X />{tr("git.cancel")}</button>
                <button
                  className="primary"
                  disabled={!branchAction.name.trim() || branchAction.name.trim() === branchAction.b.name}
                  onClick={() => doRenameBranch(branchAction.b, branchAction.name.trim())}
                >
                  <Pencil />{tr("git.rename")}
                </button>
              </div>
            </div>
          ) : (
            <div className="form account-form">
              <div className="muted small">
                {branchAction.b.remote ? (
                  rich(tr("git.deleteRemoteBranchRich"), { name: <b>{branchAction.b.name}</b>, remote: <b>remote</b> })
                ) : branchAction.force ? (
                  rich(tr("git.branchNotMergedRich"), { name: <b>{branchAction.b.name}</b>, notMerged: <b>{tr("git.notMerged")}</b> })
                ) : (
                  rich(tr("git.deleteLocalBranchRich"), { name: <b>{branchAction.b.name}</b> })
                )}
              </div>
              <div className="toolbar">
                <span className="grow" />
                <button onClick={() => setBranchAction(null)}><X />{tr("git.cancel")}</button>
                <button
                  className="primary danger"
                  onClick={() => doDeleteBranch(branchAction.b, branchAction.force || branchAction.b.remote)}
                >
                  <Trash2 />{branchAction.force ? tr("git.forceDelete") : tr("git.delete")}
                </button>
              </div>
            </div>
          )}
        </Modal>
      )}
      {switchDirty && (
        <Modal title={tr("git.uncommittedChanges")} width={480} onClose={() => setSwitchDirty(null)}>
          <div className="form account-form">
            <div className="muted small">
              {rich(tr("git.switchDirtyRich"), { cur: <b>{status?.branch}</b>, target: <b>{switchDirty.branch}</b>, bring: <b>{tr("git.bringTheseChangesAlong")}</b> })}
            </div>
            <div className="toolbar">
              <span className="grow" />
              <button onClick={() => setSwitchDirty(null)}><X />{tr("git.cancel")}</button>
              <button className="primary" onClick={() => doSwitchBring(switchDirty)}><GitBranch />{tr("git.bringAlongSwitch")}</button>
            </div>
          </div>
        </Modal>
      )}
      {mergeOpen && (
        <Modal title={<><GitMerge /> {tr("git.mergeInto", { branch: status?.branch ?? tr("git.currentBranch") })}</>} width={520} onClose={() => setMergeOpen(false)}>
          <div className="form account-form">
            <div className="muted small">
              {rich(tr("git.pickMergeSourceRich"), { branch: <b>{status?.branch}</b> })}
            </div>
            <div className="merge-list">
              {[...localBranches, ...remoteBranches].filter((b) => !b.current).map((b) => (
                <button key={b.name} className="merge-row" onClick={() => doMerge(b.name)} title={b.subject}>
                  <span className="merge-ic">{b.remote ? <Cloud /> : <GitBranch />}</span>
                  <span className="merge-main">
                    <span className="merge-name ellipsis">{b.name}</span>
                    <span className="merge-sub muted small ellipsis">
                      {b.subject || "—"}{b.time ? ` · ${ago(b.time)}` : ""}
                    </span>
                  </span>
                </button>
              ))}
            </div>
          </div>
        </Modal>
      )}
    </div>
  );
}

/** Số commit nạp mỗi trang trong History. */
const HISTORY_PAGE = 200;

/** Số dòng vẽ dư phía trên/dưới vùng nhìn (cuộn nhanh không thấy khoảng trống). */
const HISTORY_OVERSCAN = 20;

/**
 * Danh sách commit **ảo hoá**: chỉ vẽ các dòng đang thấy (+ đệm) giữa hai khối đệm cao tương ứng — lịch sử vài nghìn
 * commit không còn vài nghìn phần tử trong DOM (trước đây ~60 MB/tab với repo lớn). Dòng cao đều (một hàng, cắt …),
 * chiều cao đo lúc chạy. Cuộn vô hạn: mốc cuối danh sách vào vùng nhìn (+400px) thì nạp trang kế.
 * Bàn phím tự xử lý theo CHỈ SỐ (↑/↓/Home/End/PageUp/PageDown) vì hàng ngoài vùng nhìn không có trong DOM.
 */
const HistoryList = memo(function HistoryList({
  history,
  loaded,
  selectedHash,
  onSelect,
  onMenu,
  onMore,
}: {
  history: Commit[];
  loaded: boolean;
  selectedHash: string | null;
  onSelect: (c: Commit) => void;
  onMenu: (c: Commit, e: React.MouseEvent) => void;
  /** Có thì còn commit cũ hơn → cuộn gần cuối danh sách tự nạp tiếp (infinite scroll). */
  onMore?: () => Promise<void>;
}) {
  const tr = useT();
  const box = useRef<HTMLDivElement>(null);
  const sentinel = useRef<HTMLDivElement>(null);
  const [busy, setBusy] = useState(false);
  const more = useRef(onMore);
  more.current = onMore;
  const [rowH, setRowH] = useState(26);
  // Vùng nhìn: [scrollTop, chiều cao khung] — cập nhật theo khung hình khi cuộn / đổi cỡ.
  const [view, setView] = useState({ top: 0, h: 800 });
  const raf = useRef(0);
  const readView = useCallback(() => {
    raf.current = 0;
    const el = box.current;
    if (!el || el.clientHeight === 0) return; // tab ẩn → giữ vùng cũ
    setView((v) => (v.top === el.scrollTop && v.h === el.clientHeight ? v : { top: el.scrollTop, h: el.clientHeight }));
  }, []);
  const onScroll = useCallback(() => { if (!raf.current) raf.current = requestAnimationFrame(readView); }, [readView]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(onScroll);
    ro.observe(el);
    readView();
    return () => { ro.disconnect(); if (raf.current) cancelAnimationFrame(raf.current); };
  }, [onScroll, readView]);
  // Đo chiều cao dòng thật (font / theme khác nhau) từ dòng đầu đang vẽ.
  useLayoutEffect(() => {
    const r = box.current?.querySelector<HTMLElement>(".history-row");
    const h = r?.offsetHeight;
    if (h && Math.abs(h - rowH) > 0.5) setRowH(h);
  });

  const n = history.length;
  const start = Math.max(0, Math.floor(view.top / rowH) - HISTORY_OVERSCAN);
  const end = Math.min(n, Math.ceil((view.top + view.h) / rowH) + HISTORY_OVERSCAN);

  // Mốc ở cuối danh sách: vào vùng nhìn (+400px) thì nạp trang kế. Nạp xong mà mốc vẫn thấy (khung cao, trang
  // ngắn) thì observer không bắn lại → tự kiểm tra lại sau mỗi lần nạp.
  useEffect(() => {
    const el = sentinel.current, root = box.current;
    if (!el || !root || !onMore) return;
    let alive = true;
    const visible = () => el.getBoundingClientRect().top - root.getBoundingClientRect().bottom < 400;
    const pull = async () => {
      while (alive && more.current && visible()) {
        setBusy(true);
        try { await more.current(); } finally { if (alive) setBusy(false); }
        await new Promise((r) => requestAnimationFrame(r)); // chờ danh sách mới vẽ rồi đo lại
      }
    };
    const io = new IntersectionObserver((es) => { if (es.some((e) => e.isIntersecting)) void pull(); }, { root, rootMargin: "0px 0px 400px 0px" });
    io.observe(el);
    return () => { alive = false; io.disconnect(); };
  }, [!!onMore]); // eslint-disable-line react-hooks/exhaustive-deps

  /** Chọn commit thứ `i`: cuộn cho nó vào vùng nhìn rồi focus dòng sau khi vẽ. */
  const pick = (i: number) => {
    const el = box.current;
    const c = history[i];
    if (!el || !c) return;
    const top = i * rowH;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + rowH > el.scrollTop + el.clientHeight) el.scrollTop = top + rowH - el.clientHeight;
    readView();
    onSelect(c);
    let tries = 0; // dòng đích có thể chưa vẽ ở khung đầu → thử vài khung hình
    const focus = () => {
      const row = el.querySelector<HTMLElement>(`.history-row[data-i="${i}"]`);
      if (row) row.focus({ preventScroll: true });
      else if (++tries < 15) requestAnimationFrame(focus);
    };
    requestAnimationFrame(focus);
  };
  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if ((e.target as HTMLElement).closest("input, textarea")) return;
    const page = Math.max(1, Math.floor((box.current?.clientHeight ?? 0) / rowH) - 1);
    const cur = selectedHash ? history.findIndex((c) => c.hash === selectedHash) : -1;
    const step: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page };
    let i: number;
    if (e.key === "Home") i = 0;
    else if (e.key === "End") i = n - 1;
    else if (e.key in step) i = cur < 0 ? (step[e.key] > 0 ? 0 : n - 1) : cur + step[e.key];
    else return;
    e.preventDefault();
    i = Math.max(0, Math.min(n - 1, i));
    if (i !== cur) pick(i);
  };

  const rows = [];
  for (let i = start; i < end; i++) {
    const c = history[i];
    rows.push(<HistoryRow key={c.hash} c={c} i={i} on={c.hash === selectedHash} onSelect={onSelect} onMenu={onMenu} />);
  }
  return (
    <div className="history-list" ref={box} role="listbox" onScroll={onScroll} onKeyDown={onKeyDown}>
      <div style={{ height: start * rowH }} />
      {rows}
      <div style={{ height: (n - end) * rowH }} />
      {!loaded && !n && <Loading variant="row" />}
      {loaded && !n && <div className="muted small pad">{tr("git.noCommitsYet")}</div>}
      {onMore && <div ref={sentinel} className="history-sentinel">{busy && <Loading variant="row" />}</div>}
    </div>
  );
});

/** Một dòng commit: memo → đổi commit đang chọn chỉ vẽ lại 2 dòng (cũ + mới). */
const HistoryRow = memo(function HistoryRow({ c, i, on, onSelect, onMenu }: {
  c: Commit;
  /** Chỉ số trong danh sách (để bàn phím focus lại đúng dòng sau khi ảo hoá vẽ lại). */
  i: number;
  on: boolean;
  onSelect: (c: Commit) => void;
  onMenu: (c: Commit, e: React.MouseEvent) => void;
}) {
  return (
    <div
      className={`history-row ${on ? "on" : ""}`}
      data-i={i}
      tabIndex={0}
      role="option"
      aria-selected={on}
      onClick={() => onSelect(c)}
      onKeyDown={(e) => rowKey(e, { Enter: () => onSelect(c) })}
      onContextMenu={(e) => onMenu(c, e)}
      title={c.subject}
    >
      <span className="mono muted">{c.short}</span>
      <span className="grow ellipsis">
        {c.refs &&
          c.refs.split(", ").map((r) => (
            <span key={r} className={`ref ${r.startsWith("HEAD") ? "head" : r.includes("/") ? "remote" : ""}`}>
              {r.replace("HEAD -> ", "")}
            </span>
          ))}
        {c.subject}
      </span>
      <span className="muted small ellipsis author">{c.author}</span>
      <span className="muted small time">{ago(c.time)}</span>
    </div>
  );
});

type FileAction = "resolve" | "discard";
interface FileRowApi {
  select: (f: FileChange, staged: boolean) => void;
  menu: (f: FileChange, staged: boolean, e: React.MouseEvent) => void;
  toggle: (f: FileChange) => void;
  action: (f: FileChange, kind: FileAction) => void;
}

/** Vùng đang nhìn của khung cuộn danh sách file — các nhóm file đọc để chỉ vẽ dòng đang thấy. */
const FileViewCtx = createContext<{ top: number; h: number }>({ top: 0, h: 800 });
/** Số dòng file vẽ dư phía trên/dưới vùng nhìn. */
const FILE_OVERSCAN = 20;

/**
 * Khung cuộn danh sách file: theo dõi scrollTop / chiều cao (theo khung hình) và đưa qua context → khi cuộn chỉ
 * các `FileGroup` vẽ lại (phần tử con do RepoView tạo giữ nguyên, RepoView không vẽ lại).
 */
function FileScrollBox({ onKeyDown, children }: { onKeyDown: (e: React.KeyboardEvent<HTMLDivElement>) => void; children: React.ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, h: 800 });
  const raf = useRef(0);
  const read = useCallback(() => {
    raf.current = 0;
    const el = box.current;
    if (!el || el.clientHeight === 0) return; // tab ẩn → giữ vùng cũ
    setView((v) => (v.top === el.scrollTop && v.h === el.clientHeight ? v : { top: el.scrollTop, h: el.clientHeight }));
  }, []);
  const onScroll = useCallback(() => { if (!raf.current) raf.current = requestAnimationFrame(read); }, [read]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(onScroll);
    ro.observe(el);
    read();
    return () => { ro.disconnect(); if (raf.current) cancelAnimationFrame(raf.current); };
  }, [onScroll, read]);
  return (
    <div className="file-lists" ref={box} role="listbox" onScroll={onScroll} onKeyDown={onKeyDown}>
      <FileViewCtx.Provider value={view}>{children}</FileViewCtx.Provider>
    </div>
  );
}

/**
 * Một nhóm file (Conflicts / Changes), **ảo hoá**: chỉ vẽ các dòng nằm trong vùng nhìn của khung cuộn (±20) giữa hai
 * khối đệm — repo vài nghìn file thay đổi không còn vài nghìn dòng trong DOM. Vị trí nhóm trong khung đo bằng
 * `offsetTop` (khung `position: relative`), dòng cao đều đo lúc chạy.
 */
function FileGroup(props: {
  /** Khoá nhóm (bàn phím tìm nhóm qua `data-group`). */
  group: string;
  title: string;
  files: FileChange[];
  staged: boolean;
  selected: Selected;
  /** Nút ở cuối mỗi dòng: đánh dấu đã giải conflict / bỏ thay đổi. */
  action: FileAction;
  api: { current: FileRowApi };
  headerAction?: React.ReactNode;
  /** Ô tick "chọn tất cả" hiện trước tiêu đề nhóm. */
  headerLead?: React.ReactNode;
  /** Có thì mỗi dòng có ô tick (file nằm trong tập này = bỏ tick). */
  unchecked?: Set<string>;
}) {
  const view = useContext(FileViewCtx);
  const body = useRef<HTMLDivElement>(null);
  const [off, setOff] = useState(0);
  const [rowH, setRowH] = useState(24);
  useLayoutEffect(() => {
    const el = body.current;
    if (!el) return;
    if (el.offsetTop !== off) setOff(el.offsetTop);
    const h = el.querySelector<HTMLElement>(".file-row")?.offsetHeight;
    if (h && Math.abs(h - rowH) > 0.5) setRowH(h);
  });
  const sel = props.selected;
  const selPath = sel?.type === "file" && sel.staged === props.staged ? sel.file.path : null;
  const n = props.files.length;
  const start = Math.max(0, Math.min(n, Math.floor((view.top - off) / rowH) - FILE_OVERSCAN));
  const end = Math.max(start, Math.min(n, Math.ceil((view.top + view.h - off) / rowH) + FILE_OVERSCAN));
  const rows = [];
  for (let i = start; i < end; i++) {
    const f = props.files[i];
    rows.push(
      <FileRow
        key={f.path}
        f={f}
        i={i}
        staged={props.staged}
        on={f.path === selPath}
        checked={props.unchecked ? !props.unchecked.has(f.path) : undefined}
        action={props.action}
        api={props.api}
      />,
    );
  }
  return (
    <div data-group={props.group}>
      <div className="file-group">
        {props.headerLead}
        <span className="grow">{props.title}</span>
        {props.headerAction}
      </div>
      <div className="file-group-body" ref={body}>
        <div style={{ height: start * rowH }} />
        {rows}
        <div style={{ height: (n - end) * rowH }} />
      </div>
    </div>
  );
}

/** Một dòng file: memo + props nguyên thuỷ → tick / chọn một file chỉ vẽ lại dòng đó. */
const FileRow = memo(function FileRow({ f, i, staged, on, checked, action, api }: {
  f: FileChange;
  /** Chỉ số trong nhóm (bàn phím focus lại đúng dòng sau khi ảo hoá vẽ lại). */
  i: number;
  staged: boolean;
  on: boolean;
  /** undefined = không có ô tick. */
  checked: boolean | undefined;
  action: FileAction;
  api: { current: FileRowApi };
}) {
  const tr = useT();
  const code = f.kind === "untracked" ? "U" : f.kind === "conflict" ? "!" : staged ? f.x : f.y;
  const slash = f.path.lastIndexOf("/");
  return (
    <div
      className={`file-row ${on ? "on" : ""}`}
      data-i={i}
      tabIndex={0}
      role="option"
      aria-selected={on}
      onClick={() => api.current.select(f, staged)}
      onKeyDown={(e) => rowKey(e, {
        Enter: () => api.current.select(f, staged),
        " ": checked !== undefined ? () => api.current.toggle(f) : undefined,
        Delete: action === "discard" && !staged ? () => api.current.action(f, "discard") : undefined,
      })}
      onContextMenu={(e) => { e.preventDefault(); api.current.menu(f, staged, e); }}
      title={f.path}
    >
      {checked !== undefined && (
        <input
          type="checkbox"
          className="file-check"
          checked={checked}
          onClick={(e) => e.stopPropagation()}
          onChange={() => api.current.toggle(f)}
          title={tr("git.includeThisFileInTheCommit")}
          aria-label={tr("git.includeThisFileInTheCommit")}
        />
      )}
      <span className={`st st-${code}`}>{code}</span>
      <span className="grow ellipsis">
        {f.path.slice(slash + 1)} <span className="muted small">{slash > 0 ? f.path.slice(0, slash) : ""}</span>
      </span>
      <span className="row-actions" onClick={(e) => e.stopPropagation()}>
        {action === "resolve" ? (
          <button className="icon-btn" title={tr("git.markResolvedStage")} onClick={() => api.current.action(f, "resolve")}><Check /></button>
        ) : (
          <button className="icon-btn danger" title={tr("git.discardThisFileSChanges")} onClick={() => api.current.action(f, "discard")}><Undo2 /></button>
        )}
      </span>
    </div>
  );
});

function ago(unix: number) {
  const s = Math.floor(Date.now() / 1000) - unix;
  if (s < 60) return t("git.justNow");
  if (s < 3600) return `${Math.floor(s / 60)} ${t("git.min")}`;
  if (s < 86400) return `${Math.floor(s / 3600)} ${t("git.h")}`;
  if (s < 86400 * 30) return `${Math.floor(s / 86400)} ${t("git.d")}`;
  return new Date(unix * 1000).toLocaleDateString(getLang() === "vi" ? "vi-VN" : "en-US");
}

/* ── Clone ─────────────────────────────────────── */

function CloneView({ onClose }: { onClose: () => void }) {
  const tr = useT();
  const log = useWorkbench((s) => s.log);
  const [url, setUrl] = useState("");
  const [parent, setParent] = useState("");
  const [folder, setFolder] = useState("");
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState("");
  const [error, setError] = useState("");

  // Gợi ý tên thư mục từ URL.
  const suggested = useMemo(() => {
    const s = url.trim().replace(/\/+$/, "");
    const last = s.split(/[/:]/).pop() ?? "";
    return last.replace(/\.git$/, "");
  }, [url]);

  const chooseParent = async () => {
    const dir = await openDialog({ directory: true, title: t("git.pickAFolderToHoldThe") });
    if (typeof dir === "string") setParent(dir);
  };

  const clone = async () => {
    if (!url.trim()) return setError(tr("git.enterARepoUrl"));
    if (!parent.trim()) return setError(tr("git.pickADestinationFolder"));
    setBusy(true);
    setError("");
    setProgress("");
    const job = `j${++jobSeq}`;
    const un = await listen<{ job: string; line: string }>("git-progress", (ev) => {
      if (ev.payload.job === job) setProgress(ev.payload.line);
    });
    try {
      const dest = await git.clone(url.trim(), parent.trim(), folder.trim(), job);
      const name = repoName(dest);
      useRepos.getState().add([dest]);
      void refreshAllSummaries();
      log(`[git] clone ${url.trim()} → ${dest}`);
      onClose();
      openRepo({ path: dest, name });
    } catch (e) {
      setError(errText(e));
    } finally {
      un();
      setBusy(false);
      setProgress("");
    }
  };

  return (
    <div className="form account-form">
        <label>
          URL
          <input
            className="mono"
            autoFocus
            value={url}
            placeholder="https://github.com/user/repo.git  hoặc  git@github.com:user/repo.git"
            onChange={(e) => setUrl(e.target.value)}
          />
        </label>
        <label>
          {tr("git.destinationFolder")}
          <div className="form-row">
            <input className="grow mono" value={parent} placeholder="vd. D:\projects" onChange={(e) => setParent(e.target.value)} />
            <button onClick={chooseParent}><FolderOpen />{tr("git.browse")}</button>
          </div>
        </label>
        <label>
          {tr("git.subfolderName")}
          <input className="mono" value={folder} placeholder={suggested || tr("git.autoFromUrl")} onChange={(e) => setFolder(e.target.value)} />
        </label>
        {parent && (folder || suggested) && (
          <div className="muted small mono">→ {parent}\{folder || suggested}</div>
        )}
        <div className="toolbar">
          <button className="primary" disabled={busy} onClick={() => void clone()}><Download /><Swap on={busy} a={tr("git.cloning")} b="Clone" /></button>
          {busy && <Loading variant="inline" className="small progress-text" label={progress || tr("git.cloning")} />}
        </div>
        {error && <div className="error-box pre"><TriangleAlert /> {error}</div>}
        <div className="muted small">
          {rich(tr("git.privateRepoLoginRich"), { account: <b>{tr("git.gitAccountLabel")}</b> })}
        </div>
    </div>
  );
}

/* ── Tài khoản Git ─────────────────────────────── */

function AccountView() {
  const tr = useT();
  const log = useWorkbench((s) => s.log);
  const [ident, setIdent] = useState<{ name: string; email: string; helper: string } | null>(null);
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [savedIdent, setSavedIdent] = useState("");

  const [host, setHost] = useState("github.com");
  const [username, setUsername] = useState("");
  const [token, setToken] = useState("");
  const [credMsg, setCredMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [error, setError] = useState("");
  const [account, setAccount] = useState<GitAccount | null>(null);
  const [accLoading, setAccLoading] = useState(false);

  const load = useCallback(async () => {
    try {
      const id = await git.identity();
      setIdent(id);
      setName(id.name);
      setEmail(id.email);
    } catch (e) {
      setError(errText(e));
    }
  }, []);
  useEffect(() => { void load(); }, [load]);

  /** Đọc trạng thái đăng nhập của host hiện tại (không bật popup). */
  const loadAccount = useCallback(async (h: string) => {
    if (!h.trim()) return setAccount(null);
    setAccLoading(true);
    try {
      setAccount(await git.account(h.trim()));
    } catch (e) {
      setError(errText(e));
      setAccount(null);
    } finally {
      setAccLoading(false);
    }
  }, []);
  // Host đổi → kiểm tra lại (hoãn nhẹ để không gọi khi đang gõ).
  useEffect(() => {
    const t = setTimeout(() => void loadAccount(host), 400);
    return () => clearTimeout(t);
  }, [host, loadAccount]);

  const signOut = async () => {
    try {
      await git.signOut(host.trim(), account?.username ?? "");
      setCredMsg(null);
      log(`[git] ${tr("git.signOut")} ${host.trim()}`);
      await loadAccount(host);
    } catch (e) {
      setError(errText(e));
    }
  };

  const saveIdentity = async () => {
    try {
      await git.setIdentity(name, email);
      setSavedIdent(tr("git.savedNameEmailGlobal"));
      log(`[git] ${tr("git.updateUserNameUserEmail")}`);
      void load();
    } catch (e) {
      setError(errText(e));
    }
  };

  const enableManager = async () => {
    try {
      await git.enableManager();
      void load();
    } catch (e) {
      setError(errText(e));
    }
  };

  const saveCredential = async () => {
    if (!username.trim() || !token) return setCredMsg({ ok: false, text: tr("git.usernameAndTokenAreRequired") });
    try {
      const login = await git.storeCredential(host.trim(), username.trim(), token);
      setToken("");
      setCredMsg({ ok: true, text: tr("git.signedIn", { login }) });
      log(`[git] ${tr("git.signIn")} ${host.trim()} ${tr("git.as")} ${login}`);
      await loadAccount(host);
    } catch (e) {
      setCredMsg({ ok: false, text: errText(e) });
    }
  };

  const tokenUrl =
    host.includes("github") ? "https://github.com/settings/tokens"
    : host.includes("gitlab") ? "https://gitlab.com/-/user_settings/personal_access_tokens"
    : null;

  return (
    <div className="form account-form">
        <h3>{tr("git.identityUsedForCommits")}</h3>
        <div className="form-row">
          <label className="grow">{tr("git.name")}<input value={name} onChange={(e) => setName(e.target.value)} placeholder="Nguyen Van A" /></label>
          <label className="grow">Email<input value={email} onChange={(e) => setEmail(e.target.value)} placeholder="a@example.com" /></label>
        </div>
        <div className="toolbar">
          <button className="primary" onClick={() => void saveIdentity()}><Save />{tr("git.saveIdentity")}</button>
          {savedIdent && <span className="muted small">{savedIdent}</span>}
        </div>

        <div className="form-sep" />

        <h3>{tr("git.signInPushPullClonePrivate")}</h3>

        {/* Thẻ tài khoản đang đăng nhập cho host hiện tại. */}
        <div className="account-card">
          {accLoading ? (
            <span className="muted small">{tr("git.checking")} {host}…</span>
          ) : account?.signedIn ? (
            <>
              <span className="account-avatar">{(account.login ?? account.username ?? "?").slice(0, 1).toUpperCase()}</span>
              <span className="grow">
                <div>
                  {account.login ? <b>@{account.login}</b> : <b>{account.username}</b>}
                  {account.name && <span className="muted"> · {account.name}</span>}
                </div>
                <div className="muted small">
                  {account.login ? `${account.username} · ` : ""}{account.host}
                  {account.note && <span className="danger-text"> · {account.note}</span>}
                </div>
              </span>
              <button onClick={() => void signOut()}><LogOut />{tr("git.signOut2")}</button>
            </>
          ) : (
            <span className="muted small grow">{rich(tr("git.notSignedInRich"), { host: <b className="mono">{host}</b> })}</span>
          )}
          <button className="icon-btn" title={tr("git.reCheck")} onClick={() => void loadAccount(host)}><RefreshCw /></button>
        </div>

        <div className="muted small">
          {ident?.helper
            ? rich(tr("git.credentialHelperRich"), { helper: <b className="mono">{ident.helper}</b> })
            : rich(tr("git.noCredentialHelperRich"), { enable: <button className="link" onClick={() => void enableManager()}>{tr("git.enableGitCredentialManager")}</button> })}
        </div>
        <div className="form-row">
          <label style={{ width: 180 }}>Host<input className="mono" value={host} onChange={(e) => setHost(e.target.value)} /></label>
          <label className="grow">Username<input value={username} onChange={(e) => setUsername(e.target.value)} placeholder={tr("git.gitUsername")} /></label>
        </div>
        <label>
          Personal Access Token
          <input type="password" value={token} onChange={(e) => setToken(e.target.value)} placeholder={tr("git.pasteTokenHere")} />
        </label>
        {tokenUrl && (
          <div className="muted small">
            {tr("git.createATokenAt")} <span className="mono">{tokenUrl}</span> ({tr("git.scope")} <span className="mono">repo</span>). {tr("git.useTheTokenInsteadOfA")}
          </div>
        )}
        <div className="toolbar">
          <button className="primary" onClick={() => void saveCredential()}><LogIn />{account?.signedIn ? tr("git.signInAgain") : tr("git.signIn2")}</button>
          {credMsg && <span className={credMsg.ok ? "muted small" : "danger-text small"}>{credMsg.text}</span>}
        </div>
        <div className="muted small">
          {rich(tr("git.tokenStorageRich"), { cmd: <span className="mono">git credential approve</span> })}
        </div>
        {error && <div className="error-box pre"><TriangleAlert /> {error}</div>}
    </div>
  );
}

/** Mỗi tab Git chỉ là một repo. (Tài khoản + clone mở dạng modal, không phải tab.) */
function GitTab({ tab }: { tab: Tab }) {
  return <RepoView tab={tab} />;
}

/** Bỏ dấu tiếng Việt + chữ thường để lọc repo. */
const fold = (s: string) => s.normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/đ/g, "d").replace(/Đ/g, "D").toLowerCase();

function GitEmpty() {
  const tr = useT();
  const repos = useRepos((s) => s.repos);
  useEffect(() => { void refreshAllSummaries(); }, []);
  const [q, setQ] = useState("");
  const [sel, setSel] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  /** Lọc theo tên + đường dẫn, mọi từ gõ vào đều phải khớp (không phân biệt dấu / hoa thường). */
  const shown = useMemo(() => {
    const words = fold(q).split(/s+/).filter(Boolean);
    if (!words.length) return repos;
    return repos.filter((r) => { const h = fold(`${r.name} ${r.path}`); return words.every((w) => h.includes(w)); });
  }, [repos, q]);
  const cur = Math.min(sel, Math.max(0, shown.length - 1));
  useLayoutEffect(() => {
    listRef.current?.querySelector<HTMLElement>(`[data-i="${cur}"]`)?.scrollIntoView({ block: "nearest" });
  }, [cur, shown]);
  const onKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    const n = shown.length;
    if (e.key === "ArrowDown" && n) { e.preventDefault(); setSel((cur + 1) % n); }
    else if (e.key === "ArrowUp" && n) { e.preventDefault(); setSel((cur - 1 + n) % n); }
    else if (e.key === "PageDown" && n) { e.preventDefault(); setSel(Math.min(n - 1, cur + 10)); }
    else if (e.key === "PageUp" && n) { e.preventDefault(); setSel(Math.max(0, cur - 10)); }
    else if (e.key === "Enter" && shown[cur]) { e.preventDefault(); openRepo(shown[cur]); }
    else if (e.key === "Escape" && q) { e.preventDefault(); e.stopPropagation(); setQ(""); setSel(0); }
  };
  return (
    <div className="welcome git-empty">
      <h1><GitBranch /> Git</h1>
      {repos.length > 0 ? (
        <>
          <p className="muted">{tr("git.pickARepositoryToOpen")}</p>
          <div className="empty-repo-search">
            <Search />
            <input
              autoFocus
              value={q}
              placeholder={tr("git.filterRepository")}
              onChange={(e) => { setQ(e.target.value); setSel(0); }}
              onKeyDown={onKey}
            />
          </div>
          <div className="empty-repo-list" ref={listRef}>
            {shown.map((r, i) => (
              <button
                key={r.path}
                data-i={i}
                className={`empty-repo ${i === cur ? "hi" : ""}`}
                onClick={() => openRepo(r)}
                onMouseMove={() => { if (i !== cur) setSel(i); }}
                title={r.path}
              >
                <FolderGit2 /><span className="grow ellipsis">{r.name}</span>
              </button>
            ))}
            {!shown.length && <div className="muted empty-repo-none">{tr("git.noRepoMatch")}</div>}
          </div>
        </>
      ) : (
        <p className="muted">{tr("git.noRepositoriesYet")}</p>
      )}
      <div className="toolbar">
        <button onClick={() => void addRepos().catch(() => {})}><Plus /> {tr("git.addExistingRepo2")}</button>
        <button className="primary" onClick={openClone}><Download /> {tr("git.cloneFromUrl2")}</button>
        <button onClick={openAccount}><Settings /> {tr("git.gitAccount2")}</button>
      </div>
    </div>
  );
}

/** Gốc app Git: bố cục tab + các modal (Tài khoản, Clone) mở từ bất cứ đâu. */
function GitRoot() {
  const tr = useT();
  const accOpen = useAccountOpen();
  const cloneOpen = useCloneOpen();
  useEffect(() => { initTrace(); }, []);
  return (
    <>
      <TabbedLayout appId="git" TabView={GitTab} empty={<GitEmpty />} />
      <RepoSettingsHost />
      {accOpen && (
        <Modal title={<><Settings /> {tr("git.gitAccount2")}</>} width={560} onClose={closeAccount}>
          <AccountView />
        </Modal>
      )}
      {cloneOpen && (
        <Modal title={<><Download /> {tr("git.cloneRepository")}</>} width={620} onClose={closeClone}>
          <CloneView onClose={closeClone} />
        </Modal>
      )}
    </>
  );
}

/** Đường dẫn repo của tab Git đang mở (id tab = "git:<path>"). */
function activeRepoPath(): string | null {
  const id = useWorkbench.getState().apps.git?.activeTabId;
  return id?.startsWith("git:") ? id.slice(4) : null;
}

const gitApp: AppModule = {
  View: GitRoot,
  commands: () => [
    { id: "git.add", group: "Git", title: t("git.addExistingRepo3"), run: () => void addRepos().catch(() => {}) },
    { id: "git.clone", group: "Git", title: t("git.cloneRepositoryFromUrl"), run: openClone },
    { id: "git.account", group: "Git", title: t("git.gitAccountLoginIdentity"), run: openAccount },
    ...(activeRepoPath()
      ? [{ id: "git.repoSettings", group: "Git", title: t("git.rsOpenSettings"), run: () => { const p = activeRepoPath(); if (p) openRepoSettings(p); } }]
      : []),
    { id: "git.trace", group: "Git", title: t("git.traceToggle"), hint: traceOn() ? "ON" : "OFF", run: toggleTrace },
    ...useRepos.getState().repos.map((r) => ({
      id: `git.open.${r.path}`,
      group: "Git",
      title: `${t("git.openRepo")} ${r.name}`,
      run: () => openRepo(r),
    })),
  ],
};

export default gitApp;
