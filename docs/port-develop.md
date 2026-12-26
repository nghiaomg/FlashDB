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

- [ ] Hộp thoại kết nối: trường SSH và TLS
- [ ] Cây sidebar (`SidebarTree`), thanh tab, thanh tiêu đề
- [ ] Trình soạn thảo: gợi ý SQL (`sqlAutocomplete`), QueryGuard/safe mode, tham số (`queryGuard`), hủy truy vấn
- [ ] Bảng dữ liệu: che dữ liệu nhạy cảm, thống kê kết quả, ô phức tạp (`RichCellDrawer`)
- [ ] EXPLAIN: biểu đồ cây và phân tích điểm nghẽn (`planAnalyzer`, `PlanTreeNode`)
- [ ] Snippet: thư mục, tag, so sánh (`snippetErExport`)

## 3. Tính năng mới

Phần logic thuần trong `lib/*.ts` port vào `src/domain/` (kèm test), giao diện vào `src/app/`.

- [ ] Command palette và lưu trạng thái workspace
- [ ] Lịch sử truy vấn nâng cao, bảng log (che bí mật trong log)
- [ ] Nhập dữ liệu CSV/TSV/JSON; đọc và ghi XLSX
- [ ] So sánh dữ liệu và schema; phân tích tác động migration
- [ ] Sơ đồ ER
- [ ] Giám sát server, sức khỏe lưu trữ PostgreSQL
- [ ] Sao lưu/khôi phục và kiểm tra sức khỏe bản sao lưu
- [ ] Công cụ quản trị PostgreSQL (designer, advanced suite)
- [ ] MongoDB: công cụ kiểu Compass, sửa tài liệu BSON, biểu đồ EXPLAIN, NoSQL builder
- [ ] Thao tác nâng cao MongoDB/MySQL/Redis
- [ ] Visual query builder, join chéo cơ sở dữ liệu
- [ ] Sinh dữ liệu mẫu, lint schema
- [ ] Biểu đồ kết quả, profile dữ liệu, benchmark truy vấn
- [ ] Chạy trên nhiều môi trường và audit
- [ ] Tự động hóa vận hành (tác vụ định kỳ, cảnh báo), giả lập `psql`/`mongosh`
- [ ] AI copilot (gọi LLM; chỉ gửi metadata schema)
- [ ] Biến đổi dữ liệu bằng script (`scriptTransformer`). Cần chọn engine chạy biểu thức vì không còn JavaScript

## 4. Khác

- [ ] CI release, `docker-compose.test.yml`, smoke test với database thật
- [ ] README
- [ ] Ghi nhận `develop` vào lịch sử nhánh sau khi port xong
