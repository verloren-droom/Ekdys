# 内存记录保护与提交契约

`ekdys-protection` 在受信 Rust 调用中管理进程内记录、一次性密钥绑定与读写授权。记录交付及写入提交复核当前授权、锁定代次和记录版本。 [数据保护规范](../../security/data-protection.md) · [独立供钥验证](../../development/m1/key-owner.md) · [内存保护验证](../../development/m1/protection.md)

`begin_write` 通过 `Compression::{Disabled, IfSmaller}` 选择记录编码。SQLCipher 存储与内存记录共用编码实现，存储层继续负责完整认证和授权。公开写入及网络传输不会自动启用压缩。 [压缩与还原验证](../../development/m2/compression.md) · [产品存储](storage.md#产品记录编码与有界还原)

## 可选无损压缩与有界解压

受信调用方逐次选择压缩策略：Disabled不调用压缩器；IfSmaller只在LZ4 block比原文严格更短时采用，否则使用同一封套中的原始编码。算法异常明确`protection_encoding`，不得因异常静默改用原文。秘密与攻击者可控输入不能共用压缩记录/上下文；选择IfSmaller前必须建立适用数据边界。长度变化仍可见，不宣称加密隐藏压缩长度。

每条AEAD明文统一为10字节头加payload：编码版本u8=1、codec u8（0原始、1LZ4）、原始字节长u32大端、payload字节长u32大端、payload。头和payload一起认证加密，原目标AAD继续绑定plugin/record；调用方没有导入密文或替换元数据入口。未知版本/codec、短头、超限长度、长度不符、畸形/截断块、输出长度不符及封套尾随字节一律`protection_invalid_encoding`。外层篡改先报原完整性错误，不在认证前尝试解析或解压；不回退旧无头格式。每条记录只定义一个无字典LZ4 block，不提供多块流或逐块拼接接口。

业务明文与实际解压输出仍最多65,536字节；编码后明文最多65,546字节，含原AEAD tag的私有密文最多65,562字节。压缩尝试工作缓冲按固定版本`get_maximum_output_size`分配，最大72,109字节加头；最终payload不超过原文。解压先完整AEAD认证，再验证原长≤64KiB、payload实际长度精确相同，最后向宿主新建的零初始化固定slice解压，实际输出必须精确等于原长；不按任意自报长度无界分配、不使用size-prepended分配API。绝对输出限制及非空压缩payload也限制膨胀；不另设会拒绝合法高重复内容的任意比例。LZ4 block完整消费传入slice，不将其说成唯一规范编码或声称能把所有语法合法后缀识别成独立尾随数据。

实现固定`lz4_flex=0.14.0`，关闭默认feature，仅启std/safe-encode/safe-decode，不启frame/hash依赖、字典或复用压缩表；无原生构建或新增线程。官方包MSRV1.81满足当前工具链；版本、维护和公告核查及实际资源成本见本轮实现记录。压缩表只存位置，每次8或16KiB；解压无独立历史窗口分配。编码、原始回退、认证解密及解压缓冲归Zeroizing所有；MemoryKey消费编码缓冲并原地加密，tag扩容发生在加密后。共享机密信封在打开失败时清零调用方提供的整块输出缓冲，覆盖尺寸错误和认证错误；成功只交付已认证长度。仍不保证上游内部/栈、调用方和系统副本全部擦除。

操作顺序仍为原64KiB输入边界→owner/Host开始授权→版本可递增→编码→AEAD seal→原Pending；读取为开始授权→完整认证→有界解码→Pending。原commit/finish复核Store、owner/epoch、Host授权和版本后才提交/交付，失败不修改已提交记录。同步64KiB块没有线程/异步取消，不能中途抢占，原授权期限在最终交付时复核；后续大文件/流的期限、取消及并发另按任务契约实现，不能借本实现开放无界解压。

## 目的与信任前提

验证现有Host调用前/最终授权，能与独立内存KeyOwner、标准认证加密、锁定和单记录版本提交组合。仅使用合成字节，不接入JS、网络、UI、文件、数据库、真实账号或业务插件。共用manifest增加`host.record.read/self`和`host.record.write/self`，分别只授权该插件自身的内存记录读取和写入；Rust及TS声明校验一致。应用处理、echo或其他权限不隐含任何记录访问权，读写之间不互相授予；不授予文件、持久化、导出或网络能力，不新增JS记录调用接口。

受信调用方分别拥有Host、KeyOwner及RecordStore，串行管理授权、锁定和操作。KeyOwner独占随机钥/nonce、锁定gate、解锁epoch及进程内身份，初始锁定且未绑定。RecordStore独占固定HostIdentity、plugin及包含固定record目标的附加认证数据（AAD）、Store身份、绑定的KeyOwner身份和唯一可选当前版本/密文；不持密钥、owner引用/Arc或第二份锁定状态。Pending只拥有开始时的Store身份、epoch、版本、Host票据及私有候选缓冲，不保活Host、Store或KeyOwner。

`RecordStore::new(host, &mut owner, plugin, record)`先验证record与已安装plugin，再检查owner未绑定、分配Store身份，全部可失败检查完成后一次绑定。失败不占用owner；每个owner整个生命周期最多绑定一个Store，第二次创建返回 `protection_key_owner_bound`。Store析构不解绑、回收或重用该钥；没有注册表或自动Drop副作用。移动Host/owner/Store不改变身份。新建owner使用新身份及新随机钥，不能接管既有Store。

HostIdentity和owner身份都是不可由外部构造/序列化的进程内实例归属，不是主体认证、授权凭据或跨进程租户身份。每次begin及最终提交/交付都复核创建Host和同一owner；同名插件、相同授权、已解锁的另一owner均不能重绑。重新批准、解锁只允许新操作，不复活旧Pending。失钥不能被当作空数据或自动初始化，正式独立可信根仍未实现。

## 输入、输出与错误

公开方法固定权限，调用方不能传入替代capability；begin_write/commit_write只接受RecordWrite，begin_read/finish_read只接受RecordRead。检查发生在加密或解密之前，并在最终提交或交付时再次执行；授权拒绝的begin_write不消耗nonce，授权拒绝的begin_read不探测记录是否存在。Host仍是唯一授权权威，KeyOwner解锁只打开密钥gate，不授予记录权。

两项权限可分别声明为必需或可选。撤销必需权限按Host规则停用插件；撤销可选写权限后，新合法读取仍可继续，反向同理。任何授权决定仍推进插件整体代次，使两类在途票据失效；重新批准不复活旧Pending。期限在最终步骤按对应能力复核，过期读取不能交付已解密的Pending。

owner显式unlock后才能使用；lock立即拒绝新操作及完成在途结果。record ID为1–64个ASCII小写字母、数字、点或连字符，构造时验证一次。明文最多65,536字节，允许空内容；空内容与无记录不同。编码头与原文一起加密，合法记录密文在26–65,562字节内；密钥层复制前核对含tag的16–65,562范围，完整认证后由codec拒绝短头/未知编码。错误仅含静态分类或HostError，不携带内容、密钥、路径或密码库异常。

- begin_write只借用Store、独占借用owner并接受显式Compression：明文边界→owner身份→锁定→创建Host→Host begin_call(RecordWrite)→版本可递增→受限编码→seal，返回绑定开始记录版本及owner epoch的PendingWrite。
- begin_read借用Store及owner：owner身份→锁定→创建Host→Host begin_call(RecordRead)→记录存在→完整认证解密→编码边界及有界解压，返回PendingRead。
- commit_write独占Store、借用owner并消费Pending：Store身份→owner身份→锁定→owner epoch→创建Host→Host finish_call(RecordWrite)→记录版本→checked_add，全部成功后一次替换当前版本/密文，直接返回新版本。替换后没有可失败工作；无记录的逻辑版本0、首次提交1，没有删除接口。
- finish_read借用Store及owner并消费Pending，按相同顺序以RecordRead执行最终授权检查，再交付 `Zeroizing<Vec<u8>>`。记录更新、失效或错误时不交付旧/部分明文。Pending不可Clone、Debug、Serialize或解引用；丢弃及拒绝释放本层缓冲。

| 静态分类 | 行为 |
| --- | --- |
| protection_invalid_input | record ID或明文超限，在复制/密码操作前拒绝 |
| protection_key_owner_bound | owner已绑定过Store，拒绝再次创建，不替换绑定、不重置钥/nonce、epoch或记录 |
| protection_wrong_key_owner | 与Store固定owner身份不同，在锁定/缺失探测/密码及nonce操作前拒绝；不重绑或试用另一钥 |
| protection_locked | 同owner当前锁定，保留钥与记录，拒绝begin/commit/finish |
| protection_wrong_host | 同owner已解锁但Host不是创建实例；不探测缺失、不进入密码操作、不改记录/版本/nonce |
| protection_stale_operation | 不同Store或旧owner解锁epoch，消费操作，不交付/提交 |
| protection_record_missing | 同owner及当前授权检查通过但尚无提交记录；不静默返回空内容 |
| protection_revision_conflict | 记录已更新，消费旧操作并保留当前记录/版本，不自动重试 |
| protection_revision_exhausted | 版本无法递增，在seal前拒绝新写；已有记录仍可读 |
| protection_generation_exhausted | Store/owner身份或owner epoch不能再分配；epoch穷尽后保持owner锁定 |
| protection_key_unavailable / protection_encryption | 随机源、钥初始化或加密失败，拒绝，无明文替代或自动换钥重试 |
| protection_nonce_exhausted | 每钥seal预算耗尽，已有记录仍可认证读取，不重置计数 |
| protection_integrity | 密文长度或认证失败，不返回部分/空数据，不替换记录 |
| protection_encoding / protection_invalid_encoding | 分别为压缩执行异常、已认证内容的编码/解压/长度错误；不交付部分内容、不修改已提交版本，不猜算法或回退旧记录格式 |
| Authorization(HostError) | 保留撤权、过期、停用、旧票据等Host静态错误；最终检查优先于记录版本冲突 |

## 密码与nonce边界

沿用锁文件ring 0.17.14的CHACHA20_POLY1305；私有MemoryKey只负责系统随机256位钥、单调nonce、标准AEAD及有界缓冲。KeyOwner创建时生成钥，无Clone、原始钥导入/导出或重建API。AAD仍为固定domain `Ekdys M1 memory protection`、版本字节1、plugin ID的u16大端长度及UTF-8字节、record ID的u16大端长度及ASCII字节。构造时从已经校验的固定目标编码一次，由Store唯一持有；读写借用同一私有字节，不逐次重建，也不另存仅用于编码的record ID字符串。不信任密文自报身份，缓存目标元数据不缓存授权或供钥状态。当前版本是受信内存状态，不来自密文字段。

每个owner只绑定一个Store，避免同钥扩大至多个Store/Host上下文；没有共享钥多后端框架。nonce仍由唯一MemoryKey持有，为4个零字节加u64大端序号，从零开始，每钥最多1,048,576次seal。进入seal先不可逆消费序号，库失败、Pending丢弃、冲突或最终授权拒绝均不回退。外层拒绝输入/Host/owner/耗尽版本未进入seal，不消费序号。owner lock/unlock、移动和Store析构都不重置序列。新owner不能作为旧数据的恢复钥。

原始钥临时字节、密码临时缓冲及未交付明文使用zeroize 1.9.1清理；编码缓冲原地加密后再扩容追加tag并收缩密文容量，敏感阶段不扩容，不长期保留最坏压缩工作缓冲。不声称ring内部钥、调用方输入、已交付副本、交换区或系统转储全部清零。owner lock是本层API gate，保留内存钥，不等于OS级清钥或正式密钥保管。不允许fork后继续使用复制状态，不覆盖内存快照回滚、跨重启/备份恢复或随机源失陷。

## 生命周期、顺序与提交

RecordStore唯一持有可选CommittedRecord，版本与密文由同一值拥有；无记录逻辑版本0，不维护第二份可变版本。Pending元数据是开始快照，不是当前状态权威。每次owner从锁定变解锁分配不回绕epoch，重复unlock幂等；lock废止在途结果，解锁后旧epoch仍拒绝，epoch耗尽保持锁定。

同版本准备两写时最多一项提交，另一项冲突；准备读后记录更新也拒绝旧读。读取成功、丢弃、输入/owner/Host拒绝、密码失败、撤权、锁定、冲突均不推进记录版本；失败不合并/重放/自动重试。调用方可重新读取及显式准备新操作。授权代次、供钥epoch和记录版本分别约束权限、供钥寿命和数据新鲜度，不能替代。

供钥owner可在Store之外锁定、移动或析构。owner析构后Store仍可保留当前密文，但任何新owner均wrong_key_owner，不能读写、完成旧Pending或把旧数据初始化为新内容；新owner只能创建独立新Store。此行为验证真实失钥拒绝，不是原数据恢复。已成功交付的明文不能被后续锁定或撤权收回。

这是内存提交线性化，不提供持久成功、磁盘事务、跨进程并发、防回滚或旧备份恢复。完整旧密文仍可能通过同目标认证，私有当前记录及版本防止公开操作回退，不能宣称AEAD自动防回滚。无线程、队列、轮询、后台缓存、钥登记表或文件派生物；每个当前记录和Pending有界，总对象数仍由受信调用方限制。

进程退出丢失钥及记录。成熟存储格式、正式供钥/独立可信根、平台保管、轮换/备份恢复、崩溃确认与权限对账仍待取证，本切片不能关闭F-04。

## 验收与兼容

| 真实顺序 | 必须观察到的结果 |
| --- | --- |
| 独立创建owner→无效目标→合法建Store→再次绑定→批准/解锁→首写读取 | 无效构造不占用owner；合法绑定一次，重复拒绝；未授权不能探测缺失，空内容与无记录区分 |
| 正常读写→只读/只写批准→单项撤权/到期→旧Pending→重新批准 | 缺失/拒绝权限不能借AppHandle或另一记录权限访问；在密码/缺失探测前拒绝，最终步骤再复核，记录/nonce保持，合法方向及新操作恢复 |
| 正常读写→在途读写→owner锁定→解锁→旧Pending→新操作 | 锁定拒绝且密文/版本保留；旧epoch不复活，同一owner新操作正常恢复；重复unlock幂等 |
| 正常记录/空Store→另一owner新读写及完成→原owner移回 | wrong_key_owner，不探测缺失、不消耗任一nonce、不改当前记录；原owner仍可恢复 |
| 正常→保留在途→真实drop owner→新owner替代→独立新Store | 替代者不能接管旧Store或提交/交付旧Pending，记录保留；新owner只对自身新Store正常工作 |
| 同版本两写及一读→一项提交→完成旧结果→新操作 | 冲突不覆盖/交付旧值；丢弃/失败不跳号，新操作恢复 |
| 正常→撤权/停用/重装或另一Host→重新批准 | 旧票据、跨Host拒绝，Host失效优先版本冲突，原Host新合法操作恢复 |
| 正常→错钥/篡改/截断/跨目标/超限→恢复 | 不交付部分/空内容、不改当前记录/版本，合法操作可恢复 |
| 正常→nonce/epoch/记录版本耗尽 | 明确拒绝、不回绕；适用的已有读仍可用，新owner不接管旧Store |

所有开发接口同批切换，删除Store内自生成钥和lock/unlock管理接口；不保留旧KeyVault、公开密文替换或临时兼容入口。无正式线/磁盘格式，平台与实测范围见记录和进度。
