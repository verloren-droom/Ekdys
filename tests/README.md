# 共享测试资料

| 位置 | 用途 |
| --- | --- |
| `integration/account/` | Rust 集成测试调用的账号、邮箱、设备与媒体权限终端驱动。通过匿名管道或套接字传入合成数据。 [账号检查](../scripts/checks/account_terminal.py) |
| `fixtures/plugins/` | 跨宿主、CLI 和 SDK 的合成插件。运行 `npm --prefix sdk/ts run build:fixtures` 准备产物。 [夹具说明](fixtures/plugins/README.md) |
| `fixtures/package-archives.json` | 固定归档字节和摘要，用于验证 TLS 下载、归档安装及包内容。 |
| `support/` | 跨模块复用的进程监督、伪终端和证书夹具。 |
| `platform/` | 原生账号、剪贴板探针。macOS 使用独立命名剪贴板，Android 探针写入合成文本。 |

Linux worker 隔离测试需要同源码的 worker 和见证程序，分别从 `EKDYS_TEST_LINUX_WORKER` 和 `EKDYS_TEST_LINUX_WITNESS` 读取。仅在隔离环境执行 `--ignored --exact syscall_denials_and_address_bound_reap_then_fresh_worker_recovers --test-threads=1`。 [集成测试](../crates/ekdys-executor/tests/linux_isolation.rs) · [构建与运行记录](../docs/development/history/isolation.md#linux计算worker隔离)

Rust 单模块测试随 crate 维护，SDK 接口测试在 `sdk/ts/test/`，Python 工具测试在 `scripts/tests/`。实际业务包的专项回归随插件维护。 [插件目录](../plugins/README.md) [验证规范](../docs/development/verification.md)
