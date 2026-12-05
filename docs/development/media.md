# 可选媒体组件的构建与验证

采用一个按需安装的基础解码组件，核心安装不携带FFmpeg、外部完整播放器或每种编码器的重复副本。职责、固定范围及失败策略见[媒体契约](../contracts/host/media.md)。当前实现构建／完整性工具、Linux受信Rust有界预览、原加密记录消费者及本人账号的受限远端预览；共享媒体对象授权及撤销已接入原账号目录与私密管理终端，满段可显式加密归档并撤销后换段；插件SDK的精确记录选择器与原Engine受信Rust入口已接通，账号认证传输及CLI密文接收已接通；独立server进程已提供显式装配，其他OS隔离与正式签名安装仍待验；实际结果见[有界预览](#有界运行预览)。

此构建产物供受信服务端提供有界预览。 [界面呈现与服务端预览](../contracts/host/media.md#界面呈现与服务端预览)

## 固定来源

2026-11-17查询FFmpeg[官方发布](https://ffmpeg.org/download.html)及[安全公告](https://ffmpeg.org/security.html)：本次采用9.0.2稳定版，未取得官方LTS保证。源码包与官方发布密钥分别留存，实际GnuPG验证得到官网独立列明的`FCF986EA15E6E293A5644F10B4322F04D67658D8`完整指纹；修改源码字节后的同次验证拒绝。zlib1.4源码摘要与[上游发布资产](https://github.com/madler/zlib/releases/tag/v1.4)公布的摘要一致。固定值见[配置](../../scripts/build/media_profile.json)，原始响应及验证日志见`.cache/media-20261117/`。签名验证工具来自Alpine官方HTTPS包，记录了版本和摘要；本轮未独立核验该仓库APK签名，保留此工具供应链限制。

本次官方安全公告及OSV精确FFmpeg版本查询作为维护输入；未返回匹配记录不证明无漏洞。正式发布或升级前重新核对支持状态、公告及实际启用范围。FFmpeg基础配置不启用GPL／nonfree或外部x264／x265编码库；构建产物保留LGPL及zlib许可和源码／配方信息。合成测试所用开发机完整版编码器不进入组件。

## 离线构建

准备与固定摘要匹配的两个上游源码归档及完整工具链，再运行以下维护者命令。工具本身不下载；普通用户未来取得发布的目标二进制组件，无需执行此命令。

```sh
python3 -m scripts.build.media build --target macos-arm64 \
  --ffmpeg-source /path/to/ffmpeg-9.0.2.tar.xz \
  --zlib-source /path/to/zlib-1.4.tar.gz \
  --cc /usr/bin/clang --ar /usr/bin/ar --ranlib /usr/bin/ranlib \
  --work-dir /path/to/new-media-build
```

Linux交叉构建使用`--target linux-arm64-musl`，显式提供完整musl C编译器、对应归档工具、`--linker /path/to/ld.lld`及`--strip /path/to/llvm-strip`。采用static PIE、不可执行栈及RELRO／立即绑定，编译器须支持对应musl启动对象和静态运行库；只有C头文件的包装器不足以链接，应明确失败。多调用名工具须保留`llvm-ranlib`等入口名，不能解析符号链接后改成`llvm-ar`。Linux包另保留musl和GCC运行库许可；从包内配方重建时用`--runtime-licenses ../LICENSES`显式指定这些许可。本轮失败及修正均保留。当前构建入口只有这两个ARM64目标；其他OS／架构是后续目标，不能用ARM64结果外推。

输出工作目录保留`build.log`、`build.json`、源码和`ekdys-media-TARGET.tar.gz`。`build.json`记录实际命令、工具摘要、源摘要及安装／下载字节。gzip沿用现有包格式，避免为少量下载节省额外引入产品端解压依赖；源码、测试样本、调试信息、静态归档及构建工具链不塞入用户二进制下载包。正式发布所需对应源码可作为独立源码附件分发。

## 完整性与合成解码

`EXPECTED_SHA256`必须从独立可信的发布元数据取得；不能从待验包自己的manifest中抄取。

```sh
python3 -m scripts.build.media verify --target macos-arm64 \
  --archive /path/to/ekdys-media-macos-arm64.tar.gz \
  --expected-sha256 EXPECTED_SHA256
python3 -m scripts.checks.media --target macos-arm64 \
  --archive /path/to/ekdys-media-macos-arm64.tar.gz \
  --expected-sha256 EXPECTED_SHA256 --report /path/to/new-report.json
python3 -W error::ResourceWarning -m unittest scripts.tests.test_media
```

第一条不执行包；第二条明确执行操作者已独立信任的后端，仅解码[合成测试向量](../../tests/fixtures/media/README.md)，检查精确功能清单、已知输出、禁用协议及失败后恢复，不提供任意用户媒体输入，也不证明OS隔离。Linux另在无外部网卡／无宿主挂载的512MiB参考VM中运行相同向量，结果继续只在[进度](history/server.md#可选媒体组件构建)登记。

## 体积和资源口径

下载字节、安装字节、运行内存和解码吞吐分别测量。包体按OS／架构独立构建，不一次下载所有平台；共享后端不随每个插件复制。保持所选格式、原授权与加密边界、许可证和CPU汇编优化，不用去掉必要安全检查或性能路径压缩数字。

小图片／短音频测试只能确认功能和该样本成本，不能证明512MB设备的高清播放、多并发或长时稳定性。原始1080p RGBA单帧约7.91MiB，连续帧、解码参考帧及调用方缓冲须另计；正式流式预算、背压及完整进程资源属于运行入口与业务验收。

## 有界运行预览

受信Rust调用入口与封闭参数、预算和错误以[媒体契约](../contracts/host/media.md#linux有界预览实现范围)为唯一来源，实现位于`crates/ekdys-media`及独立`apps/ekdys-media-worker`。默认server／CLI不链接该可选库、不创建媒体线程；显式server media构建启用下述本人、共享对象及插件选择消费者。可选sqlcipher构建已提供[加密记录消费者](../contracts/host/media.md#加密记录的受信预览消费者)，沿原Store和Host双许可借用精确修订，最终复核通过才交付清零持有的输出；本人账号的受限远端消费者已接入原目录与CLI密文通道，使用和限制见[账号预览](local-servers.md#本人账号的受限远端预览)；共享对象授权及撤销的Rust装配／私密终端见[账号契约](../contracts/host/accounts.md#共享媒体对象授权与撤销)；[插件SDK选择器与原Engine受信Rust消费者](../contracts/host/media.md#插件选择与原engine预览)已接通；插件选择经账号认证传输及CLI密文通道交付，普通data／P2P路由不提供解码旁路；独立server进程装配见[本地入口](local-servers.md#独立服务进程的插件媒体装配)，正式组件安装另验。macOS后端构建不取得不可信输入运行资格。所选Linux基础格式／隔离、父死亡及回收证据见[E-ACCOUNT-MEDIA-31](history/server.md#账号设备管理与linux媒体预览)，原加密记录到隔离预览的实际组合见[E-STORED-MEDIA-35](history/server.md#加密记录的受控媒体预览)。

E-ACCOUNT-MEDIA-31修正构建配方对`native_source.py`的包内依赖，精确成员校验同步调整；该批包沿用独立钉住的原后端字节和许可证，仅重新打包完整配方，旧归档及证据不变。该批包摘要、源差异、运行及完整验收见`.cache/account-media-20261119/validation.json`，仍保留`runtime_admitted:false`，没有正式签发／安装或跨平台声明。
