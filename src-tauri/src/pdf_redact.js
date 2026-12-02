// Xoá THẬT nội dung PDF (redaction) bằng MuPDF — chạy: mutool run pdf_redact.js <job.json>
// job = { input, output, imageMethod: "remove"|"pixels"|"none", lineArt: bool,
//         marks: [{ page (0-based), rect: [x0, y0, x1, y1] (toạ độ PDF user space, gốc dưới-trái) }] }
// - applyRedactions(blackBoxes = false, …): KHÔNG vẽ ô đen / khung trắng; chữ bị gỡ khỏi nội dung trang theo từng ký
//   tự, ảnh bị xoá hẳn (remove) hoặc xoá điểm ảnh trong vùng (pixels), hình vẽ nằm gọn trong vùng bị xoá (lineArt).
// - Lưu kiểu ghi lại TOÀN BỘ file (không incremental — bản cũ không còn nằm trong file) + garbage=4 (bỏ object thừa,
//   gộp trùng) + clean.
// - Kiểm lại: mở file mới, đếm ký tự / khối ảnh còn trong từng vùng → in JSON kết quả (dòng cuối, tiền tố RESULT:).
"use strict";

var job = JSON.parse(read(scriptArgs[0]));
var IMG = {
  remove: mupdf.PDFPage.REDACT_IMAGE_REMOVE,
  pixels: mupdf.PDFPage.REDACT_IMAGE_PIXELS,
  none: mupdf.PDFPage.REDACT_IMAGE_NONE,
}[job.imageMethod || "remove"];
var LINE = job.lineArt ? mupdf.PDFPage.REDACT_LINE_ART_REMOVE_IF_COVERED : mupdf.PDFPage.REDACT_LINE_ART_NONE;

function toPageSpace(page, rect) {
  // getTransform: không gian trang MuPDF (gốc trên-trái) → PDF user space; cần chiều ngược lại.
  var inv = mupdf.Matrix.invert(page.getTransform());
  return mupdf.Rect.transform(rect, inv);
}

function overlaps(a, b) {
  return a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1];
}

function quadBox(q) {
  return [Math.min(q[0], q[2], q[4], q[6]), Math.min(q[1], q[3], q[5], q[7]), Math.max(q[0], q[2], q[4], q[6]), Math.max(q[1], q[3], q[5], q[7])];
}

// Đếm ký tự (tâm ký tự nằm trong vùng) và khối ảnh chạm vùng.
function count(page, rects) {
  var chars = 0, text = "", images = 0;
  page.toStructuredText("preserve-images").walk({
    onChar: function (c, origin, font, size, quad) {
      var b = quadBox(quad), cx = (b[0] + b[2]) / 2, cy = (b[1] + b[3]) / 2;
      for (var i = 0; i < rects.length; i++) {
        var r = rects[i];
        if (cx >= r[0] && cx <= r[2] && cy >= r[1] && cy <= r[3]) { chars++; text += c; break; }
      }
    },
    onImageBlock: function (bbox) {
      for (var i = 0; i < rects.length; i++) if (overlaps(bbox, rects[i])) { images++; break; }
    },
  });
  return { chars: chars, text: text, images: images };
}

var doc = mupdf.Document.openDocument(job.input);
var byPage = {};
for (var i = 0; i < job.marks.length; i++) {
  var m = job.marks[i];
  (byPage[m.page] = byPage[m.page] || []).push(m.rect);
}
var before = {}, pageRects = {};
for (var p in byPage) {
  var page = doc.loadPage(+p);
  var rects = byPage[p].map(function (r) { return toPageSpace(page, r); });
  pageRects[p] = rects;
  before[p] = count(page, rects);
  for (var k = 0; k < rects.length; k++) {
    var a = page.createAnnotation("Redact");
    a.setRect(rects[k]);
  }
  page.applyRedactions(false, IMG, LINE, mupdf.PDFPage.REDACT_TEXT_REMOVE);
}
doc.save(job.output, "garbage=4,compress=yes,clean=yes");

// Kiểm lại trên file vừa ghi.
var out = mupdf.Document.openDocument(job.output);
var result = { pages: [] };
for (var p2 in pageRects) {
  var after = count(out.loadPage(+p2), pageRects[p2]);
  result.pages.push({ page: +p2, before: before[p2], after: after });
}
print("RESULT:" + JSON.stringify(result));
