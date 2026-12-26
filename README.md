# WeClipSync

Windows 和 macOS 的独立剪贴板客户端。通过 [wx-ime-sdk](https://github.com/mkdir700/wx-ime-sdk) 接入微信输入法跨设备粘贴服务，保留当前输入法即可使用。该 SDK 由社区维护，服务协议变化可能影响兼容性。

## 使用

1. 在一台设备上点「生成配对码」，也可以使用微信输入法「跨设备粘贴」生成的配对码。
2. 在另一台设备上点「输入配对码」，输入六位数字。在发码端核对设备名称并确认。
3. 在一端复制文字或图片，等另一端收到后粘贴。关闭窗口后从 Windows 托盘或 Mac 菜单栏打开、暂停或退出。

配对后新复制的内容会经微信输入法服务发送给同组设备。只同步最新一项，文字上限 1 MiB，编码后图片上限 16 MiB。暂停期间本机复制的内容会跳过。恢复时可能收到对端仍有效的最新内容。

「排除应用」用于限制本机发送。Windows 按剪贴板所属进程的文件名匹配，Mac 按读取时的前台应用名或 Bundle ID 匹配。在 Mac 上快速切换窗口会影响判断。复制敏感内容前可从托盘或菜单栏暂停。

设备身份和待确认的接收内容保存在用户数据目录下。Windows 为 `%LOCALAPPDATA%\WeClipSync`，macOS 为 `~/Library/Application Support/WeClipSync`。每台设备独立配对。

## 本地构建

需要 Rust 1.92 或更高版本、Git、protoc、Perl 和 C 编译工具链。首次构建会从源码编译 OpenSSL。

- Windows 使用 Visual Studio C++ Build Tools、Windows SDK 和原生 Perl。运行 `.\desktop\build-windows.ps1 -Release`，打开 `target\release\weclipsync.exe`。脚本也能识别解压到 `target\tools` 下的便携版 Perl 和 protoc。图形界面依赖 WebView2 Runtime。
- macOS 安装 Xcode Command Line Tools 和 protobuf。在 Intel 或 Apple Silicon Mac 上运行 `sh desktop/package-macos.sh`，打开 `dist/WeClipSync.app`。脚本按本机架构构建并进行本地签名。

`core` 包含配对、设备状态、收发和回执逻辑。`desktop` 提供剪贴板适配、托盘和窗口。未来 Android 客户端可以通过 `Clipboard` 接口接入共享核心，需要另行实现系统剪贴板和应用生命周期管理。

## 验证

- `cargo test --locked --workspace` 运行离线测试。
- `cargo test --locked -p weclipsync isolated_windows_clipboard -- --ignored` 使用空的非交互 Windows 窗口站验证剪贴板读写和隐私标记。
- `cargo test --locked -p weclipsync-core --test round_trip -- --ignored` 连接真实服务，创建两个临时身份，使用内存剪贴板交换测试文字和 PNG。
