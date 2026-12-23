# API của marketplace cho Esu IDE

Dành cho người xây máy chủ marketplace. Máy chủ chỉ cần trả các file JSON và gói đã ký, nên có thể bắt đầu bằng một thư mục tĩnh sau HTTPS.

## IDE gọi những gì

Địa chỉ gốc do người dùng nhập, ví dụ `https://market.example.com`. Bắt buộc HTTPS; `http://localhost` và `http://127.0.0.1` được phép để thử.

| Lời gọi | Trả về |
| --- | --- |
| `GET /v1/registry.json` | `{"api":1,"name":"Tên marketplace","key":"<khoá công khai, base64>"}` |
| `GET /v1/extensions?q=<từ khoá>&page=1` | `{"items":[…],"next":2}`; hết trang thì `next` là `null` |
| `GET /v1/extensions/<id>` | `{"id":"<id>","versions":[<bản phát hành>…]}` |
| `GET /v1/engine/esu-sec/<máy>.json` | Một bản phát hành engine CVE, thêm `protocol`. Không phát hành engine thì trả 404 |

`<máy>` là `aarch64-macos` hoặc `x86_64-macos`.

Mỗi mục trong `items`:

```json
{"id": "nhom.ten", "name": "Tên hiện", "description": "Một câu", "version": "1.2.0", "downloads": 120}
```

Một bản phát hành:

```json
{
  "version": "1.2.0",
  "api": 1,
  "url": "/files/nhom.ten-1.2.0.esuext",
  "size": 48213,
  "sha256": "…",
  "sig": "…",
  "yanked": false
}
```

- `url` có thể là đường dẫn trên cùng máy chủ hoặc địa chỉ đầy đủ (CDN).
- IDE chọn bản cao nhất có `yanked: false` và `api` khớp, và không bao giờ hạ phiên bản.
- Đặt `yanked: true` để thu hồi: IDE nào đang dùng đúng bản đó sẽ tắt extension và báo người dùng.
- IDE hiện chỉ đọc trang đầu của kết quả tìm, tối đa 200 mục.

## Chữ ký

Marketplace có một cặp khoá Ed25519. IDE ghim khoá lúc người dùng thêm marketplace và từ chối nếu sau này khoá đổi. Mất khoá nghĩa là mọi người dùng phải gỡ rồi thêm lại, nên hãy giữ khoá riêng ngoài máy chủ web và có bản sao lưu.

```sh
esu key new market.key                              # in khoá công khai cho registry.json, và vân tay
esu ext check goi.esuext                            # kiểm gói và xem quyền
esu sign ext goi.esuext --key market.key            # in mục phát hành
esu sign engine esu-sec --key market.key            # in nội dung <máy>.json
```

`esu` nằm trong `Esu IDE.app/Contents/MacOS/esu`. Công bố vân tay ở nơi khác marketplace (trang chủ, README) để người dùng so khi thêm.

Muốn tự ký trên máy chủ: chữ ký là Ed25519 trên chuỗi UTF-8 gồm các dòng dưới đây, mỗi dòng kết thúc bằng `\n` kể cả dòng cuối. Kết quả mã hoá base64.

| Loại | Các dòng được ký |
| --- | --- |
| Extension | `esu-ext-v1`, id, version, sha256 |
| Engine | `esu-engine-v1`, tên engine (`esu-sec`), máy, version, protocol, sha256 |

## Khi nhận gói người khác đăng

1. Chạy `esu ext check` trên gói. Lệnh này kiểm định dạng, id, phiên bản và liệt kê quyền.
2. Kiểm phần trước dấu chấm của `id` thuộc về người đăng. IDE không biết ai sở hữu tên nào; việc đó là của marketplace.
3. Từ chối phiên bản đã tồn tại: một phiên bản đã phát hành thì không được đổi nội dung.
4. Xem kỹ gói xin `run` hoặc `net`. `run` chạy chương trình thật, nằm ngoài sandbox.
5. Ký rồi mới đưa lên. Chữ ký của bạn là lời bảo đảm duy nhất mà IDE kiểm được.
