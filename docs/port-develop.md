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
- [x] Lịch sử truy vấn: ghim, lọc lỗi, thời gian chạy; nhật ký hoạt động có che bí mật, lọc, tìm, xuất CSV/JSON
- [x] Nhập dữ liệu CSV/TSV/JSON; đọc và ghi XLSX
- [ ] So sánh dữ liệu và schema (xong, mở từ command palette); phân tích ảnh hưởng khi xóa bảng/cột (xong, PostgreSQL); chuyển bảng giữa hai loại cơ sở dữ liệu chưa
- [x] Sơ đồ ER (đọc khóa ngoại thật)
- [x] Giám sát server, sức khỏe bảng PostgreSQL (dung lượng, dòng chết, VACUUM/REINDEX)
- [x] Sao lưu/khôi phục: SQL (kèm pg_dump/pg_restore), MongoDB và Redis bằng tệp JSON, checksum và kiểm tra tệp trước khi khôi phục. Chưa: định dạng JSON/NDJSON cho SQL, chẩn đoán độ trễ kết nối
- [x] Công cụ quản trị PostgreSQL: xem đối tượng và vai trò, form tạo bảng (kèm khóa ngoại) và chỉ mục, ALTER TABLE, tạo vai trò, GRANT/REVOKE
- [x] MongoDB: công cụ kiểu Compass (tài liệu, cấu trúc theo mẫu, chỉ mục và số lần dùng, sửa/thêm/xóa bằng Extended JSON, biểu đồ EXPLAIN, aggregation builder), chỉ mục TTL/wildcard/sparse, quy tắc validation (collMod)
- [ ] Thao tác nâng cao MongoDB/MySQL/Redis
- [ ] Visual query builder (xong: nối, chọn cột, hàm gộp, lọc, sắp xếp); join chéo cơ sở dữ liệu chưa
- [x] Sinh dữ liệu mẫu, lint schema
- [x] Biểu đồ kết quả (cột, đường, vùng, tròn; chưa có scatter và thẻ KPI); profile dữ liệu, benchmark truy vấn
- [x] Chạy trên nhiều môi trường và so kết quả; mỗi lần chạy được ghi vào nhật ký
- [ ] Tự động hóa vận hành (tác vụ định kỳ, cảnh báo), giả lập `psql`/`mongosh`
- [ ] AI copilot (gọi LLM; chỉ gửi metadata schema)
- [ ] Biến đổi dữ liệu bằng script (`scriptTransformer`). Cần chọn engine chạy biểu thức vì không còn JavaScript

## 4. Khác

- [ ] CI release, `docker-compose.test.yml`, smoke test với database thật
- [ ] README
- [ ] Ghi nhận `develop` vào lịch sử nhánh sau khi port xong
