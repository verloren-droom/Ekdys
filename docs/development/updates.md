# 构建、发布与更新

服务端和 CLI 共用原生更新器。它验证发行记录的签名、逐文件 SHA-256、目标与构建类型，并使用独立递增的构建序号识别同版本的新构建。 [原生更新契约](../contracts/host/self-update.md) · [实施进度](progress.md)

## GitHub 下载渠道

客户端与 CLI 归档在 `v<版本>` 下载，服务端归档及 CLI／服务端共用的签名更新在 `server-v<版本>` 下载。[GitHub Releases](https://github.com/verloren-droom/Ekdys/releases)

第一方插件通过独立的 `plugin-<名称>-v<版本>` Release 提供归档和校验清单。[插件更新](../contracts/host/package-sources.md#客户端插件更新)

## Flutter 客户端构建与发布

[客户端 CI](../../.github/workflows/client.yml) 在分支提交、PR、手动触发及产品标签推送时构建五个目标。Flutter 提交与使用 Pub 官方源的依赖锁文件固定。macOS 和 iOS 从 Flutter 官方发行源下载 macOS SDK，校验归档 SHA-256 后解压并核对实际 Flutter 提交。macOS 使用同次构建的 CLI、worker 和测试包执行界面及授权回归，其他目标各自执行构建及产物核对。Android 由[公用 SDK 准备步骤](../../.github/actions/setup-android/action.yml)安装并校验固定命令行工具，同时准备 Android 平台、Build Tools 和 NDK。Actions 产物包含实际源码提交、Flutter 提交、版本元数据、字节数和 SHA-256。准备和构建日志实时输出并保留。

| 目标 | 构建产物 | 发布位置 |
| --- | --- | --- |
| macOS arm64 | 含 CLI／worker 的 DMG，应用采用 ad-hoc 签名 | Actions、开发预览及当前正式 Release |
| Android arm64 | 含 CLI／worker 的开发签名 APK | Actions 与开发预览 Release |
| Ubuntu 24.04 Linux x64 | 含 CLI／worker 的 GTK tar.gz。启用系统凭据适配的构建需要 libsecret 运行库（Ubuntu 为 `libsecret-1-0`）。启用本地媒体的构建需要 GStreamer 核心与基础运行库。Ubuntu 可安装 `gstreamer1.0-plugins-base`、`gstreamer1.0-plugins-good` 和 `gstreamer1.0-libav` 提供 MP4、AAC 和 H.264 支持 | Actions 与开发预览 Release |
| Windows x64 | 未签名界面预览安装 EXE | Actions、开发预览及当前正式 Release |
| iOS arm64 | 未签名 IPA，内含 `Payload/Ekdys.app` | Actions、开发预览及当前正式 Release |

仓库启用 Actions 后，推送 `v0.1.1-preview.1` 等 `v<版本>-preview.N` 标签会触发整套构建；版本必须与 Cargo 工作区和 Flutter pubspec 一致。`N` 为正整数。全矩阵通过后，`publish-preview` 在 GitHub `client-preview` 环境读取本次构建收据，核对源码、Flutter 提交及附件大小，再复核暂存附件的 SHA-256。成功后创建含五个平台构建、已验证 TypeScript SDK、SHA256SUMS 和构建来源记录的预发行 Release。PR、普通分支和手动运行只生成 Actions 产物。正式版本标签的客户端构建也保留候选供签发。发布任务持有专用写权限，稳定更新只读取正式客户端标签。

含原生运行时的开发预览从当前源码构建 CLI 与 worker。macOS 和 Android 在封装时校对实际二进制，Linux 在归档前核对内置 CLI、worker 的摘要与本次构建元数据。第一方插件单独构建，交付前由同源码的 CLI 校验清单、入口和资源。 [客户端构建](../../apps/ekdys-client/README.md#构建与检查) · [插件发布工作流](../../.github/workflows/plugin-packages.yml)

Release 构建在签名和记录摘要前精简产物。Flutter 编译入口并裁剪图标，Android 使用 R8 和资源压缩，Linux 剔除主程序的调试与未使用符号，Windows 按程序和动态库的依赖收集 Visual C++ 运行库。Apple 应用移除随框架复制的编译接口。各端保留语言、字体、着色器、许可、隐私声明、运行时与校验信息。插件和测试资源混入客户端时构建失败。

### 正式签名材料与接入点

签名私钥、证书容器、口令及服务凭据由发布方留在专用签名环境。签名阶段消费已经构建并核对摘要的候选。从客户端工作流选择归档时，发布工具要求对应平台构建作业成功，跳过的作业不能提供候选。发布任务使用独立选定的公共签名身份验证已签产物，并计算签名后的最终摘要。CI 的预览任务无需接触正式签名材料。

| 对象 | 发布方准备 | 正式流程接入点 |
| --- | --- | --- |
| macOS | Developer ID Application 身份、与 App ID 和证书匹配的 Developer ID 描述文件及钥匙串公证凭据 | `python3 -m scripts.build.macos_signed distribution` 构建、签名、提交公证、装订票据并核对最终 DMG 内的 App。 [macOS 签名归档](#macos-签名归档) |
| Android | 直接分发使用发行密钥库和预期证书 SHA-256。Google Play 使用 Play App Signing 和上传密钥 | `python3 -m scripts.build.android_signed` 构建 ARM64 Release APK、对齐、签名并校验最终产物。 [Android 签名](#android-签名) |
| iOS | Apple Distribution 身份、与 Bundle ID 和 entitlement 对应的描述文件，以及目标渠道的发布权限 | 构建任务生成未签名 IPA，移除内嵌框架的临时签名并核对应用版本、设备平台和可执行权限。正式签名机执行 Xcode Archive／Export，按 TestFlight、App Store 或约定设备渠道分别验收 |
| Windows | 支持 Authenticode 的签名服务或证书，以及 RFC 3161 时间戳服务 | 在最终 EXE／安装程序上签名并用 `signtool verify /pa` 检查发布者、签名及时间戳。Windows 运行时适配另验 |
| Linux | 由发布方独立固定的发行公钥与对应私钥，或目标发行渠道的包签名身份 | 在最终归档计算 `SHA256SUMS`，对清单做分离签名，发行方独立交付可核对的公钥指纹 |
| CLI／Server | 离线 Ed25519 私钥和独立可信的原始公钥 | 已有 `candidate` → 离线签名 → `promote`。签名方只接收公开 `signing-message`，返回公开签名。验证与发布见[原生工作流](#工作流) |

正式客户端签名和公证仍需提供相应平台的签名环境及独立公开身份。对外提供测试材料时可分享应用 ID、Team ID、公钥及证书指纹。口令、可导出私钥与认证令牌通过对应签名工具的私密输入提交。

### macOS 与 iOS 当前发行

macOS 发布 `ekdys-<版本>-macos-arm64.dmg`，内含采用 ad-hoc 签名的应用及 CLI 和 worker。打开 DMG 后把 Ekdys 拖到「应用程序」。iOS 发布 `ekdys-<版本>-ios-arm64-unsigned.ipa`，安装到真机前需 Apple 签名和设备配置。`latest.json` 记录各平台下载项、源码提交、大小、SHA-256 和适用的签名信息。预览附件包含 `preview.N`。

[客户端归档发布工作流](../../.github/workflows/client-archives.yml) 复核标签构建的源码、Flutter 修订、大小和摘要，将 Apple 安装文件暂存到产品 Release。可在 `main` 填写客户端 `source_run` 手动暂存。

### Linux 与 Windows 客户端预览

Linux 和 Windows 共用 Flutter 资源、CLI、worker 和构建信息的装配规则。程序后缀、目标架构和系统安装格式由平台决定。Windows 首次安装可输入路径或浏览文件夹，默认使用当前用户的 `%LOCALAPPDATA%\Programs\Ekdys`。向导按 AppId 查找当前用户的安装记录。记录目录下存在 `Ekdys.exe` 时，覆盖安装直接沿用原目录。记录缺失或程序已删除时，向导显示目录选择页。静默安装可用 `/DIR="路径"` 指定位置。

平台完成原生功能、安装及更新验收后，正式产物去掉文件名中的 `preview` 后缀。构建产物、发布附件、更新清单及客户端的识别规则同步切换。预发行标签继续使用上文定义的 `preview.N`。

同一工作流自动暂存 Linux x64 预览归档和 Windows 预览安装器。运行 `ekdys-<版本>-windows-x64-preview-setup.exe` 即可按当前用户安装。Windows 随包提供 Visual C++ 运行库、CLI 和 worker。「插件」页可检查 `.tar.gz`、`.tgz` 或插件目录，显示包内容摘要和适用的归档摘要。worker 在隔离可用前拒绝执行。CI 使用带空格及中文的路径复核安装、归档检查、覆盖安装和卸载。在 `main` 手动运行归档工作流时勾选 `windows_only`，可补发同标签的 Windows EXE。 [安装器脚本](../../apps/ekdys-client/windows/installer.iss) · [构建工作流](../../.github/workflows/client.yml)

### macOS 签名归档

在仓库根目录运行。选择与 `com.benfach.ekdys.client` 及描述文件匹配的证书指纹，交互输入公证密码。`--output` 指向新目录。

```sh
security find-identity -v -p codesigning
xcrun notarytool store-credentials Ekdys-Notary \
  --apple-id YOUR_APPLE_ID --team-id YOUR_TEAM_ID

python3 -m scripts.build.macos_signed distribution \
  --flutter /path/to/flutter/bin/flutter \
  --identity DEVELOPER_ID_SHA1 \
  --profile /path/to/Ekdys-DeveloperID.provisionprofile \
  --notary-profile Ekdys-Notary \
  --output .cache/ekdys-distribution
```

脚本签名应用、CLI 和 worker，提交公证、装订票据并核验 DMG。依赖可用 `--pub-cache DIR --offline`，时间戳和公证需要网络。[签名机配置](#macos-正式构建自动化) · [Apple 公证](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)

本机验证用 `development` 和 Apple Development 证书。验证跨重启登录时提供匹配的 `--profile`。直接从 Xcode 构建时，在本地 `macos/Runner/Configs/LocalSigning.xcconfig` 设置 `DEVELOPMENT_TEAM` 和 `CODE_SIGN_IDENTITY[sdk=macosx*] = Apple Development`。

### Android 签名

首次直接发行 APK 时，在仓库外创建并备份密钥库，核对并记录证书 SHA-256。更新时沿用原密钥和可信记录中的证书指纹，跳过生成步骤。密码通过终端交互输入，自动化使用 `--password-stdin` 私密管道。

```sh
keytool -genkeypair -storetype PKCS12 -keystore /private/path/ekdys-release.p12 \
  -alias ekdys-release -keyalg RSA -keysize 3072 -validity 10000
keytool -list -v -storetype PKCS12 -keystore /private/path/ekdys-release.p12 \
  -alias ekdys-release

python3 -m scripts.build.android_signed \
  --flutter /path/to/flutter/bin/flutter \
  --ndk "$ANDROID_HOME/ndk/28.2.13676358" \
  --build-tools "$ANDROID_HOME/build-tools/36.0.0" \
  --keystore /private/path/ekdys-release.p12 \
  --alias ekdys-release \
  --certificate-sha256 EXPECTED_CERT_SHA256 \
  --output .cache/ekdys-android-release
```

脚本校验 ARM64 APK 的签名、版本、架构、页对齐和内置运行时，生成 `SHA256SUMS` 与 `package.json`。正式 APK 无法直接覆盖使用其他签名的调试包。Google Play 使用单独的 AAB 分发流程。[签名机配置](#android-正式构建自动化)

### Windows 签名归档

在 Windows 签名机的当前用户证书库 `Cert:\CurrentUser\My` 配置由受信 CA 签发的代码签名证书及可用私钥，并准备 Windows SDK 的 `signtool.exe` 和 Inno Setup 的 `ISCC.exe`。从受信的构建记录取得 CI 制品 `signing/` 内原始 ZIP 的 SHA-256，从发布证书取得证书 SHA-256，然后用 Windows PowerShell 5.1 或 PowerShell 7 从仓库根目录运行。

```powershell
.\scripts\build\windows_signed.ps1 `
  -Candidate $candidateZip -CandidateSha256 $archiveSha256 `
  -CertificateSha256 $certSha256 -ExpectedVersion $releaseVersion -Output signed-windows
```

脚本先核对证书指纹、代码签名用途和 Windows 信任链，再为客户端、CLI、worker 和最终安装 EXE 添加 Authenticode 签名及 RFC 3161 时间戳。验签通过后输出安装 EXE、公开证书和 `SHA256SUMS`。可用 `-SignTool` 和 `-InstallerCompiler` 指定工具路径。 [正式签名脚本](../../scripts/build/windows_signed.ps1)

也可在稳定标签运行 [Windows 签名候选工作流](../../.github/workflows/client-windows-release.yml)，填写已通过 Windows 安装验证的 `source_run` 和独立核对的 `candidate_sha256`。签名机注册到 `ekdys-release-signers` 组并使用 `ekdys-windows-x64` 标签。允许组运行 `verloren-droom/Ekdys/.github/workflows/client-windows-sign.yml@refs/heads/main`，在 `client-production` 环境的 Variables 中设置公开的 `WINDOWS_CERT_SHA256`。证书私钥由签名机的当前用户证书存储或它接入的签名设备保管。工作流核对标签、源码提交及输入摘要，签名并验签后上传 EXE 和回执到 Actions。公开发行须完成 [Windows x64 正式版验收](../clients/platforms.md#windows-x64-正式版验收)。

如需用 GitHub 托管的 Windows Runner，可选 Microsoft Artifact Signing。为发布环境配置 GitHub OIDC 联合身份、公开信任证书配置及 `Artifact Signing Certificate Profile Signer` 角色，签名任务通过短期令牌调用服务。私钥由服务保管，仓库只配置公开标识。该服务接入独立于本仓库目前的证书存储签名工作流。 [Microsoft 签名集成](https://learn.microsoft.com/en-us/azure/artifact-signing/how-to-signing-integrations) · [官方 GitHub Action](https://github.com/azure/artifact-signing-action)

### macOS 正式构建自动化

具备 Apple 发行凭据后，可对正式标签手动运行[公证构建工作流](../../.github/workflows/client-macos-release.yml)。该入口调用 `main` 上的[签名工作流](../../.github/workflows/client-macos-sign.yml)，核对标签与 Flutter 版本，将含公证应用的 DMG、SHA-256 和回执保存为 Actions 制品。

在专用 ARM64 Mac 上配置 Xcode、Python 3.11 或更新版本、项目固定的 Flutter 和 Rust 工具链，以及构建所需的原生依赖。以该 Mac 的 Runner 用户配置 Developer ID Application 签名身份和 `notarytool` 钥匙串条目，描述文件放在该用户可读的本机路径。将机器加入 `ekdys-release-signers` Runner 组并标记 `ekdys-macos-arm64`，将组访问限定为 `verloren-droom/Ekdys/.github/workflows/client-macos-sign.yml@refs/heads/main`。保护 `main` 与 `v*`（正式版本标签） 标签的写入，并把 `client-production` 环境的部署来源限制为正式标签。

在 `client-production` 环境中设置以下普通变量。签名私钥和公证认证凭据由签名机的钥匙串保管。

| 变量 | 值 |
| --- | --- |
| `MACOS_FLUTTER` | 固定 Flutter SDK 可执行文件的绝对路径 |
| `MACOS_DEVELOPER_ID_SHA1` | `security find-identity -v -p codesigning` 输出的 Developer ID Application 证书指纹 |
| `MACOS_PROVISIONING_PROFILE` | Developer ID `.provisionprofile` 在签名机上的绝对路径 |
| `MACOS_NOTARY_PROFILE` | 签名机上 `notarytool store-credentials` 保存的钥匙串条目名称 |

### Android 正式构建自动化

[Android 正式构建工作流](../../.github/workflows/client-android-release.yml)在推送正式标签时构建未签名候选。成功后启动 `main` 上的独立[签名工作流](../../.github/workflows/client-android-sign.yml)。签名任务只在 `android-production` 环境读取签名秘密，核对候选记录所属仓库、GitHub 运行、远端标签提交、Flutter 版本、APK 摘要及原生程序，再上传验签通过的 ARM64 APK 和回执。也可在 `main` 上用已有候选的运行编号重新签发同一版本。普通分支构建、PR 和预览任务无需发行密钥。

在 GitHub 仓库 Settings → Environments 创建 `android-production`。将部署来源限定为默认分支 `main`，并保护 `main` 和正式标签。按下表添加环境 Variables 与 Environment secrets。

| Environment variables | 值 |
| --- | --- |
| `ANDROID_RELEASE_KEY_ALIAS` | 发行密钥别名，默认为 `ekdys-release` |
| `ANDROID_RELEASE_CERT_SHA256` | 已独立核对的发行证书 SHA-256 指纹 |

| Environment secrets | 值 |
| --- | --- |
| `ANDROID_RELEASE_KEYSTORE_BASE64` | 长期 PKCS#12 发行密钥库的单行 Base64 内容 |
| `ANDROID_RELEASE_KEYSTORE_PASSWORD` | 同一密钥库的密码 |

在本机将密钥库编码到剪贴板并直接粘贴到 Secret 值中。macOS 可执行 `base64 -i /private/path/ekdys-release.p12 \| tr -d '\\n' \| pbcopy`。密码通过本机钥匙串或既有保管渠道取得。发行密钥库本地保留备份，密钥库和密码均不写入 Git、日志或构建制品。签名任务在私有临时目录解码密钥库，以匿名管道输入密码，结束后清理临时文件。独立本机签名入口仍可使用原路径配置和离线保管方式。

客户端与独立 CLI 归档使用 `v<版本>` 产品 Release，服务端独立使用 `server-v<版本>` Release。两种标签指向同一版本的源码提交。正式客户端检查更新仅选择已公开的稳定版本，按版本数字顺序比较。带预览序号的构建也可检查后续预览及同版正式发行。更新器按标签版本和实际目标查找适用安装包，并核对附件 ID、状态、大小及 SHA-256。确认下载后可查看进度、速度，或暂停、继续及取消。查到同版时仅显示检查结果。

客户端版本和构建号来自 `pubspec.yaml`。打包时生成并嵌入构建元数据，核对随包 CLI 的版本和适用目标。未提供随包 CLI 的平台仅显示客户端行。开发包构建、安装验证和制品上传共用客户端构建配置中的文件名。

| 更新对象 | 更新入口与安装单位 |
| --- | --- |
| Flutter 客户端 | 从设置检查并下载。Android 由系统确认安装，macOS 打开 DMG，Linux 交给系统归档工具，Windows 保存 EXE 后手动运行 |
| 客户端随包CLI／worker | 设置显示随包 CLI 版本，随客户端整包更新 |
| 独立安装的CLI／server | 沿下方`update check-github`／`apply-github`及原生签名发行记录更新；使用 `server-v<版本>` 下匹配目标与类型的签名记录，不修改 GUI 应用包 |

## 构建与发布文件

服务端发行包标识为 `com.benfach.ekdys.serevr`，由服务端包元数据定义，构建回执以 `server_package_id` 报告。安装与运维命令使用 `ekdys-server`。

`python3 -m scripts.release.native prepare --binaries target/release --output native-candidate --sequence 1`消费自己刚构建的四个程序，通过CLI／server的update build-info核对同一target／flavor，生成release.json、SHA256SUMS及公开signing-message。二进制完整复制后重新计算摘要，拒绝复制期间变化。公开记录包含版本、序号、源码提交或working-tree、平台、reference／sqlcipher类型、签发／到期及四个文件的精确大小和SHA-256。私钥不在本工具、argv、环境、发布包或普通CI中；离线签名方签署原signing-message，交回128位小写hex签名。

`attach-signature`只附加公开release.sig并核对预期记录摘要；它不验证签名。必须再运行可信当前程序的`update verify-local PUBLIC_KEY native-candidate EXPECTED_CANDIDATE`，以原始记录验签并验证四个文件。不要执行下载的候选程序来验证自己。正式发布的SHA256SUMS-TARGET-FLAVOR涵盖完整元数据、签名及所有平台资产，签名发行记录仍是更新器的信任依据。摘要记录在发布构建的prepare步骤自动生成；普通本地cargo build不生成或签发Release。

带SQLCipher的原生候选先准备固定官方源码及本机macOS CommonCrypto静态前缀，再消费由受信构建产生的收据：

```text
python3 -m scripts.build.sqlcipher --output NEW_NATIVE --source-archive OFFICIAL_SQLCIPHER_ARCHIVE
python3 -m scripts.build.native_release --output NEW_CANDIDATE --sequence SEQUENCE --native-receipt NEW_NATIVE/receipt.json
```

可明确选择`--download`代替`--source-archive`；固定官方HTTPS来源、摘要、归档／展开上限和编译配置见[布局契约](../contracts/host/self-update.md#sqlcipher发行布局)。输出必须新目录；失败保留源码、部分构建和`build.log`，没有成功收据不能视为准备完成。当前自动准备只覆盖本机macOS arm64／x86_64，不为Linux静默换内核或降级reference。

已有独立核对的官方原生前缀仍可使用以下入口；两个摘要须来自独立可信选择，不能从任意下载库临时计算后作为信任：

```text
python3 -m scripts.build.native_release --output NEW_CANDIDATE --sequence SEQUENCE --sqlcipher-prefix TRUSTED_NATIVE_PREFIX --native-library-sha256 LIBRARY_SHA256 --native-header-sha256 HEADER_SHA256
```

收据与前缀／独立摘要参数互斥；收据绑定固定目标、官方源码归档、配置、实际库／头／pkg-config／许可证，构建前后均复核。收据是受信本机构建记录，不是发布签名或远端信任根。默认Cargo产物目录为`target/native-release`，可用`--target-dir`显式选择。四程序同次构建，实际CLI／server类型一致后，候选准备器检查静态数据库与系统库依赖，才复制并生成原release.json／SHA256SUMS／signing-message。Darwin拒绝非系统库路径；Linux musl拒绝动态解释器／NEEDED，其余本机目标的SQLCipher布局缺资格时明确拒绝。完整[布局契约](../contracts/host/self-update.md#sqlcipher发行布局)与签名格式保持唯一来源。不选收据或原生前缀时构建reference候选；传递原生摘要却不选前缀明确拒绝。新输出目录拒绝覆盖，失败候选与原输入保留，不隐式修复或切换类型。

| 文件 | 记录及用途 |
| --- | --- |
| release.json | 严格机器可读的版本、构建序号、来源、目标、类型、期限及四个程序的大小和SHA-256；签名绑定完整原字节 |
| release.sig | 独立发布方的Ed25519签名，128个小写hex字符；更新器使用独立公钥核验 |
| SHA256SUMS | 候选阶段记录四个程序和release.json；正式导出的SHA256SUMS-TARGET-FLAVOR再涵盖发布签名及六个实际资产名，供手动核对 |
| signing-message | 候选阶段交给离线签名方的公开域绑定消息；不含私钥，不作为程序或安装脚本执行 |

## 工作流

在根目录更新日志中用 `## v<版本>` 记录当前发布内容。预览使用完整标签 `## v<版本>-preview.N`。发布工作流读取与标签完全匹配的小节作为 GitHub Release 描述。 [更新日志](../../CHANGELOG.md)

文档工作流检查本地链接和当前产品版本的更新日志。macOS 产品、存储及客户端任务共用 OpenSSL 准备步骤。任务运行失败时可从该任务的日志制品查找首个失败环节。 [文档检查](../../.github/workflows/docs.yml)

[Product checks](../../.github/workflows/ci.yml) 在 Ubuntu 24.04 和 macOS 15 上使用锁定的 Rust、Node.js 和依赖。`python3 -m scripts.checks.workspace` 先生成并测试 TypeScript 夹具，再运行包含这些夹具的 Rust Clippy、构建及测试，同时执行第一方插件构建与测试、Python 工具及文档检查。原生更新旅程用 release profile 构建四个程序，通过发行打包器的大小和摘要检查后执行合成签名、安装及恢复。后续验证私密账号终端及账号与邮件持久预算。依赖准备与离线检查共用 `CARGO_HOME`。Rust 测试先离线编译测试产物，期限为 600 秒。完整工作区测试（含集成测试和文档测试）及其余步骤各有 180 秒期限。准备和验证日志同时输出到 Actions 步骤和制品。

Ubuntu 验证并上传独立的 `ekdys-plugin-sdk` 制品。SDK 使用 Node.js 自行打包，CI 在临时项目中验收 npm 安装、双端构建及预览。默认分支产品检查通过后，第一方插件工作流用同一提交构建，CLI 检查实际归档和资源并输出两项摘要。发布任务根据各插件的 `package.json` 复核身份和版本，比对 CLI 回执、清单与脚本指纹、归档摘要及 SDK 导出的 `checksums.json`，版本递增时创建 `plugin-<名称>-v<版本>` 标签和 Release，包含该插件的全部目标归档及 `checksums.json`。GitHub 确认附件摘要后，工作流公开 Release。CLI 和图形客户端从该 Release 校验并安装构建归档。版本相同且包内容变化时，继续提供原已发版的制品，直到提升该插件版本。也可在 `main` 手动运行该工作流。 [SDK 安装](../../sdk/ts/README.md#在插件项目中使用) · [插件发布工作流](../../.github/workflows/plugin-packages.yml)

原生存储任务在 macOS 15 准备固定版本的静态 SQLCipher，提前生成 TypeScript 夹具，并在验收计时前构建测试与 worker。准备和验收共用 `CARGO_PROFILE_DEV_OPT_LEVEL=3` 构建，保留开发断言与行号。`python3 -m scripts.checks.product_storage` 使用 270 秒总时限，执行八阶段、四次 Store SIGKILL 与恢复，检查十一项产物。服务端库和启动阶段各最多同时运行两个测试，Store 故障恢复保持串行。任务保留验证日志、构建日志、生成的收据及许可证。

外部 Actions 按完整提交固定。普通检查使用 `contents: read`，检出时禁用凭据保留。发布权限由发布任务单独持有。各平台和目标环境的实际资格见[进度](progress.md)。

### 服务端与 CLI 发行

[原生候选工作流](../../.github/workflows/delivery.yml) 复核同一默认分支提交的 Product checks，再为 Linux reference、macOS reference 和 macOS SQLCipher 生成四程序候选。SQLCipher 使用前置步骤验证过的静态库。候选按 `native-candidate-OS-ARCH-FLAVOR` 上传。发布方在离线签发前独立复核源码、产物、依赖和摘要。

[服务端发布工作流](../../.github/workflows/server-release.yml) 与 [CLI 归档工作流](../../.github/workflows/native-archives.yml) 从同一产品标签的成功原生构建读取各自的[目标配置](../../scripts/release/native_targets.json)。

| 发布位置 | 附件 |
| --- | --- |
| `server-v<版本>` | `ekdys-server-<版本>-<平台>-<架构>.tar.gz` 与 `server.json`。归档包含服务端、CLI、worker、key provider 及 `release.json`。服务端内置 `setup` 配置向导，构建时在仅含归档程序的搜索路径下验证入口。macOS ARM64 使用 SQLCipher，Linux x64 使用 reference。Windows x64 在 WSL 2 中使用 Linux x64 归档和同一份校验清单。 |
| `v<版本>` | `ekdys-cli-<版本>-<平台>-<架构>.tar.gz`。归档包含 reference CLI 和匹配的 worker，校验信息并入客户端发行的 `latest.json`。 |

服务端发行可独立公开，仓库 Latest 仍由客户端产品发行设置。安装按[服务端部署指南](../../apps/ekdys-server/README.md#快速部署)执行。

`v<版本>` 标签触发原生候选构建。构建序号默认采用该工作流的运行编号，手动候选可显式选更高序号。签发时选择 runner、flavor、候选 run、artifact、记录摘要及签名。在 `native-release` 环境使用 `NATIVE_RELEASE_PUBLIC_KEY` 验证签名、候选字节和目标。选择 `publish=true` 后上传 `release-<目标>-<类型>.json`、`.sig` 和原生程序附件到对应的服务端 Release。

### 客户端产品发行

已核验的客户端安装包及回执暂存到产品草稿。五个平台的安装包齐备后，在 GitHub 仓库默认分支调度 [稳定版发布](../../.github/workflows/stable-release.yml)。macOS 使用 DMG，Windows 使用安装 EXE，Linux 可使用预览归档或离线签发归档。工作流从选定标签构建 SDK，核对附件和 GitHub 摘要，将各平台回执并入 `latest.json` 后清除暂存回执。签发的 Linux 条目在 `signed_receipt` 保留精确的签名前文本，`signature` 为原始签名的十六进制值。预览 Release 使用同名清单。也可在默认分支手动选择 `version` 重跑。

[Linux GTK 客户端签发](../../.github/workflows/client-linux-release.yml)使用同版本标签的候选。签发者提供候选运行编号、独立确认的 SHA-256 和原 `artifact.json` 的离线 Ed25519 签名。在 `release-publication` 环境配置 `LINUX_RELEASE_PUBLIC_KEY`，核验后将资产追加到产品 Release。重复上传时核对现有资源大小和 SHA-256。

已公开的同版 Android 重建可在默认分支手动运行候选流程并填写 `version`，随后在同一提交手动运行签名流程，填写候选运行编号和同一版本。签名产物留在 Actions 供核验，回执记录重建提交。

### 产品版本自动化

[Create release for a new product version](../../.github/workflows/version-release.yml) 等待默认分支的 Product checks、Flutter client builds and previews、Documentation 在同一当前提交上通过，再读取 Cargo、pubspec、SDK 的产品版本，与远端已有正式版本标签进行数字比较。新版本自动创建 `v<版本>` 标签及发行草稿，显式调度标签上的构建流程（GitHub 工作流令牌创建标签不会触发普通 push 工作流）。相同或更低的版本不创建重复标签。已有标签不改写，签发、保护环境和发布门槛继续适用。创建或调度返回失败时可重跑该工作流。如果同一标签仍指向默认分支上已通过检查的当前提交，核对远端状态后继续创建缺失草稿、调度缺失的工作流。

工作流配置的本地验证与 GitHub 实际运行分别登记。保护环境、正式离线签发、GitHub 端发布、Apple 平台签名及 Windows 运行时适配分别验收。

## 构建错误与定位

新增原生准备／候选工具的已分类错误在stderr末行输出JSON，至少含`code`、`stage`、`message`，适用时附`exit_code`、`errno`、`cause_type`、`field`、`artifact(s)`、`reason`、`log`或精确字节计数；调用方以非零退出判断失败，错误码用于检索，不能只匹配说明文字。未知底层失败保留本地异常链，再输出明确的兜底错误码，不吞掉异常。构建诊断仅适用于公开源码与构建产物，不接收秘密；[私密终端](private-setup.md)按需生成四字段去隐私摘要，不能把构建traceback方案用于账号／邮件秘密。

| 错误码 | 含义与下一步 |
| --- | --- |
| `sqlcipher_target_unsupported` | 当前目标无自动准备资格；使用已核对目标，不静默换目标或数据库 |
| `sqlcipher_output_exists` | 已有输出被保留；另选新目录，不能覆盖失败资料 |
| `sqlcipher_tools_missing` | `missing`列出缺失工具；显式准备工具后再用新目录 |
| `sqlcipher_source_invalid` | 固定源码认证失败；查看静态`reason`与独立官方摘要，不从待验文件学习信任 |
| `sqlcipher_archive_invalid` | 已认证归档不能在固定预算内安全展开；查看异常类型及本地原因，停止构建 |
| `sqlcipher_download_redirect` | 固定官方来源出现禁止跳转；停止，不跟随未知来源 |
| `sqlcipher_download_response` | 响应的`status/origin/encoding/length`之一不符；`reason`给出具体分类，不记录响应正文 |
| `sqlcipher_download_http` | 官方源HTTP失败；`http_status`保留状态，无自动重试 |
| `sqlcipher_download_transport` | HTTPS连接／证书／传输期限失败；查看安全的原因类型及errno，保留证书验证 |
| `sqlcipher_download_timeout` | 超过60秒总下载期限；停止并保留部分归档 |
| `sqlcipher_download_size`、`sqlcipher_download_incomplete` | 固定大小超限或截短；核对`expected_bytes/observed_bytes`，不解包部分归档 |
| `sqlcipher_command_failed` | `stage`给出configure／make／cc／ar，`exit_code`及`build.log`保留实际失败 |
| `sqlcipher_command_timeout` | 同阶段命令超过180秒；监督器完成适用回收，不能以超时当作成功 |
| `sqlcipher_command_descendants` | 直接命令结束后仍有后代；回收后仍报告失败，查看退出码及日志 |
| `sqlcipher_command_supervision` | 启动或进程组回收异常；查看原因类型、errno和日志，不能确认全部后代已退出 |
| `sqlcipher_receipt_file`、`sqlcipher_receipt_json`、`sqlcipher_receipt_fields` | 收据文件／JSON／字段模式非法；不把待验收据当权威 |
| `sqlcipher_receipt_configuration` | `field`指出format／target／source／flags不符；不忽略不匹配项 |
| `sqlcipher_artifact_invalid`、`sqlcipher_receipt_artifacts` | 指定artifact不可用或与收据不同；不要复用／覆盖该前缀 |
| `sqlcipher_result_delivery_failed` | 构建收据已写入但结果输出失败；先明确复核收据，不误报为构建未发生 |
| `sqlcipher_preparation_failed` | 未分类的本地IO／准备异常；查看保留的异常链及资料，不推定成功 |
| `native_sequence_invalid`、`native_output_exists` | 序号越界或输出已有；在Cargo启动前拒绝 |
| `native_input_conflict`、`native_digest_required`、`native_prefix_required` | 输入互斥或缺失独立选择；按上述两种入口之一完整提供 |
| `native_input_mismatch`、`native_input_changed` | 构建前或构建后原生输入不符；停止准备候选，保留现场 |
| `native_build_failed`、`native_build_timeout`、`native_build_descendants` | Cargo非零、600秒超时或后代遗留；查前序Cargo输出、退出码与回收分类 |
| `native_flavor_mismatch` | 实际构建类型不符；不让reference替代sqlcipher |
| `native_candidate_failed` | 构建／链接／复制／候选校验等底层失败；保留原异常链与已有候选，不能因输出失败认定操作没发生 |
| `native_test_compile_failed` | CI原生验收前编译失败或后代遗留；`step`对应Clippy／test --no-run／worker，检查退出码及前序输出 |

这些是构建工具诊断，不改变更新协议、账号错误防枚举或原有Rust领域错误码。源码／编译失败在写成功收据前结束；收据或候选输出失败按实际已发生状态排查，不自动重试、清理或改写旧目录。

## 使用

两个程序具有相同的update子命令，`update --help`列出精确参数。首次安装先创建属于当前用户的0700目录，ROOTS_PEM及CRLS_PEM来自独立受信来源，不从待下载包获取。

```sh
ekdys-cli update check-github PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM
ekdys-cli update apply-github PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM CURRENT_SHA256 CANDIDATE_SHA256
ekdys-server update status PREFIX PUBLIC_KEY
```

未安装时CURRENT_SHA256为none；其余摘要取自独立核对的发行记录。check只读，不自动安装；先停止并观察所有托管实例退出，在无运行lease时显式apply，再启动PREFIX/current下的程序。服务运行期间apply明确busy，不在服务线程内自替换、继承旧会话或自动重启。实际顺序是先停止→执行update→观察结果→新程序启动。更新server不能授予管理员、Host或插件权限。

### 管理员远程更新托管服务端

先用原生更新命令建立签名安装，再从安装目录外启动独立管理监督进程。在 `--serve-admin` 的公告和注册参数之后、账号目录参数之前添加 `--native-update PREFIX PUBLIC_KEY ROOTS_PEM CRLS_PEM`。`PREFIX`、`ROOTS_PEM` 和 `CRLS_PEM` 使用绝对路径。托管计划的 worker 路径使用 `PREFIX/current/ekdys-worker`，随部署选择的配套原生程序也使用 `PREFIX/current` 下对应路径。监督进程按签名记录校验并启动该安装的服务端。

管理员进入「用户 → 服务器管理 → 服务端更新」检查签名发行。发现可安装版本后，通过该页停止应用服务，确认安装，再启动应用服务。服务端校验当前和候选摘要，并沿原认证会话复核权限；重新连接后可再检查版本。发布流程需要提供该目标和构建类型的签名记录、分离签名和四个程序文件，手动部署归档单独发布。 [原生更新契约](../contracts/host/self-update.md#管理员更新托管服务端)

可用check-local／apply-local消费离线签名目录；普通HTTPS自建源使用check／apply，保持无跳转与固定长度响应。GitHub路径只允许所列固定API／资产主机，系统DNS前后检查同一120秒期限，也可独立选定两个IPv4；其余协议与提供方拒绝。失败不自动换源、切P2P、降级或重放。公网GitHub实际下载不是本机回环功能测试的替代。

结果未知时先status。selection已选候选而current未切完时，recoveryRequired=true；完整验证后的相同摘要可以显式recover PREFIX PUBLIC_KEY CANDIDATE_SHA256 CANDIDATE_SHA256继续完成。已完整暂存但尚未选定的更高序号可用原CURRENT_SHA256及候选摘要恢复。过期候选不能激活，须独立签发更高序号并显式apply；损坏密文／配置不由更新恢复或重置。旧目录保留供诊断，不把指针手工降回旧版当作受支持恢复。
