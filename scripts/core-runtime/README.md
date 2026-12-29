# 本地 Core 运行时

本仓库使用带本地补丁的 **herdr-core v0.1.23**。[源码清单](source.json) 固定 Core 的归档、SHA-256 和补丁顺序。Core 与 `ht` 都使用原生 Rust 的 `qwertty-term-vt` 和 `qwertty-term-input`，共用 [VT 清单](../../vendor/qwertty-term-vt.json) 与[本地补丁](../../vendor/qwertty-term-vt.md)，不需要 Zig 或 C 绑定生成器。

## 构建与验证

在仓库根目录运行：

```sh
just build        # 构建 ht 和固定版本的 herdr-core
just test-core    # 构建脚本契约测试和 Core 的 Rust 测试
just smoke        # 用私有 Core 和 PTY 验证真实 TUI
```

依赖见[仓库构建说明](../../README.md#build)。构建和测试均使用本机架构的 `*-unknown-linux-musl` 目标。需要与默认构建完全隔离时，可运行 `python3 scripts/core-runtime/build.py build --cache-dir target/trial-hc`，产物为 `target/trial-hc/bin/herdr-core`。用 `CORE_TUI_HC` 指向这个绝对路径后直接运行 `python3 tests/core-tui/smoke.py`。默认构建也不会改动 `~/.local/bin/`。

[`build.py`](build.py) 校验归档、以零模糊度应用补丁，并在构建或测试前后校验准备好的源码。它不会覆盖手改的准备目录，也不会在构建失败时替换可执行文件。

| 仓库内默认路径 | 用途 |
| --- | --- |
| `.local/hc/downloads/` | 按 SHA-256 缓存归档，升级、清理时保留 |
| `target/core/prepared/<bundle-id>/` | 独立解包、打补丁并校验的源码 |
| `target/core/artifacts/<bundle-id>/` | Cargo 产物，默认只保留最近构建或测试的源码包对应的一套 |
| `target/core/bin/herdr-core` | 构建成功后原子替换的候选文件 |

默认构建和测试共用一把锁，切换源码包时才淘汰旧 Cargo 产物。
`just build` 构建客户端和 Core；`just install` 校验后逐个原子替换
`~/.local/bin/` 中的独立文件，另建 `hc -> herdr-core` 相对链接。
`just clean` 会先检查已展开的 Core 源码，发现手改时拒绝清理；它不会清理
`--cache-dir` 指定的独立目录，也不删除已安装的文件。

**构建不会重启或迁移正在运行的 Core，也不会修改 systemd/linger。** 重新连接旧 socket 仍会使用旧进程。验证新二进制时用[隔离启动器](../core-tui/README.md#隔离试用)和一个未使用的目录；手动启动时同时指定 `--core-home` 和 `--core-session`，并取消继承的 `HC_SOCKET`。`hc --version` 不区分同版本的不同构建，排查时请核对 `source.json` 中的提交和运行中 ELF 的 Build ID。

## 本地补丁

| 补丁 | 保留的行为 | 真实 TUI 验证 |
| --- | --- | --- |
| [0001](patches/0001-ordered-interactive-attach.patch) | 直连的交互客户端可在 `terminal.attach` 中指定 `resize_notifications: true`，保证 **RESIZE → 重画 → 实时 DATA**。被动恢复和自动回包不抢占尺寸。未请求通知的客户端（包括 iOS）仍用 size 事件；观察者的通知协商不变。交互式有序连接不支持跨 Core 转发。 | `just smoke multiclient` |
| [0006](patches/0006-single-winner-image-answers.patch) | 每次图像查询只接收第一份匹配的 `AUTOMATIC_INPUT` 回包。关联的 DA1 放行后，迟到的能力探测回包被丢弃；正常上传 ACK 不受此期限影响，传统 DATA 保持透传，并保留上游对带 `r=` 的动画帧 ACK 的识别。 | `just smoke image-answers` |
| [0007](patches/0007-pty-pixel-geometry.patch) | 将尺寸主控客户端的像素尺寸传给 Linux PTY，供 `kitten icat` 等程序读取。同网格切换主控也会更新像素；客户端的 RESIZE 帧仍是四字节。**重新构建 Core 或重连不会升级已运行的旧 holder。** | `just smoke icat`（依赖 kitten，可用 `CORE_TUI_KITTEN` 指定） |
| [0008](patches/0008-retain-detached-size.patch) | 最后一个能控制尺寸的客户端离开后保留 PTY 的行列数和像素尺寸，不触发额外重排。只剩观察者或被动挂接时也一样，其他交互客户端仍按 `latest` 接管。 | `just test-core`、`just smoke network reconnect multiclient` |
| [0009](patches/0009-native-qwertty.patch) | 用共享的 [herdr-vt](../../crates/herdr-vt/) 替换上游绑定，改用原生键码、解析器、回写、格式化和快照。原 0002 的双屏键盘栈重画与测试移到 [keyboard_replay.rs](../../crates/herdr-vt/src/keyboard_replay.rs)。 | `just test-core`、`just smoke keyboard graphics reconnect` |

构建脚本在临时目录移除旧绑定和空子模块，复制 `crates/herdr-vt/`，再独立校验并展开 qwertty，不复制客户端的生成目录。两个程序使用同一份 `TerminalState` 实现：`ht` 使用 `Terminal`，Core 使用 `CoreTerminal`。角色在编译时区分，各自维护解析器和屏幕，协议仍是 VT 字节流。源码包标识包括两个构建脚本、适配器、VT 来源和补丁、Core 清单和补丁以及 [VT 许可文本](vt-notices.txt)。升级依赖时同步更新 0009 中的锁文件和新增依赖的许可证。

只有固定的上游版本提供等价行为、宣告客户端依赖的能力（如适用），且相关 Core 和 TUI 测试在移除补丁后仍通过，才移除对应补丁。`0004`（重画完成标记）和 `0005`（单元格读取与语义键）已退役，不参与构建。

## 协议边界

- `ht` 新建的 Pane 都用 `keep: true`。丢失进程后，Core 用程序通过 OSC 7577 登记的命令在原 Pane 恢复会话；没有可用声明就开一个 Shell。Core 负责鉴权与保存，客户端不解析或执行命令。`just smoke program-resume` 验证从 TUI 创建、停止私有 Core 到恢复的完整路径。
- 尺寸采用 `latest`：一个 PTY 只有一套网格，由最后操作该 Pane 的客户端决定；其他客户端跟随，空间不足时裁剪而不重新换行。`headless`（默认 `200x120`）只用于未指定初始尺寸的新终端。断开后保留原尺寸，没有超时回退；重连时客户端请求不同尺寸仍会触发调整。
- 有序重画不提供完成标记或宿主绘制确认；重连不会重放投递结果不明的输入。
- Core 只处理直接传输的 Kitty 图像（每屏存储上限 64 MiB），保留 placement 对光标的影响；文件、临时文件和共享内存只由 `ht` 读取。沿用旧版 `GHOSTSNP v1` 的边界：保存网格、占位符、光标、键盘栈和最多 64 KiB 的未完成指令，不保存图片注册表。替换客户端后程序可能需要重发图像。
- 此客户端不支持远程 Core 传输或旧 Herdr 的 CLI API 桥。
