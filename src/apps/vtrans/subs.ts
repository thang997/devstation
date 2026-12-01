/* Phụ đề từ kết quả nhận dạng (từng từ + mốc thời gian) — logic thuần, test ở subs.test.ts. */

export interface Word { w: string; s: number; e: number }
export interface Cue { start: number; end: number; text: string; trans?: string }
/** Nội dung phụ đề: bản gốc / bản dịch / song ngữ. */
export type SubPick = "orig" | "trans" | "both";
/** Vị trí phụ đề in cứng — "top" cho video đã có chữ ở dưới (video lời bài hát, phụ đề gốc in sẵn). */
export type SubPos = "bottom" | "top";

/** Ngôn ngữ viết liền không dấu cách (nối từ không chèn khoảng trắng, ngắt dòng theo ký tự). */
export function isCjk(lang: string): boolean {
  return /^(ja|zh)/.test(lang);
}

/** Nhãn không phải lời (phụ đề tự động YouTube: "[music]", "[applause]", ">>" đổi người nói, "♪"). */
export function cleanWord(w: string): string {
  const t = w
    .replace(/>>/g, " ")
    .replace(/\[[^\]]*\]/g, " ")
    .replace(/[♪♫]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return /^(-|\([^)]*\))$/.test(t) ? "" : t;
}

const SENT_END = /[.?!…。？！]["'”’)\]]*$/;
const CLAUSE_END = /[,;:、，；：]["'”’)\]]*$/;

/** Lặng từ chừng này trở lên giữa hai từ = hết câu (khi chữ không có dấu câu). */
const SENTENCE_GAP = 0.45;

/**
 * Chữ nhận dạng giọng nói (Vosk) KHÔNG có dấu câu / chữ hoa → tự chấm câu theo khoảng lặng: lặng ≥ 0,45s (và từ cuối)
 * thêm "." ("。" cho tiếng Nhật/Trung), viết hoa đầu câu + "I"/"I'm"… (tiếng Anh). Có sẵn dấu câu (phụ đề YouTube) thì
 * giữ nguyên. Không có bước này: câu bị cắt theo chỗ ngừng tuỳ ý và đoạn đem dịch là một chuỗi chữ liền → dịch tệ.
 */
export function punctuate(words: Word[], lang: string): Word[] {
  if (!words.length || words.some((w) => /[.?!,;:…。？！、，]/.test(w.w))) return words;
  const cjk = isCjk(lang);
  const en = lang.startsWith("en");
  const end = cjk ? "。" : ".";
  return words.map((w, i) => {
    let t = w.w;
    if (en && /^i('(m|ve|ll|d|s))?$/i.test(t)) t = "I" + t.slice(1);
    const startOfSentence = i === 0 || words[i].s - words[i - 1].e >= SENTENCE_GAP;
    if (startOfSentence && !cjk) t = t.charAt(0).toUpperCase() + t.slice(1);
    const endOfSentence = i === words.length - 1 || words[i + 1].s - w.e >= SENTENCE_GAP;
    if (endOfSentence) t += end;
    return { ...w, w: t };
  });
}

/**
 * Gộp từ thành câu phụ đề — ưu tiên ngắt ở CUỐI CÂU (dịch theo câu mới tự nhiên): sau dấu . ? ! khi câu đã đủ dài;
 * buộc phải ngắt (lặng > 0,7s, dài > 6s, quá số ký tự) thì lùi về dấu phẩy gần nhất ở nửa sau để không cắt giữa ý.
 */
export function buildCues(words: Word[], lang: string): Cue[] {
  const cjk = isCjk(lang);
  const maxChars = cjk ? 24 : 72;
  const minSentence = cjk ? 6 : 16;
  const sep = cjk ? "" : " ";
  const cues: Cue[] = [];
  let cur: Word[] = [];
  const len = (ws: Word[]) => (cjk ? ws.reduce((n, w) => n + w.w.length, 0) : ws.reduce((n, w) => n + w.w.length + 1, -1));
  const emit = (ws: Word[]) => {
    if (ws.length) cues.push({ start: ws[0].s, end: ws[ws.length - 1].e, text: ws.map((w) => w.w).join(sep) });
  };
  const flush = () => {
    emit(cur);
    cur = [];
  };
  /** Ngắt bắt buộc: lùi về dấu phẩy ở 2/3 cuối câu nếu có (khỏi cắt cụt "…walked far" / "far away"), phần còn lại sang câu kế. */
  const forceFlush = () => {
    let cut = -1;
    for (let i = cur.length - 2; i >= Math.floor(cur.length / 3); i--) {
      if (CLAUSE_END.test(cur[i].w)) { cut = i; break; }
    }
    if (cut < 0) return flush();
    emit(cur.slice(0, cut + 1));
    cur = cur.slice(cut + 1);
  };
  const cleaned = words.map((raw) => ({ ...raw, w: cleanWord(raw.w) })).filter((w) => w.w);
  for (const w of punctuate(cleaned, lang)) {
    if (cur.length) {
      const last = cur[cur.length - 1];
      if (w.s - last.e > 0.7) flush();
      else if (SENT_END.test(last.w) && len(cur) >= minSentence) flush();
      else if (w.e - cur[0].s > 6 || len([...cur, w]) > maxChars) forceFlush();
    }
    cur.push(w);
  }
  flush();
  // Hiện lâu thêm chút cho dễ đọc (tối đa 0,4s, không đè câu sau), tối thiểu 0,8s.
  for (let i = 0; i < cues.length; i++) {
    const next = cues[i + 1]?.start ?? Infinity;
    cues[i].end = Math.min(Math.max(cues[i].end + 0.4, cues[i].start + 0.8), next - 0.05);
    if (cues[i].end <= cues[i].start) cues[i].end = cues[i].start + 0.3;
  }
  return cues;
}

function pad(n: number, w = 2): string {
  return String(n).padStart(w, "0");
}

/** 3725.5 → "01:02:05,500" (SRT) */
export function srtTime(t: number): string {
  const ms = Math.max(0, Math.round(t * 1000));
  return `${pad(Math.floor(ms / 3600000))}:${pad(Math.floor(ms / 60000) % 60)}:${pad(Math.floor(ms / 1000) % 60)},${pad(ms % 1000, 3)}`;
}

/** 3725.5 → "1:02:05.50" (ASS, phần trăm giây) */
export function assTime(t: number): string {
  const cs = Math.max(0, Math.round(t * 100));
  return `${Math.floor(cs / 360000)}:${pad(Math.floor(cs / 6000) % 60)}:${pad(Math.floor(cs / 100) % 60)}.${pad(cs % 100)}`;
}

function lines(c: Cue, pick: SubPick): string[] {
  if (pick === "orig" || !c.trans) return [c.text];
  if (pick === "trans") return [c.trans];
  return [c.text, c.trans];
}

export function toSrt(cues: Cue[], pick: SubPick): string {
  return cues.map((c, i) => `${i + 1}\n${srtTime(c.start)} --> ${srtTime(c.end)}\n${lines(c, pick).join("\n")}\n`).join("\n");
}

export function toTxt(cues: Cue[], pick: SubPick): string {
  return cues.map((c) => lines(c, pick).join("\n")).join(pick === "both" ? "\n\n" : "\n") + "\n";
}

/** Font có đủ chữ cho ngôn ngữ (có sẵn trên Windows; libass tự lùi font khác nếu thiếu). */
export function fontFor(lang: string): string {
  if (lang.startsWith("ja")) return "Yu Gothic UI";
  if (lang.startsWith("zh")) return "Microsoft YaHei UI";
  if (lang.startsWith("ko")) return "Malgun Gothic";
  if (lang.startsWith("th")) return "Leelawadee UI";
  return "Segoe UI";
}

/** Ngắt dòng thủ công theo bề rộng ước lượng (libass chỉ tự ngắt ở dấu cách → chữ Nhật/Trung dài tràn khung). */
export function wrap(text: string, lang: string, maxUnits: number): string[] {
  if (isCjk(lang)) {
    // Ký tự CJK ~ rộng 1 em; chia đều để hai dòng dài gần bằng nhau.
    const chars = Array.from(text);
    if (chars.length <= maxUnits) return [text];
    const n = Math.ceil(chars.length / maxUnits);
    const per = Math.ceil(chars.length / n);
    const out: string[] = [];
    for (let i = 0; i < chars.length; i += per) out.push(chars.slice(i, i + per).join(""));
    return out;
  }
  // Chữ Latin ~ rộng 0,5 em.
  const maxChars = Math.max(8, Math.floor(maxUnits * 2));
  const words = text.split(/\s+/).filter(Boolean);
  const out: string[] = [];
  let line = "";
  for (const w of words) {
    if (line && line.length + 1 + w.length > maxChars) {
      out.push(line);
      line = w;
    } else line = line ? `${line} ${w}` : w;
  }
  if (line) out.push(line);
  // Hai dòng lệch nhiều (dòng sau 1–2 từ) → cân lại.
  if (out.length === 2 && out[1].length < out[0].length / 3) {
    const all = text.split(/\s+/).filter(Boolean);
    let best = 1, diff = Infinity;
    for (let k = 1; k < all.length; k++) {
      const a = all.slice(0, k).join(" ").length, b = all.slice(k).join(" ").length;
      if (Math.max(a, b) <= maxChars && Math.abs(a - b) < diff) { diff = Math.abs(a - b); best = k; }
    }
    if (diff < Infinity) return [all.slice(0, best).join(" "), all.slice(best).join(" ")];
  }
  return out;
}

/** Chữ thường → chữ an toàn trong ASS ({…} là lệnh định dạng, \ là escape). */
function assEsc(s: string): string {
  return s.replace(/\\/g, "＼").replace(/\{/g, "(").replace(/\}/g, ")").replace(/\r?\n/g, " ");
}

/** ASS màu: #RRGGBB → &H00BBGGRR */
function assColor(hex: string, alpha = 0): string {
  const r = hex.slice(1, 3), g = hex.slice(3, 5), b = hex.slice(5, 7);
  return `&H${alpha.toString(16).padStart(2, "0")}${b}${g}${r}`.toUpperCase();
}

/**
 * File ASS để in cứng — kiểu "dễ đọc": chữ trắng đậm, viền đen dày + bóng nhẹ, căn giữa dưới, cỡ chữ theo cạnh
 * ngắn của khung (≈5,6%: video ngang lẫn dọc đều vừa). Song ngữ: bản dịch (dòng chính) ở dưới, cỡ lớn, màu trắng;
 * bản gốc ở trên, nhỏ hơn, màu vàng nhạt để phân biệt.
 */
export function toAss(cues: Cue[], o: { width: number; height: number; origLang: string; transLang: string; pick: SubPick; position?: SubPos }): string {
  const align = o.position === "top" ? 8 : 2; // ASS numpad: 2 = giữa dưới, 8 = giữa trên
  const w = o.width > 0 ? o.width : 1920, h = o.height > 0 ? o.height : 1080;
  const base = Math.min(w, h);
  const main = Math.round(base * 0.056);
  const sub = Math.round(main * 0.8);
  const marginV = Math.round(h * 0.055);
  const marginH = Math.round(w * 0.05);
  const avail = w - marginH * 2;
  const style = (name: string, font: string, size: number, color: string) =>
    `Style: ${name},${font},${size},${assColor(color)},${assColor("#FFFFFF")},${assColor("#000000")},${assColor("#000000", 0x60)},-1,0,0,0,100,100,0,0,1,${(size * 0.085).toFixed(1)},${(size * 0.035).toFixed(1)},${align},${marginH},${marginH},${marginV},1`;
  const both = o.pick === "both";
  const head = [
    "[Script Info]",
    "; DevStation — Speech → Text",
    "ScriptType: v4.00+",
    `PlayResX: ${w}`,
    `PlayResY: ${h}`,
    "ScaledBorderAndShadow: yes",
    "WrapStyle: 2",
    "YCbCr Matrix: TV.709",
    "",
    "[V4+ Styles]",
    "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
    style("Orig", fontFor(o.origLang), both ? sub : main, both ? "#FFE9A8" : "#FFFFFF"),
    style("Trans", fontFor(o.transLang), main, "#FFFFFF"),
    "",
    "[Events]",
    "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text",
  ];
  const ev = cues.map((c) => {
    const parts: string[] = [];
    const add = (style: "Orig" | "Trans", text: string, lang: string, size: number) => {
      const ls = wrap(text, lang, Math.floor(avail / size)).map(assEsc);
      parts.push(`{\\r${style}}${ls.join("\\N")}`);
    };
    const useTrans = o.pick !== "orig" && !!c.trans;
    if (o.pick === "orig" || !useTrans || both) add("Orig", c.text, o.origLang, both ? sub : main);
    if (useTrans) add("Trans", c.trans!, o.transLang, main);
    return `Dialogue: 0,${assTime(c.start)},${assTime(c.end)},${useTrans ? "Trans" : "Orig"},,0,0,0,,${parts.join("\\N")}`;
  });
  return [...head, ...ev, ""].join("\n");
}

/** Mã ISO 639-2 cho metadata luồng phụ đề (trình phát hiện tên ngôn ngữ). */
export function iso3(lang: string): string {
  const m: Record<string, string> = { en: "eng", ja: "jpn", vi: "vie", zh: "chi", ko: "kor", fr: "fre", de: "ger", es: "spa", ru: "rus", th: "tha", id: "ind" };
  return m[lang.slice(0, 2)] ?? "und";
}

/* ───────── Đọc phụ đề có sẵn (tải kèm video bằng yt-dlp) ───────── */

interface J3Seg { utf8?: string; tOffsetMs?: number }
interface J3Event { tStartMs?: number; dDurationMs?: number; segs?: J3Seg[] }

/**
 * YouTube json3. Phụ đề tự động có mốc từng từ (`tOffsetMs`) và hiện kiểu cuộn → lấy TỪ rồi gộp câu bằng
 * `buildCues` (đồng nhất với Vosk); phụ đề người đăng làm thì mỗi sự kiện là một câu.
 */
export function parseJson3(text: string, lang: string): Cue[] {
  const j = JSON.parse(text) as { events?: J3Event[] };
  const events = (j.events ?? []).filter((e) => e.segs?.length);
  const perWord = events.some((e) => e.segs!.some((s) => typeof s.tOffsetMs === "number"));
  if (perWord) {
    const words: Word[] = [];
    for (const e of events) {
      const t0 = (e.tStartMs ?? 0) / 1000;
      for (const s of e.segs!) {
        const w = (s.utf8 ?? "").replace(/\s+/g, " ").trim();
        if (!w) continue;
        const st = t0 + (s.tOffsetMs ?? 0) / 1000;
        words.push({ w, s: st, e: st + 0.3 });
      }
    }
    words.sort((a, b) => a.s - b.s);
    for (let i = 0; i < words.length - 1; i++) words[i].e = Math.max(words[i].s + 0.05, Math.min(words[i + 1].s, words[i].s + 1.5));
    return buildCues(words, lang);
  }
  const cjk = isCjk(lang);
  return events
    .map((e) => ({
      start: (e.tStartMs ?? 0) / 1000,
      end: ((e.tStartMs ?? 0) + (e.dDurationMs ?? 2000)) / 1000,
      text: cleanText(e.segs!.map((s) => s.utf8 ?? "").join("").replace(/\s*\n\s*/g, cjk ? "" : " ")),
    }))
    .filter((c) => c.text);
}

function parseTs(s: string): number {
  const m = /(?:(\d+):)?(\d{1,2}):(\d{2})[.,](\d{1,3})/.exec(s);
  if (!m) return 0;
  return Number(m[1] ?? 0) * 3600 + Number(m[2]) * 60 + Number(m[3]) + Number(m[4].padEnd(3, "0")) / 1000;
}

/** VTT / SRT. Bỏ thẻ (<c>, <00:00:01.000>, <i>…); phụ đề tự động kiểu cuộn → bỏ dòng đã hiện ở câu trước. */
export function parseVttSrt(text: string, lang: string): Cue[] {
  const cjk = isCjk(lang);
  const blocks = text.replace(/\r/g, "").split(/\n{2,}/);
  const out: Cue[] = [];
  let prevLines: string[] = [];
  for (const b of blocks) {
    const ls = b.split("\n");
    const ti = ls.findIndex((l) => l.includes("-->"));
    if (ti < 0) continue;
    const [a, z] = ls[ti].split("-->");
    const lines = ls
      .slice(ti + 1)
      .map((l) => l.replace(/<[^>]*>/g, "").replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&nbsp;/g, " ").trim())
      .filter(Boolean);
    const fresh = lines.filter((l) => !prevLines.includes(l));
    prevLines = lines;
    const t = cleanText(fresh.join(cjk ? "" : " "));
    if (!t) continue;
    const start = parseTs(a), end = parseTs(z);
    if (end - start < 0.05) continue; // cue 10ms chuyển tiếp của phụ đề cuộn
    out.push({ start, end, text: t });
  }
  return out;
}

/** Theo đuôi file phụ đề tải về. */
export function parseSubFile(name: string, text: string, lang: string): Cue[] {
  return /\.json3$/i.test(name) ? parseJson3(text, lang) : parseVttSrt(text, lang);
}

/* ───────── Dịch theo đoạn (giữ ngữ cảnh) ───────── */

/** Bỏ nhãn không phải lời trong một câu phụ đề có sẵn ("[music]", ">>", "♪"). */
export function cleanText(s: string): string {
  return s
    .split(/\s+/)
    .map(cleanWord)
    .filter(Boolean)
    .join(" ")
    .trim();
}

/**
 * Gom các câu phụ đề liền nhau thành ĐOẠN để dịch một lần (dịch vụ thấy cả câu/đoạn → dịch tự nhiên, không rời rạc
 * theo mẩu). Đoạn kết thúc ở câu có dấu kết câu, hoặc khi lặng > 2s, đủ 6 câu hay 400 ký tự. Trả về chỉ số câu.
 */
export function translationBlocks(cues: Cue[]): number[][] {
  const blocks: number[][] = [];
  let cur: number[] = [];
  let chars = 0;
  cues.forEach((c, i) => {
    if (cur.length) {
      const prev = cues[cur[cur.length - 1]];
      if (c.start - prev.end > 2 || cur.length >= 6 || chars + c.text.length > 400) {
        blocks.push(cur);
        cur = [];
        chars = 0;
      }
    }
    cur.push(i);
    chars += c.text.length + 1;
    if (SENT_END.test(c.text)) {
      blocks.push(cur);
      cur = [];
      chars = 0;
    }
  });
  if (cur.length) blocks.push(cur);
  return blocks;
}

function escHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

export function unescHtml(s: string): string {
  return s
    .replace(/<[^>]*>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&#x27;/g, "'")
    .replace(/&nbsp;/g, " ")
    .replace(/&amp;/g, "&");
}

/** Một đoạn dạng HTML: mỗi câu bọc `<a i=k>` — dịch vụ (format=html) giữ thẻ nên tách lại được đúng câu. */
export function blockHtml(cues: Cue[], idxs: number[]): string {
  return idxs.map((i, k) => `<a i=${k}>${escHtml(cues[i].text)}</a>`).join(" ");
}

/**
 * Tách bản dịch HTML của một đoạn về từng câu. Chữ nằm ngoài thẻ gộp vào câu trước. Câu bị dịch vụ gộp mất (thiếu thẻ)
 * → null (người gọi tự lùi về cách khác).
 */
export function splitBlockHtml(html: string, n: number): (string | null)[] {
  const out: (string | null)[] = Array.from({ length: n }, () => null);
  const re = /<a\s+i\s*=\s*["']?(\d+)["']?\s*>([\s\S]*?)<\/a>/gi;
  let last = -1;
  let pos = 0;
  let m: RegExpExecArray | null;
  const addTo = (k: number, t: string) => {
    if (k < 0 || k >= n || !t.trim()) return;
    out[k] = ((out[k] ?? "") + " " + t).replace(/\s+/g, " ").replace(/\s+([,.;:!?…])/g, "$1").trim();
  };
  while ((m = re.exec(html))) {
    addTo(last, unescHtml(html.slice(pos, m.index)));
    const k = Number(m[1]);
    addTo(k, unescHtml(m[2]));
    if (k >= 0 && k < n && out[k] === null) out[k] = "";
    last = k;
    pos = m.index + m[0].length;
  }
  addTo(last, unescHtml(html.slice(pos)));
  return out.map((v) => (v ? v : null));
}

/** Chia một bản dịch liền mạch thành `n` phần theo tỉ lệ độ dài câu gốc (ngắt ở dấu cách; CJK theo ký tự). */
export function splitProportional(text: string, weights: number[], lang: string): string[] {
  const n = weights.length;
  if (n <= 1) return [text.trim()];
  const total = weights.reduce((a, b) => a + Math.max(1, b), 0);
  const cjk = isCjk(lang);
  const units = cjk ? Array.from(text.replace(/\s+/g, "")) : text.split(/\s+/).filter(Boolean);
  const out: string[] = [];
  let at = 0;
  let acc = 0;
  for (let i = 0; i < n; i++) {
    acc += Math.max(1, weights[i]);
    const end = i === n - 1 ? units.length : Math.max(at + (units.length - at > n - i - 1 ? 1 : 0), Math.round((acc / total) * units.length));
    out.push(units.slice(at, end).join(cjk ? "" : " "));
    at = end;
  }
  return out;
}

/**
 * Lời bài hát đồng bộ dạng LRC (`[mm:ss.xx] câu`, LRCLIB) → câu phụ đề. Câu kết thúc khi câu sau bắt đầu (tối đa 10s —
 * đoạn nhạc dạo dài không giữ chữ cũ trên hình); dòng trống / chỉ có mốc là chỗ ngắt; bỏ ngoặc 「」 bao cả câu.
 */
export function parseLrc(lrc: string): Cue[] {
  const marks: { t: number; text: string }[] = [];
  for (const line of lrc.split(/\r?\n/)) {
    const times = [...line.matchAll(/\[(\d+):(\d+(?:\.\d+)?)\]/g)];
    if (!times.length) continue;
    const text = line.replace(/\[[^\]]*\]/g, "").trim().replace(/^「(.*)」$/, "$1").trim();
    for (const m of times) marks.push({ t: Number(m[1]) * 60 + Number(m[2]), text });
  }
  marks.sort((a, b) => a.t - b.t);
  const out: Cue[] = [];
  marks.forEach((m, i) => {
    if (!m.text) return;
    const next = marks[i + 1]?.t ?? m.t + 6;
    out.push({ start: m.t, end: Math.max(m.t + 0.5, Math.min(next, m.t + 10)), text: m.text });
  });
  return out;
}

/**
 * Whisper hay trả đoạn dài (gộp 3–4 câu hát / câu nói, 10–15s) → khó đọc, khó khớp hình. Đoạn > 7s mà có nhiều cụm
 * (cách nhau bởi dấu cách / dấu câu) thì chia thành các câu ~3–6s, thời gian chia theo độ dài chữ.
 */
/** Cắt chuỗi tiếng Nhật liền thành các đoạn ~`size` ký tự, ưu tiên ngắt ngay sau trợ từ / dấu câu (±5 ký tự). */
function cjkChunks(text: string, size: number): string[] {
  const t = text.replace(/\s+/g, "");
  const brk = "をにのてがはへとでもね、。";
  const out: string[] = [];
  let at = 0;
  while (t.length - at > size + 5) {
    let cut = at + size;
    for (let d = 0; d <= 5; d++) {
      if (brk.includes(t[at + size + d - 1] ?? "")) { cut = at + size + d; break; }
      if (d && brk.includes(t[at + size - d - 1] ?? "")) { cut = at + size - d; break; }
    }
    out.push(t.slice(at, cut));
    at = cut;
  }
  out.push(t.slice(at));
  return out.filter(Boolean);
}

export function splitLongCues(cues: Cue[], lang: string): Cue[] {
  const cjk = isCjk(lang);
  const out: Cue[] = [];
  for (const c of cues) {
    const dur = c.end - c.start;
    let parts = (cjk ? c.text.split(/(?<=[。！？!?、])|\s+/) : c.text.split(/(?<=[.!?;,])\s+/)).map((p) => p.trim()).filter(Boolean);
    if (dur <= 7) { out.push(c); continue; }
    const len = cjk ? c.text.replace(/\s/g, "").length : c.text.split(/\s+/).length;
    // Chữ ít mà đoạn dài (Whisper gộp cả nhạc dạo / khoảng lặng) → một câu, hiện tối đa 7s (chia ra thì mỗi câu một chữ).
    if (len < (cjk ? 16 : 8)) { out.push({ ...c, end: c.start + 7 }); continue; }
    // Tiếng Nhật viết liền không dấu cách → cắt ~20 ký tự, ngắt sau trợ từ gần nhất.
    if (cjk && parts.length < 2) parts = cjkChunks(c.text, 20);
    if (parts.length < 2) { out.push(c); continue; }
    // Gom các cụm thành câu: mỗi câu ≥ ~3s và ≤ ~6s theo tỉ lệ độ dài chữ.
    const total = parts.reduce((n, p) => n + p.length, 0) || 1;
    const groups: string[][] = [];
    let cur: string[] = [];
    let curLen = 0;
    for (const p of parts) {
      cur.push(p);
      curLen += p.length;
      if ((curLen / total) * dur >= 3) { groups.push(cur); cur = []; curLen = 0; }
    }
    if (cur.length) { if (groups.length && (curLen / total) * dur < 1.5) groups[groups.length - 1].push(...cur); else groups.push(cur); }
    let t = c.start;
    for (const g of groups) {
      const len = g.reduce((n, p) => n + p.length, 0);
      const d = (len / total) * dur;
      out.push({ start: t, end: t + d, text: g.join(cjk ? " " : " ") });
      t += d;
    }
  }
  return out;
}
