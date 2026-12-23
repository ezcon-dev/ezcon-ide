# Viết extension cho Esu IDE

Extension là một gói `.esuext` gồm `extension.json` và, nếu có mã, một file WASM. Theme, gói ngôn ngữ và language server không cần viết mã.

Ví dụ chạy được: [markdown-tools](../sdk/examples/markdown-tools) (có mã) và [ocean-theme](../sdk/examples/ocean-theme) (chỉ khai báo).

## Bắt đầu với Rust

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
```

```rust
esu_sdk::main!(|r: esu_sdk::Request| {
    if r.command == "hello" {
        esu_sdk::message("Xin chào");
    }
    Ok(())
});
```

`Cargo.toml` cần `crate-type = ["cdylib"]` và phụ thuộc `esu-sdk`. Đặt file `.wasm` cạnh `extension.json`, rồi:

```sh
esu ext pack thu-muc-goi
```

Cài thử bằng lệnh **Extension: Cài từ file .esuext** trong IDE.

## extension.json

```json
{
  "id": "nhom.ten",
  "name": "Tên hiện",
  "version": "1.0.0",
  "description": "Một câu",
  "api": 1,
  "main": "ten.wasm",
  "permissions": { "read": true, "write": true, "run": ["prettier"], "net": ["api.example.com"] },
  "contributes": {
    "commands": [{ "id": "hello", "title": "Chào" }],
    "servers": [{ "language": "terraform", "extensions": ["tf"], "program": "terraform-ls", "args": ["serve"], "install": "brew install …" }],
    "themes": [{ "name": "Ocean", "colors": { "background": "#0f1c2e", "accent": "#4fd1c5" } }],
    "locales": [{ "code": "fr", "name": "Français", "file": "fr.json" }]
  },
  "events": ["save", "open"]
}
```

Khoá lạ làm gói bị từ chối, để lỗi gõ sai không bị bỏ qua.

- **Màu của theme:** `background`, `sidebar`, `panel`, `border`, `hover`, `selection`, `text`, `muted`, `accent`, `green`, `red`, `yellow`, `blue`. Thiếu màu nào thì lấy theo Esu Dark.
- **Gói ngôn ngữ:** file JSON `{"câu gốc tiếng Việt": "bản dịch"}`. Danh sách câu gốc là các khoá trong [en.json](../crates/esu-app/i18n/en.json). Giữ đúng số chỗ `{…}`. Câu thiếu sẽ hiện tiếng Anh.
- **Language server:** IDE không tự cài chương trình, chỉ hiện `install` cho người dùng. Ngôn ngữ IDE đã hỗ trợ thì bản có sẵn được ưu tiên.

## Extension làm được gì

| Hàm trong SDK | Cần quyền |
| --- | --- |
| `read`, `list`, và `text`, `selection` trong yêu cầu | `read` |
| `write`, `edit` (thay file đang mở), `insert` (chèn tại con trỏ) | `write` |
| `run` | tên chương trình trong `run` |
| `fetch` (chỉ HTTPS, không theo chuyển hướng) | tên máy chủ trong `net` |
| `message`, `report` (trang Markdown), `open`, `log`, `storage_get`, `storage_set` | không |

## Giới hạn

- Mỗi lần gọi là một máy ảo mới: 64 MB bộ nhớ, tối đa 60 giây, có trần số phép tính.
- Đường dẫn luôn tính từ gốc dự án; không ra ngoài dự án, kể cả qua liên kết, và không ghi được vào `.git`.
- `storage` tối đa 1 MB, dùng chung cho mọi dự án.
- Nếu người dùng gõ tiếp trong lúc extension chạy, `edit` bị bỏ để không mất chữ của họ.
- Chưa có: giao diện tuỳ biến, debug adapter, chạy nền liên tục.

## Ngôn ngữ khác ngoài Rust

WASM cần xuất `memory` và hàm `esu_main()`, và nhập hai hàm từ mô-đun `esu`:

- `send(ptr, len) -> len`: gửi một lời gọi JSON như `{"op":"read","path":"a.txt"}`, nhận độ dài câu trả lời.
- `recv(ptr)`: chép câu trả lời vào bộ nhớ, là `{"ok": …}` hoặc `{"error": "…"}`.

Lời gọi đầu tiên nên là `{"op":"start"}` để nhận yêu cầu.
