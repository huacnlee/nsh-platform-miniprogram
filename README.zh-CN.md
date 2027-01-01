# nsh-platform-miniprogram

[![crates.io](https://img.shields.io/crates/v/nsh-platform-miniprogram.svg)](https://crates.io/crates/nsh-platform-miniprogram)
[![docs.rs](https://img.shields.io/docsrs/nsh-platform-miniprogram)](https://docs.rs/nsh-platform-miniprogram)

[English](README.md)

在**微信小程序**中运行 [Native Shell](https://github.com/longbridge/nsh)（NSH）应用。

> **仅用于演示，非 NSH 官方平台。** 本项目演示如何在 NSH 仓库之外、基于 NSH 公开的平台扩展能力构建一个平台。NSH 不发布、
> 不测试也不支持它；作者也不打算长期投入维护，因为我们自己没有小程序这类场景的需求。有兴趣接手维护的，欢迎联系
> [@huacnlee](https://github.com/huacnlee)。问题和 PR 请提到这里，而不是 `longbridge/nsh`。

它同时也是 [构建平台](https://github.com/longbridge/nsh/blob/main/website/zh-CN/docs/platform-extensions.md) 一文的完整案例：
NSH 后端的每个部分（引擎、挂载批次、文本、输入、命令行 target）在这里都有一个小而完整的实现。想把 NSH 带到其他平台，
可以对照那篇文档阅读本仓库。

## 使用

本平台是一个[平台 nshm](https://github.com/longbridge/nsh/blob/main/website/zh-CN/docs/nshm.md)，以
[`nsh-platform-miniprogram`](https://crates.io/crates/nsh-platform-miniprogram) 发布在 crates.io。把它加入应用：

```sh
rustup target add wasm32-unknown-unknown
cd my-app
nsh add nsh-platform-miniprogram                    # 写入 nsh.json 的 "dependencies"，并由 nsh.lock 锁定

nsh package --target miniprogram --out dist         # 生成小程序项目
nsh run --target miniprogram                        # 构建并在微信开发者工具中打开
```

之后 `nsh.json` 中会有：

```json
{ "dependencies": { "nsh-platform-miniprogram": "^0.12.0" } }
```

可选的微信配置写在 `nsh.json` 的 `"miniprogram"` 下：

```json
{
  "miniprogram": {
    "appId": "wx1234567890abcdef",
    "minBaseLib": "3.7.0",
    "features": ["highlight", "math"]
  }
}
```

- `appId`：小程序 AppID（`--appid <id>` 可覆盖；默认 `touristappid`）。
- `minBaseLib`：写入 `project.config.json` 的基础库版本（默认 `3.7.0`）。
- `features`：可选，用于显式保留 TSX runner 中的 `nsh/base` 特性或分片（同样读取顶层 `"features"`）。为控制小程序 2 MiB 分包体积上限，`highlight` 和 `math` 默认关闭，按需开启。

> 注：`nsh 0.12.0` 读取这些配置时会打印 ``unknown key `miniprogram`, ignored``；平台 CLI 仍会正常读取并生效。

对于不支持 WebAssembly 的第三方原生 UI set nshm，可在 `nsh.json` 中通过 `"resolve": { "alias": { "my-native-ui": "./src/mp-shim.ts" } }` 映射到 TypeScript/JavaScript 实现。

`--target miniprogram` 时，`nsh` 在应用的 `.nsh/platforms/miniprogram` 中构建平台的二进制 `nsh-platform-miniprogram`
并运行它。应用本身不链接这个平台，原来是 TSX 还是 Rust 应用都不变。生成的项目用
[微信开发者工具](https://developers.weixin.qq.com/miniprogram/dev/devtools/download.html)（`brew install --cask
wechatwebdevtools`）打开；`nsh run` 通过开发者工具的命令行打开项目，需要先开启 **设置 → 安全设置 → 服务端口**。

想直接跟随本仓库的 `main` 而不是 crates.io 发布版，可以从 GitHub 添加：
`nsh add github:huacnlee/nsh-platform-miniprogram`。

在应用中，平台是 `platform.name === "miniprogram"`（TSX）或 `platform_name() == "miniprogram"`（Rust）；`platform.os` 是微信所在手机的系统（`"ios"` 或 `"android"`）。

## 工作原理

```
你的应用（Rust 或 TSX）  组件、布局、状态
nsh-engine             LocalEngine（TSX 启用 nsh-engine/browser），以 WebAssembly 运行在小程序逻辑层
nsh-platform-miniprogram（单个 crate：库是后端，二进制是 CLI）
  src/lib.rs           Runtime：启动并驱动引擎，送回点击、滚动和设备/生命周期变化
  src/encode.rs        每个 MountBatch → JSON 操作（["c", 2, "view"]、["f", 2, 0, 0, 100, 40]……）
  src/text.rs          基于逻辑层 canvas measureText 的 TextEngine；在引擎一侧把多样式文本断成行
  src/effects.rs       阴影、渐变、滤镜、变换、过渡 → CSS
  src/anim.rs          NSH 的动画图，随小程序帧推进；绑定的值以内联 CSS 输出
  src/canvas.rs        canvas 绘制 → 2D context 调用，由 nsh/canvas.js 回放
  src/browser/         改编自 NSH `nsh-platform-web` 的宿主 JS 值与响应式桥接（`browser` feature）
  src/host_backends.rs 对接微信 `wx.*` API 的 Storage、Clipboard、Picker 和 Audio 后端
  src/ffi.rs           模块导出（nsh_mp_*、nsh_browser_*）和导入（nsh_mp.*、nsh_browser.*、nsh.*）
runtime/
  nsh/nsh-mp.js        加载 app.wasm.br（WXWebAssembly），运行定时器和帧，分发事件与宿主服务
  nsh/browser-host.js  通过静态 CommonJS facade 将 nsh_browser_* 接入微信 JS 引擎（无 `eval`）
  nsh/polyfills.js     基于 Rust `url` 的 WHATWG URL 与 URLSearchParams、TextEncoder/TextDecoder、Blob/File、AbortController、WeakRef 及 fetch/WebSocket 明确报错桩
  nsh/tree.js          视图树（普通对象）；每个批次变成最少的 setData 路径
  components/nsh-node  递归组件：每个视图绝对定位在 NSH 布局好的 frame 上
src/cli/（nshm 的二进制 nsh-platform-miniprogram）
  package / run        Rust 根应用：链接 NSH 生成的 `nsh_rust_app`（`app_ui_sets()`），输出单包
                       TSX 应用：`$NSH build --release --split`，按导入裁剪 `nsh/base` 分片（`prune.rs`），
                       通过 OXC 将 ESM 重写为 CommonJS（`cjs.rs`），抽离 i18n，构建 `browser` runner，
                       检查导入/导出并按微信分包结构写出项目、校验 2 MiB 体积上限
```

布局全部由 NSH 完成；小程序只负责把视图放在 frame 上，并把每行文本画在引擎测量的位置。TSX 应用通过 NSH 的
`nsh-engine/browser` 桥接直接运行在微信 JS 引擎中，无需内嵌 QuickJS 或使用 `eval`。

## 状态

- 同时支持 **Rust 根应用**（`nsh.json` 的 `"rust"` + `"root"`）和 **TSX 应用**（`nsh.json` 的 `"entry"` / `App.tsx`）。
- 已支持：视图（背景、圆角、边框、不透明度、裁剪、阴影、渐变、滤镜、背景模糊、变换、样式过渡和关键帧动画），
  文本（各 span 保留自己的字体、字号、字重、颜色、装饰线和字距，共用基线；行内视图），URL 图片和应用自带的图片，
  视频（`<video>`：支持 `autoplay`、`loop`、`muted`、`controls`、`fit`，以及通过 `VideoContext` 运行时控制 `play`/`pause` 与 `playbackRate`），
  canvas（在逻辑层绘制，以图片显示），滚动视图（以及由应用滚动），文本输入（单行和多行：输入、提交、焦点；已关闭
  `adjust-position`，避免微信自动顶起页面与 `keyboardFrame()` / `env(keyboard-inset-height)` 叠加，与 iOS、Android、HarmonyOS 行为一致），
  点击（`onPress`、`onPressIn` / `onPressOut`、`onLongPress`）和按下状态（`active:`），原生动画图（弹簧、时间曲线、跟随滚动偏移的值），
  基于小程序页面的导航栈（小程序自己的导航栏、返回按钮和返回手势），显示在顶层页面之上的模态框和底部弹层，
  浅色和深色外观、安全区、软键盘高度、区域语言、前后台生命周期和窗口尺寸变化，以及 TSX 应用下对接微信能力的
  `Storage`、`Clipboard`（同步 `clipboardGet` 仅返回当前小程序会话内最近一次写入的文本，无法读取其他应用复制的内容，因 `wx.getClipboardData` 为异步接口且会触发微信系统弹窗提示）、
  `Picker`（通过 WASM 线性内存直接传输二进制 `ArrayBuffer`）、`AudioPlayer` 和 `nsh/i18n`。
- 尚未支持：`fetch` 与 `WebSocket`（缺失时安装的桩会明确 reject / 抛错并提示改用 `wx.request` / `wx.connectSocket`），应用自带的字体文件，
  视频 `volume` 音量调节（微信 `<video>` 无音量接口，仅支持静音 `muted`），点击以外的手势（拖动、捏合），
  下拉刷新，列表的吸顶单元格，canvas 上的图片，基线以外对齐方式的行内视图，web view，自定义着色器。

欢迎为以上任何一项提交 PR。

## 包体积

微信限制单个包（主包或分包）上限 **2 MiB**，总包上限 **20 MiB**。模块以 `opt-level = "z"`、fat LTO、`panic = "abort"` 及
`nsh-core` 的 wasm32 裁剪特性构建，并以 brotli 压缩发布（`app.wasm.br`，由 `WXWebAssembly` 加载）：

- **Rust 根应用**：单包发布（`nsh/app.wasm.br`），仅链接 `nsh_rust_app::app_ui_sets()`。
- **TSX 应用**：静态分析打包产物，仅链接实际导入的 `nsh/base` 分片（仅用基础视图或 `NavStack`/`Input` 时零分片），并拆分为微信分包：
  `pkg-nsh-wasm`（WASM 引擎）、`pkg-app`（应用 JS bundle）、按需生成的 `pkg-i18n`（抽离的 UTF-8 翻译）与 `pkg-chunks`
  （动态分片），配合受 2 MiB 预算约束的 `preloadRule` 与 `lazyCodeLoading: "requiredComponents"`。

| 应用 | 模式 | 未压缩 WASM | Brotli `.wasm.br` |
|---|---|---|---|
| `examples/counter` | Rust 根应用 | 3.19 MB | 0.93 MB |
| `examples/counter-tsx` | TSX（裁剪后） | 4.05 MB | 1.14 MB |

任一包超过 2 MiB 或总包超过 20 MiB 时 `package` 会报错（本地开发者工具调试可传入 `--allow-oversize` 降级为警告）。

## 跟随 NSH

本平台针对 NSH `0.12.0` 构建：挂载条目、文本引擎、浏览器桥接协议和事件会随每次发布扩展。本平台版本号与所支持的 NSH
版本对齐；`package` 在写出项目前会校验全部 WebAssembly 导入（`nsh.*`、`nsh_mp.*`、`nsh_browser.*`）和 TSX 导出。

## 开发

```sh
cargo test --locked                                        # 后端（LocalEngine 计数器）和 CLI（prune、CJS、project）
node --test 'runtime/test/*.test.js'                       # 视图树、polyfill 与 CJS facade 单元测试

# 在 Node 上通过真实运行时与编译后的 WASM 模块运行端到端无头测试
cargo install --path . --locked
nsh package examples/counter --target miniprogram --out /tmp/mp-counter
nsh package examples/counter-tsx --target miniprogram --out /tmp/mp-counter-tsx
NSH_MP_PROJECT=/tmp/mp-counter \
NSH_MP_TSX_PROJECT=/tmp/mp-counter-tsx \
NSH_MP_WASM=examples/counter-tsx/.nsh/miniprogram/runner/target/wasm32-unknown-unknown/release/nsh_miniprogram_runner.wasm \
  node --test 'runtime/test/*.test.js'
```

设置 `NSH_MINIPROGRAM_SOURCE=<checkout>` 后，CLI 会基于本仓库的本地 checkout 构建 runner。

## 许可证

Apache-2.0。
