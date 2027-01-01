# Thêm 20 ngôn ngữ vào FlashDB

Báo cáo này ghi lại việc mở rộng giao diện từ 2 ngôn ngữ (English, Tiếng Việt) lên 22 ngôn ngữ.
Nhánh: `feat/gpui-port-o0m1u8`.

## Kết quả

- 22 ngôn ngữ: English (mặc định), Tiếng Việt, và 20 ngôn ngữ mới.
- Mỗi ngôn ngữ có một file catalog riêng trong `src/i18n/` với đúng 861 khóa, cùng thứ tự với `en.rs`.
- Mọi bản dịch được viết tay theo từng khóa, không dùng công cụ dịch máy tự động.
- Các test i18n đều đạt (6/6). Bộ test đơn vị `flashdb` đạt 587 test, 64 test phụ thuộc DB bị bỏ qua (xem phần kiểm thử).

## 20 ngôn ngữ đã chọn

Tiêu chí: số người dùng lớn, cộng đồng phát triển đông, và việc hỗ trợ trong GPUI (chữ Latin, CJK, Cyrillic, Devanagari, Thai) khả thi.

| Mã | Ngôn ngữ | Tên bản địa | File |
|---|---|---|---|
| zh-CN | Chinese (Simplified) | 简体中文 | `zh_cn.rs` |
| zh-TW | Chinese (Traditional) | 繁體中文 | `zh_tw.rs` |
| ja | Japanese | 日本語 | `ja.rs` |
| ko | Korean | 한국어 | `ko.rs` |
| es | Spanish | Español | `es.rs` |
| pt-BR | Portuguese (Brazil) | Português (Brasil) | `pt_br.rs` |
| fr | French | Français | `fr.rs` |
| de | German | Deutsch | `de.rs` |
| it | Italian | Italiano | `it.rs` |
| ru | Russian | Русский | `ru.rs` |
| uk | Ukrainian | Українська | `uk.rs` |
| pl | Polish | Polski | `pl.rs` |
| cs | Czech | Čeština | `cs.rs` |
| nl | Dutch | Nederlands | `nl.rs` |
| sv | Swedish | Svenska | `sv.rs` |
| tr | Turkish | Türkçe | `tr.rs` |
| hi | Hindi | हिन्दी | `hi.rs` |
| th | Thai | ไทย | `th.rs` |
| id | Indonesian | Bahasa Indonesia | `id.rs` |
| ms | Malay | Bahasa Melayu | `ms.rs` |

Không đưa vào (và lý do):

- **Arabic, Hebrew, Persian**: giao diện chưa hỗ trợ bố cục từ phải sang trái. Cần làm riêng trước khi thêm.
- **Pt-PT (Portuguese Portugal)**: hiện được ánh xạ sang pt-BR. Nếu cần bản riêng, thêm sau.

## Thay đổi kiến trúc

- `src/i18n/mod.rs`
  - Enum `Language` có 22 biến thể. `ALL` dùng làm thứ tự trong bộ chọn.
  - Các hàm `code()`, `english_name()`, `native_name()`, `from_locale()`, `from_code()`.
  - `plural_form(language, count)` trả về one/few/many/other theo quy tắc CLDR cho từng ngôn ngữ.
  - `tp(key, count, vars)` thử `{khóa}.{dạng}`, sau đó `{khóa}.other`, cuối cùng về tiếng Anh.
  - Có 15 khóa số nhiều (ví dụ `common.rows`, `format.minutesAgo`, `csvImport.rowsDetected`).
- Quy tắc số nhiều theo ngôn ngữ:
  - Tiếng Anh, Đức, Tây Ban Nha, Bồ Đào Nha (BR), Ý, Hà Lan, Thụy Điển: `one` khi đếm bằng 1, còn lại `other`.
  - Pháp, Hindi: `one` khi đếm ≤ 1.
  - Nga, Ukraina: one/few/many/other (CLDR).
  - Ba Lan: one/few/many/other.
  - Séc: one (1), few (2–4), other (còn lại).
  - Việt, Trung, Nhật, Hàn, Thổ Nhĩ Kỳ, Thái, Indonesia, Malay: chỉ dùng `other`.
- `src/ui/numbers.rs`: dấu phân cách hàng nghìn theo ngôn ngữ (`.` cho Việt, Đức, Tây Ban Nha, Bồ Đào Nha BR, Ý, Hà Lan, Thổ Nhĩ Kỳ, Indonesia; khoảng trắng hẹp U+202F cho Pháp; khoảng trắng không ngắt U+00A0 cho Nga, Ukraina, Ba Lan, Séc, Thụy Điển; `,` cho phần còn lại).
- `src/core/format.rs`: định dạng ngày theo ngôn ngữ.
  - Anh: m/d/y.
  - Trung, Nhật: y/m/d.
  - Hàn: `y. m. d.`.
  - Thụy Điển: y-mm-dd.
  - Đức, Nga, Ukraina, Ba Lan, Séc, Thổ Nhĩ Kỳ: dd.mm.yyyy.
  - Hà Lan: dd-mm-yyyy.
  - Việt, Tây Ban Nha, Bồ Đào Nha BR, Pháp, Ý, Hindi, Thái, Indonesia, Malay: dd/mm/yyyy.
- `src/features/settings/page.rs`: mục Ngôn ngữ hiển thị tất cả 22 ngôn ngữ bằng tên bản địa, xuống dòng khi cần. Thay thế cặp Việt/Anh cũ.
- `src/app/mod.rs`
  - `toggle_language` (lệnh palette) chuyển vòng qua toàn bộ `Language::ALL`.
  - Hàm mới `set_language_choice` lưu lựa chọn vào prefs và đánh dấu đã chọn ngôn ngữ.

Không cần đổi: `workspace.rs`, `prefs.rs` (`language_from_code`), `fix.rs`, `connection_fix.rs` (dùng `english_name()` cho ngôn ngữ trả lời AI), và `app/mod.rs` dòng 394 (`from_locale` ở lần chạy đầu).

## Kiểm thử

| Lệnh | Kết quả |
|---|---|
| `cargo fmt` | Sạch |
| `CARGO_INCREMENTAL=0 cargo clippy --locked --all-targets -- -D warnings` | Đạt, không cảnh báo |
| `CARGO_INCREMENTAL=0 cargo test --locked --bin flashdb i18n` | 6/6 đạt |
| `CARGO_INCREMENTAL=0 cargo test --locked --bin flashdb` | 587 đạt, 0 lỗi, 64 bỏ qua |

Các test i18n kiểm tra:
- Mỗi ngôn ngữ có đủ mọi khóa của tiếng Anh, không trùng và không rỗng.
- Placeholder như `{count}`, `{name}`, `{line}` trong mỗi bản dịch khớp với tiếng Anh.
- Quy tắc số nhiều đúng cho từng ngôn ngữ.
- Mã ngôn ngữ đi vòng (round trip) đúng.
- Máy đặt ngôn ngữ nào thì ứng dụng mở ngôn ngữ đó.

**Chưa chạy**: bộ test tích hợp cần MariaDB, PostgreSQL, Redis, MongoDB (64 test bị bỏ qua). Trên máy này, MariaDB cục bộ có thư mục dữ liệu hỏng (thiếu bảng `mysql.*`), PostgreSQL không có cluster tại `/var/tmp/flashdb-pg`, và MongoDB không có. Các thay đổi trong nhánh này không chạm vào code DB, nên rủi ro hồi quy thấp, nhưng nên chạy đầy đủ trên CI.

## Rủi ro và việc cần làm

1. **Phông chữ trên Windows**: chưa kiểm chứng hiển thị CJK, Thai và Devanagari trong GPUI. Container không có đủ phông. Cần chạy app trên Windows và chụp ảnh màn hình (đặc biệt: bộ chọn ngôn ngữ, bảng cài đặt, một vài màn hình có chữ dài như Đức và Nga).
2. **Hindi**: chuẩn thực tế dùng nhóm số kiểu lakh (12,34,567), nhưng code hiện nhóm theo ba chữ số. Đây là sai lệch đã biết.
3. **Chất lượng bản dịch**: các bản dịch do mô hình AI viết, chưa có người bản ngữ duyệt. Nên nhờ người bản ngữ xem lại, ưu tiên: Nhật, Hàn, Thái, Hindi, Ukraina, Thổ Nhĩ Kỳ.
4. **Độ dài chuỗi**: một số bản dịch dài hơn tiếng Anh (Đức, Nga, Ukraina, Pháp, Bồ Đào Nha). Cần kiểm tra các nút và nhãn có bị cắt hay không.
5. **Bộ chọn ngôn ngữ**: danh sách giờ có 22 mục, cần kiểm tra bố cục xuống dòng trên các cửa sổ hẹp.

## Thuật ngữ và quyết định dịch (tóm tắt)

- Giữ nguyên tên kỹ thuật ở mọi ngôn ngữ: SQL, JSON, CSV, XLSX, MCP, SSH, TLS, Redis, MongoDB, PostgreSQL, MySQL, DuckDB, SQLite, VACUUM, CREATE TABLE, GRANT, NOT NULL, TTL, UNLINK, WATCH, SLOWLOG, PUBSUB, pg_dump, ProxyJump, Extended JSON, pg_stat_statements.
- Tên thương hiệu và ký hiệu: giữ nguyên FlashDB, Claude, Cursor, GitHub, OpenAI, Claude Desktop, Claude Code.
- "Connection" (kết nối): dịch theo từng ngôn ngữ, không dùng "kết nối" chung cho "connect" và "connection" khi ngữ cảnh khác nhau.
- "Read-only" (chỉ đọc): Việt "chỉ đọc", Trung 只读, Nhật 読み取り専用, Hàn 읽기 전용, Đức "nur lesen", Pháp "lecture seule".
- "Transaction" (giao dịch): Việt "transaction" hoặc "giao dịch" theo ngữ cảnh, Trung 事务, Nhật トランザクション, Hàn 트랜잭션.
- "Sandbox", "guard", "dry run" được dịch mô tả, không dịch từng chữ.

## Cách thêm ngôn ngữ về sau

1. Tạo `src/i18n/<mã>.rs` với header và `pub const ENTRIES: &[(&str, &str)] = &[...]` có đủ 861 khóa, giống thứ tự `en.rs`.
2. Thêm `pub mod` và biến thể `Language` trong `src/i18n/mod.rs`, cập nhật `ALL`, `code()`, `english_name()`, `native_name()`, `from_code()`, `from_locale()`, `catalog()`, `plural_form()`.
3. Thêm dấu phân cách trong `src/ui/numbers.rs` và định dạng ngày trong `src/core/format.rs` nếu cần.
4. Chạy `cargo test --locked --bin flashdb i18n`.
