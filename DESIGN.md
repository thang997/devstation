---
name: DevStation
description: Workbench mở cả ngày của developer trên Windows — Git, HTTP, SSH, Database, Redis, Registry, PDF, Editor, Video Translate trong các cửa sổ riêng, kiểu IDE.
colors:
  canvas: "#0d1117"
  surface: "#161b22"
  raised: "#21262d"
  well: "#010409"
  line: "#30363d"
  line-muted: "#21262d"
  ink: "#e6edf3"
  ink-muted: "#8b949e"
  primary: "#1f6feb"
  primary-hover: "#1a63d4"
  accent: "#2f81f7"
  selection: "#1f6feb33"
  tab-marker: "#f78166"
  ok: "#3fb950"
  warn: "#d29922"
  danger: "#f85149"
  danger-fill: "#da3633"
  light-canvas: "#f4f5f7"
  light-surface: "#eceef1"
  light-raised: "#e2e5ea"
  light-well: "#ffffff"
  light-line: "#d7dbe1"
  light-ink: "#1b1f24"
  light-ink-muted: "#5a626c"
  light-accent: "#0969da"
  light-tab-marker: "#fd8c73"
  placeholder: "#7d8590"
  light-placeholder: "#6e7781"
  diff-add-light: "#dafbe1"
  diff-del-light: "#ffebe9"
  diff-hunk-light: "#ddf4ff"
  data-blue-light: "#0550ae"
typography:
  title:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "1.5em"
    fontWeight: 600
  body:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.4
  secondary:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "12px"
    fontWeight: 400
  label:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "11px"
    fontWeight: 600
    letterSpacing: "0.5px"
  subtitle:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "14px"
    fontWeight: 600
  badge:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "10px"
    fontWeight: 600
  tag:
    fontFamily: "system-ui, -apple-system, Segoe UI, Noto Sans, sans-serif"
    fontSize: "9px"
    fontWeight: 700
    letterSpacing: "0.4px"
  mono:
    fontFamily: "Cascadia Mono, SF Mono, Menlo, Consolas, DejaVu Sans Mono, Ubuntu Mono, monospace"
    fontSize: "12px"
rounded:
  none: "0px"
  control: "3px"
  pill: "2em"
spacing:
  xs: "4px"
  sm: "6px"
  md: "8px"
  lg: "12px"
  xl: "16px"
components:
  button:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "3px 12px"
  button-hover:
    backgroundColor: "{colors.line}"
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "#ffffff"
    rounded: "{rounded.control}"
    padding: "3px 12px"
  button-primary-hover:
    backgroundColor: "{colors.primary-hover}"
  button-danger:
    backgroundColor: "{colors.danger-fill}"
    textColor: "#ffffff"
    rounded: "{rounded.control}"
    padding: "3px 12px"
  input:
    backgroundColor: "{colors.well}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "4px 8px"
  pane:
    backgroundColor: "{colors.canvas}"
    rounded: "{rounded.none}"
  pane-title:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.ink-muted}"
    typography: "{typography.label}"
    padding: "6px 10px"
  modal:
    backgroundColor: "{colors.surface}"
    rounded: "{rounded.none}"
  badge:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.ink-muted}"
    rounded: "{rounded.pill}"
    padding: "1px 6px"
  list-row-selected:
    backgroundColor: "{colors.selection}"
    padding: "4px 10px"
---

# Design System: DevStation

## Overview

**Creative North Star: "The Night Workbench"**

DevStation là cái bàn làm việc mở từ sáng tới tối, bên cạnh editor: nền tối, dày đặc, mọi dụng cụ nằm đúng chỗ quen thuộc. Hình hài lấy từ GitHub Desktop (bảng màu Primer dark) và bố cục IDE (VS Code, Termius, Navicat): sidebar + thanh tab + vùng làm việc, các khung ghép sát nhau và sát mép cửa sổ. Không có gì để "ngắm"; giao diện lùi lại để dữ liệu (diff, lưới kết quả, terminal, cây key) đứng trước.

Màu là tín hiệu, không phải trang trí. Một màu xanh dương duy nhất cho hành động chính; đỏ dành cho lỗi và môi trường PROD (an toàn, không phải thẩm mỹ); xanh lá / vàng chỉ khi phản ánh trạng thái thật. Mỗi app có icon lucide + một màu riêng — chỉ dùng ở icon app (launcher, màn hình chính, status bar), không loang vào giao diện bên trong.

Mật độ cao là chủ ý: chữ 13px, hàng danh sách 4px đệm, nút 3px×12px. Người dùng là developer quen thuật ngữ, ưu tiên tốc độ và lượng thông tin trên màn hình hơn lời hướng dẫn. Theme sáng là bản dịch trung thành của cùng hệ thống (Primer light, nền xám dịu thay vì trắng gắt), không phải một thiết kế khác.

**Key Characteristics:**
- Tối mặc định, sáng là bản dịch 1-1 qua biến CSS (`:root[data-theme]`).
- Khung vuông ghép sát như IDE; chỉ nút, ô nhập, nhãn nhỏ được bo.
- Một xanh dương cho hành động chính; đỏ = lỗi / PROD; không chấm màu "trang trí".
- Chữ hệ thống 13px, số tabular, monospace chỉ cho mã / dữ liệu / đường dẫn.
- Phẳng: chiều sâu bằng các bậc nền, bóng chỉ cho lớp nổi (menu, dropdown, modal).
- Mọi nút có chữ đều có icon lucide đứng trước.

## Colors

Bảng Primer dark: các bậc xám-xanh lạnh làm nền, một xanh dương bão hoà làm hành động, đỏ/xanh lá/vàng làm tín hiệu.

### Primary
- **Commit Blue** (`primary`): nút chính (Commit, Pull, Bắt đầu, Lưu trong modal), thanh tiến trình, viền focus dropdown. Mỗi màn hình chỉ MỘT nút chính đặc màu này.
- **Focus Blue** (`accent`): vòng focus bàn phím 2px, viền ô nhập khi focus, hàng menu chuột phải khi rê.
- **Selection Wash** (`selection`): nền hàng đang chọn (sidebar, cây, picker, launcher).

### Secondary
- **Tab Coral** (`tab-marker`, biến `--tab-marker`; sáng `light-tab-marker`): gạch chân 2px của tab / sub-tab đang mở. Chỉ dùng cho vị trí "đang ở đây", không dùng cho hành động.

### Neutral
- **Night Canvas** (`canvas`): nền vùng nội dung, khung `.pane`, modal body.
- **Panel Slate** (`surface`): sidebar, dải tiêu đề `.pane-title`, status bar, menu nổi.
- **Raised Slate** (`raised`): nền nút thường, hover hàng, badge.
- **Well Black** (`well`): nền ô nhập, terminal, xterm (sâu hơn canvas một bậc). Sáng: trắng (`light-well`).
- **Hairline** (`line`): mọi viền 1px — khung, ô nhập, nút, đường ngăn.
- **Ink** / **Ink Muted** (`ink`, `ink-muted`): chữ chính / chữ phụ, nhãn, gợi ý.

### Signal
- **Ok Green** (`ok`): thành công, nhãn DEV, tunnel đang chạy, bước đã xong.
- **Caution Amber** (`warn`): cảnh báo không chặn (thành công một phần, thiếu cấu hình), nhãn STAGING.
- **Alarm Red** (`danger`, `danger-fill`): lỗi, nhãn và nền hàng PROD, nút / mục menu xoá. Màu riêng của app (icon launcher) KHÔNG được trùng các màu tín hiệu này.

### Diff & dữ liệu
Màu riêng cho nội dung dữ liệu, có bản cho cả hai theme (khai báo trong khối `:root[data-theme="light"]` cạnh quy tắc dùng chúng):
- Dòng thêm / xoá trong diff: tối `#2ea0433d` / `#f851493d`; sáng `diff-add-light` / `diff-del-light`. Dấu +/− và chữ trạng thái file (A/M/D/R) dùng `var(--ok)` / `var(--warn)` / `var(--danger)` / `var(--accent)`, không đặt cứng.
- Dòng hunk, ref nhánh, khoá JSON: tối `#79c0ff`; sáng `data-blue-light` trên nền `diff-hunk-light`.
- Tô cú pháp: biến `--hl-*` (GitHub dark / light).
- Chữ gợi ý trong ô nhập: tối `placeholder` (5,5:1), sáng `light-placeholder` (4,55:1).

### Named Rules
**The One Blue Rule.** Mỗi màn hình chỉ có một khối xanh đặc: nút hành động chính. Lựa chọn đang bật (segmented, tab) dùng nền chọn trung tính hoặc gạch chân, không dùng nền xanh đặc.

**The Red Means Danger Rule.** Đỏ chỉ cho lỗi và PROD. Cảnh báo / thành công một phần dùng vàng. Hỏi xác nhận dùng `confirmDialog`, không dùng khung đỏ.

**The No Decorative Dot Rule.** Chấm màu chỉ khi phản ánh trạng thái thật (tunnel chạy / dừng). Host, kết nối dùng icon trung tính + nhãn chữ DEV / STAGING / PROD.

## Typography

**Body Font:** chữ hệ thống (`system-ui`, Segoe UI trên Windows).
**Mono Font:** Cascadia Mono (Consolas, Menlo, DejaVu Sans Mono dự phòng).

**Character:** chữ hệ thống cho cảm giác "ứng dụng của máy", không phải trang web; monospace chỉ xuất hiện khi nội dung là mã, đường dẫn, SHA, lệnh, dữ liệu.

### Hierarchy
- **Title** (600, ~1.5em): tiêu đề màn hình chào / màn hình một trang (`.welcome h1`, `.webtr-box h2`) kèm icon app.
- **Body** (400, 13px): mặc định toàn app, nút, ô nhập, hàng danh sách.
- **Secondary** (400, 12px): status bar, thông báo phụ, hint dưới trường, log Output.
- **Label** (600, 11px, 0.5px): dải `.pane-title`, `.side-head`, `.field-cap` (12px), nhóm trong picker.
- **Subtitle** (600, 14px): tiêu đề nhỏ trong khung, ô tìm của launcher.
- **Badge** (600, 10px): số đếm, nhãn trạng thái nhỏ (`.badge`, `.rjson-badge`, số trên icon).
- **Tag** (700, 9px, 0.4px, viền currentColor): nhãn DEV / STAGING / PROD, PROD tag.

### Named Rules
**The Tabular Rule.** `body { font-variant-numeric: tabular-nums }` — số đổi không làm chữ nhảy; nhãn nút đổi trạng thái dùng `<Swap>` để giữ bề rộng.

**The Mono Is Data Rule.** Monospace chỉ cho mã / đường dẫn / lệnh / dữ liệu, không dùng làm "phong cách kỹ thuật" cho chữ thường.

## Layout

Khung IDE: thanh tab (34px) + sidebar 260px thu gọn được (Ctrl+B) + vùng làm việc; panel Output dưới; status bar 24px. Mỗi app một cửa sổ Windows. Nội dung tab: `.view` đệm 8px, các khung `.pane` cách nhau 8px trong `.split`, khối lớn kéo giãn bằng splitter (double-click về mặc định, nhớ localStorage).

Màn hình một trang dạng form (Web Translate, Video Translate, màn hình chính PDF/Editor): **một cột giữa tối đa ~760px**, đệm 28px trên, nhãn nằm TRÊN trường (`.field` + `.field-cap`), các trường cùng hàng xếp ngang bằng `flex-wrap`.

Thang khoảng cách: 4 / 6 / 8 / 12 / 16px. Hàng danh sách 4px×10px; gap trong toolbar 6px; giữa các nhóm 12px.

### Named Rules
**The No Layout Shift Rule.** Đổi giá trị không đổi bố cục: Picker có `min-width` theo mục dài nhất, nhãn nút đổi trạng thái chồng bằng `<Swap>`, vùng tiến trình giữ chỗ.

**The Hidden Tab Rule.** Tab ẩn dùng `content-visibility: hidden`, không `display: none`; mỗi tab là `memo` để chuyển tab không vẽ lại.

## Elevation & Depth

Phẳng. Chiều sâu ở trạng thái nghỉ đến từ các bậc nền (well → canvas → surface → raised) và viền tóc 1px. Bóng chỉ dành cho lớp NỔI tách khỏi mặt phẳng: dropdown / menu chuột phải / modal / launcher.

### Shadow Vocabulary
- **Float** (`var(--shadow-float)`: tối `0 8px 24px #010409cc`, sáng `0 8px 24px #8c959f40`): picker menu, menu chuột phải, gợi ý SQL, toast.
- **Overlay** (`var(--shadow-overlay)`: tối `0 12px 48px #000a`, sáng `0 12px 48px #1f232866`): modal; launcher dùng `0 16px 48px #010409cc, 0 0 0 1px #30363d80`.
- **Focus ring** (`box-shadow: 0 0 0 2px var(--accent)`): chỉ `:focus-visible` (bàn phím); bấm chuột không vẽ vòng.

### Named Rules
**The Flat At Rest Rule.** Khung, pane, card không có bóng. Bóng chỉ khi một lớp nổi lên trên lớp khác.

## Shapes

**Khung chứa không bo** (`0px`): `.pane`, `.modal`, `.error-box`, `.inline-panel`, thẻ ở màn hình chính, lớp phủ kéo-thả, toast — vì chúng ghép sát nhau và sát mép cửa sổ như IDE. **Chỉ nút, ô nhập và nhãn nhỏ bo 3px.** Badge / tag tròn kiểu pill `2em`. Viền luôn 1px `line`.

### Named Rules
**The Square Container Rule.** Thứ gì chứa thứ khác thì vuông; thứ gì bấm hoặc gõ được thì bo 3px. Không có ngoại lệ "card bo góc".

**The No Side Stripe Rule.** Không dùng sọc màu 2px+ bên cạnh dòng / khung làm điểm nhấn (trừ dấu hiệu chọn / PROD dạng inset 2px của hàng sidebar).

## Components

### Buttons
- **Shape:** bo nhẹ (3px), viền 1px, đệm 3px×12px, chữ 500.
- **Default:** nền `raised`, viền `line`; hover nền `line`, viền xám.
- **Primary:** nền Commit Blue, chữ trắng, không viền — một nút mỗi màn hình.
- **Danger:** nền đỏ đặc cho hành động xoá đã xác nhận; nút icon xoá chỉ chữ đỏ, hover nền đỏ.
- **Disabled:** mờ 0.5; nút chính / nguy hiểm bị khoá chuyển hẳn sang nền xám (không phủ mờ màu).
- **Icon:** mọi nút có chữ có icon lucide đứng trước (OK→Check, Huỷ→X, Lưu→Save, Xoá→Trash2, Thêm→Plus, Sửa→Pencil, Làm mới→RefreshCw, Chạy→Play, Copy→Copy…). Nút chỉ icon (`.icon-btn`) không nền, có `title` + `aria-label`.

### Segmented control (`.ax-seg`)
- Hàng nút liền nhau chung viền, góc ngoài bo 3px. Mục đang chọn dùng nền chọn trung tính + chữ đậm (The One Blue Rule), không nền xanh đặc.

### Inputs / Fields
- **Style:** nền `well` (theo theme), viền 1px `line`, bo 3px, đệm 4px×8px.
- **Focus:** viền đổi sang `accent`, không glow.
- **Field:** `.field` = nhãn `.field-cap` (12px, 600, muted) ở trên + control; Picker thay `<select>` native.

### Pane (khung nội dung)
- Vuông, nền canvas, viền 1px; đầu khung là dải `.pane-title` (nền surface, chữ 11px đậm muted, viền dưới).

### Navigation
- **Thanh tab:** tab muted, tab đang mở nền surface + gạch chân Tab Coral 2px; tab PROD gạch chân đỏ. ←/→ chuyển, Delete đóng.
- **Sidebar:** hàng 4px×10px, chọn = Selection Wash, PROD = nền đỏ nhạt + nhãn chữ; click = chọn, double-click / Enter = mở, F2 đổi tên.
- **Launcher (Ctrl+G):** hộp 600px nổi, ô tìm 14px, mục đang chọn Selection Wash, ↑/↓ tự cuộn.

### Feedback
- **Lỗi:** `.error-box` (nền đỏ 10%, viền đỏ 30%, chữ đỏ nhạt, vuông), hiển thị tại chỗ, không popup.
- **Cảnh báo / thông tin:** dòng chữ nhỏ có icon (`.webtr-msg`, vàng `webtr-warn` / xanh `webtr-ok`).
- **Loading:** một kiểu vòng xoay duy nhất `.spinner` (16px; 12px trong nút / hàng) qua `<Loading>` / `<Spinner>`.
- **Tiến trình:** `.update-bar` 6px, phần chạy màu primary; không biết % thì chạy vòng lặp.
- **Copy:** mọi nút Copy gọi `copyText` → toast "Copied to clipboard" phía trên status bar.

### Modal
- Vuông, nền surface, đầu `.modal-head` nền canvas chữ 600, thân nền canvas đệm 14px; Esc đóng, giữ Tab trong modal. Modal của app chỉ phủ vùng app.

## Do's and Don'ts

### Do:
- **Do** dùng biến CSS (`var(--bg-1)`, `var(--line)`…) cho mọi màu nền/viền/chữ — theme sáng chỉ đổi biến.
- **Do** đặt icon lucide trước chữ của mọi nút, mọi mục menu chuột phải.
- **Do** giữ khung vuông, nút / ô nhập bo 3px.
- **Do** để lỗi tại chỗ (`.error-box`), cảnh báo bằng vàng, xác nhận bằng `confirmDialog`.
- **Do** gắn PROD bằng nhãn chữ + nền đỏ nhạt + hỏi lại trước thao tác ghi.
- **Do** dùng một cột giữa ≤760px + nhãn trên trường cho màn hình một trang dạng form.
- **Do** dựng màn hình chào của app bằng `<Welcome>` (`src/shell/Welcome.tsx`: `<AppIcon>` + tên + một dòng mô tả + hàng nút); màn hình chính PDF/Editor (`.pdf-home`) cũng dùng `<AppIcon>`.
- **Do** gắn môi trường bằng `EnvTag` / `EnvPicker` (`src/shell/env.tsx`) — mọi app dùng ba mức DEV / STAGING / PROD.
- **Do** để `.error-box` tự vẽ icon cảnh báo (CSS `::before`), không chèn icon trong JSX.
- **Do** ghi phím tắt mới vào bảng chung `ShortcutsSheet` (F1).

### Quy ước khi viết phần mới
- **Giá trị:** chỉ dùng màu, cỡ chữ (9 / 10 / 11 / 12 / 13 / 14px, tiêu đề 1.5em), khoảng cách (4 / 6 / 8 / 12 / 16px), bo góc (0 / 3px / 2em) và bóng (`--shadow-float`, `--shadow-overlay`) đã khai báo ở trên; màu luôn qua biến CSS. Giá trị mới dùng ở ≥2 chỗ → thêm biến + ghi vào tệp này.
- **Thành phần dùng chung (tái sử dụng trước khi tạo mới):** `Modal`, `confirmDialog`, `Picker`, `Combo`, `ContextMenu`, `Loading` / `Spinner`, `Swap`, `Splitter`, `TabbedLayout`, `copyText` (toast), `listNav` / `rowKey`, `AppIcon` — đều ở `src/shell/`; lớp CSS chung ở `src/styles.css` (`.pane`, `.side-item`, `.tree-row`, `.toolbar`, `.form`, `.field`, `.error-box`, `.env-tag` / `.prod-tag`, `.badge`).
- **Trạng thái bắt buộc cho mỗi thành phần tương tác:** bình thường, rê chuột (`--bg-3`), đang chọn (`--sel`; hàng PROD đang chọn giữ sắc đỏ + vạch trong 2px), focus bàn phím (`:focus-visible` vòng 2px `--accent`; phần tử không phải `button` thì có `role` + `tabIndex={0}` + Enter/Space), vô hiệu (mờ 0.5, nút chính/nguy hiểm chuyển xám), đang tải (`<Spinner />` thay icon trong nút, `<Loading />` cho vùng), lỗi (`.error-box` tại chỗ), trống (`.empty` hoặc `muted small pad` trong sidebar).
- **Chân form / hộp thoại:** `[Thử kết nối]` bên trái, khoảng giãn, rồi `[Xoá]` (khi đang sửa) · `[Huỷ]` · `[nút chính]` — nút Huỷ luôn đứng TRƯỚC nút chính, nút chính luôn cuối cùng.
- **PROD:** mọi hàng thuộc PROD (kể cả con của thư mục PROD) tô nền đỏ nhạt (`.prod`), có nhãn chữ; thao tác ghi lên PROD hỏi bằng `confirmDialog` (không dùng khung đỏ báo lỗi).
- **Cỡ cửa sổ:** app desktop, cửa sổ tối thiểu 960×600 — không có mốc màn hình di động. Dưới ~1100px: sidebar thu gọn được (Ctrl+B), các cột kéo giãn bằng `Splitter` và nhớ kích thước; màn hình form một cột giữ tối đa 760px; hàng nút dùng `flex-wrap`.
- **Chữ hiển thị:** câu hướng dẫn / thông báo viết câu thường, ngắn, nói rõ việc gì xảy ra và làm gì tiếp; thuật ngữ kỹ thuật giữ tiếng Anh (Commit, Tunnel, HOSTS…); mọi chuỗi qua `tr()` + có ở cả `en.json` / `vi.json`. Tiếng Việt: ngày giờ `dd/MM/yyyy HH:mm` (`toLocaleString()` theo ngôn ngữ đang chọn), số dùng dấu chấm ngăn hàng nghìn và dấu phẩy thập phân, tiền tệ `1.234.000 ₫`; số luôn `tabular-nums`.

### Don't:
- **Don't** đặt cứng mã màu của theme tối (vd. `#010409`) trong quy tắc dùng chung — theme sáng sẽ hỏng.
- **Don't** dùng emoji / ký tự Unicode làm icon (chỉ ✓ / ⚠ / ✗ trong chuỗi trạng thái thuần chữ).
- **Don't** dùng nhiều hơn một khối xanh đặc trên một màn hình.
- **Don't** dùng chấm màu cố định làm "trạng thái" khi nó không phản ánh trạng thái thật.
- **Don't** bo góc khung chứa, thêm bóng cho khung ở trạng thái nghỉ, hay dùng sọc màu bên cạnh làm điểm nhấn.
- **Don't** viết chuỗi giao diện thẳng trong code — thêm khoá vào cả `en.json` và `vi.json`.
