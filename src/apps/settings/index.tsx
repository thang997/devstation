import { memo, useEffect, useState, type ReactNode } from "react";
import "./settings.css";
import { invoke } from "@tauri-apps/api/core";
import { Bot, Check, ExternalLink, FlaskConical, KeyRound, Languages, Palette, Plus, Save, Trash2, TriangleAlert, Upload, Download } from "lucide-react";
import type { AppId, AppModule } from "../types";
import { appById } from "../registry";
import { confirmDialog } from "../../shell/confirm";
import { Picker } from "../../shell/Picker";
import { Spinner } from "../../shell/Loading";
import { listNav, rowKey } from "../../shell/listNav";
import { launchApp } from "../../shell/windows";
import { exportConfig, importConfig } from "../../shell/configTransfer";
import { setTheme, useTheme } from "../../store/theme";
import { setLang, t, useLang, useT, type TKey } from "../../store/lang";
import { useWorkbench } from "../../store/workbench";
import { AI_PROVIDERS, providerOf, readAiEntries, writeAiEntries, type AiEntry } from "../../store/ai";

/* App Settings — cấu hình dùng chung của cả project. Mỗi nhóm ghi rõ app nào dùng tới.
   Key / mật khẩu nằm trong kho mật khẩu của hệ điều hành (keyring), KHÔNG trả về giao diện: UI chỉ biết "đã lưu / chưa". */

type Section = "general" | "translate" | "ai";

const SECTIONS: { id: Section; icon: ReactNode; title: TKey; usedBy: AppId[] | "all" }[] = [
  { id: "general", icon: <Palette />, title: "settings.general", usedBy: "all" },
  { id: "translate", icon: <Languages />, title: "settings.translate", usedBy: ["translate", "vtrans"] },
  { id: "ai", icon: <Bot />, title: "settings.ai", usedBy: ["vtrans"] },
];

const openUrl = (url: string) => invoke("pdf_open_url", { url }).catch(() => {});
const fmtNum = (n: number) => n.toLocaleString("vi-VN");
const errOf = (e: unknown) => (e instanceof Error ? e.message : String(e));

/* ───────── AI providers ───────── */


/* ───────── khung ───────── */

function UsedBy({ apps }: { apps: AppId[] | "all" }) {
  const tr = useT();
  if (apps === "all") return <span className="muted small">{tr("settings.usedByAll")}</span>;
  if (!apps.length) return <span className="muted small">{tr("settings.usedByNone")}</span>;
  return (
    <span className="set-used">
      <span className="muted small">{tr("settings.usedBy")}</span>
      {apps.map((id) => {
        const a = appById(id);
        return <button key={id} className="set-chip" title={tr("settings.openApp")} onClick={() => void launchApp(id)}>{a.iconNode}{tr(`apps.${id}.title` as TKey)}</button>;
      })}
    </span>
  );
}

function SettingsView() {
  const tr = useT();
  const [sec, setSec] = useState<Section>(() => (localStorage.getItem("devstation.settings.section") as Section) || "translate");
  const pick = (s: Section) => { setSec(s); localStorage.setItem("devstation.settings.section", s); };
  const cur = SECTIONS.find((s) => s.id === sec)!;
  return (
    <div className="set-app">
      <nav className="sidebar set-nav">
        <div className="side-list" role="listbox" aria-label={tr("settings.title")} onKeyDown={(e) => listNav(e, { row: ".side-item", select: true })}>
          <div className="side-head"><span>{tr("settings.title").toUpperCase()}</span></div>
          {SECTIONS.map((s) => (
            <div key={s.id} className={`side-item${s.id === sec ? " sel" : ""}`} tabIndex={0} role="option" aria-selected={s.id === sec}
              onClick={() => pick(s.id)} onKeyDown={(e) => rowKey(e, { Enter: () => pick(s.id) })}>
              {s.icon}{tr(s.title)}
            </div>
          ))}
        </div>
      </nav>
      <div className="set-main">
        <div className="set-box">
          <h2>{cur.icon} {tr(cur.title)}</h2>
          <UsedBy apps={cur.usedBy} />
          {sec === "general" && <GeneralSection />}
          {sec === "translate" && <TranslateSection />}
          {sec === "ai" && <AiSection />}
        </div>
      </div>
    </div>
  );
}

/* ───────── Chung ───────── */

function GeneralSection() {
  const tr = useT();
  const theme = useTheme();
  const lang = useLang();
  const [msg, setMsg] = useState("");
  const run = async (f: () => Promise<string | null | boolean>) => {
    setMsg("");
    try {
      const r = await f();
      if (typeof r === "string") setMsg(tr("shell.exportedConfig", { p: r }));
    } catch (e) {
      setMsg(errOf(e));
    }
  };
  return (
    <>
      <div className="vt-row">
        <div className="field">
          <span className="field-cap">{tr("settings.theme")}</span>
          <div className="ax-seg" role="radiogroup">
            <button role="radio" aria-checked={theme === "dark"} className={theme === "dark" ? "on" : ""} onClick={() => setTheme("dark")}>{tr("shell.darkTheme")}</button>
            <button role="radio" aria-checked={theme === "light"} className={theme === "light" ? "on" : ""} onClick={() => setTheme("light")}>{tr("shell.lightTheme")}</button>
          </div>
        </div>
        <div className="field">
          <span className="field-cap">{tr("settings.language")}</span>
          <div className="ax-seg" role="radiogroup">
            <button role="radio" aria-checked={lang === "en"} className={lang === "en" ? "on" : ""} onClick={() => setLang("en")}>English</button>
            <button role="radio" aria-checked={lang === "vi"} className={lang === "vi" ? "on" : ""} onClick={() => setLang("vi")}>Tiếng Việt</button>
          </div>
        </div>
      </div>
      <div className="field">
        <span className="field-cap">{tr("settings.backup")}</span>
        <div className="webtr-msg">{tr("settings.backupHint")}</div>
        <div className="toolbar">
          <button onClick={() => void run(exportConfig)}><Download />{tr("shell.exportConfigToFile")}</button>
          <button onClick={() => void run(importConfig)}><Upload />{tr("shell.importConfigFromFile")}</button>
        </div>
        {msg && <div className="webtr-msg webtr-ok"><Check />{msg}</div>}
      </div>
    </>
  );
}

/* ───────── Dịch ───────── */

interface DeeplUsage { hasKey: boolean; count: number | null; limit: number | null; quotaOut: boolean; error: string | null }

/** Ô key dùng chung: đã lưu → nhãn + Xoá; chưa → ô nhập mật khẩu + Lưu (+ link lấy key). */
function KeyField(p: {
  has: boolean | null; onSave: (k: string) => Promise<void>; onForget: () => Promise<void>; placeholder: string; getUrl?: string; status?: ReactNode;
  /** Có thì hiện nút Kiểm tra: `typed` = key đang gõ (chưa lưu), null = key đã lưu. */
  onTest?: (typed: string | null) => void; testing?: boolean; testDisabled?: boolean;
}) {
  const tr = useT();
  const [val, setVal] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const save = async () => {
    if (!val.trim()) return;
    setBusy(true);
    setErr("");
    try {
      await p.onSave(val.trim());
      setVal("");
    } catch (e) {
      setErr(errOf(e));
    } finally {
      setBusy(false);
    }
  };
  if (p.has === null) return <Spinner />;
  return (
    <div className="set-key">
      {p.has ? (
        <div className="vt-inline">
          <span className="set-saved"><KeyRound />{tr("settings.keySaved")}</span>
          {p.onTest && <button disabled={p.testing || p.testDisabled} onClick={() => p.onTest!(null)}>{p.testing ? <Spinner /> : <FlaskConical />}{tr("settings.test")}</button>}
          {p.status}
          <span className="grow" />
          <button onClick={() => void p.onForget()}><Trash2 />{tr("settings.forgetKey")}</button>
        </div>
      ) : (
        <div className="vt-inline">
          <input type="password" className="mono grow" value={val} placeholder={p.placeholder} aria-label={p.placeholder} autoComplete="off"
            onChange={(e) => setVal(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") void save(); }} />
          {p.onTest && <button disabled={!val.trim() || p.testing || p.testDisabled} title={tr("settings.testTypedHint")} onClick={() => p.onTest!(val.trim())}>{p.testing ? <Spinner /> : <FlaskConical />}{tr("settings.test")}</button>}
          <button disabled={!val.trim() || busy} onClick={() => void save()}>{busy ? <Spinner /> : <Save />}{tr("settings.saveKey")}</button>
          {p.getUrl && <button onClick={() => void openUrl(p.getUrl!)}><ExternalLink />{tr("settings.getKey")}</button>}
        </div>
      )}
      {err && <div className="error-box">{err}</div>}
    </div>
  );
}

function TranslateSection() {
  const tr = useT();
  const [deepl, setDeepl] = useState<DeeplUsage | null>(null);
  const refresh = () => {
    void invoke<DeeplUsage>("webtr_deepl_usage").then(setDeepl, () => setDeepl(null));
  };
  useEffect(refresh, []);
  const forget = async (provider: string, name: string) => {
    if (!(await confirmDialog({ title: tr("settings.forgetTitle", { name }), message: tr("settings.forgetTranslate"), confirmLabel: tr("settings.forgetKey"), danger: true }))) return;
    await invoke("webtr_forget_key", { provider }).catch(() => {});
    refresh();
  };
  const deeplStatus = deepl?.error === "__BAD_KEY__" ? <span className="set-bad"><TriangleAlert />{tr("vtrans.deeplBadKey")}</span>
    : deepl?.quotaOut ? <span className="set-warn"><TriangleAlert />{tr("settings.deeplQuotaOut")}</span>
    : deepl?.count != null && deepl.limit != null ? <span className="muted small">{tr("settings.deeplLeft", { left: fmtNum(Math.max(0, deepl.limit - deepl.count)), limit: fmtNum(deepl.limit) })}</span>
    : null;
  return (
    <>
      <div className="field">
        <span className="field-cap">DeepL API key</span>
        <div className="webtr-msg">{tr("settings.deeplHint")}</div>
        <KeyField
          has={deepl ? deepl.hasKey : null}
          placeholder={tr("vtrans.deeplKeyPlaceholder")}
          getUrl="https://www.deepl.com/your-account/keys"
          status={deeplStatus}
          onSave={async (k) => { await invoke("webtr_save_key", { provider: "deepl", key: k }); refresh(); }}
          onForget={() => forget("deepl", "DeepL")}
        />
      </div>
      <div className="webtr-msg"><KeyRound />{tr("settings.keyStorage")}</div>
    </>
  );
}

/* ───────── AI ───────── */

interface ChatProbe { ok: boolean; ms: number; text: string }
interface KeyTestOut { models: number; sample: string[]; chat: ChatProbe | null }
/** Kết quả kiểm tra: dòng key (liệt kê model) + dòng model (hỏi thử một câu), hoặc lỗi. */
type TestResult = { ok: true; out: KeyTestOut; typed: boolean; model: string } | { ok: false; text: string };

const AiRow = memo(function AiRow({ e, has, onChange, onRemove, onKey }: {
  e: AiEntry; has: boolean; onChange: (e: AiEntry) => void; onRemove: (e: AiEntry) => void; onKey: () => void;
}) {
  const tr = useT();
  const p = providerOf(e.provider);
  const [test, setTest] = useState<TestResult | null>(null);
  const [testing, setTesting] = useState(false);
  const base = e.baseUrl || p.base;
  const runTest = async (typed: string | null) => {
    setTesting(true);
    setTest(null);
    try {
      const out = await invoke<KeyTestOut>("ai_key_test", { id: e.id, baseUrl: base, auth: p.auth, key: typed, model: e.model?.trim() || null });
      setTest({ ok: true, out, typed: !!typed, model: e.model?.trim() ?? "" });
    } catch (err) {
      const t = errOf(err);
      setTest({ ok: false, text: t === "__NO_KEY__" ? tr("settings.testNoKey") : t });
    } finally {
      setTesting(false);
    }
  };
  return (
    <div className="set-ai">
      <div className="set-ai-head">
        <b>{p.name}</b>
        <input className="grow" value={e.label} placeholder={tr("settings.aiLabel")} aria-label={tr("settings.aiLabel")} onChange={(ev) => onChange({ ...e, label: ev.target.value })} />
        <button className="icon-btn danger" title={tr("settings.aiRemove")} aria-label={tr("settings.aiRemove")} onClick={() => onRemove(e)}><Trash2 /></button>
      </div>
      <div className="webtr-msg">{tr(p.free)}</div>
      {e.provider === "custom" && (
        <input value={e.baseUrl ?? ""} placeholder="https://…/v1" aria-label="Base URL" className="mono" onChange={(ev) => onChange({ ...e, baseUrl: ev.target.value })} />
      )}
      <div className="vt-row">
        <div className="field vt-grow">
          <span className="field-cap">{tr("settings.aiModel")}</span>
          <input className="mono" value={e.model ?? ""} placeholder={p.example ? tr("settings.aiModelHint", { example: p.example }) : tr("settings.aiModelOptional")} onChange={(ev) => onChange({ ...e, model: ev.target.value })} />
        </div>
      </div>
      <KeyField
        has={has}
        placeholder={tr("settings.aiKeyPlaceholder", { name: p.name })}
        getUrl={p.keyUrl}
        onTest={(typed) => void runTest(typed)}
        testing={testing}
        testDisabled={e.provider === "custom" && !base}
        onSave={async (k) => { await invoke("ai_key_save", { id: e.id, key: k }); setTest(null); onKey(); }}
        onForget={async () => {
          if (!(await confirmDialog({ title: tr("settings.forgetTitle", { name: p.name }), message: tr("settings.forgetAi"), confirmLabel: tr("settings.forgetKey"), danger: true }))) return;
          await invoke("ai_key_forget", { id: e.id }).catch(() => {});
          setTest(null);
          onKey();
        }}
      />
      {test && (
        <div className="set-test" aria-live="polite">
          {test.ok ? (
            <>
              <div className="webtr-ok"><Check />{tr("settings.testKeyOk", { n: test.out.models })}{test.out.sample.length ? ` — ${test.out.sample.join(", ")}…` : ""}{test.typed ? ` ${tr("settings.testNotSaved")}` : ""}</div>
              {test.out.chat ? (
                test.out.chat.ok
                  ? <div className="webtr-ok"><Check />{tr("settings.testChatOk", { model: test.model, reply: test.out.chat.text, ms: test.out.chat.ms })}</div>
                  : <div className="set-bad"><TriangleAlert />{tr("settings.testChatFail", { model: test.model, error: test.out.chat.text })}</div>
              ) : <div className="muted">{tr("settings.testNoModel")}</div>}
            </>
          ) : <div className="set-bad"><TriangleAlert />{tr("settings.testKeyFail", { error: test.text })}</div>}
        </div>
      )}
    </div>
  );
});

function AiSection() {
  const tr = useT();
  const [list, setList] = useState<AiEntry[]>(readAiEntries);
  const [has, setHas] = useState<boolean[]>([]);
  const refreshHas = (l = list) => void invoke<boolean[]>("ai_key_has", { ids: l.map((x) => x.id) }).then(setHas, () => setHas([]));
  useEffect(() => refreshHas(), []);
  const save = (l: AiEntry[]) => { setList(l); writeAiEntries(l); };
  const add = (provider: string) => {
    const e: AiEntry = { id: `${provider}-${Math.random().toString(36).slice(2, 8)}`, provider, label: "" };
    const l = [...list, e];
    save(l);
    refreshHas(l);
  };
  const remove = async (e: AiEntry) => {
    const p = providerOf(e.provider);
    if (!(await confirmDialog({ title: tr("settings.aiRemoveTitle"), message: tr("settings.aiRemoveConfirm", { name: e.label || p.name }), confirmLabel: tr("settings.aiRemove"), danger: true }))) return;
    await invoke("ai_key_forget", { id: e.id }).catch(() => {});
    const l = list.filter((x) => x.id !== e.id);
    save(l);
    refreshHas(l);
    useWorkbench.getState().log(`${t("settings.aiRemoved")}: ${e.label || p.name}`);
  };
  return (
    <>
      <div className="webtr-msg"><Bot />{tr("settings.aiHint")}</div>
      {list.map((e, i) => (
        <AiRow key={e.id} e={e} has={!!has[i]} onChange={(x) => save(list.map((y) => (y.id === x.id ? x : y)))} onRemove={remove} onKey={() => refreshHas()} />
      ))}
      {list.length === 0 && <div className="muted small">{tr("settings.aiEmpty")}</div>}
      <div className="toolbar">
        <Picker
          label={<><Plus />{tr("settings.aiAdd")}</>}
          items={AI_PROVIDERS.map((p) => ({ id: p.id, label: p.name, hint: tr(p.free).split(" — ")[0] }))}
          onPick={add}
        />
      </div>
      <div className="webtr-msg"><KeyRound />{tr("settings.keyStorage")}</div>
    </>
  );
}

const settingsApp: AppModule = {
  View: SettingsView,
};

export default settingsApp;
