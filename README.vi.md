<p align="center"><img src="https://rissoagent.dev/risso-mark.svg" alt="Risso, a friendly blue dolphin" width="120" height="120"></p>

# Risso Agent

Tên cũ là Orca. Bản đã cài có thể chuyển dữ liệu khi khởi chạy lần đầu. Xem [Chuyển từ Orca](#chuyển-từ-orca).

Risso Agent là tác nhân lập trình dành cho terminal, được thiết kế riêng cho DeepSeek.

Hãy giao cho Risso Agent một nhiệm vụ. Risso sẽ đọc mã, chỉnh sửa tệp, chạy lệnh,
kiểm tra kết quả và tiếp tục cho đến khi hoàn thành hoặc cần quyết định của bạn.
Dùng TUI cho công việc tương tác hoặc `risso exec` cho script và CI. Risso được
viết bằng Rust, chạy cục bộ và phát hành theo giấy phép MIT.

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja-JP.md) · [Tiếng Việt](README.vi.md) · [한국어](README.ko-KR.md) · [Español](README.es-419.md) · [Português](README.pt-BR.md)

> **Tên gọi.** Risso Agent không liên quan đến các dự án khác có tên "Orca", bao gồm trình điều phối tác nhân máy tính để bàn stablyai/orca, gói `orca` của Plotly và trình đọc màn hình GNOME Orca. Kho lưu trữ này là tác nhân lập trình terminal native cho DeepSeek tại [rissoagent.dev](https://rissoagent.dev/).

[Trang web](https://rissoagent.dev/) · [Nhật ký thay đổi](https://rissoagent.dev/changelog/) · [Bản phát hành](https://github.com/echoVic/risso/releases/latest) · [npm](https://www.npmjs.com/package/@blade-ai/risso)

## Cài đặt

```bash
npm i -g @blade-ai/risso
```

Hoặc cài trực tiếp tệp nhị phân gốc:

```bash
curl -fsSL https://rissoagent.dev/install.sh | sh
```

Trên Windows PowerShell:

```powershell
irm https://rissoagent.dev/install.ps1 | iex
```

Khi nâng cấp bản Orca hiện có bằng trình cài đặt gốc, lệnh `orca` được giữ lại để chạy Risso. Đặt `RISSO_NO_ORCA_ALIAS=1` trước khi chạy trình cài đặt để bỏ qua việc tạo bí danh.

Trong thư mục dự án, cấu hình sandbox giới hạn bằng lệnh:

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

Gói npm hỗ trợ macOS, Linux và Windows trên ARM64 và x64. Các tệp dựng sẵn cũng có tại
[GitHub Releases](https://github.com/echoVic/risso/releases/latest).

## Chuyển từ Orca

Trong lần khởi chạy tương tác đầu tiên sau khi cập nhật, chọn **Migrate now** khi thấy lời nhắc. Risso chuyển thư mục dữ liệu mặc định từ `~/.orca` sang `~/.risso`, bao gồm cấu hình, thông tin xác thực, phiên làm việc, lịch sử, tác vụ, mục tiêu và bộ nhớ. Một liên kết tương thích vẫn nằm ở `~/.orca`. Nếu bạn đặt `RISSO_HOME` hoặc `ORCA_HOME`, thư mục đã chỉ định vẫn được dùng.

Chạy `risso migrate` để chuyển dữ liệu thủ công, tiếp tục sau khi bị gián đoạn hoặc sửa thư mục đã chuyển. Dùng `risso migrate --dry-run` để xem trước và `risso migrate --rollback` để đưa thư mục mặc định về vị trí cũ. Dùng `risso migrate --yes` khi chạy lệnh chuyển dữ liệu trong tập lệnh.

Khi không chỉ định đường dẫn, `<home>` là `~/.risso` sau khi Risso tạo hoặc di chuyển thư mục vào đó. Nếu chưa, Risso dùng `~/.orca` khi đường dẫn này dẫn đến một thư mục khác `~/.risso`. Các trường hợp còn lại dùng `~/.risso`. `ORCA_HOME` chỉ được đọc khi chưa đặt `RISSO_HOME`. Giá trị trống chọn đường dẫn mặc định.

Nếu `~/.risso` có tệp nhưng chưa được xác nhận là thư mục của Risso, quá trình di chuyển sẽ hợp nhất các tệp đó vào thư mục Orca trước khi chuyển thư mục. Nếu `~/.risso` đã là thư mục Risso và Orca cũ tạo một thư mục thực tại `~/.orca`, dữ liệu Orca được hợp nhất vào Risso. Mỗi đường dẫn trùng ưu tiên bản trong thư mục đang dùng. Lệnh in từng đường dẫn tương đối bị xung đột và lưu các mục đó tại `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]`. Hoàn tác vẫn giữ bản sao lưu đó. Nếu một tệp hoặc liên kết không được hỗ trợ chặn `~/.risso`, hãy đóng Risso và chuyển tệp hoặc liên kết đang chặn sang nơi an toàn. Nếu không đọc được thư mục, hãy sửa quyền trước khi thử lại.

Nếu vẫn dùng gói cầu nối npm, hãy chạy `orca migrate`. `--rollback` ghi nhận việc bỏ qua lời nhắc chuyển dữ liệu khi khởi động. Để quay lại bản 0.5.x trên npm, trước tiên hãy chạy `orca migrate --rollback` hoặc `risso migrate --rollback`, tùy lệnh nào đang có sẵn. Sau đó chạy `npm install -g @blade-ai/orca@0.5`. Để 0.5.x ngừng đề xuất cập nhật lại gói cầu nối, hãy đặt `update_check = false` trong `~/.orca/config.toml`.

Khi khởi chạy qua gói cầu nối npm và chọn **Migrate now**, Risso bắt đầu đổi gói sau khi chuyển dữ liệu thành công. Trên macOS và Linux, khi đổi gói xong, Risso hiện “Done. Start Risso with `risso`.” rồi thoát. Trên Windows, Risso hiện “Upgrade started.” và trình cài đặt hoàn tất trong cùng cửa sổ sau khi Risso thoát. Hãy giữ cửa sổ mở đến khi npm in kết quả rồi chạy `risso`. `orca migrate` giữ nguyên gói npm. Để đổi gói thủ công, chạy lần lượt hai lệnh bên dưới.

Nếu bạn đã cài Orca 0.5.x trên Windows bằng trình cài đặt độc lập, hãy chạy `irm https://rissoagent.dev/install.ps1 | iex` trong PowerShell để nâng cấp. Bản cập nhật trong Orca 0.5.x có thể không khởi chạy được trình cài đặt mới.

Nếu bạn đã cài Orca 0.5.x qua npm, hãy nâng cấp bằng các lệnh chuyển gói bên dưới. Tệp thực thi 0.5.x còn sót lại vẫn có thể chạy qua liên kết tương thích. Hãy gỡ tệp đó sau khi nâng cấp.

Nếu dự án chỉ có `.orca/`, các tệp dự án mới vẫn được lưu tại đó. Hãy đổi tên thư mục thành `.risso/` để chuyển sang đường dẫn mới.

- Trong dòng 0.6.x, biến `RISSO_*` được ưu tiên. Risso vẫn đọc các biến `ORCA_*` khi biến tương ứng chưa được đặt.
- Dùng `.risso/` cho trạng thái dự án. Risso vẫn đọc `.orca/` để tương thích.
- Bí danh `orca` do trình cài đặt gốc hoặc gói cầu nối npm cung cấp vẫn dùng được trong dòng 0.6.x. Dùng `risso` cho tập lệnh mới.
- Khi tự chuyển gói npm, hãy cài gói mới trước. Gỡ gói cầu nối cũng sẽ gỡ bí danh `orca` do gói đó cung cấp.

```sh
npm install -g @blade-ai/risso@0.6
npm uninstall -g @blade-ai/orca
```

## Sử dụng

```bash
export DEEPSEEK_API_KEY=sk-...

risso                                      # mở TUI
risso exec "sửa bài kiểm thử đang lỗi"      # chạy không giao diện
risso exec --verifier "cargo test" "sửa nó" # kiểm tra trước khi hoàn tất
risso --mode=acp                           # kết nối máy khách ACP
```

Trên Windows PowerShell, đặt khóa bằng
`$env:DEEPSEEK_API_KEY = "sk-..."`; các lệnh `risso` vẫn giữ nguyên.

Trong TUI, `@` tìm kiếm tệp, Skills, Plugins và MCP Resources. Dùng `/plan`
để lập kế hoạch chỉ đọc, `/goal` cho mục tiêu lâu dài, `/tasks` để hiện dock tác vụ
chứa công việc nền, `/agents` để mở Agent Workspace và `/recap` để tóm tắt phiên.
Lệnh gọi công cụ cần phê duyệt hiện ngay tại vị trí ô nhập; `Shift+Tab` chuyển chế độ
phê duyệt. `/trust` quyết định Risso có nạp cấu hình và chỉ dẫn của dự án hay không; nó
không thay đổi sandbox của hệ điều hành. Xem
[hướng dẫn Terminal UI](https://rissoagent.dev/docs/#terminal-ui) (tiếng Anh và tiếng
Trung) để biết màn hình và các phím.

### Dùng Risso từ Pilion Browser

[Pilion Browser](https://github.com/echoVic/pilion-browser) là một trình duyệt desktop hoạt động như một ACP client. Cấu hình **Orca** có sẵn chuyển tiếp `DEEPSEEK_API_KEY` và cung cấp các tab của chính nó cho Risso dưới dạng công cụ MCP (`browser_snapshot`, `browser_screenshot`, điều hướng, nhấp, gõ) kèm phê duyệt trước hành động và bàn giao cho con người. Bộ cài đặt cho macOS, Windows và Linux có tại [trang phát hành của Pilion](https://github.com/echoVic/pilion-browser/releases).

Khi có lệnh `orca`, cấu hình có sẵn **Orca** chạy `orca --mode=acp`. Bạn có thể giữ bí danh này khi nâng cấp Orca bằng trình cài đặt gốc. Gói `@blade-ai/risso` chỉ cài `risso`, và lệnh chuyển gói npm ở trên gỡ gói cầu nối `@blade-ai/orca`. Sau khi chuyển, hãy thêm lệnh cục bộ tùy chỉnh cho `risso --mode=acp` trong phần cài đặt Agent của Pilion. Đặt lệnh là `risso` (hoặc đường dẫn tuyệt đối tới chương trình) và đối số là `["--mode=acp"]`.

Khi không tìm thấy `orca`, cấu hình Orca có sẵn của Pilion tự cài và chạy phiên bản cố định `@blade-ai/orca@0.4.31`, một bản Orca cũ dùng `~/.orca`. Sau khi chuyển gói, hãy dùng lệnh tùy chỉnh ở trên để chạy `risso`. Lệnh tùy chỉnh chỉ nhận các biến môi trường mà Pilion cho phép, không có khóa API. Hãy lưu khóa trong `<home>/auth.json` hoặc đặt khóa trong trường env của lệnh.

## Khả năng chính

- Tích hợp trực tiếp ngữ nghĩa suy luận và sử dụng công cụ của DeepSeek, với SSE,
  prompt thân thiện với bộ nhớ đệm tiền tố, quản lý ngữ cảnh tự động và thử lại.
- Đọc, tìm kiếm, chỉnh sửa và ghi mã; chạy lệnh shell; kiểm tra kết quả bằng lệnh bạn chọn.
- Kiểm soát rủi ro bằng `suggest`, `auto-edit` trong sandbox, `full-auto` toàn
  quyền, `plan` chỉ đọc và cơ chế tin cậy theo thư mục.
- Lưu lịch sử hội thoại cục bộ với hỗ trợ tiếp tục, phân nhánh, tìm kiếm, đổi tên,
  lưu trữ và nén.
- Chạy mục tiêu lâu dài không có giới hạn lượt cố định, cùng tác nhân con và
  workflow JavaScript cho các nhiệm vụ cần tiếp tục hoặc xử lý song song.
- Tải chỉ dẫn dự án, Skills, Plugins, công cụ tùy chỉnh, công cụ và tài nguyên MCP
  sau khi workspace được tin cậy.
- Cung cấp hợp đồng JSONL, app-server và Agent Client Protocol (ACP) ổn định
  cho trình soạn thảo, harness và CI.

Thứ tự ưu tiên cấu hình là tham số CLI, biến môi trường, tệp cấu hình và mặc định.
Chạy `risso --help` hoặc `risso exec --help` để xem đầy đủ lệnh. Cấu hình người dùng
nằm tại `<home>/config.toml`; dự án đã tin cậy cũng có thể cung cấp
`.risso/config.toml`, `AGENTS.md`, quy tắc, Skills và workflow.

Tài liệu chi tiết:

- [Persistent Goal Mode](docs/goal-mode.md)
- [Hợp đồng harness và app-server](docs/harness-contract.md)
- [Thiết kế workflow động](docs/claude-code-workflow-parity.md)
- [Lộ trình production](docs/production-roadmap.md)

## Cộng đồng

- Nhóm QQ: `472309526`
- [Telegram](https://t.me/+11No1w5ZbTMyZTQ1)

## Đóng góp

Đọc [CONTRIBUTING.md](CONTRIBUTING.md) trước khi đóng góp. Hãy mở Issue trước
đối với thay đổi lớn hoặc có ảnh hưởng đến khả năng tương thích.

- [Báo lỗi](https://github.com/echoVic/risso/issues/new?template=bug_report.yml)
- [Đề xuất tính năng](https://github.com/echoVic/risso/issues/new?template=feature_request.yml)
- [Nhận hỗ trợ](SUPPORT.md)
- [Báo cáo lỗ hổng](SECURITY.md)

## Giấy phép

[MIT](LICENSE)
