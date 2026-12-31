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
    "minBaseLib": "3.7.0"
  }
}
```

> 注：`nsh 0.12.0` 读取这些配置时会打印 ``unknown key `miniprogram`, ignored``；平台 CLI 仍会正常读取并生效。

`--target miniprogram` 时，`nsh` 在应用的 `.nsh/platforms/miniprogram` 中构建平台的二进制 `nsh-platform-miniprogram`
并运行它。应用本身不链接这个平台，原来是 TSX 还是 Rust 应用都不变。生成的项目用
[微信开发者工具](https://developers.weixin.qq.com/miniprogram/dev/devtools/download.html)（`brew install --cask
wechatwebdevtools`）打开；`--appid <id>` 覆盖 `miniprogram.appId`（默认是测试号）。`nsh run` 通过开发者工具的命令行打开项目，
需要先开启 **设置 → 安全设置 → 服务端口**。

想直接跟随本仓库的 `main` 而不是 crates.io 发布版，可以从 GitHub 添加：
`nsh add github:huacnlee/nsh-platform-miniprogram`。

在应用中，平台是 `platform.name === "miniprogram"`（TSX）或 `platform_name() == "miniprogram"`（Rust）；`platform.os` 是微信所在手机的系统（`"ios"` 或 `"android"`）。

## 工作原理

```
你的应用（Rust）         组件、布局、状态
nsh-engine             LocalEngine，以 WebAssembly 运行在小程序逻辑层
nsh-platform-miniprogram（单个 crate：库是后端，二进制是 CLI）
  src/lib.rs           Runtime：启动并驱动引擎，送回点击、滚动和尺寸变化
  src/encode.rs        每个 MountBatch → JSON 操作（["c", 2, "view"]、["f", 2, 0, 0, 100, 40]……）
  src/text.rs          基于逻辑层 canvas measureText 的 TextEngine；在引擎一侧把多样式的文本断成行
  src/effects.rs       阴影、渐变、滤镜、变换、过渡 → CSS
  src/anim.rs          NSH 的动画图，随小程序的帧推进；绑定的值以内联 CSS 输出
  src/canvas.rs        canvas 的绘制 → 2D context 调用，由 nsh/canvas.js 回放
  src/ffi.rs           模块的导出（nsh_mp_*）和导入（nsh_mp.*、nsh.*）
runtime/
  nsh/nsh-mp.js        加载 app.wasm.br（WXWebAssembly），运行定时器和帧，分发事件
  nsh/tree.js          视图树（普通对象）；每个批次变成最少的 setData 路径
  components/nsh-node  递归组件：每个视图绝对定位在 NSH 布局好的 frame 上
src/cli/（nshm 的二进制 nsh-platform-miniprogram）
  package / run        `$NSH build <app>`，基于 NSH 生成的 `nsh_rust_app` 写出 cdylib runner，按体积优化构建到
                       wasm32，检查导入，写出项目，模块用 brotli 压缩
```

布局全部由 NSH 完成；小程序只负责把视图放在 frame 上，并把每行文本画在引擎测量的位置。

## 状态

- 支持用 **Rust** 编写的应用（`nsh.json` 的 `"rust"` 和 `"root"`）。TSX 应用需要 QuickJS，本平台暂未把它构建到 WebAssembly。
- 已支持：视图（背景、圆角、边框、不透明度、裁剪、阴影、渐变、滤镜、背景模糊、变换、样式过渡和关键帧动画），
  文本（各 span 保留自己的字体、字号、字重、颜色、装饰线和字距，共用基线；行内视图），URL 图片和应用自带的图片，
  视频（`<video>`：支持 `autoplay`、`loop`、`muted`、`controls`、`fit`，以及通过 `VideoContext` 运行时控制 `play`/`pause` 与 `playbackRate`），
  canvas（在逻辑层绘制，以图片显示），滚动视图（以及由应用滚动），文本输入（单行和多行：输入、提交、焦点；已关闭
  `adjust-position`，避免微信自动顶起页面与 `keyboardFrame()` / `env(keyboard-inset-height)` 叠加，与 iOS、Android、HarmonyOS 行为一致），
  点击（`onPress`、`onPressIn` / `onPressOut`、`onLongPress`）和按下状态（`active:`），原生动画图（弹簧、时间曲线、跟随滚动偏移的值），
  基于小程序页面的导航栈（小程序自己的导航栏、返回按钮和返回手势），显示在顶层页面之上的模态框和底部弹层，
  浅色和深色外观、安全区、软键盘高度、区域语言、前后台生命周期和窗口尺寸变化。
- 尚未支持：应用自带的字体文件，视频 `volume` 音量调节（微信 `<video>` 无音量接口，仅支持静音 `muted`），点击以外的手势（拖动、捏合），
  下拉刷新，列表的吸顶单元格，canvas 上的图片，基线以外对齐方式的行内视图，web view。

欢迎为以上任何一项提交 PR。

## 包体积

小程序主包上限 2 MB。模块以 `opt-level = "z"`、fat LTO 和 `panic = "abort"` 构建，只链接应用自己的 UI set
（`nsh_rust_app::app_ui_sets()`，不含 `nsh/base` 面向 TSX 的注册表），并以 brotli 压缩发布（`app.wasm.br`，基础库
2.14.0 起 `WXWebAssembly` 可直接加载）。

| 应用 | 模块 | 压缩后 |
|---|---|---|
| `examples/counter` | 3.19 MB | 0.93 MB |
| NSH 的 `examples/gallery-rs` | 6.28 MB | 1.54 MB |

主包超过 2 MiB 时 `package` 会报错（本地开发者工具调试可传入 `--allow-oversize` 降级为警告）。

## 跟随 NSH

本平台针对 NSH `0.12.0` 构建：挂载条目、文本引擎和事件是 NSH 的协议，会随每次发布扩展。本平台版本号与所支持的 NSH
版本对齐；在 WebAssembly 中，NSH 的 crate 会从宿主导入几个函数（`nsh.now_ms`、`nsh.date_now_ms`、`nsh.local_offset`），
新版 NSH 需要运行时未提供的导入时，`package` 会报错。

## 开发

```sh
cargo test                                   # 后端（在 LocalEngine 上运行的计数器）和 CLI
node --test 'runtime/test/*.test.js'         # 运行时的视图树

# 完整应用：打包计数器，再在 Node 上通过真实运行时运行它的真实模块
# （examples/counter 从本仓库取平台："dependencies" → { "path": "../.." }）
nsh package examples/counter --target miniprogram --out /tmp/mp-counter
NSH_MP_PROJECT=/tmp/mp-counter node --test 'runtime/test/*.test.js'
```

设置 `NSH_MINIPROGRAM_SOURCE=<checkout>` 后，CLI 会基于本仓库的本地 checkout 构建 runner。

## 许可证

Apache-2.0。
