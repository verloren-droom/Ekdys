# 受控加密记录存储契约

- 版本：0.1.1；状态：Reviewed（2026-11-07，限Unix实现及本机macOS受信Rust记录／供钥、原Engine／逐项管理／组合锁、完整加密副本／单文件备份／逐条对账与本进程源终态交接及未轮转／两次轮转历史新目录重建；外部根／最新期待保管未验收）。已执行回归及当前源码的验证状态见[实现记录](../../development/m2/storage.md)。
- 所属层：通用宿主；提供方：`ekdys-storage`；调用方：持有当前Host及受信上下文的Rust owner。服务端宿主的显式`sqlcipher` feature提供原Engine的受信Rust组装入口；已准入应用可经SDK／认证WSS声明受控记录操作或持久事件发布／查询，不取得数据库路径、Context、数据钥、SQL或连接接口。
- 关联R-15／R-16／R-21、O-02／O-04／O-08；依据[数据保护](../../security/data-protection.md)、[Host授权](plugin-host.md)和[ADR-0023](../../decisions/0023-product-storage.md)。
- 本契约独立于[M1固定合成记录与独立恢复参考](encrypted-storage.md)，后者保留其原证据范围，不是本库已执行恢复的证明。
- 公开调用、固定修订范围、有界上传与持久事件日志适用于已验证的 macOS／Unix SQLCipher 参考组合。事件确认指独立日志已提交。应用状态和投递结果由各自的契约定义。 [数据调用验证](../../development/m2/storage.md#插件选择的数据调用增量) · [持久事件验证](../../development/m2/storage.md#持久事件发布与查询增量)
- 请求共用宿主的绝对期限和协作取消。存储层负责开始及提交授权、位置核验与事务终态。 [请求寿命](events.md#公开请求寿命与取消) · [事务屏障验证](../../development/m2/storage.md#事件提交屏障与独立进程恢复)
- 受信 Rust 调用方逐次选择写入编码。SQLCipher 保护编码头和正文，读取按认证后的标记有界还原。 [编码验证](../../development/m2/compression.md#产品数据库的记录编码)

## 输入与可信上下文

受信调用方在数据库之外确定`Context`：非零16字节`store_id`、合法plugin ID、namespace及`Limits`。库内认证加密元数据必须逐项精确匹配，不能从待打开文件反推出期待值。namespace是宿主分配的存储归属和路由，不是账号／房间／主体ACL；只有可信owner可以选择数据库路径、上下文和钥，不能让插件自行指定另一命名空间。

namespace和公开record ID均为1–64字节ASCII小写字母、数字及`_.:-`；持久事件另由类型化入口生成保留内部ID，普通记录API不能选择它，见下文。记录值允许空正文，最大65,536字节；不自动转为文本。每库显式逻辑配额为1–4,096条和1–67,108,864明文字节。配额一经创建须与独立期待一致，不支持打开时静默改限；配额与CAS更新差额均按原始正文计算，不使用压缩长度，也不等于数据库／索引／WAL的物理大小。

数据钥仅由`SealedKey::generate`在库内随机生成，认证解封后以不透明`DataKey`消费式交给Store。公共API没有原始DEK导入、导出、getter、Clone或Debug，也不提供原始连接、任意SQL和无保护写入；不接管原MemoryKey／KeyOwner的内存记录密文。外部高熵wrapping root、独立密钥封套hash、完整Context及非零epoch由可信owner提供，不能从待解封密钥封套或待打开数据库发现期待值。

## 受控密钥封套

`SealedKey`只提供定长密文字节接口；`SEALED_KEY_BYTES=88`，不包含明文Context、epoch或DEK：

| 字段 | 字节数 | 含义 |
| --- | --- | --- |
| 固定头`EKDYSKEY` | 8 | 精确当前格式标识 |
| salt | 32 | 每次生成重新随机取得的HKDF盐 |
| 密文 | 32 | 库内新生成的256位SQLCipher DEK |
| tag | 16 | ChaCha20-Poly1305认证标签 |

使用ring的HKDF-SHA256，从外部32字节高熵root、随机salt、独立用途域、Context绑定及epoch派生256位封装子钥；ChaCha20-Poly1305采用该派生子钥和固定零nonce。每次生成重新取得salt及DEK，不重复使用已生成的封装尝试。AAD包含独立用途域、固定头、salt、Context绑定和大端epoch；Context绑定以另一个用途域对store_id、明确长度的plugin／namespace及两个Limits字段做SHA-256，避免字段拼接歧义。此root必须为高熵钥，HKDF不提供口令加固。

`SealedKey::generate(root, &context, epoch)`消费调用方转移的`Zeroizing<[u8;32]>`，拒绝epoch为0，在库内生成DEK后只返回`SealedKey`。`as_bytes()`借用88字节密文，`hash()`返回整份精确密文的SHA-256；这两个公开结果不能导出DEK或授予Host权限。

`SealedKey::open(ciphertext, &expected_hash, root, &context, epoch)`先拒绝零epoch、非88字节或错误固定头，再核对独立期待hash，随后以外部Context／epoch完成认证。成功仅返回绑定该Context的不透明`DataKey`；错误密钥封套不产生可传给Store的钥。读取已有密钥封套时，不能将刚从该密钥封套计算出的hash当作独立期待。相同root／Context／epoch可以显式解封同一密钥封套以供冷重开；消费一个DataKey不表示这份密文已全局用尽，已解封句柄也不因外部hash／epoch变化自动失效。

该模块不读取或保存文件、不发布最新期待、不接入OS保管或控制通道，也不实现密钥封套保留确认、root更换、DEK轮换或备份恢复。调用方必须在创建数据库前，可靠保留密文及其独立期待，并继续保管root；丢失密钥封套或独立校验值时不生成替代DEK打开旧库。epoch是外部密钥封套代次，不是数据库revision；密钥封套hash不认证数据库当前快照。root／hash／Context／epoch一同回退，不能仅靠该封套检测，不能据此声称产品托管或全局防回退已完成。

## 权限与API

`host.storage.read`和`host.storage.write`分别沿Host的`self`范围、用途、明确同意、有效期和代次规则。安装声明、成功解密、内存`host.record.*`或其中一种存储权限都不授予另一种。新Host不从数据库恢复grant、票据或会话。

| Rust入口 | 行为与确认点 |
| --- | --- |
| `Store::create(path,key:DataKey,context,host)` | 仅显式新建。开始写授权后消费DataKey并核对完整Context，在任何文件操作前拒绝错绑定；随后准备私有目录，在创建名称前复核票据，在WAL配置前再核对，初始化事务COMMIT前最终验票。成功提交并同步目录后返回唯一Store。 |
| `Store::open(path,key:DataKey,context,host)` | Host整体锁定时在文件操作前拒绝；消费DataKey并核对Context后只打开既有文件；认证引擎、精确schema／应用标识／初始格式、外部context及实际行／计数后才配置写入。不初始化、不授予读写。 |
| `check_available(host)` | 只读核对原Host身份及Store Ready状态；错Host、Locked、Retired分别明确拒绝。不检查或授予读写权限，不分配票据、不做I/O／解密／事务；供调用方在计算前拒绝不可用目标，不能替代实际操作的开始／最终授权与位置检查。 |
| `check_write_ready(host)` | 复用`check_available`，再核对当前StorageWrite；不分配票据、不做文件I/O或创建事务，用于暂存前拒绝不可用目标，不预留未来许可或替代begin／commit。 |
| `begin_read(host,id)` → `finish(host)` | 开始验票后复核位置再取得有界值及revision；候选独占借用Store，完成时先复核原票据及位置，重查revision后再最终验票。缺失返回`None`同样须最终授权。 |
| `begin_write(host,id,expected,value,compression)` → `commit(host)` | 受信Rust明确选择`Compression::Disabled`或`IfSmaller`；`expected=None`只插入不存在的ID，`Some(revision)`只更新匹配版本。原开始授权、位置／WAL维护、IMMEDIATE事务及COMMIT前最终验票保持；值、逻辑用量与修订一次提交，成功返回新revision。 |
| `begin_event_read(host,&EventKey)`／`begin_event_write(host,&EventKey,value)` | 仅访问类型化key生成的保留内部地址；复用原读候选／写候选及授权、位置、配额和COMMIT顺序，事件写固定expected=None，不提供更新。输入摘要与事件正文身份校验归原Engine发布模块，精确协议见下节。 |
| `begin_copy(host,path,key:DataKey,cancelled)` → `PendingCopy::commit(host)` | 同Context、独立私有目标目录及create-only；开始与最终分别验证原Host读、写两票据。逐条准备完整副本，同一目标事务保留schema／Context／全局Usage及每条原revision；成功提交并同步目录后返回目标Store，源保持原附着与数据。 |
| `begin_copy(...)` → `PendingCopy::commit_backup(host)` | 复用原完整复制提交，再明确检查点／关闭／同步单一目标并交付公开`BackupReceipt`，只含密文hash和长度；目标lease保留至收据产生，交付前再以同Host读写票据最终授权。 |
| `begin_handoff(host,path,key:DataKey,cancelled)` → `PendingHandoff::commit(host)` | 只打开已有目标，原Host读写双票据，双快照逐条完整对账。目标同步并明确关闭后最终授权，源终态Retired并显式关闭，不返回可写目标。 |
| `PendingHandoff::cancel()` | 显式清理临时目标，健康源保持Ready，不删除文件、不发布current。 |
| `PendingCopy::cancel()` | 显式回滚并关闭目标，两项均尝试且错误可见；不删除目标、不改变健康源。 |
| `PendingWrite::cancel()` | 显式回滚；错误可见，清理失败使连接不可用。 |
| `Store::lock()` | 受信owner同步关闭原生持钥连接及缓存，成功才进入Locked，目录lease不释放。锁定不修改Host grant。 |
| `Store::unlock(key:DataKey,host)` | 仅Locked、原Host且未整体授权锁定时消费新解封的DataKey；先匹配原Context，再重新验证路径、引擎、schema／context／记录及锁前用量，成功才恢复Ready，不启用插件或恢复grant。 |
| `Store::close(&mut self)` | Ready／Locked／Retired统一先退役再显式关闭；失败保留Connection及目录lease，不能隐式重试或复活业务。成功仍持lease，原owner显式drop Store才释放；无连接重复close幂等。 |

记录修订的范围为 `1..=i64::MAX`。公开记录创建时使用创建前的全局提交修订，在同一事务增加全局修订。更新同一记录时增加该记录的修订。维护清理亦增加全局修订，因此原 ID 被删除后重建会取得更高的修订，旧 CAS 和分段读取期待值随之失效。已存在的记录保留其修订。不可变内部事件的修订固定为 1。所有递增与用量计算检查溢出，值、修订及用量一同提交，内存用量仅在 COMMIT 成功后更新。

### 受信记录清理

受信 Rust 调用方可在原 Host 的读写票据下检查当前命名空间。存储逐条交付认证的记录和修订。清理规则可从同一快照按 ID 读取一条关联记录。每条规则只能保持、删除或替换该条记录，也可返回错误中止预检。只保留发生变更的候选，候选的正文总字节数受原存储配额约束。预检结束后释放读事务，候选继续独占 Store，直至明确取消或提交。

提交时，Store 在一个写事务中复核命名空间、全局修订、原记录修订、文件身份、Host 读写票据和调用方的提交条件。任何提交前拒绝回滚全部变更。提交未知沿原 Store 退役和对账规则处理。存在独立内部事件日志时拒绝这项维护，直到受信调用方能确认该数据所有者的清理范围。此接口处理当前库的逻辑记录，跨所有者恢复和备份的选择仍由 [账号注销流程](../../product/accounts.md#普通账号主动注销) 管理。

创建文件名是单独的副作用准入点。后续认证／初始化失败可能留下私有无效文件，必须显式处理；不删除未知文件或自动重新初始化。主库已存在时拒绝；主库不存在而任一`-wal`／`-shm`／`-journal`残留时也拒绝，避免接管未知文件。

## 产品记录编码与有界还原

`ekdys-protection::codec`是内存记录与产品数据库共用的唯一原始／LZ4块格式实现，不拥有钥、Host授权或文件。产品Store在原SQLCipher页加密／HMAC内保存同一10字节编码头及payload，最多65,546字节；钥及授权由原owner维护。原始长度只从严格校验后的编码头取得，精确schema与编码校验共同限定可接受的记录格式。

Disabled写入同一格式的原始编码；IfSmaller尝试无字典LZ4，只有实际payload严格变小才保留，否则使用原始编码。选择由已明确整条记录数据边界的可信Rust owner作出，不能由插件声明、客户端参数、扩展名、路径或熵猜测取得。秘密与攻击者可控输入不能共用压缩记录，长度仍可能泄露信息。公开data／upload写入和内部事件写入均明确Disabled；网络没有新增压缩字段，base64不是压缩。

读取不依赖当前写入策略：SQLCipher先认证它实际读取的页，Store再严格校验头与真实BLOB长度；压缩块还须完整有界解压，输出最多64KiB且精确等于原长，最终仍复核原授权与记录修订。范围读取以同一SQL SELECT的类型及10–65,546字节长度守卫取得一次有界完整编码BLOB，在当前row回调内借用；RAW由Rust只复制所请求正文片段，LZ4沿原单次有界解压后截取，不能宣称数据库每片只读取／物化8KiB或压缩块只复制片段。打开／冷解锁由受信供钥owner实际解压验证完整性，不交付正文、不授予StorageRead；普通读取仍须原开始／最终票据。完整复制和交接对账也实际验证压缩payload；副本保留精确编码字节和原修订，不重压缩。未知编码、错误长度、畸形／截断块或超限明确报静态storage错误，故障Store退役，不当作缺失、空值或原始数据继续交付。

内存AEAD记录的自有编码缓冲由`codec::decode`消费，RAW可复用原分配。SQLCipher完整读取与LZ4范围读取使用`codec::decode_borrowed`，仅在当前row回调内借用已认证BLOB；RAW只复制正文，LZ4直接向新的有界清零缓冲解压，省去编码记录的中间副本。两入口共用头校验及完整解压实现，均不返回部分结果；借用不跨row或连接生命周期，候选只持自有正文。SQLCipher负责原页／行缓冲，Rust负责自己的Zeroizing结果及失败缓冲；最终位置、修订和授权复核保持。

## 插件选择的公开数据调用

本节是SDK／认证WSS数据调用的唯一协议定义，当前状态为 **Reviewed（上述受限范围）**。通路仅面向已精确准入的第一方应用：客户端提交当前视图已声明的action和有界文本，原应用处理器选择记录ID、读写方向及CAS期待；原Engine和原Store执行授权、位置核验及加密事务。客户端不能直接选择数据库、namespace、Context、钥、SQL或连接，也不能把任意存储动作绕过处理器送入Store。SDK只构造／解析声明，不掌握授权或供钥权威。

客户端在原认证WSS上发送以下完整封套；所有字段必填，不接受未知或重复字段，整条UTF-8 JSON至多16,384字节：

```json
{"version":1,"kind":"data","id":1,"revision":1,"inputRevision":1,"action":"record","value":"{\"operation\":\"read\"}"}
```

`id`、`revision`及`inputRevision`为`1..=9,007,199,254,740,991`的整数，后两项沿用当前视图的修订规则。`action`为`[a-z][a-z0-9-]{0,31}`且必须匹配当前公开input声明；`value`为合法Unicode文本，拒绝U+0000–U+001F、U+007F–U+009F控制字符，并同时受声明的`maxBytes`及512个UTF-8字节上限约束。示例中的JSON字符串是参考应用的领域输入，不是宿主允许客户端直接提交StorageAction的入口。

Engine验证当前连接、主体、视图及声明后，将当前应用state编码为本次有界只读输入快照，向同一个已准入应用处理器传递`DataInput`，不允许客户端提供`source`：

```json
{"dataVersion":1,"state":null,"request":{"id":1,"source":"subject:alice","action":"record","value":"{\"operation\":\"read\"}"}}
```

`state`为当前应用JSON状态的只读输入；`request.source`由受信连接映射为同次引导的稳定主体ID。处理器必须返回一种完整`StorageAction`。普通读动作恰有三个字段，写动作恰有五个字段，范围读见下节；拒绝未知／缺失／重复字段及超过16,384个UTF-8字节的结果：

```json
{"dataVersion":1,"operation":"read","record":"subject:alice"}
{"dataVersion":1,"operation":"write","record":"subject:alice","expected":null,"value":"example"}
```

临时记录操作使用相同字段，操作名和回执中的 `operation` 为 `read_temporary` 或 `write_temporary`。宿主将记录绑定到当前应用和经过认证的 `request.source`。每个主体最多 16 条，每个应用实例最多 1024 条，到达配额后仍可更新已有记录。临时记录按应用运行期管理，停用或锁定后重新读取取得新状态。每条记录使用独立的认证加密密钥，读写各需 `host.record.read` 或 `host.record.write` 的可选授权。控制台以 `approve record read`、`approve record write` 分别批准，以 `revoke record read`、`revoke record write` 分别撤销。服务端默认构建支持临时记录，持久操作需要已就绪的 SQLCipher 存储。 [内存记录保护](data-protection.md)

`record`为`[a-z0-9_.:-]{1,64}`；写入`value`为最多2,048个UTF-8字节的合法Unicode字符串，允许空字符串及经JSON转义的控制字符。此存储正文预算独立于客户端公开输入的512B预算，处理器不能借较大正文预算扩大公开输入。`expected`必须显式为null或规范正十进制字符串：null仅创建缺失记录，字符串仅更新匹配修订；字符串不含前导零，范围为`"1"..="9223372036854775807"`。修订使用字符串以保留完整i64正数范围。原生库仍支持更大的BLOB；经普通`read`动作读取超2,048B或非UTF-8的已有值，明确返回`storage_value_unsupported`，不截断、不替换。

服务端在`engine/data/action`直接解码一个封闭的标量对象，不先构建通用JSON值树。除`expected`外，显式null不能替代缺失字段；各动作只接受自己的完整字段组合，未知／重复字段（含转义后的同名字段）、非对象、嵌套值及尾随内容均拒绝。写入正文解码成功后立即由`Zeroizing<String>`持有，超限、后续字段失败或动作组合不合法都会释放并清零该自有正文；成功时转移给原存储执行路径，不另复制正文。这不保证JSON解码器内部暂存、运行时原输出或系统分配器所有历史副本都被清零；原输入／输出owner及其预算和清理责任仍按各自契约执行。

`StorageRead`／`StorageWrite`仍是当前应用的`self`权限，不是按`source`自动实施的通用主体ACL。可信应用负责记录归属路由；参考`storage-js`只接受`record`动作，将受信`request.source`作为记录ID，并拒绝客户端指定记录字段。该参考验证主体隔离的应用规则，不把它提升为宿主对所有插件的账号／房间授权模型。

每次数据调用均须原`AppHandle`开始授权。Unix显式`sqlcipher`构建将处理器选择阶段拆为准备、纯计算和最终执行：actor保留原票据、主体／连接代次、当前state对应的精确`revision`及`inputRevision`，计算线程只取得已准入不可变应用包的共享引用、本次自有且释放时清零的有界输入及只读停止观察。完成后仍由actor严格校验输出，复核当前连接、原请求期限、任务取消、原Host票据及两个修订；只有输入声明未变不足以接受读取旧state的选择结果。任一授权代次或快照变化均拒绝旧结果，不刷新期限、不重新执行处理器。并发、输入顺序及回收预算统一见[数据选择的有界调度](events.md#数据选择的有界调度)。

仅使用持久存储的应用在公共输入、修订及原 AppHandle 授权通过后，由附着的 Store 执行`check_available`；已锁定或退役时在序列化选择输入和创建计算任务之前返回`storage_locked`或`storage_unavailable`，不执行处理器。同步dispatch和actor准备共用这一入口；合法新请求号仍先消耗，拒绝不会回退floor。Engine不复制Store状态或推测处理器会选择读还是写；可用性检查不代替后续具体能力、记录、CAS、配额、路径及开始／最终授权。冷解锁或显式关闭后由新owner认证重开，均沿原恢复流程，不重试被拒请求、不复活原任务或自动恢复grant。

通过上述复核后才进入原Store的读／写开始及最终授权。读值只有在Store完成读授权、原`AppHandle`最终复核和[请求控制](events.md#公开请求寿命与取消)检查均通过后才可交付；请求检查覆盖连接关闭、会话到期、停机及原入队前期限。写候选在原`AppHandle`最终复核或请求检查失败时，由原owner显式cancel／ROLLBACK；回滚／清理错误保持可见，不用停止原因覆盖。通过这些前提后，Store仍在真实COMMIT前完成自己的最终授权；成功COMMIT才形成`committed`。最终准入后发生的撤销、断线、停机或期限到达不能追溯取消内核已完成的提交，也不能把成功或提交未知改写为拒绝；回执丢失不表示未执行。

数据回执只发给请求连接，整条UTF-8 JSON至多24,576字节。普通`read`成功恰有下列七个字段，缺失记录的`revision`和`value`同时为null；已有空值必须返回正修订及空字符串。成功写也恰有七个字段，`value`固定为null：

```json
{"version":1,"kind":"data_result","id":1,"status":"read","operation":"read","revision":null,"value":null}
{"version":1,"kind":"data_result","id":2,"status":"read","operation":"read","revision":"1","value":"example"}
{"version":1,"kind":"data_result","id":3,"status":"committed","operation":"write","revision":"2","value":null}
```

拒绝或提交未知只含`version`、`kind`、`id`、`status`、`code`五个字段，不夹带正文或内部诊断。`code`为`[a-z][a-z0-9_]{0,63}`静态码，失败`id`允许0作为无可关联请求号，成功`id`必须为正安全整数。仅`storage_commit_unknown`和`storage_commit_unknown_rollback_failed`使用`status:"unknown"`，不能降为rejected；其余完整失败回执使用`status:"rejected"`：

```json
{"version":1,"kind":"data_result","id":4,"status":"rejected","code":"storage_revision_conflict"}
{"version":1,"kind":"data_result","id":5,"status":"unknown","code":"storage_commit_unknown"}
```

封套尚未被识别为合法data分支时，畸形JSON／字段／版本等可沿原事件错误通路返回`result`及`invalid_input`；识别为合法data分支后的失败使用`data_result`。解析前的请求检查失败沿原dispatch错误路径终止，不能保证一定有应用回执。显式unknown或没有收到完整匹配回执都要求调用方将本次结果视为未知；后者是调用方本地状态，不能伪造服务端unknown码。恢复须显式读取所选记录并结合已知版本／内容对账，再以新的用户操作和CAS期待决定后续写入；不自动重试或重放写请求。

input／data／event／upload共用原Engine每主体的已观察请求号上界；解析前请求检查通过后，合法新号在业务检查前即消耗，后续拒绝也不回退，重复号返回`request_repeated`。该floor仅在当前进程内保存，不是数据库幂等键或重启后去重保证；SDK不另建权威计数器。数据调用不提交应用state／view、不增加公共事件revision或inputRevision、不触发扩展，也不产生快照广播；它仍可消耗请求号并计入原有执行／拒绝观测。数据记录的持久COMMIT不改变普通事件`memory_accepted`的内存含义，也不代替下节独立持久事件日志的提交确认或查询。

actor继续独占Engine和唯一长期附着Store，普通`data`及独立事件发布共用按可用并行度与实际主体数分配的纯选择任务预算，最终Store执行与回执按原准入顺序完成；无计算的事件查询／重复确认也保留同一顺序槽，最终读取及授权仍由actor执行。不建立连接池、额外后台消息队列或常驻worker。上传及其他应用输入保持原同步执行屏障；精确准备、完成、取消与回收边界见[数据选择的有界调度](events.md#数据选择的有界调度)。每次计算仍走版本1逐调用worker，保留新进程／新VM、请求及响应EOF、成功退出、原限额与直接child回收。默认构建对通过前置检查的数据调用返回`storage_unsupported`；只有Unix显式`sqlcipher`构建提供原生存储，未附着库时为`storage_unavailable`。公开写入明确Disabled；读取仍可透明还原受信Rust写入的压缩记录。通路不供钥、建库、发布当前选择或切换引用。TLS、Cookie、来源、连接／消息／出站容量及原权限预算继续独立执行；这不是新增HTTP数据库路由、通用不可信插件开放或完整OS沙箱资格。

### 同一记录的受控更新与结果投影

`data` 处理器可返回 `{"dataVersion":1,"operation":"transform","record":"example"}`。actor 沿原 StorageRead 权限读取所选 UTF-8 记录，正文至多 32 KiB。第二次调用同一已准入包，沿原 DataInput 增加 `record` 对象，其 `value` 为原文或 null（记录缺失）。可选的 `guards` 按顺序指定同命名空间的 1 至 4 条不同的只读记录。每条至多 32 KiB，组合沿用原 JSON 字节预算，且不得包含主记录。第二次调用的 `guards` 按同一顺序提供 `{value}`，缺失记录的值为 null。提交或交付前复核所有选中记录的原修订，包含当时缺失的记录。策略更新后，旧快照计算出的结果返回 `storage_revision_conflict`。写入仍只落在 `record`。原 `request`、`state`、请求号及主体继续由宿主提供。插件按原文检查业务授权，宿主只返回插件投影。Store、路径、SQL、票据和修订均留在 actor。

读取主记录后，插件可返回 `{dataVersion:1, records:[...], context:"..."}` 申请同一插件命名空间内 1–8 个不重复记录。上下文最多 2048 字节。宿主按序读取能装入 64 KiB 执行输入预算的连续前缀，通过 `projection.context` 和 `projection.values` 交给同一插件。最终回执仅允许只读投影。交付前再次检查主体、授权、存储代次、主记录、守卫及所有已交付记录的修订；调用方可按实际返回的末项翻页。

第二阶段只接受 `{"dataVersion":1,"value":null,"response":"..."}` 或同形的非 null `value`。null 表示保持记录，字符串表示以原宿主读取的修订为期待值更新同一记录（缺失时 create-only），最多 32 KiB UTF-8。每个投影 `response` 至多 2,048 UTF-8 字节。计算输入和输出各有 64 KiB 限额，按 JSON 编码后的字节计算。宿主生成输入时在达到预算前停止编码。重复／额外字段和超限值拒绝。任何存储变更前先校验完整输出。读投影回执使用 `status:"read", operation:"transform"`，`revision` 为所读修订或 null，`value` 为投影字符串。写成功回执使用 `status:"committed", operation:"transform"`，带新修订及投影字符串。原有拒绝和提交未知语义适用。

读取与第二次计算之间不持有 Store 事务。actor 在原顺序槽内使用原期限和取消信号完成第二次纯计算。最终复核原 AppHandle、原 StorageRead、应用修订、存储附着代次、记录修订及当前请求。非 null 写候选还需原 StorageWrite 和提交时复核，明确取消已失效候选。两个阶段均无快照广播、状态写入或隐式重试。宿主始终使用原来选中的记录和修订，插件输出无法指定新目标或扩大记录权限。

### 固定修订的分段读取

本增量为 **Reviewed（上述受限范围）**。它沿原`data`封套读取最多65,536B的任意二进制记录，普通小文本`read`语义保持；上传另按下节独立封套处理，不交付无界流或网络压缩。客户端只提交短范围元数据；应用仍决定记录，`storage-js`将受信source作为唯一记录ID，不能借范围参数访问其他主体或内部事件地址。

```json
{"dataVersion":1,"operation":"read_range","record":"subject:alice","expected":null,"offset":0,"length":8192}
```

动作恰有六个字段。`offset`为0–65,536整数，`length`为1–8,192整数；`expected`必填null或前述规范正i64修订字符串，offset大于0时必须提供修订。首片offset=0／expected=null选择当前记录；后续片必须使用首片修订，调用方也可从首片即指定期待。修订改变、带期待的记录缺失返回`storage_revision_conflict`；offset超过当前完整长度返回`storage_invalid_input`，恰好位于末尾返回空片。缺失只在offset=0／expected=null时返回下述null结果。每段读取原记录的`min(length,totalBytes-offset)`个字节。

```json
{"version":1,"kind":"data_result","id":1,"status":"range","operation":"read_range","revision":"1","totalBytes":4,"offset":0,"value":"AAECAw=="}
{"version":1,"kind":"data_result","id":2,"status":"range","operation":"read_range","revision":null,"totalBytes":null,"offset":0,"value":null}
```

成功回执恰有九个字段，实际片长须与所请求范围匹配。`value`是RFC4648标准字母表、带必要`=`填充的规范base64，不是加密或压缩；拒绝空白、非规范填充／非零padding bits。解码后每片至多8,192B、base64至多10,924个ASCII字节；totalBytes为0–65,536整数，offset不能超过totalBytes，片长不能超过剩余字节。缺失时revision／totalBytes／value同时null且offset=0；已有空记录为正修订、totalBytes=0、offset=0、value=""。回执仍受原24KiB整条JSON上限约束。

受信Rust入口为`ReadRange::new(expected_revision,offset,length)`及`Store::begin_read_range(host,id,range)`。同一次SQL SELECT取得修订和一个有界完整编码BLOB：CASE先短路检查`typeof(value)='blob'`及真实长度10–65,546字节，失败产生NULL，沿原`storage_record_failed`退役Store；通过后只取得一次完整value。在当前row回调内借用该BLOB，以前10字节和真实长度校验编码头；RAW由Rust只复制当前请求slice至原Zeroizing结果，LZ4沿原单次有界解压后取片，最多64KiB原始正文。每次拉取都重新执行该过程，不保留明文缓存。`PendingReadRange`组合原`PendingRead`，最终复用其票据、位置和记录修订检查；错误候选的字节沿原Zeroizing释放。原SQLCipher页认证／解密工作仍计入成本，不把一次BLOB物化解释为一次物理磁盘读取或页解密，也不声称数据库只读取片段长度。没有跨消息持有的游标、快照缓存或SQL事务，也没有第二个Store；每段独立重新经过AppHandle、StorageRead及原请求寿命检查。

上传、下载的传输回调抛错时，SDK 在本地错误的 `cause` 中保留原异常。回执和诊断只传递稳定错误码。

SDK的`storage.download`以同一主体／连接绑定的exchange顺序请求最多八片，只在收到当前请求的完整匹配回执后拉取下一片。exchange自行分配并在发送前保留期待id，再返回该id与原文；不能从回执学习期待，也不能在下载期间热换连接／主体。断开、身份失效或重连必须拒绝当前exchange，由调用方显式重新开始。SDK不持连接、主体权限或请求号权威，无法验证一个谎报绑定的transport。

SDK逐片严格核对id、revision、totalBytes、连续offset和完整预期片长；只有整个有界结果校验完成才交付Uint8Array。拒绝、截断、错序／重复、修订改变、取消和总期限到达都废弃并清零已分配的可变字节缓冲，不交付部分数据，不自动重试。JS临时字符串由运行时回收，不能承诺确定擦除。下载的本地总期限默认10秒、允许1–30,000ms整数；不合作的exchange也不能延长SDK等待，迟到回执不继续组装。每片仍有独立的服务端一秒原请求期限，不把本地总期限描述为服务器父任务或跨段原子授权；撤权无法收回此前已交付给客户端的片段。

队列容量、消息／字节速率、出站预算及worker执行限制不扩大。一次64KiB读取需要八次原应用执行和独立授权，慢端通过逐片pull形成背压；测量需包含这些真实开销。持久编码按上文产品记录规则还原；totalBytes、offset及片长始终描述原始正文，客户端不解析数据库codec。

### 有界暂存与一次提交的分段上传

本增量为 **Reviewed（上述受限范围）**，沿原认证WSS、actor、Host和SQLCipher Store接通最多65,536B的记录写入。它与普通`data`的小文本写入分别解析，不扩大512B公开动作预算，也不把二进制正文交给JS处理器。仍仅适用于精确准入的第一方应用；SDK不取得数据库、记录选择或授权权威。

```json
{"version":1,"kind":"upload","operation":"begin","id":1,"revision":1,"inputRevision":1,"action":"record","value":"{\"operation\":\"write_upload\",\"expected\":null,\"totalBytes\":65536}"}
{"version":1,"kind":"upload","operation":"append","id":2,"uploadId":1,"offset":0,"value":"AAECAw=="}
{"version":1,"kind":"upload","operation":"cancel","id":3,"uploadId":1}
```

begin恰有八字段，append恰有七字段，cancel恰有五字段，拒绝缺失／未知／重复字段；整条UTF-8 JSON仍最多16,384B。示例append展示base64形状；实际片长必须匹配下述剩余长度规则。`id`及`uploadId`为正JS安全整数，所有公开请求共享原主体请求号上界；`uploadId`固定为begin的请求号，仅关联当前连接的候选，不是授权凭据、跨连接恢复令牌或持久去重键。begin的修订、action、value沿普通公开输入的严格规则验证。

begin在原AppHandle票据下运行准入处理器，传递同一`DataInput`短元数据；只有以下恰五字段的结果可以创建候选：

```json
{"dataVersion":1,"operation":"write_upload","record":"subject:alice","expected":null,"totalBytes":65536}
```

record及expected沿普通StorageAction规则，totalBytes为0–65,536整数。客户端只给领域输入，记录、CAS期待及长度最终由处理器选择；`storage-js`始终从受信request.source选择记录。Engine取得原StorageWrite票据后才分配候选；同一主体同时至多一个候选，第二个begin不得静默覆盖第一个。

Engine 只为活跃上传分配候选，按主体索引，绑定连接代次、上传 ID、原 AppHandle／StorageWrite 票据、输入声明修订、短元数据和绝对父期限。追加、取消及其重复请求只可取走匹配的候选。旧连接或旧上传的迟到请求不得清除当前上传。每份正文由独立的 Zeroizing 缓冲一次分配，受记录格式和部署策略约束，无需提前建立 SQL 事务、第二连接、文件暂存、worker 或线程。父期限沿用 begin 入队前取得的一秒请求期限，后续分片、计算与排队都不能刷新。每条消息仍受自身请求期限、会话期限、关闭和停机控制。

append的offset为当前已收字节数，value为RFC4648标准字母表及必要填充的规范base64；拒绝空白、非零padding bits及错误填充。解码后片长必须恰为`min(4096,totalBytes-offset)`；空记录使用begin后的唯一空append。64KiB需要一次begin加16次append，继续遵守原消息／字节速率及队列上限。错序、重复片、长度不符、非法编码或其他候选验证失败销毁该候选，不改变已有记录／用量。每片复核原票据与输入声明，撤权后重新批准不能复活旧上传。

上传开始与末片共用[数据选择计算槽](events.md#数据选择的有界调度)。actor 继续独占候选、票据与请求顺序。最后一片以原短元数据、受信source和当前应用state再运行一次处理器，要求record／expected／totalBytes与begin完全一致；正文仍不进入worker。完整正文随后只创建一次原`PendingWrite` CAS事务。在COMMIT准入前检查原AppHandle最终授权、父控制及本次请求控制，失败显式cancel并保留清理错误；原Store承担最终写授权、位置和COMMIT终态。中间片不写数据库、不产生持久回执；只有完整COMMIT才能确认committed。准入后的成功或提交未知不能被迟到取消或回执写失败改写。

回执只交请求连接，基础字段恰为六个：`version:1`、`kind:"upload_result"`、`id`、`uploadId`、`status`、`code`。成功请求号均为正安全整数；失败回执缺少对应关联时可用0，绑定消费者仍必须匹配发送前独立保留的期待。各状态只允许下表附加字段，修订仍是规范正i64字符串：

| status | 附加字段 | 含义 |
| --- | --- | --- |
| staged | nextOffset、totalBytes两个整数 | code为upload_staged；只确认候选及已收字节，不确认持久化 |
| committed | recordRevision字符串 | code为storage_committed；确认本次完整记录事务 |
| cancelled | 无 | code为upload_cancelled；确认仍存在的未提交候选已销毁 |
| rejected | 无 | 明确静态拒绝；候选不存在为upload_missing，不能伪造取消成功 |
| unknown | 无 | 仅storage_commit_unknown或storage_commit_unknown_rollback_failed；须显式对账 |

连接替换、断连／close、会话到期及停机沿原 actor 清理候选。原循环也清理父期限、票据或输入声明失效的暂存。父期限到达后，若空闲清理已执行，追加收到 `upload_missing`。若追加先取得过期候选，则返回 `request_expired` 并销毁候选。两种调度顺序均不会写入记录，后续对同一候选的追加返回 `upload_missing`。Store 锁定、冷解锁、关闭或交接尝试先销毁候选，失败后也禁止恢复旧正文。

SDK的`storage.upload`顺序发送begin与append，每次先核对完整回执的kind／期待id／uploadId／长度和状态再发送下一片：begin须为nextOffset=0且totalBytes等于输入长度的staged，中间片须确认精确累计长度，末片须为committed。成功返回`{uploadId,recordRevision}`，未知提交以`RecordUploadError.code=record_upload_unknown`及静态detailCode保留原因。默认本地总期限一秒；选项只能收紧为1–1000ms，不能延长服务器父期限。exchange在发送前保留原请求号，并绑定同一主体／连接；begin短元数据由transport结合totalBytes构造。helper不自动重试或cancel，不交付部分成功；最后一片发出后缺失、无效、超时或取消回执，均不能认定未提交。调用方须显式按记录内容／版本读取对账，再以新用户操作和CAS决定后续行为；不重放末片，也不把已提交后的upload_missing当作未执行证明。SDK暂存及JS字符串的擦除能力与Rust、TLS内部各自有边界，不承诺抹除所有运行时副本。

## 持久事件发布与查询

本节是SDK／认证WSS持久事件发布、去重及查询的唯一协议定义，新增范围为 **Reviewed（上述受限范围）**。它把已准入第一方处理器产生的一个有界事件追加到独立逻辑日志；日志复用原SQLCipher数据库、连接、加密事务和配额。它不执行普通`apply`、保存或恢复应用state／view、不加入扩展队列、不持久投递、不发布快照，也不交付正式业务插件。普通input的`memory_accepted`和data的记录事务回执继续遵守各自语义，不能替代本节确认。

客户端在原认证WSS上发送以下两种严格封套。publish恰有九个字段，lookup恰有五个字段；拒绝缺失、未知或重复字段，整条UTF-8 JSON至多16,384字节：

```json
{"version":1,"kind":"event","id":1,"operation":"publish","key":"0123456789abcdef0123456789abcdef","revision":1,"inputRevision":1,"action":"publish","value":"example"}
{"version":1,"kind":"event","id":2,"operation":"lookup","key":"0123456789abcdef0123456789abcdef"}
```

`id`为正JS安全整数；publish的`revision`、`inputRevision`、`action`、`value`沿[公开数据调用](#插件选择的公开数据调用)的整数、当前视图、声明动作、合法Unicode、控制字符和最多512个UTF-8字节规则。`key`为非零16B、精确32位小写十六进制公开操作标识；它不是授权凭据。受信调用方须独立生成并可靠保留本次key及原action／value，不能从服务端回执学习新的操作身份，不能在结果未知时改key重新发布同一操作。SDK不替调用方保管key或自动重发。

去重作用域为**精确包摘要＋认证主体＋当前数据库**。Rust从已准入包取得包摘要，从原会话取得主体，不接受客户端另传身份。请求摘要为SHA-256，先输入独立域`Ekdys publication request`＋NUL＋`0x01`，再依次输入action和value各自的UTF-8字节长度（u64大端）及原字节；不做文本清洗。它排除连接请求号、revision和inputRevision，因此新连接可用新的请求号及当前修订显式核对同一持久key；摘要不采纳处理器输出作为请求身份。input／data／event／upload仍共用原Engine每主体的进程内请求号上界，合法新号照常消耗；持久key独立于floor，不能把floor称为跨重启去重账本。

publish先以当前`AppHandle`及`StorageRead`开始／最终授权读取原日志。已有同key且原action／value摘要相同的记录，直接返回原提交确认并置`duplicate:true`，不重新执行处理器，不要求旧view token仍有效，也不修改原事件；同key异输入返回静态`publication_conflict`。读取已有项仍须当前授权及[请求控制](events.md#公开请求寿命与取消)复核，成功历史不授予永久读取权。只有明确缺失的key才继续按当前view／inputRevision及声明检查发布前提；lookup不携带旧视图token，但始终需要当前`AppHandle`和`StorageRead`开始／最终授权及请求检查通过。

缺失key通过上述声明及请求检查后，原Store在创建计算任务前复用其写入可用性检查，核对当前Host、Store状态和`StorageWrite`授权，再观察原用量中的记录数是否已达到原上限。缺权或记录数满立即拒绝，不序列化发布输入或启动worker；已有key的查询、重复确认及冲突判断不要求写权限或空闲名额。此观察不分配事务、不执行额外SQL、不预留容量或权限，也不证明位置、磁盘或数据库健康；逻辑字节数须等待处理器输出确定，仍在原最终事务中核对。先前在途任务可能占用最后一个名额，观察通过后撤权、锁定或状态改变也仍由原开始／最终检查拒绝，计算与提交的FIFO规则保持。

首次发布把以下完整发布输入交给同一个已准入处理器，不传应用state、连接请求号或公开修订，不提供任意记录路由：

```json
{"publishVersion":1,"request":{"source":"subject:alice","key":"0123456789abcdef0123456789abcdef","action":"publish","value":"example"}}
```

`source`仍是Rust提供的受信稳定主体ID。处理器仅返回恰有三个字段的事件声明，拒绝缺失、未知或重复字段，完整输出最多16,384个UTF-8字节：

```json
{"publishVersion":1,"topic":"message","payload":{"text":"example"}}
```

`topic`满足`[a-z][a-z0-9-]{0,31}`；`payload`为合法JSON值，由Rust以实际紧凑JSON编码核对最多2,048个UTF-8字节。SDK的`events.parsePublished`是按JavaScript序列化长度作本地预检，不能代替宿主对最终输出的独立校验；跨语言的有限数值格式不保证逐字相同。首次执行只允许计算这个声明，不提交状态或产生扩展副作用；宿主严格校验后将原身份、原输入摘要和完整事件一起写入只追加日志。原`AppHandle`及`StorageWrite`开始／最终授权、位置规则、配额和COMMIT前请求复核均保留，关闭／到期／停机／请求期限沿共用定义判断。准入失败由原owner显式cancel／ROLLBACK，回滚／清理错误保持可见，成功COMMIT才返回首次`committed`。原最终准入通过后的内核提交不可追溯取消，成功或提交未知不因随后停止而改写为拒绝，也不用回执写入失败伪造事务回滚。

持久内部地址为`!`加64位小写SHA-256：先输入独立域`Ekdys persistent event key`＋NUL＋`0x01`，再依次输入原32B包摘要、主体UTF-8字节及原16B key，各字段前加u64大端字节长度。它不属于公开record ID语法，普通读写及插件StorageAction不能访问。`EventKey`与专用Store入口是生成／读写该地址的唯一通路，写入固定create-only，不提供覆盖、更新或删除；原SQLCipher页认证之外，读取正文还须再次验证包／主体／key及请求摘要绑定，不能只凭地址命中交付。完整事件封装最多4,096字节，包含规范格式、包摘要、主体、key、请求摘要、topic及payload；字段损坏或绑定矛盾明确拒绝，不能当作missing重新初始化。

每个事件占用原库一条记录及其完整封装正文的逻辑字节，所有计数在同一原事务提交；容量满明确拒绝新发布，不清理旧key或截断去重历史来腾空间。copy、backup和handoff包含全部内部事件行、正文、原修订及用量；普通记录和事件日志不能各自虚报一份独立的可用配额。这不是新增文件日志、第二连接、连接池、后台投递owner或无界去重缓存。

`event_result`只发送给请求连接，完整UTF-8 JSON最多24,576字节。基础字段为`version:1`、`kind:"event_result"`、正安全整数`id`、原非零key及`status`；各状态只允许表内字段，不接受混用或额外字段：

found回执中的payload由服务器按已核对的紧凑格式输出；SDK在完成原严格JSON、重复字段、Unicode、安全数值及深度校验后，直接核对根payload字段原始值片段的UTF-8字节数不超过2,048，不重新stringify计量。片段不含冒号前后及值结束后的外层空白，但包含值内部全部字节和转义。这样既保留上限，也避免Rust输出`1e-6`后被JavaScript展开为`0.000001`而错误拒绝合法回执；定位片段不承担第二套JSON语法解析。

| status | 完整字段数及附加字段 | 确认含义 |
| --- | --- | --- |
| `committed` | 6；`duplicate:boolean` | false确认本次首次日志COMMIT，true确认同key同输入已提交；均不确认投递或应用state／view |
| `found` | 7；`topic:string`、`payload:JsonValue` | 当前授权下查询到原完整事件，topic／payload遵守上述相同限制 |
| `missing` | 5；无附加字段 | 当前认证数据库中未找到该作用域的key，不代表另一数据库或旧快照没有它 |
| `rejected` | 6；`code:string` | 静态拒绝，不附正文、路径、SQL或内部诊断 |
| `unknown` | 6；`code:string` | 仅`storage_commit_unknown`或`storage_commit_unknown_rollback_failed`，不能改写为rejected |

```json
{"version":1,"kind":"event_result","id":1,"key":"0123456789abcdef0123456789abcdef","status":"committed","duplicate":false}
{"version":1,"kind":"event_result","id":2,"key":"0123456789abcdef0123456789abcdef","status":"found","topic":"message","payload":{"text":"example"}}
{"version":1,"kind":"event_result","id":3,"key":"0123456789abcdef0123456789abcdef","status":"missing"}
{"version":1,"kind":"event_result","id":4,"key":"0123456789abcdef0123456789abcdef","status":"rejected","code":"publication_conflict"}
```

失败码仍满足`[a-z][a-z0-9_]{0,63}`；SDK仅在失败回执解析时容许`id:0`表示无可关联请求号，成功id仍须为正安全整数，key始终非零且必须匹配。只有上述两个原存储提交未知码使用unknown。尚未识别合法event分支的畸形封套继续沿原`invalid_input`错误路径；连接已经失效时不能保证产生应用回执。客户端只有完整匹配id及key的合法回执才能确认本次结果。断线、超时或未获完整回执是调用方本地unknown，须显式lookup或以**同key、同action／value**、新请求号确认，不能自动重试、改变key绕过去重或把missing直接等同此前未执行。

当前同数据库的持久key可跨进程重开使用，新Host仍须重新认证、批准并读取完整加密数据。换包摘要、另一主体或另一数据库是不同作用域；复制后两库并行使用、旧快照回退、整套文件与外部期待一起回退，均不能由本日志提供全局exactly-once或单调最新保证。完整数据库备份恢复保留其当时事件，但不恢复之后缺失的历史；独立当前选择与旧副本退役仍按原边界验收。默认构建仍`storage_unsupported`，实际能力仅Unix显式sqlcipher；不自动建库、供钥、广播、重放、投递或发布当前选择；事件新写明确Disabled，读取仍统一校验并还原已认证的持久编码。

## 所有权、并发与性能边界

一个Store固定HostIdentity、plugin、namespace和context，独占一个连接及私有父目录lease；不同数据库若共用该目录也不能并行接管。每库应由调用方配置独立私有目录。候选以`&mut Store`独占借用，至多一个在途读、写或复制；没有队列、后台线程、连接池或自动重试。

开库对实际记录做一次受配额约束的核对；写入只复核固定context、目标记录及增量用量，配额计算为O(1)，目标查询使用主键。复用连接，避免逐笔开库／重新供钥；不为减少固定开销跳过授权、页认证或FULL同步。

每个原生连接仅复用三个固定读取SQL的编译程序：完整记录／事件、范围读取及最终revision复核，容量固定为3。每次执行重新绑定当前地址，结束时reset并清除绑定；不缓存读取结果、授权票据或路径判定，不复用跨连接的程序。准备及执行失败仍走原`storage_record_failed`与owner退役路径。lock／close在原连接关闭时finalize这些程序，失败仍按原连接／lease保留规则处理；冷解锁及新owner重新建立自己的程序。SQLCipher内存保护、每次开始／最终位置与授权、revision及有界解码检查保持。

每次新写在IMMEDIATE之前用原连接观察WAL，达到256帧触发线后读取并复核私有WAL规则及物理大小：不超过2MiB时执行RESTART以复用已分配空间，超过时执行TRUNCATE回收。普通写入在此前的位置准入中已检查现存sidecar的私有规则，低帧WAL同样受检，不固定其活动inode。RESTART只接受busy为0、非负总帧数与已回填帧数相等；TRUNCATE只接受`(0,0,0)`。维护完成后复核原写票据，正常维护不创建后台owner；忙返回`storage_checkpoint_busy`，维护异常退役并返回`storage_checkpoint_failed`，位置或权限拒绝也退役且保留原错误。FULL同步、页加密、内存保护和授权检查保持。触发线及复用阈值允许单笔有界事务或完整复制越线，也不约束绕锁的外部写者，不是物理磁盘硬配额；超阈值空间在下一次达到维护条件的新写或正常连接收尾时处理。250ms busy等待不是全部文件I/O的硬期限。

普通读写在开始授权通过后、任何读取SQL或WAL维护之前，复用Location核对保留目录的私有规则、当前父目录身份、主库inode及私有regular／单硬链接、现存sidecar。读取完成在原票据初验后再次核对位置，再重查revision并最终授权；缺失结果None同样执行。写提交按错Host／原票据初验→位置复核→最终消费票据→COMMIT顺序，不能因已持原生连接而跳过当前文件准入。位置拒绝立即Retired，保留Connection和目录lease供显式close；写候选由原owner单次ROLLBACK，失败明确storage_rollback_failed且不隐式重试，Usage不更新。Host授权错误先于位置诊断，cancel／close不增加位置前置条件，避免受损路径阻止清理。

上述固定元数据I/O计入实际操作成本，不扫描表／正文或增加常驻FD。它只观察边界时刻，不提供SQLite VFS原子路径绑定或任意同UID竞态隔离；之后修复路径也不复活Retired，须显式close／drop后以新owner认证打开并重新批准。

创建Host掌握授权权威；库只能消费Host票据。撤权、停用、同ID重装或另一Host不能交付／提交旧候选。最终验票是同步COMMIT的准入点，COMMIT返回是持久结果点；不能追溯取消在准入后阻塞完成的内核提交。已合法交付的明文也不能追溯收回。

## 复制与对账的协作取消

`begin_copy`与`begin_handoff`强制接收受信调用方借出的`&dyn Fn() -> bool`停止观察器，Pending保留同一借用直到commit／cancel消费，不能在提交时换成新的宽松观察器。存储不拥有取消信号、不依赖executor，也不把停止条件当作Host许可。原开始授权通过后，在目标创建／打开前检查；已接管目标后的事务准备、逐条源读取／目标读取或插入、扫描结束和最终准入继续检查，空库也不能跳过结束检查。观察到停止返回`storage_cancelled`，健康源不因此退役。

管理调用方在入队前建立独立请求取消信号和原三秒绝对期限，排队与执行共用这一期限，等回执只用剩余时间；超时或通道断开时标记本次请求取消。actor把本次取消、原shutdown及绝对期限合为借用观察器，Engine只向原Store传递，不复制授权表或创建后台线程。请求寿命由[统一管理封套](events.md#管理请求寿命与失效准入)维护，全部actor控制动作在失效准入前均不得产生副作用；复制／备份／交接沿同一封套继续观察，准入前拒绝使用control_cancelled／control_deadline，准入后Store观察停止使用storage_cancelled。缓冲中的quit命令仍须由原控制owner读取，不能把尚未读取的字节当作已经发布的停机信号。

取消仍须由原owner结束源／目标快照、显式单次回滚和关闭，实际清理错误保留原优先级；清理过程不因取消再次中断。copy最终停止检查及Host双票据finish通过后，COMMIT／目录同步／显式关闭保持原顺序，准入后到达的取消不能改写成功、unknown或已提交关闭失败。handoff在目标同步并关闭后、最终Host复核和源终态关闭前最后检查；源进入Retired／close后不追溯取消。单次SQLite、文件I/O、COMMIT和close不可抢占，因此这是协作停止，不是三秒硬期限或取消确认后的全局无副作用承诺；回执超时仍须停机并显式对账，不自动重发。

停止观察器属于受信调用方，仍可能异常展开。copy持有源快照期间，实际源owner先保持Retired，只有显式回滚完成后才恢复已确认的健康状态；观察器panic时，即使rusqlite析构回滚成功，也不能静默恢复Ready。调用方若捕获展开，须显式close并销毁原owner，再按当前Host授权核对并打开；新Host仍须重新批准，析构回滚失败不能复用原连接或重试已尝试的回滚。进程直接终止不执行这些析构，其恢复证据另验。

## 加密与文件边界

SQLCipher的原始DEK供给语句在一次预分配的Zeroizing字符串中构造完整固定PRAGMA，再直接执行；不经过会额外构造普通SQL字符串的pragma便捷封装，执行成功立即释放该自有语句。仍使用原始`x'64hex'`密钥语义，静态错误不输出SQL或DEK；SQLite原生prepare／statement及部分第三方错误路径可能仍保留内部副本，此处不承诺全部清零。该适配属于存储引擎层，不向Host或插件提供SQL／裸钥入口。

仅显式`sqlcipher` feature启用原生适配；默认构建不链接SQLite。当前原生实现限定Unix；其他目标明确不提供该feature的能力。采用已核查的rusqlite／SQLCipher官方版本，运行时核对维护下限及SQLCipher HMAC-SHA512／PBKDF2-HMAC-SHA512、零明文头、cipher memory security、内存临时存储、禁止扩展加载、DEFENSIVE及不信任schema配置。SQLite原生行物化限制为64KiB＋4KiB，禁止ATTACH；WAL与FULL同步保持。实际测试链接的版本、提供方及编译参数见实现记录。

路径由部署提供，不内置开发机位置。目录及主库／sidecar检查euid、私有权限、常规文件、单硬链接和最终路径NOFOLLOW，目录非阻塞lease贯穿连接关闭。父目录先借用components规整末尾可忽略语法，再以NOFOLLOW打开原目录，之后才规范化绝对路径并比较实际dev／ino；不能先canonicalize消除末级目录链接再检查。此规则统一适用于create／open／copy／handoff，指向另一合法私有目录的末级链接也拒绝。

原目录FD贯穿Location寿命。目录租约由原生适配持有，Location 销毁时显式解锁后关闭 FD。并发启动其他进程时，短暂共享同一打开文件描述的副本不会延长旧租约。每次位置复核仍真实打开当前规范父目录，检查其私有权限与dev／ino，再以该次临时目录FD通过openat打开主库及三个sidecar的最终文件名；文件仍要求读访问、NOFOLLOW、NONBLOCK、CLOEXEC及原元数据检查，主库另核原dev／ino，缺失sidecar允许。三个sidecar最终名在Location建立时生成并持有，复核不重复拼接完整路径。临时目录FD保留到本次子文件复核结束后关闭，不新增常驻FD；检查子文件时比逐次绝对路径打开多暂持一个目录FD。可信祖先链接仍按原边界处理。本库经文件名交SQLite打开，**不等于FD-only沙箱**；同UID主动绕锁、管理员、不可信祖先目录及ACL不在该保护范围。部署方必须保有这些信任前提。

主库、索引／元数据、WAL／回滚日志在SQLCipher保护内；SHM保存协调元数据，临时内容留内存。Rust自有root／DEK／读取候选缓冲用Zeroizing，静态错误不打印SQL、钥或正文；不能据此承诺清除密码库、OS和已合法交付的全部副本。Host锁定拒绝后续调用和旧候选，但Host不拥有SQLCipher连接。受信组合控制方应先整体锁Host，使旧grant失效，再完成／取消候选并调用Store.lock；库锁失败仍保持Host锁，不补偿放开。Store.lock成功释放原生持钥连接和页缓存；保留的Context／Usage／lease不是正文或钥。原Engine的组合锁接线见下节，不代替外部保管或产品供钥协议。

DataKey与调用Context不符时，在文件操作前返回`storage_key_context_failed`；尚未解封的密钥封套若使用错误Context则认证失败，不产生DataKey。同Context但属于另一个DEK的合法DataKey仍会在SQLCipher认证时拒绝。打开／关闭待恢复的既有WAL数据库仍可能创建SHM或执行SQLite恢复，不能将认证拒绝或已关闭库的字节不变旅程外推成所有物理文件始终不变。整体数据库快照回退在没有独立新鲜度来源时不可检测。

## 连接锁与冷恢复

连接状态只有Ready／Locked／Retired：Ready持有效连接；Locked不持连接，保留原Host身份、外部context、锁前Usage与目录lease；Retired不得再次解锁。Store不保留root、DEK槽或密钥封套，解锁必须取得新的DataKey。候选独占借用Store，必须先消费／取消／放弃候选，才能调用lock；没有候选注册表、后台线程或另一份连接锁代次。

lock不依赖读写许可、路径正常与否或Host是否已锁，避免撤权或文件故障阻止释放连接。Ready先保守置Retired，原生close成功才Locked；close失败保留返回Connection及lease并报告storage_close_failed。重复Locked.lock幂等成功，Retired.lock／unlock始终storage_unavailable，不能清除COMMIT未知或Drop退役。

unlock先核原Host身份，再要求Locked（Ready明确storage_not_locked）；Host整体锁定时authorization_locked，在文件操作或提取DEK前拒绝。调用方可能已经在库外取得DataKey，传入后仍被消费并释放；不能将此gate解释成阻止此前独立密钥封套解封。该gate用于受信生命周期准备，不是新的StorageRead／Write授权；禁用或无grant时可完成冷准备，后续业务仍由Host拒绝。单独库锁后原Host仍有效的grant可复用；整体Host锁清除的grant必须显式重新批准，解锁不会恢复。

开库与unlock复用同一严格验证路径。SQLite打开前重新检查保留目录FD权限／euid、当前父目录dev／ino与lease身份、主库身份及sidecar；打开后的检查仍保留。不增加常驻FD；普通读写按上述准入点执行固定元数据复核。锁期间原lease持续持有，没有合法协作写者；冷解锁要求认证得到的累计revision／条数／字节与锁前Usage一致，不能静默采纳其他版本。该内存核对不能检测所有同修订内容替换或全局数据库回滚，不称独立防回滚。

错钥／认证／context／路径／用量拒绝且候选连接确认关闭时，原Store仍Locked，可显式修正后重新供钥；候选清理失败则保留返回连接于Retired，禁止继续unlock。构造create／open失败时没有已发布Store返回，错误仍明确，未关闭连接由析构作终态兜底；不能称构造错误保留了可继续调用的owner。

正常lock可能checkpoint及清除WAL／SHM，不承诺全部物理字节／mtime不变。释放连接、自有Zeroizing及SQLCipher memory security均不证明第三方／OS／已合法交付的全部副本清零；调用方仍负责它持有的Record和输入缓冲。

## 完整加密副本

`begin_copy`独占借用原Store，先取得原Host的StorageRead和StorageWrite票据，消费目标DataKey并核对完整原Context，再进行文件操作。源目录和目标目录按实际dev/ino区分，拒绝同目录及其别名；目标已有主库或孤立sidecar均拒绝，不能覆盖或接管。外部owner须在创建前保留目标封套、独立期待及根。应使用重新generate的新随机DEK；不透明DataKey不提供比较钥值的接口，本API不证明两次输入的DEK一定不同。

目标使用临时第二连接，schema、Context、原全局revision／条数／字节及全部记录revision在同一个未提交事务中准备，不先发布合法空库，不用普通逐条写入重置修订。源以短只读事务固定快照，核对schema、Context、实际记录类型／范围及累计用量；读取结束即显式释放源事务。准备后仍借用源直到commit／cancel，阻止原owner同时修改源。SELECT／INSERT各复用一个statement，直接借用当前源Row的至多65,546B编码记录同步绑定目标INSERT；返回后才推进源行，不保留额外Rust正文镜像。SQLite必要的内部绑定复制和cipher_memory_security保持；不整体装入数据库，不ATTACH、不原地rekey、不直接复制活动WAL主文件，不新增后台线程、池或常驻DEK。

预留名称、WAL准备、逐条处理及最终提交均复核原票据；最终两票据都消费后才COMMIT和目录同步。取消、撤权、错Host及目标写入失败均尝试目标ROLLBACK和close；显式清理失败可见，不退役健康源。源读取／结构／用量或源读事务收尾失败则退役源，必须保留 `storage_source_rollback_failed` 错误。Drop只对目标兜底，无法报告清理成功；应显式commit或cancel。任何创建后的失败都可能保留私有不完整文件，不能自动删除或重试覆盖。

COMMIT错误保留storage_commit_unknown及可能的rollback／close复合错误；目录同步未知保留storage_initialization_unknown。成功副本仅表示这一快照在目标完整提交，源库及旧封套仍有效。缺失响应或未知结果后须用原目标封套及独立期待显式open，对照Context、记录／revision／用量；不得把重复create失败视作首次成功证明。当前没有自动切换外部current引用、旧库退役、备份保留删除或全局防回滚；完整轮换必须另行确认这些步骤，恢复新Host仍须重新批准。

## 进程退出与结果对账

业务确认和COMMIT返回分别记录。准备写事务后、COMMIT前进程退出，重新认证打开后应只观察已提交的旧正文／修订；COMMIT已成功但业务确认尚未交付时退出，新owner必须按实际记录／修订对账，旧CAS前提拒绝，不能自动重发。新Host从文件不继承grant或旧票据，正常读写仍须重新批准。

完整复制尚未COMMIT时退出可能留下空或不完整目标；普通open须拒绝缺失schema，create不能覆盖遗留文件。控制方保留该目标，须显式选择新的独立目标及已保管封套才能继续。复制已COMMIT但回执前退出时，显式认证两库并核对完整记录／修订／用量，源仍有效；不能由目标存在推断current已发布、源已退役或副本已被选中。

本机SIGKILL测试只覆盖真实API准备／成功COMMIT两侧的精确屏障，并在精确确认终止和回收后由新owner恢复；它不等同任意提交中途、文件I/O错误、机器断电、介质丢失、完整备份或外部current发布资格。这些既有存储测试不验证新增持久发布回执，也不能单独取得可靠业务消息确认或投递语义。

## 维护交接与副本对账

`begin_handoff`用于已有完整副本的恢复对账和维护交接，不能用作只读状态查询。源Ready且原Host同时允许StorageRead／StorageWrite后，先消费目标DataKey核对原完整Context，再打开实际目录独立的既有目标；不存在、孤立文件、错钥／Context和同源目录明确拒绝，不初始化、不补表、不自动重做copy。

源和目标各持短只读事务固定快照，分别核对精确schema、Context和Usage。源实际Usage必须等于原内存期待，目标必须完全相同；两个有序SELECT同步逐条比较record ID、revision、BLOB类型／长度和完整正文，并核对累计记录数／字节。双方可以拥有相同revision和Usage却正文分叉，不能仅比较聚合值或引用hash。逐条复核双票据，结束时显式清理两读事务；候选继续独占借用源并持目标lease，直到commit／cancel，不能保存一个脱离源借用的“已验证”布尔值。

比较复用两份statement，直接借用各自当前行的有界内容，不整体加载或另外复制全库。SQLCipher仍持两连接及页缓存；逻辑有界和借用不代表RSS、I/O或低配资格。目标认证／内容分叉／权限拒绝不退役健康源；源结构、读取或源快照清理故障退役源。两边事务清理都尝试，复合错误可见；显式cancel及Drop仅清临时目标，Drop不宣称清理已确认。

commit先核目标身份并同步其目录，显式关闭目标连接；随后重新核对源身份、最终消费原Host双票据，再把源标为Retired并显式关闭原生连接。源close失败保留Connection和lease供原owner收尾，不可通过lock／unlock复活。成功也保留源lease到原Store销毁／原Engine成功close后移除附件，源读写、冷解锁和再次交接都拒绝。API只返回`()`，不把目标交给当前进程接受新写入。

受信控制器须在操作前可靠保管目标引用／独立hash／封套及根，成功后显式quit停服（服务不会自动退出，原内存事件通路可继续），并明确将目标引用及独立期待交给新进程；新Host仍须新批准。这样在外部current发布前，两库不会因本次交接自动同时接受新写而分叉。新current的可靠保管／发布不是该API的副作用。交接响应或输出丢失时可能已终态关闭源，必须停机后显式打开两库重新对账；不能自动回旧源、继续供旧钥或重发创建。

本进程Retired不写持久退役标志、不删除旧库／封套、不撤销旧root；释放lease后，外部旧引用和旧钥仍可能打开旧库。全局旧副本退役、备份保留／删除、失去源钥后的恢复授权和独立最新权威仍须另行闭合，不能借本次成功宣称完成。

## 原Engine的受信Rust接线

服务端宿主只有显式启用`sqlcipher`且目标为Unix时才组装存储；默认features为空，不链接数据库。Engine继续独占原Host，并至多拥有一个长期附着源Store；没有第二Host、授权镜像、连接池或后台存储线程。通用core不依赖存储，JS与HTTP不能指定路径、Context或DataKey。

应用包必须声明`AppHandle`，作用域为`self`；显式存储构建才允许额外声明`StorageRead`／`StorageWrite`，二者都必须为optional及`self`。其他应用能力、错误作用域、required存储能力或未启用feature却声明存储能力均拒绝`invalid_application_package`。扩展原三项能力及其`app:<id>/main`范围不变。签名部署上限和逐项明确同意仍在原Host生效，不能因声明optional、创建Engine或提供DataKey而跳过。

| 受信Rust入口 | 所有权及行为 |
| --- | --- |
| `Engine::create_storage(path,key:DataKey,context)` | 只显式创建，要求Context.plugin为当前应用；由原Host授权创建，成功后Store归该Engine独占。调用前须由外部owner可靠保留封套及独立期待。 |
| `Engine::open_storage(path,key:DataKey,context)` | 只打开已存在库，沿同一原Host及Store完整认证路径；不授予存储权限或启用应用。 |
| `Engine::read_storage(id)` | 原Store开始及最终授权后交付Record；原Engine的独占借用不允许同时管理撤权和读候选。 |
| `Engine::write_storage(id,expected,value)` | 原Store的CAS／逻辑配额事务及COMMIT前最终验票；返回存储记录revision，不修改公共事件revision、view或内存ACK。 |
| `Engine::unlock_storage(key:DataKey)` | 只冷准备原附着Store，不替代Host解锁、应用启用或逐项重新批准。 |
| `Engine::copy_storage(path,key:DataKey,cancelled)` | 原Host读写两项授权，向独立新目标准备并提交完整副本，再显式关闭该目标；源仍是唯一长期附件。成功提交后关闭失败为storage_copy_committed_close_failed，不能当作复制未提交。 |
| `Engine::handoff_storage(path,key:DataKey,cancelled)` | 完整对账已有目标，确认目标关闭后终态停用本进程源附件；不切换References、不附着可写目标，之后应停服并以目标引用重新启动。 |
| `Engine::close_storage()` | 借用附着Store显式close，成功后才移除并销毁附件、释放lease；失败保留Retired附件及Connection／lease，原Engine可再次明确请求close，不能恢复业务或把失败称为关闭已确认。 |

无附着库的读／写／解锁／显式关闭返回`storage_unavailable`；已附着时再次create／open返回`storage_attached`，Context.plugin不是原应用时返回`storage_wrong_application`。完全未声明任一存储能力的应用返回permission_undeclared；上述组装检查先于Store文件操作，传入DataKey被消费释放；不自动换库、接管扩展的namespace或在open缺失时建库。数据库路径及独立Context仍由受信调用方提供，不内置部署位置。

原`lock authorization`先锁原Host、使旧grant失效，再取消扩展／清除应用state与view，最后同步调用附着Store.lock。关闭成功才确认整体动作成功；失败明确返回并保持Host已锁，禁止补偿解锁，重试也不能恢复已退役的 Store。Store的目录lease继续保留。`unlock authorization`只解Host锁，既不解封供钥，也不调用Store.unlock、启用应用或恢复许可；受信调用方须另供新DataKey，并按原流程重新申请及启动。正常actor收尾先尝试扩展清理，再无条件尝试关闭附着Store；两项失败均被执行，返回值以扩展错误优先、再存储错误，异常析构仍只是终态兜底。

受信管理支持精确`approve storage read|write`及`revoke storage read|write`。`approve app`只请求并授予`AppHandle`，不会批量提示或授予存储能力；存储两方向也不能相互授予。易失模式每次批准请求原已准入manifest中的所选一项新明确同意；持久模式使用原精确包摘要＋capability的PermissionKey，应用保存多项精确映射，不把非AppHandle能力默认路由到扩展。Deny先由原actor撤权再持久提交，Allow先保留／确认候选并持久提交再交原actor授予；保存Allow不恢复grant。完整管理协议见[服务端会话契约](event-sessions.md#加密持久整体授权锁)。

启动Approved只表示参考AppHandle／扩展事件权限的新同意，不自动批准存储；启动提示同样只申请AppHandle。存储始终另行逐项请求，避免可选存储拒绝阻止应用启动。

存储单项批准／撤销保持应用state／view，其他能力的grant不被代替或延期。每次能力决定仍遵守原Host的plugin generation规则；旧应用票据和引用该票据的投递失效后，Engine按[扩展失效回收契约](events.md#扩展依赖失效与资源回收)清理失效队列并取消原在途工作，原owner继续监督到join，最终授权仍拒绝旧结果。普通存储方法不自动持久化内存事件或广播，普通事件通路的`memory_accepted`仍只确认内存提交；显式事件日志另按[持久发布与查询](#持久事件发布与查询)确认。原Engine接线不负责密钥封套文件发布、OS保管、全局最新期待、DEK轮换或恢复授权；运行期供钥由下节控制owner承担。

## 引用封存与显式确认

显式Unix/sqlcipher构建提供StorageReferencePlan::new(database,context,epoch)以及分开的create／confirm。公开Context由受信调用方在数据库外选择，plugin必须满足原ID规范；实际服务仍从准入manifest取得plugin并重新匹配AEAD。路径、ID、namespace、配额及epoch均是公开部署元数据，不接受业务正文或秘密，root只通过精确32B高熵输入临时提供。

create对引用目录与DB目录做实际分离检查，固定reference→database取得两个短非阻塞lease；DB名称已经存在时返回storage_exists，已有引用名称返回storage_reference_exists。只生成新随机DEK及原88B认证密钥封套，以原严格JSON格式保留引用；唯一private_file writer执行4096B上限、私有临时文件同步及不可覆盖安装，成功才返回完整引用hash。此阶段不创建或修改DB，不核对sidecars或替代原Store准入，不是已有库失钥恢复；后续正式create／copy仍由原Host授权并检查完整DB边界。

confirm只取得引用目录lease，严格解析既有文件并逐项匹配原plan，包括database原始路径字符串、storeId、plugin对应的Context、namespace、配额和epoch，再用root完整认证sealedKey。数据库路径仍按该引用父目录解析并验证父目录身份，但不取得DBlease或读取DB；成功同步原FD和引用目录后返回原完整hash，不生成新DEK、不修改字节／inode／mtime。改变公开元数据或错root都拒绝，同钥可认证不代表可以修改数据库路径后重新采用；sealedKey的AEAD本身不绑定database字符串，完整plan匹配不可省略。

CLI精确语法如下，两入口只接收stdin精确32B root＋EOF，完整参数数量及公开字段先于读钥检查，不提示或输出密钥。路径相对引用输出父目录解析并保留原拼写，迁移整套目录后可按同一外部pin重新加载。

```text
--prepare-storage-reference REF DATABASE STORE_ID PLUGIN NAMESPACE MAX_RECORDS MAX_BYTES EPOCH
--confirm-storage-reference REF DATABASE STORE_ID PLUGIN NAMESPACE MAX_RECORDS MAX_BYTES EPOCH
```

成功须完整刷新storage_reference_prepared HASH或storage_reference_confirmed HASH一行并退出0；输出失败为storage_reference_unknown，安装／清理失败按failed／cleanup_failed／unknown／unknown_cleanup_failed明确分类。结果未知后不重发prepare或生成替代封套，显式confirm认证原plan/root；已有名称拒绝不证明首次生成成功。新引用和所得hash须先由外部控制方可靠保管，才送入现有create storage／copy storage。供钥只证明root持有权，不是在线管理员证明或Host许可；之后仍须正常管理员认证及freshyes。

确认所得hash是受限初始化交接结果，最多证明完整给定plan与root下已有认证封套；它不证明同一个预期随机DEK、最新世代、数据库内容或全局防回退。正常StorageReference::load仍强制外部独立hash，不从文件自行学习当前期待，不把确认端点接入自动启动／恢复fallback。外部保管提供方、外部当前选择权威、全局退役及完整恢复政策继续分别验收；本入口不保管root或创建同机最新权威。--help-storage提供独立有界帮助，默认无feature拒绝这些入口。

## 服务运行期的受控供钥

显式Unix/sqlcipher构建的`--serve`可先附加`--storage REFERENCE HASH`，其后可选`--storage-copy TARGET_REFERENCE HASH`，随后才是原可选授权状态／启动凭据前缀及其余参数。默认构建拒绝该前缀`storage_feature_required`，`--check-config`不接受；不自动附库、建库或换库；storage-copy不能脱离storage使用。管理员原proof通过并准入应用后，加载引用，检查应用声明存储能力及目录分离；这些检查失败不监听／不执行worker，也不请求存储root。

`StorageReference::load(path,expected_hash,admitted_plugin_id)`复用唯一私有文件reader，文件最多4096字节、euid／私有／regular／单硬链接／NOFOLLOW，引用目录非阻塞lease由控制owner持有至原线程join。必须先核对外部64位lowerhex整文件SHA-256，再严格解析；不能用文件自身计算值代替外部pin。JSON精确字段为`database`、`storeId`、`namespace`、`maxRecords`、`maxBytes`、`epoch`、`sealedKey`，未知／重复／缺失字段、越限或错误类型均拒绝，无旧格式兼容。storeId是非零16字节lowerhex，sealedKey是88字节lowerhex密文，epoch非零。plugin来自已准入manifest。引用中路径／ID／namespace／配额是公开部署元数据，不能放入业务正文或秘密；root和DEK不在引用中。

数据库路径可显式绝对指定，或相对引用父目录解析，路径最多1024字节并固定为绝对位置，不依赖源码树。引用和DB目录互相分离，并分别与配置、检查点、可选状态及启动凭据按实际dev/ino分离。引用owner另持一个DB目录观察FD但不取DBlease，Store仍唯一持DBlease。每次unseal重新读取私有引用并核对原pin，复核当前DB父目录身份，再使用已认证的完整Context／epoch／密文进行AEAD；内部密文hash来源于被外部整文件pin认证的引用，不能独立证明全局最新。读取后文件被改不热撤销已解封DataKey，但下一次供钥拒绝不匹配。

受保护启动凭据可把源引用pin与源存储根一起保存于同一认证密文快照。选择`--storage-credentials REFERENCE`并使用`--startup-credentials`时，不接收另一份命令行源pin；引用pin来自快照，原包目录与源／目标引用及库目录仍实际分离。缺选择或混用明确拒绝，未启用原生feature明确storage_feature_required。显式update_storage可在认证两引用／同Context后生成只改变存储选择的不可变后继，不打开DB或代替copy／handoff对账；新服务仍须重新批准。封装、选择更新、字段／角色判同和模式规则见[受保护启动契约](event-sessions.md#受保护的启动凭据交接)。

此模式的源create／open／unlock提示为`storage_provider_required`，原输入owner先刷新本次随机挑战，再精确读取192B、Storage用途的签名响应，核对独立提供方公钥签名／本次挑战／用途／部署及原启动选择；字段和错误分类以[提供方契约](event-sessions.md#受保护的启动凭据交接)为准。StorageUnlock仅保存原凭据路径／整文件pin／部署绑定／引用pin，每次重读原608B密文并核对原hash、完整AEAD及规范，再将临时根直接消费为该StorageReference的DataKey；不缓存明文根、不公开导出、不接受裸根回退，也不采用另一份有效凭据改变运行中选择。错钥／凭据被改明确拒绝；恢复原精确快照后可显式发起新操作。目标copy／backup／handoff仍使用各自原32B目标根。两条路径最终都复用原actor与Host开始／最终授权，没有持久grant或JS供钥入口。

手工供根模式下，认证后的stdin接受精确命令`create storage`、`open storage`、`unlock storage`、`copy storage`、`backup storage`或`handoff storage`；源缺引用返回`control_rejected storage_reference_required`，独立目标缺引用返回`control_rejected storage_copy_reference_required`。先验证输入FD是FIFO，再成功写出并flush `storage_root_required`一行，然后由原ControlInput精确读取32字节高熵root。控制器应等待该提示才提交二进制帧；提前抵达的预读字节仍由同一owner消费。root可以含LF／NUL／非UTF8，不作为String／JSON／argv／环境变量或日志。预读缓冲和行暂存均Zeroizing，消费原槽立即清零，root不足32字节EOF明确`invalid_storage_root`；终端／普通文件／socket拒绝`storage_root_requires_pipe`。任一后台owner退出优先于已预读数据；终止监督先清预读缓冲再join，不遗留输入线程。

控制owner消费root认证密钥封套，只将不透明DataKey移动到原有界actor邮箱；`ControlAction::CreateStorage {path,context,key}`、`OpenStorage {path,context,key}`与`UnlockStorage(key)`分别调用原Engine入口，不广播、不授予或启用。ControlAction不再派生Debug／Eq，秘密仍不可克隆／导出。错误root／密钥封套返回静态`control_rejected`且不交key；完整32字节后才可继续读取下一控制命令。Host整体锁定时原Engine仍拒绝create／open／unlock；解Host锁与供钥、重新批准、显式start各自独立。

显式`create storage`只创建原source引用指定的新库，引用密文、外部pin与root须在命令前可靠保管；它复用正常或受保护供钥，不生成替代DEK。原actor调用Engine::create_storage，开始／最终StorageWrite及原应用启用条件全部成立后才初始化并附着。没有写批准时不预留文件；已有附着返回storage_attached，已有文件返回storage_exists且不覆盖。open storage仍只打开已有库，缺失不会转成create。初始化准入后失败可能保留不完整私有文件，提交／同步或响应未知均须停服，使用同一引用／钥显式open核对；重复create的storage_exists不是首次成功证明，不自动删除文件或重试创建。创建与打开均不授予StorageRead，不恢复旧grant或广播事件。引用生成／确认沿上一节显式入口；外部可靠保管仍是独立前置，不因本入口完成而视为已提供系统保管服务。

运行期`copy storage`使用独立目标引用，经相同成功flush提示及32字节root读取后发送typed `CopyStorage {path,key}`。未配置目标时返回`control_rejected storage_copy_reference_required`且不读root；目标Context须与源完全一致，源／目标的引用及DB四目录互相分离，并各自与原其他owner目录分离。目标DB可尚不存在，但父目录必须已私有建立。目标引用不授予读写，原actor执行完整双授权复制；目标创建成功后显式close，不切换源、不广播或改变事件ACK。再次复制同目标返回storage_exists。已提交但目标close失败返回storage_copy_committed_close_failed，必须对账，不能作为安全重发依据。

`backup storage`复用同一独立目标引用、32B供钥、请求期限与原actor，构造typed `BackupStorage {path,key}`。`PendingCopy::commit_backup`先完成原完整复制及最终COMMIT授权，再强制目标TRUNCATE检查点精确返回(0,0,0)，显式关闭，持原目录lease核对单一数据库文件、同步并流式计算SHA256，再同步目录及复核收据交付授权。成功单行`storage_backup_ready HASH BYTES`只证明该已关闭目标的精确密文身份和长度；目标不再需要WAL／SHM／journal。提交后的失败保留已提交事实和文件，不自动重做／覆盖／删除；收据不证明整套文件的新鲜度或完成外部保管。没有新常驻连接、线程、密钥缓存或逐消息工作。

`handoff storage`沿同一copy目标引用及32字节root，通过typed `HandoffStorage {path,key}`交原actor，不新建current镜像或切换References。control_ok只确认目标完整对账／关闭及本进程源终止，后续open仍storage_attached，unlock或重复handoff均storage_unavailable；目标新引用必须在停服后作为新source供给。无目标引用仍storage_copy_reference_required且不请求root。此动作不广播、不改变事件内存ACK，也不使旧文件全局失效。

复制及交接同步执行于原actor，临时目标连接只活在本次操作中；管理请求入队前建立的3秒绝对期限同时约束排队、扫描及回复等待，超时取消信号和原shutdown由存储协作观察。慢盘单次I/O或已经准入的提交仍可能超过回复期限，监督停服并等待原owner收尾，目标可能已提交、源可能已终态关闭。同步阶段仍会延迟事件和后续管理操作，不提供I/O抢占、无停顿在线备份或全配额低配性能保证。

动作入队后的`control_deadline`／`control_unavailable`可能已执行，必须结束监督并原路停机／join，不重发或补偿；最终存储控制响应写出失败为`storage_control_unknown`，同样停机。open／unlock遇到缺失库或错钥不会初始化或生成替代DEK。正常退出显式close后，新进程须重新提供引用pin、管理员证明、root及新许可。该协议提供显式受控建库、现有库重新打开和供钥交接，不拥有外部root／最新期待的持久保管，不建立数据库快照防回滚或备份恢复授权。

## 错误、取消与恢复

| 类别 | 结果与下一动作 |
| --- | --- |
| `storage_cancelled` | 原停止观察器在不可逆准入前已返回true；仍完成原快照／候选清理，清理失败优先保留原错误。未创建的目标保持缺失，已创建的不完整目标保留；健康源可继续合法操作。管理回复超时不等于收到该确定结果。 |
| Host授权／`storage_wrong_host` | 不交付候选；写入先显式回滚，合法重新批准只允许新调用。 |
| `storage_key_epoch_invalid`／`storage_key_format`／`storage_key_mismatch`／`storage_key_integrity` | 密钥封套代次、固定格式、独立hash或认证失败，不返回DataKey，不访问数据库或产生grant。 |
| `storage_key_random_failed` | 新DEK或salt生成失败，不返回密钥封套，不自动换实现或重试。 |
| `storage_key_context_failed` | 已解封DataKey与Store输入／保留Context不符，在文件操作前拒绝；Locked Store保持Locked。 |
| `startup_credentials_storage_required`／`unexpected_startup_credentials_storage` | 受保护存储选择缺失或模式混用，拒绝忽略认证字段或改走手工供根。 |
| `invalid_startup_credentials_storage`／`startup_credentials_storage_mismatch` | 存储字段无效或StorageUnlock与引用不符；不返回DataKey、不采用其他包或root。 |
| `storage_encoding_failed` | 当前写授权和位置／WAL准入后编码失败，尚未开始记录事务，不提交候选或静默换格式。 |
| 输入／context／schema／record无效 | 静态码拒绝；读取损坏使Store不可用，不把损坏当缺失。错钥／完整性失败不换钥或创建空库。 |
| `storage_quota_exceeded`／`storage_revision_conflict`／`storage_revision_exhausted` | 未提交候选；不合并、不覆写、不绕过限制。取消或回滚正常后可发起符合当前状态的新操作。 |
| `storage_busy`／`storage_exists`／权限与目标错误 | 不抢占lease或覆盖已有文件；由原owner释放资源或可信方修正后显式重试新调用。 |
| `storage_rollback_failed` | 清理故障优先可见并退役连接；不能用原授权错误掩盖。 |
| `storage_commit_unknown` | 结果未知并退役连接，不声称未提交；显式关闭、重新打开，重新批准后按记录ID／revision／内容对账。 |
| `storage_commit_unknown_rollback_failed`／`storage_initialization_unknown_rollback_failed` | 提交结果未知且显式回滚失败；保留两项事实，不重试或恢复Ready。初始化后续close也失败时返回storage_initialization_unknown_rollback_close_failed。 |
| `storage_initialization_unknown` | 初始化COMMIT或目录同步未知；不得重新创建覆盖。关闭也失败用`storage_initialization_unknown_close_failed`保留两项事实。 |
| `storage_copy_mismatch` | 已有目标与源Usage、记录ID／修订或完整正文不一致，拒绝交接；健康源仍可继续。 |
| `storage_copy_committed_close_failed` | 目标已完整提交，随后关闭失败；不自动重试、切换源或删除目标，显式停机／重开对账。 |
| `storage_backup_committed_authorization_failed` | 复制已提交，但备份收据的开始或最终授权失败；不交收据、不撤销已提交副本。 |
| `storage_backup_committed_checkpoint_busy`／`storage_backup_committed_checkpoint_failed` | 复制已提交，独立备份的TRUNCATE被reader阻止或失败／返回不符；明确关闭，目标保留，不能只取main文件。 |
| `storage_backup_committed_close_failed`／`storage_backup_committed_file_failed`／`storage_backup_committed_sync_unknown` | 副本已提交，但关闭、精确私有文件／无sidecar核查或同步未确认；不报告可保管的完整备份。 |
| `storage_backup_committed_authorization_close_failed`／`storage_backup_committed_file_close_failed`／`storage_backup_committed_checkpoint_busy_close_failed`／`storage_backup_committed_checkpoint_close_failed` | 收据前置步骤失败且目标显式关闭也失败，同时保留两项事实；原owner继续收尾，不自动重做。 |
| `storage_handoff_target_close_failed` | 已有目标关闭失败，未确认交接；健康源不退役，控制方显式停机对账，不把清理失败当作成功。 |
| `storage_handoff_source_close_failed` | 源已Retired，原生关闭失败；保留原连接及lease到原owner收尾，拒绝读写／冷解锁，不恢复为Ready。 |
| `storage_target_rollback_failed`／`storage_handoff_rollback_failed` | 对账目标或双方读快照清理失败；两方清理均尝试，源失败才退役源。 |
| `storage_source_rollback_target_rollback_failed`／`storage_source_rollback_target_close_failed`／`storage_source_rollback_target_rollback_close_failed` | 源快照回滚失败，目标所列清理同时失败；保留具体方向和全部失败，不以目标错误掩盖源已退役。 |
| `storage_target_rollback_close_failed`／`storage_handoff_rollback_close_failed` | 目标或双方快照回滚失败后，目标原生关闭也失败；已尝试的回滚不在后续清理中重发。 |
| `storage_source_rollback_failed`／`storage_rollback_close_failed` | 源读快照或目标两项清理失败，显式报告；源失败退役源，目标失败不清除健康源。 |
| `storage_close_failed` | 借用式显式close失败，原Store保持Retired、Connection和lease，不能读写／冷解锁；原owner可以再次明确请求close，成功后须drop才释放lease。不把该返回解释为此前COMMIT已回滚。 |

普通写、初始化及复制源Transaction共用显式单次回滚；COMMIT失败保留未知，普通写退役且不更新Usage。共享回滚入口先检查SQLite是否已经自动回滚，仅活动事务执行一次ROLLBACK；进入显式结束路径后关闭rusqlite的Drop自动结束行为。交接在BEGIN尝试前分别承担两侧快照的清理义务，显式回滚前清除对应义务，两方均尝试，目标后续只关闭；Drop仅对尚未尝试的展开路径兜底，不因失败后仍活动而重复已报告的回滚。放弃候选及最终owner销毁时析构仍只作尽力兜底，无法报告已确认清理成功；临时候选失败不等于返回长期可恢复owner。调用方应使用显式commit／cancel／close，再由原owner销毁资源。连接不可用时不自动恢复，重新打开仍核对独立context及实际数据；重开不恢复旧grant。

实际文件写入失败同样遵守这些边界。故障验证须在恢复环境或解除限额之前观察原事务清理，也不能由close成功推断WAL已全部checkpoint。普通写COMMIT失败后不更新内存Usage且保持Retired；目标COMMIT失败不退役健康源，残目标不能覆盖或自动重做。新owner须先认证并对账实际记录／revision／用量，再以当前Host重新批准；某次受控故障恢复旧值不表示所有unknown都等同未提交。文件大小限制生效时的真实业务COMMIT拒绝与恢复按[文件增长失败记录](../../development/m2/storage.md#文件增长失败与跨进程恢复)取证，其他介质、同步及断电故障分别验证。

## 兼容、评审与验证

内部开发版本保持0.1.1，当前只接受精确初始schema，不保留旧格式、自动补表或普通SQLite兼容路径。Rust API及存储契约尚未发布冻结；原生、SDK和Web没有可互换的连接接口。

实际执行、源码与产物身份统一见[实现记录](../../development/m2/storage.md#验证状态与剩余边界)。原适配／Engine、复制与完整对账／终态源交接分别取证；公共磁盘旅程和实际服务覆盖同Usage／revision的正文分叉、撤权与新owner重新批准，原精确供钥／预读／短帧／owner退出旅程保持。交叉复核覆盖核心实现、业务流程、服务装配及契约，范围限于内部评审。

原生故障验证已包含SQLite authorizer拒绝事务结束的定向旅程，覆盖普通写／初始化及复制、交接的源／目标单次回滚、方向错误保留与显式收尾后新批准恢复。另以三个有界子进程保留真实未finalize的statement，分别使close、lock及交接源close收到SQLITE_BUSY；确认原Store保持Retired、Connection及lease，禁止业务复活，子进程退出后由新Host重新批准、重开核对和CAS更新。成功close后的Store也持lease至drop。此证据限定原生关闭拒绝及进程退出后恢复，不是文件I/O、断电或同进程解除遗留statement后的恢复资格，也不表示临时候选失败会返回长期可恢复owner。

本机单文件备份及未轮转／两次轮转历史新目录重建已有实际证据；显式完整链核验按[会话契约](event-sessions.md#受保护的完整历史核验)，不改变数据库或Host授权；密钥封套轮换、恢复根替换、备用Recovery消费和新owner恢复已有本机证据，精确范围以[当前进度](../../development/progress.md#m2交付单元状态)为准；独立root／当前预期摘要的实际保管交接、恢复主体批准、已泄露根及全局旧副本处置仍待目标验收，主体ACL与独立全局current权威未交付，不能把已完成的M2本机第一方有限验收外推为这些目标资格。文件增长拒绝只按本机实际场景取证；Apple成功供钥、其他设备、其余文件I/O及断电引起的事务结束／关闭故障、任意崩溃／断电NAS、Release／饱和／低配分别保留门槛，不沿用旧工具或旧事件尾延迟证明新库资格。

### 受信派生操作的记录借用

`Store::context`只提供原独立选择的公开上下文，不授予权限。`PendingRead::with_record`在同一Host、原存储读票据、路径身份和记录修订复核后，向受信Rust回调借用可选记录；回调期间保留独占Store借用，结束再次沿原finish检查。最终检查失败销毁回调结果；回调不得提前向外部交付结果或绕过所属消费者的最终检查。此接口不建立用户ACL或允许插件取得Store。首个消费者为[加密记录媒体预览](media.md#加密记录的受信预览消费者)，复用原命名空间、容量、认证解码及正常关闭，不新增记录格式或连接。

`Store::validate_record_read`复核调用方保留的原StorageRead票据、当前路径及精确记录修订（含明确不存在），不重新读取／复制正文或建立连接。它复用PendingRead的同一校验；最终网络交付使用原票据，不能通过重新begin取得新grant来恢复旧操作。失败按原存储错误／退役规则处理。

### 管理目录投影

经过监督器确认的应用管理命令可由插件选择受限目录。SDK 的 `ManagementDirectory` 只允许已验证的管理来源使用。选择 `accounts` 时，启用共用注册的应用从当前账号目录读取已启用账号 ID，其他部署使用签名启动配置的账号映射。两种方式均可包含已准许参与应用的操作员，按 ID 排序和去重，至多交付 65 个 ID。动态目录根据同一写入者的当前权威核验，有写入或会话操作正在使用目录时返回忙碌，权威不可用时返回失败。选择 `keys` 时 Store 只在本插件命名空间按包含冒号的合法前缀查询公开记录键，按主键顺序每页最多 8 项。下一页游标须属于同一前缀。服务端校验应用与读取授权和请求有效期，回执为 `entries` 与可空 `nextAfter`。目录只交付标识，普通插件输入无法选用管理目录。
