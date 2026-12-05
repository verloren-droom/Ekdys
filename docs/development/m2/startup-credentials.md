# M2：受保护的启动凭据交接

当前更新：2026-11-08。本文说明当前启动快照、供钥、存储选择及恢复的职责和边界；共用格式与交接以[启动交接契约](../../contracts/host/event-sessions.md#受保护的启动凭据交接)及[供钥记录契约](../../contracts/host/provider-record.md)为准，恢复副本接收验证的精确API／CLI只在[对应章节](#恢复副本的接收验证)维护。实际执行结果、失败记录及源码身份只在[进度](../progress.md)和对应证据目录维护。当前推进M2-1“可信状态与数据恢复”，主体／策略、存储及密钥生命周期在同一交付单元内推进；恢复副本接收验证API／CLI已实现，本机验证范围及剩余资格见[进度](../progress.md)，不代表该交付单元的产品保管已整体验收，见[路线图](../roadmap.md#m2步骤与依赖)。

## 行为与所有权

受保护启动快照保存同一次选择的签名公钥、配置摘要、状态ID／摘要、授权数据钥及可选存储选择。外部解锁根、部署ID和最新整文件摘要由可信保管方独立选择；不能从待验快照、配置或供钥挑战学习信任。读取先核外部密文摘要，再完整AEAD和规范解析，消费式交给原BootstrapTrust、状态及AuthorizationKey，不新增授权表或秘密导出入口。

| 所有者 | 唯一职责 |
| --- | --- |
| `startup_credentials` | 固定快照编码、认证、Recovery接收验证及窄用途转换；复用私有read_ciphertext／open／retain处理选择、认证和不可变保留 |
| `private_file` | 私有文件与目录检查、原FD读写、非阻塞lease、同步安装及选定名称删除 |
| `startup_provider` | 单次公开请求及签名响应验证，不保管全局当前选择 |
| `provider_record`及其私有模块 | 加密供钥记录、调用者证明、用途／状态校验、响应签发及记录主密钥、快照绑定、供给根和身份转换 |
| 私有app准备模块 | 显式来源、参数和输入寿命的薄装配；不接管配置、状态或存储事务 |
| 原配置／状态／Store／Host | 各自事务和寿命；Host继续开始及最终授权，原管理员proof与freshyes保持 |

快照固定256B规范明文、304B封套、608位小写hex；正常Startup与Recovery采用独立用途域并绑定部署。外部解锁／恢复根和授权数据钥必须非零；有存储时存储根也非零，解锁根、授权数据钥和存储根两两不同。封装在文件I/O前拒绝零钥与已知角色复用；加载在完整认证和规范解析后、采用内层钥前再次校验。复用恒时比较及Zeroizing，不导出根；非零和判异不证明随机熵或保管主体独立。

普通封装和转换只创建独立目标，或在完整认证全部相同规范内容后同步确认，保持字节／inode／mtime；第三内容拒绝。转换固定source→destination双非阻塞lease，实际目录分离，源不改写或删除。安装／同步／回执未知须相同输入显式确认，不自动重试、回滚或覆盖。固定入口替换只由[认证存储发布](#固定启动入口的认证存储发布)承担。快照与状态／配置／检查点目录实际分离，加载仍核对签名stateID、原ready／签名／状态认证、TLS及管理员证明；保存Allow不授予运行grant。

## 初始交接验证与证据

磁盘、真实CLI及控制器／TLS／双Web旅程沿同一契约覆盖认证失败、角色复用、实际目录和lease冲突、同内容保身份、第三内容拒绝、unknown同参确认及新Host重新批准。实现状态及每批实际通过范围见[进度](../progress.md)；原始命令、源码快照、失败日志和产物身份保存在相应`.cache/m2-*`证据目录，不将历史协议或测试计数混入当前调用规范。同任务交叉复核不是独立安全审计。

供钥、系统来源和恢复入口的实际执行状态分别见进度及对应批次证据，不由先前身份更换或其他入口通过推导。历史CLI／worker期限、EOF与存储长尾等未归因失败仍保留原执行身份，后续通过样本不证明已经消除。功能通过不能代替Release、端到端尾延迟、RSS、低配、长稳或断电／NAS验收。

## 解锁钥更换与当前验证

`rewrap`与`--rewrap-startup-credentials`只执行Startup→Startup。完整认证源后，用不同的新解锁根保留同一规范payload；信任字段、授权数据钥及可选存储选择保持，不重新供应或导出内层根。旧新根相同在文件I/O前明确`startup_credentials_key_unchanged`，源自封装或新根复用内层钥明确`startup_credentials_key_reuse`。

受保护CLI精确接收Maintenance用途192B签名响应＋新解锁根32B＋EOF，共224B。新根独立供应，来源错误不回退到手工注入。成功回执只确认新文件及摘要，不切换运行实例或外部期待；旧根＋旧快照仍可使用，外层更换不等于数据钥轮换或泄露撤销。

新快照改用新解锁根时，供钥记录须通过[供给根更换](#供给根与绑定快照更换)同时绑定新根和新摘要；只保留原根的快照摘要更新不能完成这一步。调用者和保管方分别独立批准新选择，实际接收端仍验证供钥响应与新快照，旧运行实例不热切换。

## 同一启动快照中的存储选择

原256B明文内以tag、引用pin及存储根表达可选选择：tag0时三个存储字段全零；tag1时pin和根非零；剩余46B保留为零。首次封装无存储时输入解锁根32B＋授权数据钥32B＋EOF，有存储时再加存储根32B，共64B／96B；这是创建新快照的独立输入。

`StorageUnlock`只持原绝对快照路径、整文件摘要、部署绑定与引用pin，不缓存解锁根、存储根、DEK或密文副本。每次open／冷unlock重新请求Storage用途供钥，重读并认证原精确608hex快照，临时根随即消费为原StorageReference和DataKey。另一份同根或同引用pin的合法快照不能替代原选择。

`--storage-credentials REF`只配合受保护来源，引用pin来自认证快照，不从argv再次提供。缺失、多余或混合选择明确拒绝；含存储选择的快照不能走忽略存储的装配入口。Store仍拥有数据库lease、完整Context及事务，Host仍逐次授权。复制、备份、handoff的目标根和记录对账继续由原存储owner负责。

## 独立恢复与原解锁钥丢失

`prepare_recovery`认证Startup源后，以独立恢复根保留完整Recovery快照；`recover`只认证Recovery源，以新解锁根生成正常Startup目标，不要求原Startup文件或原解锁根。两用途分别固定域，正常load／rewrap／StorageUnlock不消费Recovery，不猜测用途或回退读取。跨用途源／目标根相同在文件I/O前明确拒绝，源认证后仍拒复用内层角色。

准备恢复精确接收Maintenance用途192B签名响应＋新恢复根32B＋EOF；恢复正常启动精确接收Recovery用途192B签名响应＋新解锁根32B＋EOF。恢复只重建启动快照，不改配置／检查点／状态／数据库，不恢复旧Cookie或grant。新服务仍须原当前文件认证、管理员proof和freshyes；Recovery只保留创建当时的payload，不能据此声称最新。

独立恢复根与最新恢复摘要的持有权是当前受限离线恢复授权，须预先由外部可信方独立保管。已有本机真实加密数据库恢复和[完整文件集重建](storage.md#单文件加密备份与新目录重建)证据；产品恢复审批、系统保管、备份组合独立保管及全局防回滚仍分别验收。

## 恢复副本的接收验证

本入口API／CLI已实现；本机验证范围及剩余资格见[进度](../progress.md)。接收认证与同步不证明介质／账户／保管主体独立，也不取得目标平台或全局退役资格。

`startup_credentials::verify_recovery(path, expected_hash, deployment_id, recovery_root: &AuthorizationKey) -> Result<(), &'static str>`确认一份独立选定Recovery在本机可认证读取并同步保留。入口先按原规则校验公开hash／部署及非零恢复根，再打开私有文件owner并取得单一目录lease；由`read_ciphertext`先核对独立整文件摘要，`open`再完成固定Recovery用途域AEAD、完整规范及已知钥角色校验。正常Startup不能代替Recovery，不能读取文件后学习期待或猜测用途。

认证完成后立即释放Zeroizing规范明文，再沿原`Target::synchronize`同步同一个已验证File及目录。成功不重写密文，保持字节、inode和mtime，返回`()`；不生成正常Startup、导出内层钥、加载配置／状态／数据库或授予Host许可。文件、hash、AEAD、格式和角色错误保留原分类，同步失败为`startup_credentials_unknown`。复用原文件与密码owner，不新增算法、依赖、长期FD、线程或消息热路径开销。

显式CLI为`ekdys-server --verify-startup-recovery --startup-provider PUBLIC_KEY RECOVERY HASH DEPLOYMENT`，必选提供方前缀，不接受裸根或失败回退。公开参数先验后沿原接收owner生成新的Recovery用途5随机nonce，完整刷新`startup_provider_request HEX224`；pipe精确读取绑定该次请求、独立提供方公钥、部署及Recovery摘要的192B签名响应＋EOF，无额外新根32B或其他后缀。旧响应、正常／Maintenance用途或其他选择均沿原供钥边界拒绝；每次接收验证与后续恢复分别使用新挑战，不缓存已供给根或复用旧响应。

只有完整`startup_recovery_verified HASH`回执行且退出0才确认，HASH为调用方独立选定的Recovery摘要；成功回执写入／刷新失败同样明确`startup_credentials_unknown`。未知须以相同文件、公开选择和合法供钥重新显式确认，不自动重试、重建或回滚；重新确认仍必须完成本次新挑战、完整认证和同步。原帮助与输入预算保持，验证不代替后续`recover`的独立目标创建、当前配置／状态核对及管理员proof／freshyes。

正常Startup、主Recovery及其系统来源不可用时，备用组合须在故障前独立保管：合法备用Recovery、独立摘要、Recovery-only供钥记录及其独立记录摘要／部署／调用者信任、记录master与caller seed。恢复接收方通过原caller证明和真实fetch供钥，仅批准所选`recovery`用途，再由此入口确认接收到的副本，随后沿原recover生成新正常Startup。该流程明确选用预持备用，不是原来源失败后的自动降级；正常用途记录不能供应Recovery，接收确认也不发布current、证明全局最新或撤销旧根。

本机可读／同步确认不能证明介质、账户、设备或保管主体独立；独立备份部署、恢复人批准、对应钥与最新摘要的可用性及真实异机／介质验证仍属外部前提，不能据此关闭全部产品保管验收。全部合法正常／预持恢复渠道不可用时明确拒绝，不从密文重建根、不重置数据钥或建立空库。实际旅程及平台结果仅见进度，不由本节接口描述推导已执行通过。

## 显式配置与状态期待更新

`StartupExpectations`只持严格公开摘要；`update_expectations`认证正常Startup源后，只替换配置／状态两个期待。公钥、stateID、授权数据钥、存储选择及根保持，沿原read／open／retain生成不可变后继，不另造writer或公开转换回调。受保护入口只接收Maintenance用途192B签名响应＋EOF；公参先验，Recovery须先显式recover。

新期待由可信方独立选择，不从待验文件学习，不证明单调、最新或已提交。新快照可先保管prospective期待，但状态未提交时正常启动仍拒绝；原owner须持独立候选显式恢复。更新不提交其他owner、不授grant，原Recovery不自动跟随。

## 受保护来源的离线授权状态恢复

显式`recover-authorization-state`可消费正常Startup快照中的trust、stateID、目标状态pin和opaque授权数据钥。管道为StateRecovery用途192B签名响应＋独立保管的2144hex候选＋EOF，不重供授权数据钥。旧状态摘要仍独立提供，新摘要只来自认证快照；原ready／签名／sealed政策和状态ID全部保持。

私有`ProtectedInput`只共享引用语法、目录分离和加载，手工／受保护两种来源最终共用唯一`AuthorizationStateStore::recover`。原lease、old安装／new同步确认／第三状态拒绝及unknown同参确认保持。离线恢复不打开数据库、不取Store lease、不取得在线管理员身份或grant；含存储快照只释放无秘密的句柄。正常启动的EOF／proof后缀寿命仍由原输入owner持有。

## 恢复根替换与选定快照退役

正常Startup及当前配置／状态仍可认证时，先准备独立新根保护的替代Recovery，再由`StartupSnapshotRetirement`持实际状态lease及source→replacement→obsolete非阻塞lease，完整认证正常来源和替代Recovery，恒时比较全部规范payload。先同步替代文件／目录，再按外部旧摘要、严格封套及原FD／名称身份移除一个选定本地名称；活服务busy，旧项缺失仍须完整认证和同步后显式确认。

旧恢复根丢失时不能认证旧项AEAD或用途，只能认证替代Recovery并核对调用方精确选定的旧密文及文件身份。本地名称移除不等于安全擦除、其他副本退役或全局撤销。正常来源及替代副本不改写，未知须同参确认。

Recovery仍可认证时，`rewrap_recovery`与`--rewrap-startup-recovery`直接Recovery→Recovery，不需正常来源或原正常根，也不产生中间Startup。精确输入为Recovery用途192B签名响应＋新恢复根32B＋EOF；同用途旧新根相同明确`startup_credentials_key_unchanged`，已知角色复用拒绝。成功为`startup_recovery_rewrapped HASH`，unknown同参确认；源及全部内层字段保持。

正常Startup与主Recovery均不可用时，只能使用预先合法独立保管的备用Recovery、对应根和独立摘要沿原入口恢复或重封装；不能临时制造可信备用根或从密文学习期待。该路径仍须后续当前配置／状态认证和新批准；旧根＋旧Recovery仍可能恢复相同秘密。

## 剩余边界

正常Startup和全部预先保管的Recovery均无法合法解锁时明确不可恢复；不能从密文重建丢失密钥、自动更换数据钥、初始化空库或在未来绕过加密。备用Recovery／根／独立摘要的产品保管、安全审批和可用性仍未验收。

独立供钥调用者证明及记录用途边界已实现；供钥记录主密钥／调用者seed已有Linux TPM系统来源消费与显式写入接线，OS接收者已有macOS连接UID／PID校验。这些能力仍须对应目标部署取证，不代表系统托管、完整OS主体与最终接收者隔离已经验收。系统恢复审批、独立全局当前权威、全局旧根／副本退役和已泄露根处置也有各自门槛。整套密文与外部期待一起回退时，本地不能自证最新；已有离线转换不构成M2-1整体验收，O-02／O-04／O-08按实际适配继续收敛。Apple签名／成功Keychain及其他设备仍待验收，不作为本轮平台无关核心工作的阻塞。

## 显式存储选择更新

`update_storage`认证正常Startup源及两份StorageReference；源引用pin／根只来自认证快照，目标pin／新根由外部独立选择。两引用、两数据库及两快照共六个实际目录分离，完整Context一致后只替换存储pin／根。管道精确为Maintenance用途192B签名响应＋目标新根32B＋EOF；公钥、stateID、配置／状态期待和授权数据钥保持，不再重供原内层根。

该入口不打开数据库或持Store lease，引用和DEK封套认证也不证明数据库存在、副本等价或handoff完成。原copy／handoff仍负责记录／修订／用量对账；新实例仍须proof、freshyes和原Store／Host校验。操作不发布current、不撤销旧快照或全局旧副本。

## 固定启动入口的认证存储发布

`StartupStoragePublication`及`--publish-startup-storage`接收独立OLD／NEW整文件摘要、部署及原状态／配置／检查点路径。候选须通过正常用途AEAD、ready／签名配置、签名stateID、政策钥和实际状态hash／binding认证，原状态owner持寿命lease。源和候选均有存储选择，签名根、stateID及授权数据钥分别恒时相同；配置／状态期待可推进至已提交文件，旧入口可已过期。该入口不重新授权旧→新策略，也不证明完整历史连续性。

固定current→candidate非阻塞lease内重验候选，先同步候选及目录，再沿原state owner verify。current为OLD时安装候选精确608hex；为NEW时只同步原文件并保身份；第三状态拒绝，缺失不初始化。候选保留，未知同参确认，不回滚、重seal或自动重试。受保护输入仅Maintenance用途192B＋EOF；此入口Unix默认可用，不要求SQLCipher。

实际状态路径映射由可信部署方提供，克隆同绑定密文不能凭本机锁识别。state lease至publish返回，不承诺跨回执锁或跨owner原子提交；原copy／handoff／停服先完成。运行期`StorageUnlock`固定原pin，不热切换；新服务按NEW期待重新认证和批准。发布只安装外部选择，不建立独立全局current或退役旧根。

## 外部提供方管道交接

`MODE --startup-provider PUBLIC_KEY`显式选择受保护来源，公开trust独立传入原输入owner。完整参数和目录先验后才请求供钥；check保留精确EOF，serve保留后续管理员proof，维护／恢复保留新根及候选后缀。来源错误明确拒绝，不回退到原手工瞬时注入。

秘密仅经受信pipe读取到原定长Zeroizing缓冲；短帧、超长和尾随输入明确失败，不进入argv、环境、普通钥文件或日志。签名不加密pipe，FIFO类型不能证明匿名性或最终接收者身份；受信控制器负责原总期限和两端进程监督。Unix入口读取秘密前禁止普通core dump，自有缓冲擦除不扩大为ring内部副本、交换区、休眠或系统诊断全部清零。未完成的目标平台明确不可用，不以削弱检查取得兼容。

## 提供方签名与单次请求

原owner每次产生新32B随机nonce，先完整刷新`startup_provider_request HEX224`。112B公开请求依次为`EKDYSREQ`8B、用途1B、零保留7B、期待快照pin32B、部署binding32B、nonce32B。用途固定Startup1、Storage2、StateRecovery3、Maintenance4、Recovery5，不混用。

192B响应依次为`EKDYSKEY`8B、用途1B、状态1B、零保留6B、部署ID16B、hash32B、root32B、nonce32B、Ed25519签名64B。专用域`b"ekdys-startup-provider-response\0"`加前128B组成定长Zeroizing验签消息。`StartupKeyRequest`消费一次，按结构、nonce、独立签名、用途／部署／pin及状态规范依序校验，不缓存响应或根。Ready须非零根且hash匹配期待；认证Locked／Missing／Unavailable响应的hash及root必须全零。静态`startup_provider_unavailable`也可能来自输入I/O失败，单凭错误码不能证明收到认证拒绝。

签名与新挑战认证固定签名方对本次请求的响应，不证明调用者OS身份、系统保管或全局最新，也不撤回已交付根、打开连接或Host许可。原快照AEAD、独立期待、管理员proof、freshyes、Host开始／最终授权、适用的认证后有界解压及SQLCipher FULL保持；签名供钥不代替这些固定安全开销。

## 加密文件供钥后端

独立单次进程`ekdys-key-provider`以外部随机32B主密钥保护160B规范记录，生成208B封套／416hex。记录绑定部署、快照pin、用途、显式状态、响应seed及一个调用者公钥；Ready有非零根，Locked／Missing／Unavailable根全零。用途为正常四用途的非空子集或Recovery独占；Maintenance不是逐命令ACL。完整布局、API、CLI和错误只在[供钥记录契约](../../contracts/host/provider-record.md)定义。

`--seal`精确输入master32＋signing_seed32＋root32＋EOF，共96B；`--seal-refusal`只输入master32＋signing_seed32＋EOF，共64B，不读取或保管实际供给根。主密钥和响应seed非零且不同，Ready根与两者不同；调用者seed另行独立生成，调用者与响应公钥不同。记录创建及认证按实际持有秘密检查角色复用；这些接口不接收caller seed，不将校验结果写成已经确认该seed与其他秘密不同。

fetch读取request112并刷新`provider_call_challenge HEX480`，校验proof64成功后才读取master32＋EOF并访问记录。240B挑战绑定记录hash、部署、完整应用请求、提供方随机nonce及调用者公钥；`--authorize`以独立`ProviderCallPolicy`核对期待，输入caller_seed32＋challenge240＋EOF，输出proof64。私有call通过`ProviderCallPlan`、`PendingProviderCall`及消费式`AuthorizedProviderCall`封闭裸请求签发旁路；记录认证后仍再次核对真正绑定的caller、部署、非零pin和用途。提前排队在pipe的字节只保证尚未读取，不能称内核未收到。

独立选定的拒绝记录只表达提供方政策，签出拒绝前仍须完整调用者／记录认证。真实主密钥或记录缺失、错钥、损坏、选择失败仍静态失败，不伪造Missing或补旧RAM根。Locked不锁已开库，Missing／Unavailable不证明OS实际状态，选用拒绝记录不撤销旧Ready或已交付根。契约保持Draft，系统保管及OS／全局当前边界按[剩余边界](#剩余边界)验收。

## Linux系统凭据的显式写入

`SystemCredentialPlan`从独立服务账户的TPM-only密文加载caller seed、记录主密钥及当前record摘要，交付前复核同一密文；应用账户和备份集合须与系统来源分离。系统来源通过`SystemCredentialWritePlan`显式初始化或更新，管理pipe只输入caller seed和主密钥，不重新供应供给根或响应seed。先复用原record认证、实际caller绑定及已知角色判异，随后以操作方明确选择的PCR政策调用官方systemd-creds生成候选，并解密回验精确96B后才沿原Target安装。

initial只创建或认证相同供给／政策后同步确认，update以独立旧密文hash限定替换；相同内容确认保留原密文身份，unknown须同参数明确确认。实际写入仅Linux；单总期限、输入／回执预算、严格pinned-SRK／PCR政策及错误以[系统写入契约](../../contracts/host/provider-record.md#系统凭据初始化与更新)为准。目标Linux TPM、helper／账户／ACL／PCR部署仍待实际验收；系统写入不证明全局最新或根撤销，同一TPM备份也不能替代独立Recovery可用性，备用恢复组合仍按[剩余边界](#剩余边界)验收。

## 供钥记录主密钥更换与共享目录锁释放

`provider_record::rewrap`与`ekdys-key-provider --rewrap`只接收旧／新主密钥共64B＋EOF。外部hash／AEAD／规范认证源后，以不同主密钥在实际独立目录保留同一完整160B内容；状态、调用者／响应公钥、用途、部署、pin及根保持，不导出seed或根。零／同主密钥先于文件I/O拒绝，新主密钥复用已知内部角色拒绝；原主密钥＋旧记录＋合法调用者证明仍可使用原状态，新hash须独立重新批准。

共享`private_file::Target`只记录成功取得的lease，owner销毁时显式unlock再关闭原FD；未持锁对象不能解锁，重复FD不延长正常lease寿命。Drop解锁失败仍沿File关闭兜底，不承诺任意文件系统故障下即时释放。该修复不接管配置／状态／存储事务或延长锁寿命，相关历史失败及红绿证据保留在进度。

## 供给根与绑定快照更换

`ProviderRootPlan`及`--replace-root`在完整认证Ready源后，以不同记录主密钥在独立目录保留新记录，同时更换供给根与绑定快照摘要；部署、原caller／signer和正常／Recovery用途保持，不重新供应或导出原根和响应seed。精确输入为old_master32＋new_master32＋new_root32＋EOF，共96B。新主密钥、新根和新快照都必须实际改变；拒绝记录不能转成Ready，已知秘密角色复用明确失败。源认证及Ready检查后，还分别用新根／新主密钥两个已知候选派生Ed25519公钥，拒绝与认证caller公钥相同；该检查先于root／snapshot未变检查，只覆盖这两个候选，不证明任意密钥独立性。准确API、错误顺序和回执以[供给根更换契约](../../contracts/host/provider-record.md#供给根更换)为准。

此入口连接Startup解锁根更换或Recovery恢复根更换与原供钥记录，而不是重新创建一套身份。转换不读取新快照，配对关系须经实际接收端重新供钥、签名和快照AEAD验证；新record／snapshot摘要由各信任方独立批准，系统模式仍显式更新原系统来源。目标沿原transfer／retain创建或认证相同内容后同步确认，第三内容拒绝，源不变，unknown须同参显式确认。外层根替换不改变快照内授权钥、存储根、数据库DEK或Host许可，旧根／快照及其他副本仍可能使用，不能据此关闭已泄露根处置、全局退役或M2-1整体验收。

## 供钥身份更换

`ProviderIdentityPlan`及`--replace-identity`在完整认证源后，以不同主密钥保留独立目标，并实际更换调用者或响应签名方至少一项；部署、pin、用途、状态和供给根保持。精确输入为old_master32＋new_master32＋new_signing_seed32＋EOF，共96B，调用者新公钥显式提供。沿原双目录lease与不可变retain，不增加秘密导出、writer或当前选择账本；精确角色复用和错误优先级见[供钥身份契约](../../contracts/host/provider-record.md#供钥身份更换)。

新摘要及新响应公钥须分别独立批准。调用者seed泄露须换caller，响应seed泄露须换signer，两者均泄露须均换；主密钥或根泄露不能仅由身份更换解决。旧记录和相应合法凭据可能继续供钥，已交付能力不撤销；该入口不取得OS主体认证、系统保管、全局当前或全局撤销资格。所有操作均为有界单次离线工作，不增加新依赖、daemon、常驻线程／FD、后台轮询或业务逐消息开销，自有版本保持0.1.0。
