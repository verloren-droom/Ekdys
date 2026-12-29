# 客户端文字剪贴板

CLI 持有剪贴板操作的授权和请求。原生适配器访问系统剪贴板，客户端呈现授权申请并接收图形输入。 [插件宿主](plugin-host.md) · [权限规则](../../security/permissions.md) · [验证范围](../../development/progress.md)

## 声明和申请

`target:"client"`的插件可独立声明`client.clipboard.read`和`client.clipboard.write`，scope固定为`self`，purpose沿manifest的256B上限。client目标还可按[P2P契约](peer-connections.md)独立声明可选连接／监听能力，不接受server能力或贡献；server目标不能声明客户端剪贴板能力。声明、包准入和启用均不授予权限。剪贴板一般声明为可选，未批准不阻断插件其他功能；在用户粘贴／复制时由受信CLI明确申请，由Host批准当前操作或复用现有有效grant。SDK不提供approve／grant接口。

授权取原主体、精确Host／插件实例、操作、用途、会话及平台限制交集。OS已允许应用访问也不授权插件；依赖、同发布者、其他插件、服务器管理员或复制请求不能转授。请求不携带自报pluginId、批准、系统对象或任意原生方法名。trusted调用者从当前执行上下文选择pluginId，不能从插件输出学习身份。

## 请求与结果

请求为严格有界JSON，重复／未知字段拒绝：

请求文本至多65,536 UTF-8字节，原生入口同样拒绝重复键（含转义后的同名键）、非法UTF-8、非对象、错类型、额外字段及非JSON语法，不能以平台字典“后值覆盖前值”处理。Rust固定标量schema由同一次类型解码完成严格检查，不重复执行通用JSON预扫描；结果仍沿原严格JSON及原请求预算复核。macOS为Foundation丢弃重复键的行为补充原始字段数核对，内外两层封套共用；Android使用系统JsonReader非宽松模式、固定字段位图及UTF-8错误拒绝，并为该解析器仍容忍的非法字符串转义／控制字符补充无分配词法检查；从原字节流解码，不复制整份请求为String或构建输入JSONObject。完整验证后才读取或写入系统剪贴板内容，拒绝不改变剪贴板。

```json
{"clipboardVersion":1,"operation":"read","maxBytes":8192}
```

```json
{"clipboardVersion":1,"operation":"write","text":"用户主动复制的文字"}
```

交付或写入单次最多8192 UTF-8字节；read可再收紧至1–8192B。写入允许换行、空字符串和有效Unicode，不解释HTML、URI或文件。read只读一个纯文字条目，空剪贴板返回null；多条目、其他类型、超限或无效Unicode明确拒绝，不能截断、合并或隐式读取URI内容。原生适配核对可见性、类型、条目数和长度后才产生交付用UTF-8副本。NSPasteboard／ClipboardManager自身取得原生快照可能先分配OS／托管对象，8192B不是整个系统调用的硬内存限额；同次helper期限／回收限制其持续寿命，原生整进程内存硬界仍需另验。

成功结果精确为read的`{"clipboardVersion":1,"operation":"read","text":null}`或有效有界text，以及write的`{"clipboardVersion":1,"operation":"write"}`。SDK提供请求构造、严格解析及结果校验，不访问系统、不创建长期监听／历史缓存。复制到系统剪贴板是用户明确选择的明文导出，其他应用及系统同步／历史可能取得它；宿主不自动复制密码或令牌，不把系统剪贴板称作加密存储。文字不进入本应用日志、argv、环境、普通临时文件或报告；Rust临时自有文字随owner清零。系统／托管运行时的内部副本不能据此宣称全部可清零。

## 生命周期和副作用

CLI准备对象持有原Host调用票据、原插件身份、原请求、取消观察及绝对期限；不可clone，执行消费一次。准备、原生访问开始及读结果交付均核验。设备执行最长1秒，不能覆盖父期限；缺少授权不调用原生适配。准备后撤权、禁用、锁定、重装或换Host均拒绝；新批准不复活旧票据。

写入前最终检查，系统调用一旦开始就可能产生副作用。调用失败、取消／期限在调用中发生或成功后最终检查失败均返回`clipboard_write_unknown`，不自动重试、读回、清空或恢复旧剪贴板；旧内容可能属于另一个应用。读取失败不交付部分文字。原生适配是可信装配依赖，业务插件不得自行替换适配或执行原生代码。原生拒绝、不可用和类型／大小错误保持静态错误，不回显系统异常或文字。

macOS适配使用NSPasteboard的纯文字操作，由显式选择的可信helper承担阻塞系统调用；复用原executor的匿名有界通道、清空环境、期限／取消和直接child回收，不另建常驻进程或监控线程。只接受执行器的 `call` 模式和固定标识 `ekdys.clipboard.v1`。helper不是计算worker，不接受JS、设备句柄或任意选择器；产物路径必须由可信安装装配固定，不能取自插件。helper在读取文字前关闭并回读core dump限制，不以系统剪贴板替代加密持久化。

Android适配属于CLI的平台部分，使用前台Activity的ClipboardManager；只接受原生String纯文字，不调用`coerceToText`，不读取URI／Intent／HTML。读写前检查主线程、Activity存活、resumed且有窗口焦点；后台、失焦、销毁或OS拒绝均拒绝。Java适配由可信Android装配调用，不注册WebView JavaScript接口、导出组件或广播入口。Rust与Android图形客户端的实际桥接／对端绑定和设备运行分别验收；适配源码存在不表示已接通安装客户端。

## 隔离和支持范围

client manifest仅表达协议，执行和能力仍由 CLI 运行入口与 Host 管理。server装配拒绝client包；未完成客户端执行隔离、受信交互及绑定身份／生命周期验收前，不开放不可信客户端插件。GUI只提交图形输入，系统剪贴板与框架便捷接口也必须经过CLI授权路径。

最低验收：可选拒绝仍可启用；read／write互不授权；跨插件／Host、过期／撤权、旧实例和伪造字段不能触发原生调用；读期间失效不交付，写期间失效报告unknown；超限／多类型／空值及Unicode一致；正常→拒绝／故障→清理→合法恢复。平台测试使用独立命名剪贴板或合成适配，不读取真实用户文字；实际OS、图形客户端、Android桥接及设备资格分别登记。

## 原生装配与参考

macOS将`apps/ekdys-cli/platform/macos/{Clipboard,ClipboardTransport,ClipboardWorker}.swift`用`xcrun swiftc -g -O -whole-module-optimization -emit-object`合并编译为保留的`Clipboard.o`，再用`xcrun swiftc -g Clipboard.o -o ekdys-clipboard`链接到可信安装目录；调试构建保留原对象或完整dSYM，不能仅留下指向已删除编译器临时对象的debug map。CLI装配显式选择其绝对路径并创建`MacosClipboard`，不从插件参数或PATH取值。Swift编译器和系统AppKit属于客户端构建／运行条件，server构建不编译或链接它们。测试的独立命名pasteboard／入口留在`tests/platform/clipboard`，不内建到生产helper。

Android将`apps/ekdys-cli/platform/android/dev/ekdys/cli/ClipboardAdapter.java`编入所属可信客户端；由受信原生绑定传入当前Activity、真实resumed状态和CLI已核验请求。GUI／插件不能直接调用或伪造状态；实际Rust／Android绑定仍待安装端装配，原生适配测试不等于完整产品链路。

Rust与平台代码分工不依赖GUI工具包，逐插件许可由Host持有。[arboard上游](https://github.com/1Password/arboard)提供桌面剪贴板思路，其支持范围不包含Android；当前使用窄原生实现，不引入整套GUI框架、第三方剪贴板库或新的Rust依赖版本。

## SDK便捷入口与申请装配

`clipboard.bind(trustedExchange)`提供异步`read({maxBytes?,signal?})`及`write(text,{signal?})`。SDK一次提交对应请求，并严格校验结果或固定错误码；当前exchange参数由受信客户端装配提供，不是已实现的全局OS／GUI接口。宿主在同一次操作内根据原用户动作按需申请、复用有效grant、检查并执行；SDK不先查询权限、不另发重试或维护授权状态。拒绝明确抛出`ClipboardError`，原生空剪贴板才可为null；未知写入独立报错。底层请求构造／解析仍供组合使用。

正式图形申请须遵循[两层批准](../../security/permissions.md#宿主批准与系统批准)、[次数与期限](../../security/permissions.md#次数期限与可用条件)。CLI的`request_on_use`供受信装配在已验证的用户主动操作中使用：严格解析一次，已有有效grant返回Ready，否则仅对已启用、已声明且未明确拒绝的可选剪贴板能力返回Pending。普通`Prepared::new`用于无交互调用，缺grant直接拒绝。Pending只持有原请求和Host不透明申请，不产生grant、设备访问或后台任务；可信界面经`details`取得当前manifest的身份、操作、用途、self范围及字节上限，不展示正文。界面和OS核验完成后才调用`decide`；允许由Host消费原申请并返回本次票据，CLI直接继续原操作，不让SDK重发。

等待最长60秒，实际执行从批准或复用grant时起最长1秒，两者均不超过原操作总期限；无交互上下文不得调用按需入口。Pending被丢弃、取消、过期、跨Host、原插件／授权代次或依赖变化均不能批准。单次允许不修改插件代次，不使独立申请、有效票据或依赖方失效；每个独立申请仍必须单独取得可信决定，不共享批准。本次票据没有可供其他调用复用的grant，失败／未知／丢弃不返还许可。明确拒绝使用同一Host记录并阻止再次按需申请；只有可信用户主动重置拒绝或作新的显式批准后才可重新申请，重置本身不授予权限。

该一次性批准仅支持客户端可选能力，不替代必需基础grant，不授予其他插件、server或依赖能力。开始和最终交付继续检查Host、插件、代次、能力、原期限、政策和必需依赖。申请、票据及原请求只在受信Rust内部转移，不序列化给插件或GUI。GUI弹窗、可信动作来源、主体／会话绑定、系统批准和Android产品桥接仍待装配，不能把Rust状态机通过写成这些安装端流程已经完成。

## 多项同意与逐项选择

同一可信用户动作需要同时展示剪贴板读写时，CLI的`PendingGroup::new([first, second])`接收原两个Pending，要求同一插件且能力不同。`details`分别借用每项当前manifest身份、能力、用途、self范围与原字节预算，不读取／展示剪贴板正文。`decide(host, [Consent::Allow, Consent::Deny])`要求逐项显式决定，没有默认全选；仅允许项返回对应Prepared，拒绝项返回None并在同一Host留下拒绝。普通单次调用继续复用已有grant；该组合是主动申请的补充，不把每次API调用变成多权限弹窗。

核心`resolve_consents`支持1–8项固定大小请求数组，所有项必须属于同一Host／插件／原代次、能力不重复且均为已声明可选client能力。空组、超额、跨插件／Host、过期／陈旧项、扩大的执行期限及政策／依赖失败，在提交任何决定前拒绝整个组合；不产生部分批准或部分拒绝。CLI先复核两项原取消／期限，以两者原期限和1秒执行预算的最早值作为组合执行期限，保留各自原请求。

全允许只消费这些不透明申请，不改变代次、不生成通用grant；每张票据只能交给其对应操作。包含拒绝时，一次分配新代次并同时移除拒绝项的grant、记录拒绝，旧在途票据／申请因此失效；同组允许项在同一提交中绑定新代次，彼此不会因逐项循环更新代次而作废。代次耗尽则不提交任何决定，并沿既有全局耗尽语义拒绝调用。组合返回后不自动执行、重试或回滚任何操作，消费者显式消费所选Prepared，执行开始和最终交付仍逐项复核；一项完成后不能宣称另一项已经执行。

GUI合并展示、可信动作／主体会话及系统许可仍由安装端组装和验收。Rust组合不允许插件自行构造批准，也不接受插件自报身份、选择、OS状态或任意原生入口。
