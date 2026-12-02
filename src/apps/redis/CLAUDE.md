# App `redis` — ghi chú chi tiết

Tách từ CLAUDE.md gốc (quy ước chung, Stack, giao diện, lệnh build/phát hành ở đó). Claude Code tự nạp file này khi làm việc trong `src/apps/redis/`; sửa phần Rust của app thì đọc file này trước.

app Redis (`src-tauri/src/redis.rs`, crate `redis` + ConnectionManager tự nối lại).
Duyệt key bằng SCAN có phân trang, xem giá trị theo kiểu (string/hash/list/set/zset/stream), sửa string,
xoá key (hỏi lại, cảnh báo PROD), chọn db, INFO. Mọi lệnh đọc đều chặn số lượng.
**Cây key gấp theo `:`** (kiểu RedisInsight, `treeRows` dựng cây từ danh sách phẳng): folder có mũi tên ▸/▾ + số key, leaf hiện đoạn cuối (title = full key); nút 🗂/☰ ở `pane-title` chuyển **tree ↔ list phẳng** (nhớ localStorage `redis.treeView`). Mở folder lưu trong `openFolders`.
**Form cấu hình kết nối mở dạng MODAL** (`ConnForm`/`ConnFormHost`, store `formReq`/`openForm`/`closeForm`/`useFormReq` — giống app DB), không phải tab. **Trạng thái `offline`**: bấm Ngắt hoặc nối lỗi KHÔNG phải lỗi xác thực → màn "chưa kết nối" (lỗi + Sửa cấu hình + Kết nối); chỉ lỗi NOAUTH/WRONGPASS/invalid password mới mở modal mật khẩu (trước đây Ngắt xong tab quay vòng mãi, lỗi mạng cũng hỏi mật khẩu). Xoá key qua `confirmDialog`.
**Không nối được → báo sau 5s** (như SSH; `redis_connect` nhận `timeoutMs`, mặc định 5000): `probe_tcp` (db.rs) mở TCP thử trước — bị từ chối / sai tên → báo NGAY lỗi thật (ConnectionManager tự thử lại nên trước đây chờ rất lâu); hết hạn → `__TIMEOUT__:<s>` → câu dịch. Lỗi không phải xác thực → màn "chưa kết nối" (Đóng tab / Sửa cấu hình / Kết nối) + `confirmDialog` hỏi đóng tab. Qua SSH tunnel: thời hạn chung 10s (SSH + Redis), timeout / sai mật khẩu thì thôi thử lại.
**SSH tunnel cho Redis** (kiểu Navicat, `conn.ssh: RedisSsh`): bật thì `redisConnectMaybeTunnel` mở `ssh -L <cổng local ngẫu nhiên>:<redis host>:<redis port>` (tái dùng `ssh_tunnel_open`, BatchMode nên cần key/agent) rồi nối Redis tới `127.0.0.1:<cổng local>` (thử lại vài lần); disconnect/unmount/Ngắt đóng cả tunnel. Form có mục SSH Host/Port/User/key (như DB).
