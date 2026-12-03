import type { ReactNode } from "react";
import type { AppId } from "../apps/types";
import { useT, type TKey } from "../store/lang";
import { AppIcon } from "./AppIcon";

/**
 * Màn hình chào dùng chung của app (khi chưa mở tab nào): icon + màu của app (như launcher), tên app, một dòng mô tả,
 * hàng nút hành động. Mọi app dùng cùng một khuôn để vị trí nút chính giống nhau. `children` cho nội dung riêng
 * đặt giữa mô tả và hàng nút (vd. danh sách repo của Git).
 */
export function Welcome({ app, title, subtitle, actions, children, className }: {
  app: AppId;
  title?: ReactNode;
  subtitle?: ReactNode;
  actions?: ReactNode;
  children?: ReactNode;
  className?: string;
}) {
  const tr = useT();
  return (
    <div className={`welcome ${className ?? ""}`}>
      <h1><AppIcon id={app} /> {title ?? tr(`apps.${app}.title` as TKey)}</h1>
      {subtitle && <p className="muted">{subtitle}</p>}
      {children}
      {actions && <div className="toolbar welcome-actions">{actions}</div>}
    </div>
  );
}
