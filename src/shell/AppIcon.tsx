import { appById } from "../apps/registry";
import type { AppId } from "../apps/types";

/** Icon + màu của app đúng như trong launcher (`iconNode` ở registry.ts) — dùng cho tiêu đề màn hình chào của app,
 *  để mỗi app chỉ có MỘT icon nhận diện (trước đây mỗi màn hình chào tự gõ icon khác, vd. HTTP mang icon của Redis). */
export function AppIcon({ id }: { id: AppId }) {
  return <>{appById(id).iconNode}</>;
}
