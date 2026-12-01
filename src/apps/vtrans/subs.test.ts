import { describe, expect, it } from "vitest";
import { assTime, blockHtml, buildCues, punctuate, cleanWord, iso3, parseJson3, parseLrc, parseSubFile, splitLongCues, parseVttSrt, splitBlockHtml, splitProportional, srtTime, toAss, toSrt, toTxt, translationBlocks, wrap, type Word } from "./subs";

const W = (w: string, s: number, e: number): Word => ({ w, s, e });

describe("subs", () => {
  it("gộp từ thành câu, ngắt khi lặng lâu", () => {
    const cues = buildCues([W("hello", 0.5, 0.9), W("world", 1.0, 1.4), W("again", 3.0, 3.5)], "en");
    expect(cues.map((c) => c.text)).toEqual(["Hello world.", "Again."]); // Vosk không có dấu câu → punctuate chấm câu + viết hoa
    expect(cues[0].start).toBe(0.5);
    expect(cues[0].end).toBeCloseTo(1.8);
    expect(cues[1].end).toBeCloseTo(3.9);
  });
  it("tiếng Nhật nối liền, ngắt theo số ký tự", () => {
    const ws = Array.from({ length: 30 }, (_, i) => W("あい", i * 0.2, i * 0.2 + 0.15));
    const cues = buildCues(ws, "ja");
    expect(cues[0].text).not.toContain(" ");
    expect(cues.every((c) => c.text.length <= 24)).toBe(true);
  });
  it("không đè câu sau", () => {
    const cues = buildCues([W("a", 0, 0.5), W("b", 1.3, 1.6)], "en");
    expect(cues[0].end).toBeLessThan(cues[1].start);
  });
  it("định dạng thời gian", () => {
    expect(srtTime(3725.5)).toBe("01:02:05,500");
    expect(assTime(3725.5)).toBe("1:02:05.50");
  });
  it("SRT / TXT song ngữ", () => {
    const cues = [{ start: 0, end: 1, text: "hello", trans: "xin chào" }];
    expect(toSrt(cues, "both")).toBe("1\n00:00:00,000 --> 00:00:01,000\nhello\nxin chào\n");
    expect(toSrt(cues, "trans")).toContain("\nxin chào\n");
    expect(toTxt(cues, "orig")).toBe("hello\n");
  });
  it("ngắt dòng", () => {
    expect(wrap("こんにちは世界", "ja", 4)).toEqual(["こんにち", "は世界"]);
    expect(wrap("one two three four five six", "en", 6).every((l) => l.length <= 12)).toBe(true);
  });
  it("ASS: song ngữ, escape ngoặc", () => {
    const ass = toAss([{ start: 0, end: 2, text: "a {b}", trans: "c" }], { width: 1280, height: 720, origLang: "en", transLang: "vi", pick: "both" });
    expect(ass).toContain("PlayResX: 1280");
    expect(ass).toContain("Dialogue: 0,0:00:00.00,0:00:02.00,Trans,,0,0,0,,{\\rOrig}a (b)\\N{\\rTrans}c");
    expect(iso3("ja")).toBe("jpn");
  });
  it("json3 phụ đề tự động (mốc từng từ) → gộp câu", () => {
    const j = { events: [{ tStartMs: 0, dDurationMs: 3000, segs: [{ utf8: "hello" }, { utf8: " world", tOffsetMs: 400 }] }, { tStartMs: 1000, segs: [{ utf8: "\n" }] }, { tStartMs: 4000, dDurationMs: 2000, segs: [{ utf8: "again" }, { utf8: " friends", tOffsetMs: 300 }] }] };
    expect(parseJson3(JSON.stringify(j), "en").map((c) => c.text)).toEqual(["Hello world.", "Again friends."]);
  });
  it("json3 phụ đề thủ công: mỗi sự kiện một câu", () => {
    const j = { events: [{ tStartMs: 1200, dDurationMs: 2160, segs: [{ utf8: "All right, so here\nwe are" }] }] };
    expect(parseJson3(JSON.stringify(j), "en")).toEqual([{ start: 1.2, end: 3.36, text: "All right, so here we are" }]);
  });
  it("VTT cuộn bỏ dòng lặp, SRT tiếng Nhật nối liền", () => {
    const vtt = ["WEBVTT", "", "00:00:00.000 --> 00:00:02.000", "<c>hello</c> there", "", "00:00:02.000 --> 00:00:02.010", "hello there", "", "00:00:02.010 --> 00:00:04.000", "hello there", "how are you"].join("\n");
    expect(parseVttSrt(vtt, "en").map((c) => c.text)).toEqual(["hello there", "how are you"]);
    const srt = ["1", "00:00:01,500 --> 00:00:03,000", "こんにちは", "世界", "", "2", "00:01:00,000 --> 00:01:02,000", "さようなら"].join("\r\n");
    const s = parseSubFile("video.ja.srt", srt, "ja");
    expect(s.map((c) => [c.start, c.text])).toEqual([[1.5, "こんにちは世界"], [60, "さようなら"]]);
  });
  it("bỏ nhãn không phải lời", () => {
    expect(cleanWord(" [music]")).toBe("");
    expect(cleanWord(">> [singing]")).toBe("");
    expect(cleanWord(">> hello")).toBe("hello");
    expect(cleanWord("♪")).toBe("");
  });
  it("ngắt ở cuối câu, buộc ngắt thì lùi về dấu phẩy", () => {
    const words = "I came back home. Boots full of water and mud, could not run anymore and then I walked far far away".split(" ").map((w, i) => W(w, i * 0.3, i * 0.3 + 0.25));
    const cues = buildCues(words, "en");
    expect(cues[0].text).toBe("I came back home.");
    expect(cues[1].text.endsWith(",")).toBe(true);
  });
  it("gom đoạn theo câu + tách bản dịch HTML", () => {
    const c = (t: string, s: number) => ({ start: s, end: s + 1, text: t });
    const cues = [c("You said, child,", 0), c("don't forget.", 1), c("Mama.", 2)];
    expect(translationBlocks(cues)).toEqual([[0, 1], [2]]);
    expect(blockHtml(cues, [0, 1])).toBe("<a i=0>You said, child,</a> <a i=1>don't forget.</a>");
    expect(splitBlockHtml("<a i=0>Bạn nói, con à,</a> <a i=1>đừng quên &amp; nhớ</a>.", 2)).toEqual(["Bạn nói, con à,", "đừng quên & nhớ."]);
    expect(splitBlockHtml("<a i=0>gộp hết</a>", 2)).toEqual(["gộp hết", null]);
    expect(splitProportional("một hai ba bốn", [1, 1], "vi")).toEqual(["một hai", "ba bốn"]);
  });
  it("tự chấm câu cho chữ không dấu (Vosk) theo khoảng lặng", () => {
    const ws = [W("oh", 0, 0.3), W("i'm", 1.0, 1.2), W("sorry", 1.25, 1.6), W("we're", 1.65, 1.9), W("closed", 1.95, 2.3)];
    expect(punctuate(ws, "en").map((w) => w.w)).toEqual(["Oh.", "I'm", "sorry", "we're", "closed."]);
    expect(buildCues(ws, "en").map((c) => c.text)).toEqual(["Oh. I'm sorry we're closed."]); // câu quá ngắn gộp vào câu sau
    expect(punctuate([W("Hello,", 0, 1), W("you", 2, 3)], "en").map((w) => w.w)).toEqual(["Hello,", "you"]);
  });

  it("đọc lời LRC (LRCLIB)", () => {
    const c = parseLrc(["[00:06.41] 「さくら さくら 会いたいよ」", "[00:11.97] だいじょうぶ もう泣かないで", "[00:30.00]", "[00:42.41] ここに"].join("\n"));
    expect(c.map((x) => x.text)).toEqual(["さくら さくら 会いたいよ", "だいじょうぶ もう泣かないで", "ここに"]);
    expect(c[0].start).toBeCloseTo(6.41);
    expect(c[0].end).toBeCloseTo(11.97);
    expect(c[1].end).toBeCloseTo(21.97); // tối đa 10s
  });

  it("chia đoạn Whisper quá dài", () => {
    const c = splitLongCues([{ start: 68.4, end: 83.4, text: "桜並木を抜けてゆき よく遊んだ川面の 上の空の光る方へと もう会えなくなるけど 寂しいけど 平気だよ" }], "ja");
    expect(c.length).toBeGreaterThan(2);
    expect(c[0].start).toBeCloseTo(68.4);
    expect(c[c.length - 1].end).toBeCloseTo(83.4);
    const short = splitLongCues([{ start: 0, end: 30, text: "桜 桜 会いたいよ" }, { start: 30, end: 33, text: "a b" }], "ja");
    expect(short.map((x) => x.text)).toEqual(["桜 桜 会いたいよ", "a b"]); // chữ ít → không chia
    expect(short[0].end).toBe(7);
    const text = "桜並木を抜けてゆき横遊んだ川面の上の空の光る方へともう会えなくなるけど";
    const glued = splitLongCues([{ start: 68, end: 83, text }], "ja");
    expect(glued.length).toBeGreaterThanOrEqual(2);
    expect(glued.map((x) => x.text).join("")).toBe(text);
  });
});
