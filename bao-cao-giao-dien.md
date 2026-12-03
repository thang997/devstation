# Báo cáo giao diện DevStation

**Thời điểm:** 03/12/2026 · **Chế độ:** kiểm tra (đã có DESIGN.md, không có thay đổi giao diện nào chưa commit) · **Phạm vi:** toàn bộ `src/`

**Cách kiểm tra:**
- Bộ dò tự động của impeccable (`impeccable detect --json src`).
- Quét thủ công màu cứng theo theme, độ tương phản (tính bằng công thức WCAG), khả năng dùng bàn phím, nhãn của nút icon, emoji và icon.
- Một agent riêng đánh giá thiết kế (Nielsen, tải nhận thức, tính nhất quán giữa các app), chạy độc lập với bộ dò.

**Giới hạn:** chưa chụp màn hình app đang chạy. Bản cài đang mở và app chỉ cho chạy một bản cùng lúc, nên chưa kiểm được trên màn hình thật. Mọi nhận định dưới đây đều đã kiểm trong mã nguồn.

## Tóm tắt

### Điểm kỹ thuật (audit)

| # | Hạng mục | Điểm | Phát hiện chính |
|---|---|---|---|
| 1 | Khả năng truy cập | 3/4 | Theme sáng: chữ trạng thái Git và chữ gợi ý (placeholder) có độ tương phản 2,3–3,0:1 |
| 2 | Hiệu năng | 4/4 | Hàng memo, ảo hoá, splitter `live`, tab ẩn bằng `content-visibility` (đọc mã, chưa đo trên máy) |
| 3 | Theme | 3/4 | Token dùng rộng rãi; còn khoảng 10 màu cứng tối ưu cho nền tối, chưa có bản cho theme sáng |
| 4 | Bố cục theo cỡ cửa sổ | 3/4 | App desktop, cửa sổ tối thiểu 960×600; không cần mốc màn hình di động |
| 5 | Tính toàn vẹn khi triển khai | 2/4 | Nhiều chỗ lệch giữa các app: icon màn hình chào, cách đánh dấu PROD, chân form, khung hỏi xác nhận |
| | **Tổng** | **15/20** | **Tốt**: cần xử lý hạng mục yếu |

### Điểm Nielsen (đánh giá thiết kế)

29/40. Thấp nhất là **Nhất quán** (2/4) và **Trợ giúp** (2/4).

### Số lỗi theo mức độ

| Mức | Số lỗi | Ý nghĩa |
|---|---|---|
| Cao | 2 | Ảnh hưởng an toàn PROD hoặc nhận diện app |
| Trung bình | 7 | Lệch chuẩn DESIGN.md, có thể dùng tạm |
| Thấp | 6 | Hoàn thiện |

## Bảng lỗi

| Mức | Vị trí | Mô tả | Vi phạm | Lệnh gợi ý |
|---|---|---|---|---|
| Cao | `src/apps/http/index.tsx:455`, `:498` | Thư mục PROD của HTTP chỉ có nhãn `PROD` 9px. Hàng `tree-row` không tô nền đỏ, request bên trong thư mục PROD không có dấu hiệu gì. Dễ gửi nhầm request lên PROD khi nhìn cây. | Nguyên tắc 2 "PROD nhận ra ngay ở mọi nơi"; quy ước hàng PROD tô nền đỏ nhạt | `harden` |
| Cao | `src/apps/http/index.tsx:1152`, `redis/index.tsx:849`, `ssh/index.tsx:1265`, `registry/index.tsx:820`, `db/index.tsx:4454` | Icon màn hình chào khác icon trong launcher: HTTP dùng `Zap` (là icon của Redis), Redis dùng `Database`, SSH dùng `Monitor` (launcher `SquareTerminal`), Registry dùng `Package` (launcher `Container`), DB dùng `Database` thay vì `DbIcon`. Icon cũng không mang màu của app. | Quy ước "icon màn hình chính của app = icon + màu của app trong launcher" | `polish` (lấy `iconNode` từ `registry.ts`) |
| Trung bình | `src/apps/db/index.tsx:1972-1977` | Hỏi xác nhận chạy câu ghi trên PROD dùng khung đỏ `.error-box` cùng nút `primary danger`. | Quy tắc Red Means Danger: hỏi xác nhận dùng `confirmDialog`, không dùng khung đỏ; không dùng `primary danger` | `harden` |
| Trung bình | `src/apps/git/git.css:203-209`, `:131`, `:135` | Chữ trạng thái A/M/D/R và dấu +/− trong diff đặt cứng màu của theme tối (`#3fb950`, `#d29922`, `#f85149`, `#58a6ff`). Ở theme sáng độ tương phản chỉ 2,3–3,1:1 (cần 4,5:1). | Không đặt cứng màu theme tối; WCAG 1.4.3 | `polish` (đổi sang `var(--ok/--warn/--danger/--accent)`) |
| Trung bình | `src/styles.css:60` | Chữ gợi ý ở theme sáng `#8c959f` trên nền trắng: 3,04:1. DESIGN.md yêu cầu ≥ 4,5:1 (theme tối đạt 5,5:1). | WCAG 1.4.3; quy ước chữ gợi ý ≥ 4,5:1 | `polish` |
| Trung bình | `src/styles.css:509` | `button.link:hover` đặt cứng `#79c0ff`. Ở theme sáng độ tương phản 1,78:1, gần như không đọc được. | Không đặt cứng màu theme tối | `polish` |
| Trung bình | `db/index.tsx:609-614`, `redis/index.tsx:380-384`, `registry/index.tsx:322-335`, `ssh/index.tsx:731-733` | Chân form kết nối mỗi app một kiểu. DB/Redis/Registry có [Test] [Xoá] [Lưu] nhưng không có Huỷ; SSH có [Huỷ] [Lưu]. Icon nút Test cũng khác: DB dùng `Zap`, Redis/Registry dùng `Plug`. | Nguyên tắc 4 "cùng hành động cùng hình dạng"; Thử→Plug | `extract` |
| Trung bình | `git/RepoSettings.tsx:175-176`, `redis/index.tsx:801-802` | Nút chính đứng trước nút Huỷ. Mọi chỗ khác, kể cả `confirmDialog`, đặt Huỷ trước, nút chính sau. | Nhất quán vị trí nút | `polish` |
| Trung bình | `db/index.tsx:4408`, `git/DiffParts.tsx:109`, `:130` | Phần tử bấm được chỉ dùng được bằng chuột: mở/gập bảng trong Struct sync, mở thông tin commit, copy hash. Là `div`/`span` có `onClick`, không có `tabIndex`/`role`. | Quy ước điều hướng bàn phím; WCAG 2.1.1 | `harden` |
| Thấp | `ssh/index.tsx:472`, `http/index.tsx:312`, `ssh/index.tsx:671`, `git/index.tsx:1497` | Chuỗi viết cứng: placeholder tiếng Việt (`vd. prod-web`, `… hoặc …`) vẫn hiện khi giao diện ở tiếng Anh. (`HOSTS`/`COLLECTIONS` là thuật ngữ cố ý giữ tiếng Anh, nhưng nên đi qua `tr()` cho nhất quán.) | Không viết chuỗi giao diện thẳng trong code | `clarify` |
| Thấp | `editor/index.tsx:44` | Nút "Don't save" không có icon. | Mọi nút có chữ đều có icon | `polish` |
| Thấp | `ssh/index.tsx:676` | Nút duyệt file của SSH dùng `FileUp`; quy ước là `FolderOpen` (DB/Git/Redis đã đúng). | Duyệt file→FolderOpen | `polish` |
| Thấp | `styles.css:191`, `:252` | Gạch chân tab đang mở đặt cứng `#f78166` thay vì token (đã có `tab-marker` trong DESIGN.md nhưng chưa có biến CSS). | Dùng biến CSS cho mọi màu | `extract` |
| Thấp | `pdf.css:45`, `pdf.css:173`, `registry.css:29`, `ssh.css:252`, `ssh.css:258`, `styles.css:579` | Nhãn tròn viết bằng 8/10/12px thay vì `2em`; `.rjson-badge` và `kbd` bo 4px thay vì 3px. Nhìn gần giống nhau nhưng lệch thang bo góc. | Thang bo góc 0 / 3px / 2em | `extract` |
| Thấp | `ssh.css:118` | Chữ 8px (biểu tượng file terminal trong SFTP) dưới mức đọc được, kể cả với thang 9px của nhãn. | Thang cỡ chữ | `typeset` |

## Quan sát thêm (không tính là lỗi)

- **Ba kiểu màn hình chào:**
  - `.welcome` với `h1` cho Git/DB/HTTP/SSH/Redis/Registry/Tools.
  - `.pdf-home` cho PDF/Editor.
  - `.webtr-box` cho Translate/VTrans.
  - Nên chọn một kiểu cho màn hình chào của app quản lý kết nối.
- **Hai mô hình môi trường:**
  - DB/Redis/Registry dùng `env` ba mức DEV/STAGING/PROD.
  - SSH/HTTP chỉ có cờ `prod` bật/tắt.
  - Cùng một server có thể mang hai kiểu nhãn ở hai app.
- **`.error-box` không theo một kiểu:** khoảng một nửa có icon `TriangleAlert`, một nửa không.
- **Sidebar HTTP** có 5 nút chỉ-icon liền nhau. Ba nút import có thể gộp vào một menu.
- **Trùng định nghĩa CSS:** `.side-item.sel` khai báo hai lần (`styles.css:158`, `:314`); `.redis-offline` trùng `.conn-offline`.
- **Màu app:**
  - Redis dùng `#f85149`, trùng màu nguy hiểm.
  - HTTP và Editor cùng `#3fb950`.
- **Chưa có bảng phím tắt chung:** F2/Delete/Space phải tự thử mới biết chạy ở đâu.

## Bộ dò tự động của impeccable

85 cảnh báo, đều ở mức nhắc nhở (advisory):
- 48 màu không có trong DESIGN.md.
- 27 cỡ chữ ngoài thang.
- 10 bo góc ngoài thang.

Đã đối chiếu từng nhóm:
- Phần lớn màu nằm trong khối `:root[data-theme="light"]` (bản theme sáng của diff, ref, JSON) hoặc là bóng đổ, chữ trắng trên nút xanh/đỏ, màu tô cú pháp. Đây là chủ ý, chỉ là DESIGN.md chưa ghi.
- Các cỡ 14/15/18/20/22px là tiêu đề màn hình chào và icon. Cỡ 10px là badge, nhiều hơn nhãn 9px trong thang.
- Lỗi thật đã đưa vào bảng trên.

## Giá trị nên ghi vào DESIGN.md

| Giá trị | Số lần | Đề xuất |
|---|---|---|
| `font-size: 10px` (badge, số đếm) | 12 | Thêm bậc `badge` 10px vào thang chữ |
| `font-size: 14px` / `15px` (tiêu đề nhỏ, ô tìm launcher) | 6 | Thêm bậc `subtitle` 14px, gộp 15px về 14px |
| Bảng màu diff / ref / JSON của theme sáng (`#dafbe1`, `#ffebe9`, `#ddf4ff`, `#0550ae`…) | khoảng 20 | Ghi thành nhóm màu "Diff & dữ liệu" cho cả hai theme |
| `#f78166` gạch chân tab | 2 | Biến `--tab-marker` (DESIGN.md đã có tên token) |
| Bóng `0 8px 24px #010409cc` | 5 | Biến `--shadow-float` |

## Thứ tự sửa đề xuất

1. **[Cao] `harden`:** tô nền đỏ nhạt cho thư mục PROD và request con trong HTTP; đổi khung hỏi xác nhận chạy câu ghi trên PROD của DB sang `confirmDialog`; thêm `tabIndex`/`role` cho 3 phần tử chỉ bấm được bằng chuột.
2. **[Cao] `polish`:** màn hình chào lấy `iconNode` (icon + màu) từ `registry.ts`.
3. **[Trung bình] `polish`:** đổi màu cứng của trạng thái Git, `button.link:hover`, chữ gợi ý theme sáng sang biến; sửa thứ tự nút ở RepoSettings và Redis.
4. **[Trung bình] `extract`:** chuẩn hoá chân form kết nối ([Test] … [Huỷ] [Lưu]); thêm `--tab-marker`, `--shadow-float`; đưa nhãn tròn về `2em`.
5. **[Thấp] `clarify`:** chuyển các chuỗi viết cứng vào locale; thêm icon cho "Don't save".
6. **`polish`:** lượt hoàn thiện cuối, rồi chạy lại kiểm tra.

---

## Kết quả sửa (03/12/2026)

Đã chạy `tsc` (qua) và `npm test` (121/121 qua). Chạy lại bộ dò trên các tệp đã sửa: còn 42 cảnh báo nhẹ, trước đó là 85.
- Phần còn lại là các tông phụ của bảng màu diff ở theme sáng (đã ghi thành nhóm "Diff & dữ liệu" trong DESIGN.md) và màu icon loại file.
- Còn vài cỡ chữ là kích thước icon (chữ cái avatar 15px, nút đóng launcher, icon launcher 22px, biểu tượng `>_` 8px), không phải chữ để đọc.

Chưa kiểm trên màn hình app đang chạy.

| Mục | Kết quả |
|---|---|
| Thư mục PROD của HTTP | Đã sửa. Thư mục PROD và mọi thư mục/request con tô nền đỏ nhạt (`.tree-row.prod`). Hàng PROD đang chọn hoặc đang focus giữ sắc đỏ và vạch trong 2px. |
| Icon màn hình chào | Đã sửa. Thêm `src/shell/AppIcon.tsx`, dùng cho Git/DB/HTTP/SSH/Redis/Registry/Tools/Web Translate/Video Translate. |
| Hỏi xác nhận chạy câu ghi trên PROD (DB) | Đã sửa. Dùng `confirmDialog` có xem trước câu lệnh và nút "Run on PROD" kèm icon `Play`. Đã bỏ khung đỏ. `confirmDialog` có thêm tham số `icon`. |
| Màu trạng thái Git ở theme sáng | Đã sửa. Dùng `var(--ok/--warn/--danger/--accent)`. |
| Chữ gợi ý theme sáng | Đã sửa: `#6e7781` (4,55:1). |
| `button.link:hover` | Đã sửa: `var(--accent)` + gạch chân dày hơn. |
| Chân form kết nối | Đã sửa. DB/Redis/Registry thêm nút Huỷ; nút Test của DB đổi sang icon `Plug`. |
| Thứ tự nút | Đã sửa ở `RepoSettings.tsx` (2 chỗ) và ô sửa giá trị của Redis. |
| Phần tử chỉ bấm được bằng chuột | Đã sửa. Thêm `role="button"`, `tabIndex`, Enter/Space. Struct sync còn có ←/→ để mở/gập và Space để tick bảng. |
| Chuỗi viết cứng | Đã sửa. Thêm khoá `ssh.displayNamePh`, `ssh.hostsHead`, `http.collectionsHead`, `git.cloneUrlPh` vào cả hai tệp ngôn ngữ. |
| Nút "Don't save" / "Save" của Editor | Đã thêm icon `FileX` / `Save`. |
| Icon Duyệt file của SSH | Đã sửa: `FolderOpen` (2 chỗ). |
| Gạch chân tab, bóng đổ | Đã sửa. Thêm biến `--tab-marker`, `--shadow-float`, `--shadow-overlay`, mỗi biến có bản cho theme sáng. |
| Nhãn tròn, bo góc lệch | Đã sửa. Nhãn tròn về `2em`; badge, `kbd`, vòng focus về 3px. |
| Chữ 8px | Giữ nguyên. Đây là biểu tượng `>_` vẽ trong ô 16×13px, không phải chữ để đọc. |
| DESIGN.md | Đã cập nhật: token mới, bậc chữ Subtitle 14px / Badge 10px, nhóm màu "Diff & dữ liệu", bóng đổ dùng biến, mục "Quy ước khi viết phần mới". |

**Các quan sát cũng đã làm (đợt 2, 03/12/2026):**

| Mục | Kết quả |
|---|---|
| Ba kiểu màn hình chào | Thêm `<Welcome>` dùng chung (`src/shell/Welcome.tsx`) cho Git/DB/HTTP/SSH/Redis/Registry/Tools: icon app, tên, một dòng mô tả, hàng nút ở cùng chỗ. SSH có thêm nút chính **Thêm host**; phụ đề DB có thêm Cassandra/ScyllaDB. PDF/Editor giữ màn hình chính có danh sách file gần đây, nhưng icon dùng `<AppIcon>`. |
| SSH/HTTP dùng nhãn môi trường ba mức | Thêm `src/shell/env.tsx` (`Env`, `EnvTag`, `EnvPicker`). Host SSH chọn DEV/STAGING/PROD trong modal và hiện nhãn ở sidebar. Thư mục HTTP: chuột phải → Đánh dấu DEV/STAGING/PROD hoặc Bỏ đánh dấu. Dữ liệu cũ (cờ `prod`) vẫn đọc được; `prod` luôn đồng bộ với `env`. |
| Icon trong `.error-box` | Mọi khung lỗi có icon cảnh báo vẽ bằng CSS `::before`. Đã gỡ 20 chỗ tự chèn `<TriangleAlert />`. |
| Ba nút import của HTTP | Gộp vào một menu Import (Postman / file curl / thư mục lệnh). Thanh đầu sidebar còn 4 nút. |
| Màu app | Redis `#db6d28` (trước trùng màu nguy hiểm), Editor `#8957e5` (trước trùng màu HTTP). Cả hai ≥3:1 ở hai theme. |
| Bảng phím tắt chung | Thêm `src/shell/ShortcutsSheet.tsx`. Mở bằng F1 (trừ Editor, vì Editor có bảng riêng) hoặc Ctrl+G → "Phím tắt"; có ô lọc. CSS bảng dùng chung `.key-grid`. |
