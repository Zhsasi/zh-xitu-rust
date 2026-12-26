# ZH 洗图工具 · Rust

面向 Windows 的批量图生图工具。把图片拖入工作区，为选中的任务添加公共参考图，使用提示词模板生成不同版本，再对比历史成图。工作进度会自动暂存，也可以保存为 `.xitu` 项目文件。

## 从源码运行

在已安装 Rust、Cargo 和对应 Windows 链接工具的环境中，进入项目根目录运行：

```powershell
cargo run --locked --release
```

程序会启动本机服务并打开浏览器。如果窗口没有自动打开，可访问 `http://127.0.0.1:15381`。仅编译时运行 `cargo build --locked --release`，默认输出为 `target\release\zh-xitu-rust.exe`。

`build.ps1` 是原开发环境的可选打包脚本，使用 Windows GNU 工具链。使用前请按本机环境调整 `$targetDir` 和 `$rcedit` 路径；缺少 rcedit 时将跳过图标与版本信息写入。

## 首次使用

1. 拖入 JPG、PNG、WebP 或 BMP 图片，或按 `Ctrl+O` 打开已有的 `.xitu` 项目。
2. 在「API 管理」中填写自己的接口地址、模型和 API Key，并测试连接。不配置密钥也能查看已有项目和历史成图。
3. 选择图片，填写提示词，按需添加参考图，再发起生成。按 `Ctrl+S` 保存项目。

生成时，所选图片、参考图和提示词会发送到配置的服务提供商，可能产生费用。请仅使用可信接口，并确认图片可以分享给该服务。

## 本地数据

默认数据目录为 `%APPDATA%\ZH洗图工具`，包含 API 配置和暂存工作区。不要将该目录或密钥提交到仓库。分享 `.xitu` 文件前，请检查其中的图片与提示词。

- `ZHXITU_DATA_DIR`：自定义本地数据目录。
- `ZHXITU_PORT`：更改本机服务端口，默认 `15381`。
- `ZHXITU_NO_BROWSER=1`：不自动打开浏览器。
