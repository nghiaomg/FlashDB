# Port các tính năng của `develop` sang Rust + GPUI

Nguồn: `origin/develop` (`40ca878`), điểm rẽ nhánh `accbf93`. Đọc mã gốc bằng
`git show origin/develop:<đường-dẫn>`. Đường dẫn `lib/…`, `components/…` bên dưới nằm trong `src/`.

Đánh dấu một mục khi đã port **và** có test chạy đạt.

## 1. Backend (Rust sang Rust)

- [x] Thay đổi trong `db`, `drivers`, `mongo`, `redis_driver`, `store`, `commands`
- [x] SSH tunnel (`ssh_tunnel.rs`) và cấu hình TLS/mTLS (`types.rs`)
- [x] Hủy truy vấn theo kết nối và theo `query_id`
- [x] CLI gốc (`pg_dump`, …), tác vụ định kỳ (`native_ops.rs`)
- [ ] Build Windows GNU liên kết tĩnh (`build.rs`, `.cargo/config.toml`): đã port, chưa build thử
- [x] Đổi tên FlashPostgre thành FlashDB; chuyển cấu hình `flashpostgre.json` sang `flashdb.json`

## 2. Thay đổi trên giao diện đã có

- [x] Hộp thoại kết nối: trường SSH và TLS
- [ ] Cây sidebar (`SidebarTree`), thanh tab, thanh tiêu đề
- [x] Trình soạn thảo: gợi ý SQL, QueryGuard, tham số, hủy truy vấn
- [x] Bảng dữ liệu: che dữ liệu nhạy cảm (bật/tắt cả bảng, chưa mở riêng từng ô), xem ô dài/JSON, thống kê cột, chép Markdown
- [x] EXPLAIN: biểu đồ cây và phân tích điểm nghẽn
- [ ] Snippet: thư mục, tag, tìm và sửa (xong); so sánh và xuất (`snippetErExport`) chưa

## 3. Tính năng mới

Phần logic thuần trong `lib/*.ts` port vào `src/domain/` (kèm test), giao diện vào `src/app/`.

- [ ] Command palette (xong, Ctrl/Cmd+K) và lưu trạng thái workspace
- [ ] Lịch sử truy vấn: ghim, lọc lỗi, thời gian chạy (xong); bảng log (che bí mật trong log) chưa
- [x] Nhập dữ liệu CSV/TSV/JSON; đọc và ghi XLSX
- [ ] So sánh dữ liệu và schema (xong, mở từ command palette); phân tích ảnh hưởng migration
- [x] Sơ đồ ER (đọc khóa ngoại thật)
- [x] Giám sát server, sức khỏe bảng PostgreSQL (dung lượng, dòng chết, VACUUM/REINDEX)
- [ ] Sao lưu/khôi phục (xong cho SQL, kèm pg_dump/pg_restore; chưa có MongoDB/Redis, định dạng JSON) và kiểm tra sức khỏe bản sao lưu
- [ ] Công cụ quản trị PostgreSQL. Đã xong: xem đối tượng và vai trò, form tạo bảng và chỉ mục. Chưa: ALTER TABLE, khóa ngoại trong form, tạo vai trò, GRANT
- [x] MongoDB: công cụ kiểu Compass (tài liệu, cấu trúc theo mẫu, chỉ mục và số lần dùng, sửa/thêm/xóa bằng Extended JSON, biểu đồ EXPLAIN, aggregation builder). Chưa có: chỉ mục TTL/wildcard, quy tắc validation (collMod)
- [ ] Thao tác nâng cao MongoDB/MySQL/Redis
- [ ] Visual query builder (xong: nối, chọn cột, hàm gộp, lọc, sắp xếp); join chéo cơ sở dữ liệu chưa
- [x] Sinh dữ liệu mẫu, lint schema
- [x] Biểu đồ kết quả (cột, đường, vùng, tròn; chưa có scatter và thẻ KPI); profile dữ liệu, benchmark truy vấn
- [ ] Chạy trên nhiều môi trường và so kết quả (xong); nhật ký audit chưa
- [ ] Tự động hóa vận hành (tác vụ định kỳ, cảnh báo), giả lập `psql`/`mongosh`
- [ ] AI copilot (gọi LLM; chỉ gửi metadata schema)
- [ ] Biến đổi dữ liệu bằng script (`scriptTransformer`). Cần chọn engine chạy biểu thức vì không còn JavaScript

## 4. Khác

- [ ] CI release, `docker-compose.test.yml`, smoke test với database thật
- [ ] README
- [ ] Ghi nhận `develop` vào lịch sử nhánh sau khi port xong
