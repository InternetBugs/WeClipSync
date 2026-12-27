# WeClipSync

Windows 和 macOS 的独立剪贴板客户端。通过 [wx-ime-sdk](https://github.com/mkdir700/wx-ime-sdk) 接入微信输入法跨设备粘贴服务，保留当前输入法即可使用。该 SDK 由社区维护，服务协议变化可能影响兼容性。

## 使用

1. 在一台设备上点「生成配对码」，也可以使用微信输入法「跨设备粘贴」生成的配对码。
2. 在另一台设备上点「输入配对码」，输入六位数字。在发码端核对设备名称并确认。
3. 在一端复制文字或图片，等另一端收到后粘贴。关闭窗口后从 Windows 托盘或 Mac 菜单栏打开、暂停或退出。

配对后新复制的内容会经微信输入法服务发送给同组设备。只同步最新一项，文字上限 1 MiB，编码后图片上限 16 MiB。暂停期间本机复制的内容会跳过。恢复时可能收到对端仍有效的最新内容。

「排除应用」用于限制本机发送。Windows 按剪贴板所属进程的文件名匹配，Mac 按读取时的前台应用名或 Bundle ID 匹配。在 Mac 上快速切换窗口会影响判断。复制敏感内容前可从托盘或菜单栏暂停。

### 文件传输

配对设备之间可以在主窗口拖入或选择单个文件，也可以从 Windows 托盘或 Mac 菜单栏选择「发送文件」。文件通过同一局域网直连传输，接收端会先显示发送设备名称并等待确认。接收文件保存到系统下载目录下的 WeClipSync 文件夹，同名文件会自动增加序号。发送中的文件可以取消，收到邀请时可以忽略。

文件传输默认关闭「复制文件时发送到」和「自动接收」。在设置中选择具体设备后，复制文件才会自动发送。对某台设备开启信任后，可以自动接受它发来的文件。单个普通文件最大为 1 GiB，接收完成后可以把文件放入系统剪贴板，之后在文件管理器中粘贴。文件传输使用与剪贴板同步相同的 wx-ime-sdk 服务能力，官方微信输入法客户端是否将本程序显示为文件目标尚未完成互操作验证。

设备身份和待确认的接收内容保存在用户数据目录下。Windows 为 `%LOCALAPPDATA%\WeClipSync`，macOS 为 `~/Library/Application Support/WeClipSync`。每台设备独立配对。

## 本地构建

需要 Rust 1.92 或更高版本、Git、protoc、Perl 和 C 编译工具链。首次构建会从源码编译 OpenSSL。

- Windows 使用 Visual Studio C++ Build Tools、Windows SDK 和原生 Perl。运行 `.\desktop\build-windows.ps1 -Release`，打开 `target\release\weclipsync.exe`。脚本也能识别解压到 `target\tools` 下的便携版 Perl 和 protoc。图形界面依赖 WebView2 Runtime。
- macOS 安装 Xcode Command Line Tools 和 protobuf。在 Intel 或 Apple Silicon Mac 上运行 `sh desktop/package-macos.sh`，打开 `dist/WeClipSync.app`。脚本按本机架构构建并进行本地签名。

macOS 发布包使用 WeClipSync 专用的自签名证书。维护者在本机安装 `rcodesign`，用 `git config --local weclipsync.macosSigningCertificate` 和 `git config --local weclipsync.macosSigningPasswordFile` 分别设置 P12 和密码文件的绝对路径。两项都未设置时，本地构建使用临时签名。GitHub Actions 从仓库 Secrets 读取 `MACOS_CERTIFICATE_BASE64`（P12 文件的单行 Base64）和 `MACOS_CERTIFICATE_PASSWORD`。发布时会核对证书的 SHA-256 指纹并验证签名，缺少证书或验证失败会停止发布。

Windows 正式签名需要 Windows SDK 中的 SignTool。本机用 `git config --local weclipsync.signingCertificate` 和 `git config --local weclipsync.signingPasswordFile` 分别设置 P12/PFX 证书和密码文件的绝对路径，之后 `-Release` 构建会自动签名并添加 DigiCert 时间戳。GitHub Actions 从仓库 Secrets 读取 `WINDOWS_CERTIFICATE_BASE64`（证书文件的 Base64 编码）和 `WINDOWS_CERTIFICATE_PASSWORD`。两项都未配置时，工作流会提示警告并生成未签名包。

`core` 包含配对、设备状态、收发和回执逻辑。`desktop` 提供剪贴板适配、托盘和窗口。未来 Android 客户端可以通过 `Clipboard` 接口接入共享核心，需要另行实现系统剪贴板和应用生命周期管理。

## 验证

- `cargo test --locked --workspace` 运行离线测试和文件传输回归测试。
- `cargo test --locked -p weclipsync isolated_windows_clipboard -- --ignored` 使用空的非交互 Windows 窗口站验证剪贴板读写和隐私标记。
- `cargo test --locked -p weclipsync-core --test round_trip -- --ignored` 连接真实服务，创建两个临时身份，使用内存剪贴板交换测试文字和 PNG。
