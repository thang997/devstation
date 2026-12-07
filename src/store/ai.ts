/**
 * Cấu hình dịch vụ AI dùng chung (app Settings ghi, app khác đọc — vd. Video Translate dịch phụ đề bằng AI).
 * Key nằm ở keyring phía Rust (service "DevStation AI", tài khoản = id mục) — ở đây chỉ phần không bí mật.
 * Đặt ở store (không phải trong app Settings) vì app không được import tĩnh app khác.
 */
import type { TKey } from "./lang";

export interface AiProvider {
  id: string;
  name: string;
  /** Base URL API (chuẩn OpenAI trừ Gemini). */
  base: string;
  auth: "bearer" | "query-key";
  keyUrl?: string;
  /** Mô tả gói miễn phí (khoá locale). */
  free: TKey;
  /** Ví dụ model (gợi ý ô Model mặc định). */
  example?: string;
}

export const AI_PROVIDERS: AiProvider[] = [
  { id: "gemini", name: "Google Gemini (AI Studio)", base: "https://generativelanguage.googleapis.com/v1beta", auth: "query-key", keyUrl: "https://aistudio.google.com/apikey", free: "settings.freeGemini", example: "gemini-3.5-flash" },
  { id: "deepseek", name: "DeepSeek", base: "https://api.deepseek.com", auth: "bearer", keyUrl: "https://platform.deepseek.com/api_keys", free: "settings.freeDeepseek", example: "deepseek-chat" },
  // Kimi (Moonshot AI): API chuẩn OpenAI — base chính thức api.moonshot.ai/v1 (docs platform.kimi.ai), model kimi-k3.
  { id: "kimi", name: "Kimi (Moonshot AI)", base: "https://api.moonshot.ai/v1", auth: "bearer", keyUrl: "https://platform.kimi.ai", free: "settings.freeKimi", example: "kimi-k3" },
  { id: "groq", name: "Groq", base: "https://api.groq.com/openai/v1", auth: "bearer", keyUrl: "https://console.groq.com/keys", free: "settings.freeGroq", example: "openai/gpt-oss-120b" },
  { id: "openrouter", name: "OpenRouter", base: "https://openrouter.ai/api/v1", auth: "bearer", keyUrl: "https://openrouter.ai/keys", free: "settings.freeOpenrouter", example: "deepseek/deepseek-chat-v3-0324:free" },
  { id: "mistral", name: "Mistral", base: "https://api.mistral.ai/v1", auth: "bearer", keyUrl: "https://console.mistral.ai/api-keys", free: "settings.freeMistral", example: "mistral-small-latest" },
  { id: "cerebras", name: "Cerebras", base: "https://api.cerebras.ai/v1", auth: "bearer", keyUrl: "https://cloud.cerebras.ai", free: "settings.freeCerebras", example: "llama-3.3-70b" },
  { id: "huggingface", name: "Hugging Face", base: "https://router.huggingface.co/v1", auth: "bearer", keyUrl: "https://huggingface.co/settings/tokens", free: "settings.freeHf", example: "meta-llama/Llama-3.3-70B-Instruct" },
  { id: "custom", name: "Custom (OpenAI-compatible)", base: "", auth: "bearer", free: "settings.freeCustom" },
];
export const providerOf = (id: string) => AI_PROVIDERS.find((p) => p.id === id) ?? AI_PROVIDERS[AI_PROVIDERS.length - 1];

/** Một mục cấu hình AI (phần không bí mật; key ở keyring theo `id`). */
export interface AiEntry { id: string; provider: string; label: string; baseUrl?: string; model?: string }
export const AI_KEY = "devstation.settings.aiKeys";
/** Đọc danh sách mục AI — agent sau này dùng (key lấy phía Rust theo `id`). */
export function readAiEntries(): AiEntry[] {
  try { const v = JSON.parse(localStorage.getItem(AI_KEY) ?? "[]"); return Array.isArray(v) ? v : []; } catch { return []; }
}
export const writeAiEntries = (v: AiEntry[]) => localStorage.setItem(AI_KEY, JSON.stringify(v));

/** Base URL + kiểu xác thực hiệu lực của một mục (Custom dùng base URL người dùng nhập). */
export function aiEndpoint(e: AiEntry): { base: string; auth: AiProvider["auth"] } {
  const p = providerOf(e.provider);
  return { base: (e.baseUrl?.trim() || p.base).replace(/\/+$/, ""), auth: p.auth };
}

/** Model hiệu lực: model người dùng nhập, không có thì model gợi ý của nhà cung cấp (Custom không có gợi ý → ""). */
export const aiModel = (e: AiEntry) => e.model?.trim() || providerOf(e.provider).example || "";
