import { Picker } from "./Picker";

/** Môi trường của một kết nối / host / thư mục — dùng chung mọi app (DB, Redis, Registry, SSH, HTTP). */
export type Env = "dev" | "staging" | "prod";
export const ENVS: Env[] = ["dev", "staging", "prod"];

/** Nhãn chữ DEV / STAGING / PROD (màu ok / warn / danger) — thay cho chấm màu. */
export function EnvTag({ env }: { env: Env }) {
  return <span className={`env-tag ${env}`}>{env.toUpperCase()}</span>;
}

/** Ô chọn môi trường (Picker) cho form cấu hình. */
export function EnvPicker({ value, onPick }: { value: Env; onPick: (env: Env) => void }) {
  return (
    <div className="picker-field">
      <Picker
        label={<span className="ellipsis">{value.toUpperCase()}</span>}
        items={ENVS.map((x) => ({ id: x, label: x.toUpperCase(), selected: value === x }))}
        onPick={(id) => onPick(id as Env)}
      />
    </div>
  );
}
