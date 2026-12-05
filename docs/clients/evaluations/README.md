# 原生GUI候选与验证方案

本页记录原生客户端工具包的评估条件、候选及测量依据。客户端采用 Flutter，共享界面与 CLI 桥接见[客户端说明](../../../apps/ekdys-client/README.md)。 [原生呈现决策](../../decisions/0011-native-client-ui.md)

## 推荐及判断边界

**桌面原型覆盖四个框架，综合评估保留 Flutter 和 Qt Quick，最终采用 Flutter。** [实测报告](desktop-20261120.md)按安装体积、进程内存、完整窗口启动和CPU／动画逐轮值比较：Slint安装体积较小，Flutter完整窗口启动中位较短，Qt初始physical footprint较小；当前三项等权资源指数Slint与Flutter接近，不能把不足一分的差距说成确定胜负；交互硬门槛可以使资源指数较高的候选退出。新增iOS 27模拟器检查中，Slint 1.19.0的Winit／Skia组合英文输入通过，但中文拼音无可提交候选；Makepad widgets 1.0.0因未采用Scene生命周期启动崩溃。中文输入和 iOS 启动属于验收门槛，两者均退出主候选。历史桌面结果仍适用于当时的测量条件。移动端证据见[移动对照](mobile-20261120.md)。

候选范围涵盖 Rust、C++、Zig 及其他可满足平台要求的技术。Flutter 参与对照时将额外的 Dart 工具链计入维护成本。NoesisGUI核心为商业授权，移出开源优先主候选。开源许可、五端交互、维护承诺和实际升级试验保持独立门槛，不凭宣传或主观“美观／成熟”打总分。Qt有一轮前台但未暴露且无动画回调；五项含CPU指数未发布，不能把未完成动画工作的低CPU视为优势。原始失败、峰值和未测范围均在实测报告保留。

## 共同硬条件

- 目标为Windows、macOS、Linux、Android、iOS安装客户端，采用原生渲染，不使用WebView。五端是目标范围，实际架构、最低系统和渠道分别验收。
- 比较卡片、面板、主题和过渡动效。系统 WebView 用于呈现与资源对照。 [原生呈现决策](../../decisions/0011-native-client-ui.md)
- 插件UI在受控能力内可组合布局、主题、状态和视觉效果；按需创建长列表可见项，限制同时挂载控件、待更新量及渲染任务，记录点击到下一帧、键盘输入、批量变更及滚动的尾延迟，不让GUI线程扫描全量业务数据。
- 一套共享页面、组件、主题及图形交互，按可用窗口尺寸自适应；系统窗口、软键盘、安全区、生命周期、通知、OS许可和分发保留薄适配。共享源码不意味着各平台共用一个二进制或完全没有条件代码。
- 中英文是基础：验证界面文案切换、两种字体显示与布局、英文输入，以及中文IME组合／候选提交／删除。其他语言、RTL和混排单列扩展能力，不能由中英文通过推导全部多语言支持。候选窗定位、触摸／鼠标／键盘、缩放、字体回退、emoji、文本选择和无障碍属于实际交互门槛。能绘制按钮、交叉编译或运行演示不能替代这些条件。
- 包体、安装磁盘、完整进程树内存、GPU资源、冷启动、空闲CPU／唤醒、动画及长列表响应都需要测量，保留首样本、异常、p99与最大值。低内存NAS是服务端目标，不能把它自动当作五端GUI最低设备；GUI设备与预算须按O-05明确。
- 开源许可证和依赖可核查，有当前维护版本、发布／修复渠道及升级路径。维护承诺、商业支持和社区活跃度分别记录，按[技术政策](../../development/technology-policy.md)选择实际版本。

## 候选比较

下表是本次公开资料评估，资源一栏表达需要验证的成本与设计路径，不是测量排名。

| 候选 | 语言与共享界面 | 五平台依据与自适应 | 视觉／动画及资源考量 | 开源、维护与主要缺口 | 当前定位 |
| --- | --- | --- | --- | --- | --- |
| Slint | Rust／C++＋编译式`.slint`，可复用布局与组件 | 官方桌面及Android／iOS指南；有布局、属性动画、安全区和键盘处理文档 | 可定制主题及状态动画；可选择渲染后端，但iOS指南采用Winit＋Skia，不能将桌面软件后端的小依赖外推到手机 | 框架有GPL开源选项、Royalty-free及商业选项；本轮确认稳定发布1.19.0。五端IME、无障碍、低配驱动、移动包体与升级均需本项目验证 | 已排除当前已测iOS组合：中文拼音提交失败 |
| Flutter | Dart界面＋原生渲染引擎，Rust核心通过窄绑定复用 | 官方支持矩阵覆盖五端，提供响应式／自适应指导 | 适合自有主题、触摸及复杂动画；引擎、Dart运行时、字体／图像与Rust桥接共同计量，不能预设最低占用 | BSD开源，官方稳定发布和升级渠道；额外语言／工具链、桌面系统集成及各原生插件分别核实 | 接受Dart时的成熟开源对照 |
| Qt Quick／QML | C++薄适配＋QML，复用Rust客户端运行时 | 官方五端支持矩阵、Qt Quick Layouts及响应式布局文档 | 视觉和动画自由度高，系统集成资料完整；QML引擎、Qt库、平台插件、字体／图形资源带来成本，精简后仍须实测 | 多数适用模块有LGPL／GPL开源路线，另有商业许可；具体模块及开源／商业LTS范围须逐项核对，不能将商业支持承诺写成免费维护承诺 | 保留主候选；按实际包体、内存及交互分别比较 |
| Makepad | Rust＋自有UI描述／GPU渲染 | Makepad有原生跨端工具；其下游Robrix自报macOS、Windows、Linux、Android、iOS均可构建运行 | 定制与共享原生渲染方向吻合，有复杂聊天应用案例；已有桌面资源数据；当前iOS正式包启动失败，低配GPU、中文与无障碍未取得资格 | MIT开源；有stable及日期release标签，latest-release接口404不表示没有版本。标签不等于LTS或受支持期限承诺，须锁定实际提交并核实发布／修复与升级成本 | 已排除当前稳定包：iOS 27实际启动崩溃 |
| Tauri 2＋轻量Web前端 | Rust薄宿主＋HTML／CSS／JS；共享页面，复用原CLI业务边界 | 官方列五端；Windows WebView2、Apple WKWebView、Linux WebKitGTK、Android系统WebView | 自有包不捆绑完整浏览器引擎，适合WebUI主题与CSS动画；引擎／系统依赖及辅助进程另计，包小不证明输入延迟低 | 代码MIT／Apache-2.0路线；本批核对Rust crate 2.12.7、CLI 2.12.6分别发布。没有Ekdys Tauri构建／交互／资源数据，原WKWebView探针不能替代Tauri回归 | 优先补充实测的系统WebView实现；正式呈现决定未变 |
| Dioxus | Rust声明式RSX＋HTML／CSS；桌面／移动默认WebView，原生渲染另计 | 固定0.7.10 README列三桌面及Android／iOS打包 | 系统WebView路线不捆绑完整浏览器；WGPU／Skia路线在固定README仍标实验，不能合并为成熟五端原生资格 | MIT／Apache-2.0；正式发布0.7.10已核对。上游小示例包体及“最快”描述不是本项目数据；不能因Rust UI就认为优于Tauri输入／动画 | 接受系统WebView且偏好Rust编写UI时的补充候选 |
| Avalonia | C#／XAML、样式及自绘控件，Rust核心需窄绑定 | 官方列五端并按OS版本分支持等级；12.1.6稳定发布已核对，当前iOS支持表列26，不推导本机iOS27已验 | 有样式与动画体系；Native AOT／裁剪可评估，但.NET原生代码／运行资源及Skia成本需实际打包，不能预设比Flutter小 | 核心MIT；商业XPF与核心开源许可不同。AOT下动态加载、反射／第三方控件限制须结合插件声明式适配验证 | 新增原生对照，未取得Ekdys中英文／资源资格 |
| Compose Multiplatform | Kotlin声明式共享UI；桌面JVM、iOS Kotlin/Native等平台路径 | 官方1.12.2兼容矩阵列Windows／macOS／Linux／Android／iOS及各自最低版本 | 复用Compose布局／动画API；桌面打包计入运行时及图形资源，移动路径分开测；不因为Android体验基础就推导五端低占用 | Apache-2.0路线；1.12.2稳定发布已核对，Kotlin／Gradle／JDK与Rust绑定增加维护组合；没有本项目包体／延迟数据 | 接受Kotlin技术栈时的新增原生对照 |
| Iced | Rust响应式UI，GPU／软件渲染器 | 当前README列Windows、macOS、Linux、Web及响应式布局，未给出本项目所需五端正式路线 | 自定义控件及布局可用；真实活动资源和动画须测 | 当前README仍标experimental；Android／iOS与稳定维护线不足以支持当前主候选判断 | 暂不作为五端主界面候选 |
| egui／eframe | Rust即时模式，可自定义绘制 | 当前官方eframe范围包含桌面、Web、Android，不能遗漏其Android能力；未取得同等iOS产品路线依据 | 适合工具界面；长聊天列表、复杂布局与动画需额外设计。官方支持按需重绘，不能因为即时模式就断言持续空转 | MIT／Apache-2.0；无障碍有AccessKit基础，具体平台和控件仍须核对 | 更适合辅助工具，未满足当前主候选依据 |
| GPUI | Rust，自定义GPU界面 | 当前官方说明为macOS、Linux／FreeBSD、Windows；没有足够五端依据 | 桌面高自由度；低配GPU和移动适配成本未解决 | 官方说明仍pre-1.0且经常有破坏性变化；不以Zed产品能力推导移动客户端资格 | 桌面候选，暂不选为五端基础 |
| DVUI | Zig，即时模式，多渲染后端 | 有桌面／Web后端及IME／AccessKit接入，未取得本项目五端成熟路线依据 | 可定制、动画及按需重绘；实际应用资源未测 | MIT；当前README明确字素簇、RTL／混排尚不支持，会影响聊天emoji与多语言；Zig版本、API及平台维护需持续核实 | 当前不满足聊天主界面条件 |
| FLTK／LVGL | FLTK为C++桌面工具包；LVGL为C嵌入式GUI | FLTK主要为三桌面；LVGL的可移植绘制不等于五端完整安装客户端 | 都有精简路径；FLTK要达到所需视觉／动画需较多自建，LVGL的嵌入式RAM宣传不能外推桌面应用 | 分别有公开许可证／维护路线；五端窗口、输入法、无障碍与移动交互成本需单独解决 | 当前用途不如主候选贴合 |
| NoesisGUI | C++＋XAML，提供应用框架／渲染集成 | 官网列五端；具体平台指南本轮请求失败，不能写成已取得全部适配证据 | 主题、动画与定制值得关注；官方性能宣传不是Ekdys资源实测，仍需接窗口／输入／资源提供者 | 核心商业授权，存在有条件免费档；公开应用框架不等于核心开源，条件与EULA需核对 | 按开源优先要求移出主候选 |

若只考虑 Rust／C++／Zig，在当时的对照中仅 Qt Quick 保留主候选资格；Slint当前已测iOS组合有中文IME失败，Makepad当前正式稳定包有iOS启动失败，均退出主候选。其后续版本需另行满足稳定发布及目标平台门槛，不能沿用旧标签或下游产品声明恢复资格。

## 移动交互与系统WebView

另用专用 iOS 模拟器检查基础触控、软键盘、明确的英文键盘、中文拼音组合／候选提交／删除、中英文界面切换、横竖屏、滚动和生命周期。系统WKWebView使用本地合成HTML和非持久数据存储，用于系统控件对照。实测、失败、构建模式、评分分母、资源测量限制和模拟器数据清理见[移动报告](mobile-20261120.md)。

基础点击／拖动通过不能代替多点触控、长按、文本选择、手势冲突或真机触控延迟。中英文通过也不代表全部输入法、RTL、无障碍或所有语言可用。Flutter模拟器仅支持Debug，不能与其他Release产物计算手机资源综合分；WKWebView包体不包含系统引擎，主进程内存不包含WebContent／GPU等辅助进程，不能将其当作总内存优势。正式系统WebView方案还需要分别验证Windows WebView2、Linux WebKitGTK、Android WebView及macOS／iOS WKWebView，不从一个系统控件外推五端资格。

## 新增候选与比较优先级

为比较包体、响应与动画，评估补查了 Tauri、Dioxus、Avalonia和Compose Multiplatform的官方平台、许可／部署及稳定发布资料。除随后完成实测的Tauri外，上述新增行只代表有依据的候选，未构建、运行或给出资源分，不更改此前Slint／Makepad排除结果。该阶段通过原生呈现初筛的实测候选为 Flutter 和 Qt；新增原生候选Avalonia／Compose未取得本项目基础资格。系统WebView对照优先考虑Tauri 2＋轻量前端，Dioxus作为Rust编写界面的同类选择；它们都不能沿用直接UIKit／WKWebView探针的18项结果。

Tauri／Dioxus的自有应用包可省去随应用分发完整浏览器内核，但Windows运行时安装、Linux系统依赖、引擎更新渠道及WebContent／GPU等进程成本继续记账；不引用上游Hello World大小作为Ekdys安装包估算。当前新增候选均没有本项目同条件包体、输入延迟、p99或最大值，不能填造数值或与已测候选计算综合分。Svelte是可评估的前端选择，未引入生产依赖；不自动捆绑完整组件库或动画库。

动画能力按属性／过渡／自绘接口核对，性能按真实操作测量：60Hz每帧约16.67ms、120Hz约8.33ms只是参考帧间隔，输入到屏幕呈现需独立时钟和分母。CSS动画不自动保证合成线程执行，Rust／原生自绘也不自动消除主线程卡顿。输入、滚动与局部动画应由呈现端处理，业务动作通过原受控CLI／Rust接口提交；不以逐键或逐帧跨桥通信扩大延迟与维护成本。

来源与失败保存在`.cache/gui-alternatives-20261120/`。此轮没有安装新SDK、启动新模拟器或取得新的应用性能／支持资格；下一步如进行新增原型，使用各自正式稳定版本、相同中英文触控流程、长列表与完整进程测量，保留首样本及最大值。

## Qt的占用与维护取舍

完整开发SDK、源码／构建缓存、发布安装包和运行开销是四种不同成本。部署不需要携带整个Qt SDK；只选择需要的模块、QML导入、平台／图像插件及字体资源可以控制包体。但Qt Quick仍需要QML引擎、渲染和平台适配，其CPU／GPU缓存也不由库文件尺寸决定。精简Qt不自动等于满足低占用目标，其他候选也不能因为使用Rust就自动获胜。

Qt候选只验证Quick／Controls及实际需要的系统适配，不默认引入Widgets、WebEngine、3D或Multimedia。移除无用模块可以减少维护与资源；中文字体回退、输入法、无障碍、安全检查、证书验证和数据保护不能为减体积被删去。系统Qt动态库和应用自带Qt应分别记录部署成本，不能靠省略系统依赖取得不公平的包体优势。

Qt开源授权与商业支持按所选模块和版本核对，尤其是移动端链接／分发、库替换、通知及修改源码义务。不能概括为“Qt必须收费”或“所有模块都可按同一条款使用”。如果项目需要某个商业LTS的修复时限，应将实际支持资格计入成本；开放源码本身不提供相同的维护承诺。

## 开源与持续支持

Slint的1.19.0标签许可证已核对：框架可选GPL、Royalty-free或商业授权，文档／例子的MIT不等于整个框架为MIT。Royalty-free 2.0覆盖桌面、手机和Web，要求相应署名，并限制嵌入式及暴露框架API的应用。Ekdys有插件声明式UI入口，正式采用前须核对这种入口与许可限制的关系；不默认开放任意`.slint`、解释器或工具包API，也不由“免费”推导无限制。按GPL使用时亦应核对组合／分发义务。

持续支持还要核对实际修复承诺：Slint公开安全政策承诺最新一次发布的安全更新，较早版本的额外支持依商业条款，不能把当前稳定版长期固定而默认持续获修复。Qt官方发布政策将LTS额外补丁的即时访问限定为商业客户；开源用户可取得初始补丁，但不能据此宣称拥有相同五年支持。Flutter官方为生产推荐stable渠道并提供迁移指导；本轮没有查到可直接承诺给Ekdys的固定多年LTS合同。三者均需有升级验证，不用“有大公司”替代这些事实。

Makepad的MIT便于集成，但维护风险须通过实际版本发布、升级试验、平台回归和缺陷响应评估。本轮已取得stable及`release-2026-11-06`等标签的提交身份，可以作为复现起点；标签名字本身不证明长期支持或适用于本项目的版本资格。其README同时包含Studio、AI、地图、语音和3D等方向；选用UI运行时不表示Ekdys需要捆绑这些功能、模型或下载器。Robrix是相关场景的下游案例，其五端声明和资源宣传保留来源身份，不作为框架每个功能或本项目的支持证据。

Slint、Qt和Flutter有官方发布／维护入口；其安全公告、实际依赖图、受影响版本和修复状态仍须在选定版本及构建后核对。本轮未完成这些候选及全部间接依赖的漏洞审计，不作无漏洞或长期不变的承诺。Makepad当前正式稳定包因实际iOS启动失败已退出主候选；未固定的开发分支不作为默认依赖。

## 一套自适应界面的维护方式

共享页面和组件按可用尺寸组合，而非按OS复制五套界面。宽窗口可同时显示导航／列表／内容，窄窗口复用同一内容组件与选择状态，改为栈式导航；中间尺寸按内容最小可用宽度切换。断点、间距、字号、颜色、图标和动画参数集中维护，不把桌面固定像素界面等比缩到手机。

布局须同时处理窗口拖动、分屏、横竖屏、DPI／文字放大、安全区、软键盘遮挡、焦点、鼠标悬停与触摸目标。GUI只保存焦点、滚动、当前页和过渡等必要临时视图状态；账号、连接、会话、数据和授权由CLI原owner维护。有server时服务端保持业务权威，本地图形状态不反向授予权限。

插件继续提交原有类型化视图／动作，由所选工具包的受信适配渲染；不允许插件直接加载QML、Slint解释代码、Makepad脚本、原生指针或框架便捷网络／文件API。无需提前造一套能替换任意GUI框架的通用引擎，也不长期维护同一产品的多套GUI；候选对照只用于一次选型证据，最终产品保留选中的实现。

## 媒体与核心复用

GUI工具包与完整播放后端分别选型，职责仍按[媒体契约](../../contracts/host/media.md#界面呈现与服务端预览)。Qt Multimedia已有播放API，但当前官方文档说明多数目标默认FFmpeg后端，平台原生后端支持范围有限；使用Qt并不自动免除FFmpeg依赖、格式差异或硬件解码验证。Slint／Makepad的图像或视频呈现能力也不自动包含完整解码、音频、同步和定位。Flutter的媒体插件及其平台实现亦须分别核对。

首个GUI验证使用播放表面的合成占位，不提前捆绑第二套播放器。后续优先复用满足安全、格式和资源要求的系统／工具包后端；服务端预览与客户端播放仍属不同操作，服务端不因有GUI而获得E2EE明文或客户端本地权限。GUI和桥接继续复用CLI会话及授权，不解析终端文字、不经shell／argv／环境传秘密，不另建账号或网络权威。

## 实际选型的最小证据

四个候选的实测对象均为隔离呈现原型。Flutter 客户端与 CLI 桥接的实测范围，以及非图形性能资格见[当前进度](../../development/progress.md)。对照使用相同Rust核心、合成数据、字体／图片、页面、窗口尺寸、安全条件和操作序列，先排除平台／许可证／维护硬缺口，再比较资源与体验。

| 范围 | 固定内容及需要保留的结果 |
| --- | --- |
| 功能与共享 | 连接／登录、受信权限申请、插件视图、设置、长列表及合成播放表面；桌面／手机布局来自同一组件；撤销、取消、断连及关闭保持原CLI边界 |
| 磁盘 | 单架构Release的下载与解包安装大小、运行库、平台插件、字体／媒体资源；开发SDK和target缓存另列，依赖OS预装的部分不得漏计 |
| 内存 | GUI＋CLI实际进程树的空闲、活动、峰值、返回空闲及关闭回收；记录共享页统计方式、图片／字形／纹理缓存及可取得的GPU内存，不能只报主进程或最好一次 |
| 启动／空闲 | 真正冷启动至首个可交互画面，保留首次运行和失败；稳定空闲的CPU、唤醒及后台行为，不用持续动画掩盖空闲成本 |
| 动画／输入 | 切页、弹窗、缩放、滚动与连续输入的帧时间、输入到呈现耗时、p99、最高值及掉帧；60Hz的16.67ms是帧间隔参考，不是已验性能承诺。实际设备、刷新率和预算另定，不套用服务端25ms指标 |
| 文本／系统 | 中文IME组合输入／候选位置、emoji字素、选区、字体回退、RTL、键盘导航及屏幕阅读；软键盘、安全区、横竖屏、前后台和许可撤销分别验收 |
| 平台／维护 | 五端固定版本的构建与真实运行、图形驱动／后端、签名和渠道；至少一次升级及恢复试验，记录必需适配数量与未决缺陷，不将macOS验证外推其余四端 |

资源和体验在通过实际硬条件的候选之间比较；重复轮次及基线按[验证规范](../../development/verification.md#性能基线)预先声明，记录全部分母、中位数、范围和最差值，不挑最好单次。GUI最低设备和绝对内存／磁盘预算尚未冻结，先取得数据再形成可审查的预算决定，不能在评估中凭空保证。

## 官方依据与局限

- Tauri：[固定Rust库发布2.12.7](https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.12.7)、[CLI发布2.12.6](https://github.com/tauri-apps/tauri/releases/tag/tauri-cli-v2.12.6)、[项目平台／许可说明](https://github.com/tauri-apps/tauri)、[系统WebView对应关系](https://v2.tauri.app/reference/webview-versions/)。单仓多包独立版本，不能把latest-release返回的CLI版本当作Rust库版本。
- Dioxus：[稳定发布0.7.10](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.10)、[固定README与渲染状态](https://github.com/DioxusLabs/dioxus/blob/v0.7.10/README.md)。默认系统WebView与实验原生后端分别评估；宣传包体不作为本项目测量。
- Avalonia：[稳定发布12.1.6](https://github.com/AvaloniaUI/Avalonia/releases/tag/12.1.6)、[固定README](https://github.com/AvaloniaUI/Avalonia/blob/12.1.6/readme.md)、[官方平台与支持分级](https://docs.avaloniaui.net/docs/overview/supported-platforms)、[Native AOT部署](https://docs.avaloniaui.net/docs/deployment/native-aot)。不同OS版本及商业支持与开源核心分别核对。
- Compose Multiplatform：[稳定发布1.12.2](https://github.com/JetBrains/compose-multiplatform/releases/tag/v1.12.2)、[官方兼容矩阵](https://www.jetbrains.com/help/kotlin-multiplatform-dev/compose-compatibility-and-versioning.html)、[项目说明](https://github.com/JetBrains/compose-multiplatform)。桌面JVM与iOS Kotlin/Native资源分别统计，不把平台支持表外推为Ekdys资格。

- Slint：[已发布1.19.0](https://github.com/slint-ui/slint/releases/tag/v1.19.0)、[固定标签README](https://github.com/slint-ui/slint/blob/v1.19.0/README.md)、[许可证](https://github.com/slint-ui/slint/blob/v1.19.0/LICENSE.md)、[Royalty-free条款](https://github.com/slint-ui/slint/blob/v1.19.0/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md)、[安全维护政策](https://github.com/slint-ui/slint/blob/master/SECURITY.md)、[移动端](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/general/)、[iOS](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/ios/)、[布局](https://docs.slint.dev/latest/docs/slint/guide/language/coding/positioning-and-layouts/)。本轮带1.19.0的文档地址重定向到latest，保留重定向，不将该文档快照当作固定标签实现证据。
- Qt：[支持平台](https://doc.qt.io/qt-6/supported-platforms.html)、[Quick](https://doc.qt.io/qt-6/qtquick-index.html)、[响应式布局](https://doc.qt.io/qt-6/qtquicklayouts-responsive.html)、[无障碍](https://doc.qt.io/qt-6/accessible-qtquick.html)、[许可证](https://doc.qt.io/qt-6/licensing.html)、[发布与LTS政策](https://doc.qt.io/qt-6/qt-releases.html)、[开源使用说明](https://www.qt.io/development/download-open-source)、[媒体后端](https://doc.qt.io/qt-6/qtmultimedia-index.html)。qt-6链接是随版本更新的文档；本次不据此冻结实际依赖或LTS版本。若干猜测的安全说明地址404，未取得的公告审计保持待验，不从空结果推导安全。
- Flutter：[平台矩阵](https://docs.flutter.dev/reference/supported-platforms)、[自适应](https://docs.flutter.dev/ui/adaptive-responsive)、[架构](https://docs.flutter.dev/resources/architectural-overview)、[稳定分支许可证](https://github.com/flutter/flutter/blob/stable/LICENSE)、[升级与发布渠道](https://docs.flutter.dev/install/upgrade)。官方持续更新页面不等于Ekdys实际运行或能耗资格。
- Makepad：[维护者仓库](https://github.com/makepad/makepad)、[MIT许可证](https://github.com/makepad/makepad/blob/main/LICENSE)、[标签](https://github.com/makepad/makepad/tags)、[Robrix五端案例](https://github.com/project-robius/robrix)。当前分支文件身份已归档，未将main自动锁定为生产依赖。
- 其他：[Iced](https://github.com/iced-rs/iced)、[egui](https://github.com/emilk/egui)、[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)、[DVUI及文本限制](https://github.com/david-vanderson/dvui)、[FLTK](https://github.com/fltk/fltk)、[LVGL](https://github.com/lvgl/lvgl)、[NoesisGUI](https://www.noesisengine.com/noesisgui/)、[Noesis授权](https://www.noesisengine.com/licensing.php)。这些是对应上游的范围声明与取舍依据，不是本项目兼容性或占用测试。

原始获取时间、URL／重定向、成功／失败、文件摘要和GitHub文件身份保管于`.cache/gui-evaluation-20261120/`。该资料批次内容仅作读取，没有安装或执行；后续原型构建、运行及其身份另见`.cache/gui-comparison-20261120/`和实测报告。资料摘要不替代上游来源认证、固定依赖构建或独立安全审计。
