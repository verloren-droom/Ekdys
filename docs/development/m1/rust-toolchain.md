# M1 Rust 工具链

复核：2026-11-12。当前固定Rust/Cargo **1.99.1**，本次官方stable分发清单与本机编译器版本及commit一致，保留该版本。工具链更新依据上游维护状态、安全公告和兼容性证据。本页分别记录当前复核与2026-11-05的升级验证，不把历史检查或性能结果当作当前源码的验收。最新项目结果统一见[进度](../progress.md)，原升级证据见[E-RUST-TOOLCHAIN-01](../history/evidence.md#当前证据与未验证)。

## 2026-11-12版本与缺陷复核

本次完整读取[官方stable分发清单](https://static.rust-lang.org/dist/channel-rust-stable.toml)，清单日期仍为2026-10-15，rust／rustc为1.99.1，commit为`58cf8f9c35b355199727627d07ae34a4e2846d67`，与本机`aarch64-apple-darwin`一致。[官方博客订阅](https://blog.rust-lang.org/feed.xml)尚未包含1.100.0发布公告；[stable分支发布说明](https://github.com/rust-lang/rust/blob/stable/RELEASES.md)已列出2026-11-12的1.100.0，但该版本的[专用分发清单](https://static.rust-lang.org/dist/channel-rust-1.100.0.toml)本次返回HTTP404。因此不将仓库内发布说明视作工具链已正式可获取，不安装预发布版本，也不调整pin、最低版本或依赖。正式分发可用后，按相同完整回归及性能门槛评估升级。

[1.99.1公告](https://blog.rust-lang.org/2026/10/15/Rust-1.99.1/)的三项回归修复已包含在当前版本：部分UEFI／嵌入式目标的wcslen fallback、x86_64 FFI bool返回值高位处理，以及macOS直接调用rustc时rust-lld的libLLVM加载路径。macOS链接器与当前开发相关，x86_64属于后续目标；没有证据将当前运行时长等待归因于这些已修复问题。1.100.0说明中的SGX waitqueue soundness修复涉及SGX目标，本项目当前验证目标不是SGX；此判断不替代全部标准库及第三方依赖审计。

同时核对[官方Miri缓存泄密公告](https://blog.rust-lang.org/2026/09/21/github-actions-leaking-secrets-when-miri-output-is-cached/)：Miri输出可能把运行环境留在target中，公开CI缓存可暴露其中秘密。当前CI仅执行文档检查，未运行Miri或使用target缓存；当前仓库配置没有该公告的命中组合。后续引入Miri／缓存须按秘密隔离规则处理，不能把工具链更新当作该配置风险的替代措施。

官方原文、SHA256、本机版本与获取失败记录保留于`.cache/m3-storage-wait/rust-assessment.json`及同目录原文。首次stable下载超时的部分文件单独保留，结论依据后来完整解析的清单；本次未安装或修改工具链。该复核不是完整编译器／供应链漏洞审计。

## 版本与来源

2026-11-05升级时读取 [Rust官方stable发行清单](https://static.rust-lang.org/dist/channel-rust-stable.toml)及 [Rust1.99.1官方公告](https://blog.rust-lang.org/2026/10/15/Rust-1.99.1/)，清单日期为2026-10-15，版本为 `1.99.1 (58cf8f9c3 2026-10-13)`。该补丁修复部分目标的 `wcslen` 链接、x86_64 FFI `bool` 返回值误编译，以及macOS上直接调用编译器时 `rust-lld` 加载 `libLLVM` 的问题。原始清单、公告和升级命令证据保留于 `.cache/rust-upgrade/`；这不表示已经完成全部编译器或项目依赖漏洞审计，也不把稳定版称为LTS。

[rust-toolchain.toml](../../../rust-toolchain.toml)固定实际开发与检查工具链为1.99.1，采用minimal安装及rustfmt、Clippy组件；[workspace清单](../../../Cargo.toml)的 `rust-version = "1.99"` 声明最低Rust版本，edition仍为2024。最低版本声明与本次实际验证的1.99.1补丁版本分别记录，不声称已在1.99.0执行检查。项目和SDK版本仍为0.1.0，依赖继续由原锁文件固定；升级编译器不自动更新第三方依赖。

[Rust官方安全政策](https://www.rust-lang.org/policies/security)明确仅为最新stable及最新beta/nightly提供支持和安全更新；本轮采用最新stable，不停留在仅满足依赖MSRV的1.89。固定版本用于可重现，后续仍须跟随官方维护与安全公告核查更新。

## 安装与执行

使用 [Rust官方安装入口](https://www.rust-lang.org/tools/install)取得rustup，再在仓库根目录安装固定版本：

```sh
rustup toolchain install 1.99.1 --profile minimal --component rustfmt --component clippy
rustup run 1.99.1 rustc --version
rustup run 1.99.1 cargo --version
```

`rust-toolchain.toml`由rustup选择机制读取。若PATH优先命中Homebrew等独立安装的cargo/rustc，直接运行它们不保证遵循该文件；不要用旧可执行文件的版本或构建结果登记新工具链通过。直接Cargo命令显式选择工具链，例如：

```sh
rustup run 1.99.1 cargo fmt --all --check
rustup run 1.99.1 cargo clippy --workspace --all-targets --locked --offline -- -D warnings
```

Python检查与基准脚本共用 [工具链选择器](../../../scripts/ekdys_tools/rust_toolchain.py)，读取同一固定版本，通过rustup解析实际cargo／rustc路径，显式选择匹配的工具及子进程PATH；缺少rustup、工具链或组件时明确失败，不回退Homebrew或其他旧工具。正常入口无需额外包装：

```sh
python3 -m scripts.checks.workspace
python3 -m scripts.benchmarks.execution --profile standard --repeat 3
```

先准备 [锁定开发依赖](local-host.md#环境与重现)，并核对本次日志中的实际工具链。脚本仍使用既有Cargo缓存和进程监督；真实应用测试保持仅回环，基准与浏览器取证分别报告，不因工具链切换放宽原限额或补写未运行结果。

## 2026-11-05升级验证记录

本轮已在1.99.1下通过完整检查：245项Rust功能＋1doc、54项SDK/Web、66项Python，真实网络测试无过滤；4个私有资源限制child helper与1项容量测试仍按原设计忽略。格式、workspace all-targets Clippy `-D warnings`、debug构建与TS/JS探针通过，Release清理后重建无告警。保留 `unsafe_code = "forbid"`、原预算和锁文件。

适配仅将4处已弃用Atomic `fetch_update`替换为同语义 `try_update`，折叠actor成功分支，以及使性能入口在debug运行时继续明确拒绝。显式运行debug容量测试得到预期失败，在任何负载前报告 `performance workloads require --release`；Release负载见下方三轮基准。

首次Release虽退出0，但 `rust-objcopy`因找不到LLVM动态库而SIGABRT，裁剪失败，未当作成功。选择器现在依据 [rustup1.29.3官方源码](https://github.com/rust-lang/rustup/blob/1.29.3/src/toolchain.rs) 为私有子环境设置同一工具链的运行时库搜索路径：macOS用fallback路径并保留默认／已有条目，其他POSIX用LD路径。未修改全局环境或关闭strip。清理host与ekdys-server的Release缓存后实际重建成功；首次告警与最终日志均保留。

检查／基准共用实际工具路径与运行环境，缺组件明确拒绝；源码摘要包含固定工具链与选择器。安装器同时自动更新rustup至1.29.3，既有全局默认工具链和shell配置保持，项目靠精确pin选择。

最终worker与component的standard各3轮通过，分别每轮12／6场景，意外错误均为0；有意拒绝／VM故障按原预期单独核算。64KiB输入输出、并发4每轮128/128成功。报告为 `.cache/performance/20261105T004559847081Z-worker-standard.json` 及 `20261105T004652718795Z-component-standard.json`，均记录实际Rust/Cargo与本轮源码摘要。

同次Release的Zen1.24b两个临时profile、原证书校验和认证／连接／会话／权限恢复通过，60秒soak960/960，未知／重复／接受未观察均0；planned→peer p99/max为16/79ms，原25/100ms门槛保持。服务端与可见worker的采样峰值8000KiB，平均单核CPU2.429%，不含浏览器；原16MiB/10%门槛通过。应用正常停机及负载后新操作通过，不构成低配、高在线或长期资格，也不关闭旧startup、64KiB期限或事件长尾根因。

本轮来源、命令、日志、产物SHA256、223文件基线与最终源码／差异集中于 `.cache/rust-upgrade/validation.json`；最终worker取基准构建后交给浏览器的实际产物，事件服务取workspace Release重建产物；两者均用1.99.1。基准前workspace产物身份另存 `workspace-artifacts-before-benchmark.json`，不将其worker摘要与后续产物混用。主要日志是 `full-m1-complete.log`、`release-final.log`、`browser-soak.log`，浏览器结构化记录为 `browser-soak-report.json`。来源4份原文及摘要见 `official.json`，实际工具版本／私有环境见 `toolchain.json`。内部复核覆盖工具、测试、API 及上游 loader 策略。

升级选择覆盖rusqlite所要求的Rust1.89及libsqlite3-sys所要求的1.88。当前采用rusqlite0.41.1/sys0.39.1非bundled链接官方SQLCipher4.20.0/CommonCrypto，实际链接及适配证据见[存储适配记录](storage.md)。产品受控存储、供钥／恢复及保护语义的后续实现与验收分别见[产品存储](../m2/storage.md)、[启动与恢复](../m2/startup-credentials.md)及[当前进度](../progress.md)，不沿用本次历史升级记录判断其完成状态。
