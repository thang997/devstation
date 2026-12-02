import { Component, Suspense, memo, use, useMemo, useState, type ReactNode } from "react";
import { RefreshCw, TriangleAlert } from "lucide-react";
import { appById, loadApp } from "../apps/registry";
import type { AppId, AppModule } from "../apps/types";
import { t, useT, type TKey } from "../store/lang";
import { claimApp } from "./windows";
import { ModalLayerContext } from "./Modal";
import { Loading } from "./Loading";

/**
 * Vỏ của một mini app: tự tải code khi mount lần đầu, chiếm toàn bộ vùng làm việc,
 * và có error boundary riêng để app này lỗi không kéo sập các app khác.
 * memo: Shell vẽ lại (đổi số tab, panel, launcher…) không kéo theo vẽ lại cả app.
 */
export const AppHost = memo(function AppHost({ id, active }: { id: AppId; active: boolean }) {
  const m = appById(id);
  const tr = useT();
  // Lớp modal riêng của app (xem ModalLayerContext): modal chỉ phủ vùng app, không chặn thanh tab app.
  const [layerEl, setLayerEl] = useState<HTMLDivElement | null>(null);
  const layer = useMemo(() => ({ el: layerEl }), [layerEl]);
  return (
    <div className="app-host" hidden={!active}>
      <ModalLayerContext.Provider value={layer}>
        <AppErrorBoundary title={m.title}>
          <Suspense fallback={<Loading label={<>{tr("shell.loading")} {tr(`apps.${id}.title` as TKey)}…</>} />}>
            <AppView id={id} />
          </Suspense>
        </AppErrorBoundary>
      </ModalLayerContext.Provider>
      <div className="app-modal-layer" ref={setLayerEl} />
    </div>
  );
});

/** Xin quyền (perms.rs) rồi mới nạp mã app — mã app chạy lệnh ngay khi nạp, chưa có quyền sẽ bị Tauri chặn. */
const hosted = new Map<AppId, Promise<AppModule>>();
function hostApp(id: AppId): Promise<AppModule> {
  let p = hosted.get(id);
  if (!p) {
    p = claimApp(id).then((ok) => {
      if (!ok) throw new Error(t("shell.appNotAllowedHere"));
      return loadApp(id);
    });
    p.catch(() => hosted.delete(id));
    hosted.set(id, p);
  }
  return p;
}

function AppView({ id }: { id: AppId }) {
  const { View } = use(hostApp(id));
  return <View />;
}

class AppErrorBoundary extends Component<{ title: string; children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="welcome">
        <div className="error-box"><TriangleAlert /> {this.props.title} {t("shell.crashed")} {this.state.error.message}</div>
        <button onClick={() => this.setState({ error: null })}><RefreshCw />{t("shell.retry")}</button>
      </div>
    );
  }
}
