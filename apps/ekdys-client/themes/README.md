# 外观主题

在设置中导入 `theme.json` 或带图片的 ZIP 主题包。导入按钮在主题下拉框左侧，选择主题后立即应用。未使用的自定义主题可从选项右侧移除，操作需确认。默认主题和当前主题受保护。最多保存 20 份自定义主题，相同内容只保存一份。

**只有`name`必填**，去除首尾空白后须为1–60个有效可见字素，不能全为空白、不可见字符或包含控制／双向格式控制符。其他样式字段均可省略、设为`null`或空字符串，使用内置默认值；空对象表示不覆盖该组样式。最小主题：

```json
{"name": "我的主题"}
```

普通JSON最多16KiB，示例[forest/theme.json](forest/theme.json)可直接导入。没有图片的主题无需资源目录，也无需完整复制内置样式。

## 复用设计值与控件样式

`tokens` 给颜色或数值命名。用 `{名称}` 引用整个值，也可以引用另一个变量。`styles` 定义可复用的控件样式。一组控件的 `use` 接受样式名或按顺序排列的样式名数组，后面的样式覆盖前面的同名属性。控件自身的显式设置优先，`light.controls` 和 `dark.controls` 再覆盖各自模式。

```json
{
  "name": "松青",
  "tokens": {"brand.ink": "#16604A", "corner": 12},
  "styles": {"rounded": {"radius": "{corner}"}},
  "seedColor": "{brand.ink}",
  "controls": {"buttons": {"use": "rounded"}, "inputs": {"use": "rounded", "borderWidth": 2}},
  "pageMotion": {"opacity": 0.6, "offsetY": 12, "scale": 0.99, "durationMs": 180, "curve": [0.2, 0, 0.2, 1]}
}
```

每份主题最多包含 128 个变量、32 份样式，每个控件组最多组合 8 份样式。变量名以英文字母开头，可用字母、数字、`_`、`-` 和分段的 `.`。变量限 64 字符，样式名限 48 字符且不使用 `.`。导入时解析引用，缺失、循环、类型错误或目标控件不支持的属性会阻止导入。客户端保存解析后的外观，分享和修改时使用原始配置文件。

## 图片资源包

ZIP主题包必须在根目录有且只有一份精确命名的`theme.json`；缺失、错名或嵌套到其他目录均拒绝。图片位于`assets/`，没有图片也可仅打包`theme.json`。独立配置文件也必须精确命名为`theme.json`，不再接受其他JSON文件名。每份主题使用自己的目录或ZIP，名称仍取自文件内的`name`；颜色、控件、导航、角标都集中在这一份文件中，不加载额外配置或include。示例[paper.zip](paper.zip)约7.5KiB，可直接导入；可编辑源文件见[paper/theme.json](paper/theme.json)和[背景图](paper/assets/paper.png)。资源不随默认应用内置。

```text
paper.zip
  theme.json
  assets/paper.png
```

```json
{
  "name": "Paper",
  "images": {
    "background": "assets/paper.png"
  }
}
```

`images`可单独覆盖`background`工作区背景、`plugins`插件管理图标、`settings`设置图标、`account`默认账号入口图标；留空则继续使用默认外观。图片不会新增或改变账号状态。背景以低透明度显示在工作区内容后方，宿主授权、对话框和菜单保持独立表面。图片只影响呈现，不拦截点击。

图片限静态PNG／JPEG；文件名使用ASCII字母、数字、`_`和`-`，如`assets/my_icon.png`。最多4张被引用图片，可在多个位置共用一张。ZIP及解压后总量各≤4MiB，单图≤2MiB、每边≤4096像素且总像素≤4,194,304；JSON仍≤16KiB。同批读取总量≤32MiB。拒绝重复路径、未引用资源、缺失引用、符号链接、加密ZIP、绝对／越界路径及其他文件类型；ZIP校验和与实际图片解码均须通过。解析在独立isolate执行，解压前校验声明大小，不将压缩包直接释放到磁盘。

图片由官方`path_provider`定位到应用支持目录，按内容SHA-256去重存放；列表与当前选择沿`shared_preferences`保存，只包含公开外观配置，不保存导入源路径。图片按原比例解码，图标最长边上限为 128 个物理像素。背景复用 512、1024、1536、2048 四档解码尺寸，连续改变窗口大小时可共用缓存。默认主题不读取图片；全部已存图片合计上限32MiB。移除主题后清理无其他主题引用的图片，当前／默认主题保护保持。保存失败保留当前内存外观，清理失败单独提示；该偏好不承担业务机密或强持久事务。读取损坏时提示并使用默认外观，不自动覆盖原保存内容。

启动时校验当前主题图片，切换主题时校验目标图片。未选中的主题在启动时只加载配置。当前主题图片损坏时提示并回退到默认外观，保留已保存的主题；切换遇到损坏图片时保留当前外观。

分享主题时使用原始 `theme.json`，带图片的主题使用原 ZIP 或按上面的目录结构重新打包。

## 样式字段

未知字段、错误类型、越界数值和不合法路径拒绝；同批任一输入非法时不保存任何新主题配置。颜色只接受不透明`#RRGGBB`。字体限系统已有字体，缺字沿系统回退；不下载或导入字体。系统文字放大和减少动画继续生效。

| 字段 | 外观作用及范围 |
| --- | --- |
| `pageMotion` | 主内容切换的起始透明度 `opacity`（0–1）、位移 `offsetX`／`offsetY`（各 −48 至 48 逻辑像素）和 `scale`（0.9–1.1）可叠加，终点为原大小、原位置和完全可见。`curve` 是四个 0–1 的三次贝塞尔控制坐标。默认淡入 160 毫秒。`durationMs` 范围 0–300，设为 0 或开启系统减少动画后立即切换。 |
| `name` | 唯一必填，主题名称，1–60个有效可见字素 |
| `seedColor` | Material主题种子色 |
| `light`／`dark` | 浅／深色的`highlight`高亮、`surface`面板、`background`页面、`navigation`导航、`text`正文、`mutedText`次要文字、`border`边界 |
| `fontFamily`／`fontScale` | 系统字体名称≤80字符；倍率0.85–1.4，叠加系统字号 |
| `controls` | 按控件组覆盖按钮、输入框、卡片、菜单、对话框、选项标签、开关、提示和滚动条样式，见下文 |
| `navigation.radius`／`iconSize` | 导航圆角0–24，图标16–28，固定32px占位 |
| `navigation.itemWidth` | 底栏按钮64–104，按实际宽度重新分配容量 |
| `navigation.sidebarWidth`／`compactSidebarWidth` | 展开预设168–320；图标预设72–104。用于自动布局的初始宽度及键盘切换 |
| `navigation.labelSize`／`bottomLabelSize` | 侧栏字号12–20；底栏11–16 |
| `navigation.animationMs` | 侧栏动画0–300ms，系统减少动画时为0 |
| `navigation.edgeHighlight`／`edgeHighlightWidth` | 鼠标悬停在侧栏边缘时的高亮颜色与线宽。颜色省略时跟随当前明暗模式高亮色；线宽1–4，默认2 |
| `builtInIcons` | `plugins`、`settings`、`account`的静态内置图标；空值恢复默认图标，设置入口默认使用齿轮 |
| `images` | ZIP内的背景与内置入口PNG／JPEG引用；只需写需要覆盖的项 |
| `badges` | 导航角标外观；可控制计数格式、图标、颜色、尺寸和偏移 |

静态图标名：`widgets`、`tune`、`person`、`settings`、`extension`、`folder`、`grid`、`cloud`、`chat`、`star`、`home`、`palette`。继续支持Release图标裁剪。插件未指定图标时仍取标题第一个有效可见字素，以空心圆环和20px粗体居中显示；主题图片不修改插件入口身份或标题。

## 控件样式

公共控件样式在 `controls` 中配置。`light.controls`／`dark.controls`只覆盖该明暗模式需要改变的项；合并顺序是内置默认→公共`controls`→当前明暗模式。省略、null或空字符串表示不覆盖，整组为空也使用默认；按钮与卡片圆角分别使用 `controls.buttons.radius` 和 `controls.cards.radius`。可直接导入[完整theme.json样例](forest/theme.json)，不需要完整复制字段。

| 控件组 | 可覆盖的字段 |
| --- | --- |
| `buttons` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`fontSize`、`height`、`paddingHorizontal`、`paddingVertical`、`hoverBackground`、`pressedBackground`、`disabledBackground`、`disabledForeground` |
| `inputs` | `radius`、`background`、`border`、`borderWidth`、`focusedBorder`、`labelColor`、`hintColor`、`labelSize`、`paddingHorizontal`、`paddingVertical` |
| `cards` | `radius`、`background`、`border`、`borderWidth`、`elevation` |
| `menus` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`fontSize`、`paddingHorizontal`、`paddingVertical` |
| `dialogs` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`titleSize`、`bodySize` |
| `chips` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`selectedBackground`、`fontSize`、`paddingHorizontal`、`paddingVertical` |
| `switches` | `activeTrack`、`activeThumb`、`inactiveTrack`、`inactiveThumb`、`border` |
| `tooltips` | `radius`、`background`、`foreground`、`fontSize`、`paddingHorizontal`、`paddingVertical` |
| `scrollbars` | `radius`、`thickness`、`thumbColor`、`trackColor`、`border` |
| `pluginList` | 已安装插件条目的 `background`、`foreground`、`border`、`activeBorder`、`borderWidth`、`radius`、`paddingHorizontal`、`paddingVertical`、`spacing` |
| `accountProfile` | 资料卡的 `background`、`foreground`、`border`、`borderWidth`、`radius`、`paddingHorizontal`、`paddingVertical`，以及默认红色的退出按钮文字 `signOutColor` |
| `conversation` | 对话区的 `background`、收发气泡的 `incomingBackground`、`incomingForeground`、`outgoingBackground`、`outgoingForeground`、气泡 `radius` 及引用的 `quoteBackground`、`quoteForeground`、`quoteAccent` |
| `announcementDialog` | 弹窗与公告详情的 `background`、`foreground`、`border`、`borderWidth`、`radius`、`elevation`、`paddingHorizontal`、`paddingVertical`、`titleSize`、`bodySize` |
| `announcementToast` | 顶部消息条的 `background`、`foreground`、`fontSize`、`paddingHorizontal`、`paddingVertical` |

数值单位为逻辑像素：圆角0–32、边框0–4、阴影高度0–8、普通／标签／正文文字10–24、对话框标题14–32、按钮最小高度44–64、水平内边距0–32、垂直内边距0–24、滚动条2–12。颜色仍为`#RRGGBB`；悬停／按下颜色沿框架叠加层显示，不改变交互状态。系统字号与触摸目标继续生效；主题不提供任意尺寸树、脚本、事件回调、按钮隐藏、授权页替换或系统托盘原生控件换肤。菜单配置用于应用内菜单，系统保存／文件选择器遵循系统外观。插件使用宿主声明式控件时继承同一基础样式，不能借主题越过宿主边界。

启用条目默认使用当前主题主色描边，可用 `activeBorder` 覆盖。插件列表的 `spacing` 为条目间距 0–24 逻辑像素。列表样式可写在公共 `controls.pluginList`，也可由 `light.controls.pluginList` 或 `dark.controls.pluginList` 覆盖单个字段。权限、安装来源和启停由宿主决定。

用户页底部「退出登录」的文字和图标默认使用当前明暗模式的红色错误色。`controls.accountProfile.signOutColor` 可覆盖两者，`light.controls.accountProfile.signOutColor` 和 `dark.controls.accountProfile.signOutColor` 可分别调整浅色和深色模式。

设置的语言和主题选择按钮沿用 `controls.buttons`，下拉选项沿用 `controls.menus`。主题菜单与按钮等宽，按选项数收缩，超过可用高度时滚动。选择即应用，勾选标记指示当前主题。

```json
{
  "name": "Soft",
  "controls": {
    "buttons": {"radius": 18, "height": 48},
    "inputs": {"radius": 12},
    "cards": {"radius": 20, "elevation": 1},
    "menus": {"radius": 12},
    "accountProfile": {"signOutColor": "#B3261E"}
  },
  "dark": {
    "controls": {
      "cards": {"background": "#20262B"},
      "accountProfile": {"signOutColor": "#FFB4AB"}
    }
  }
}
```

## 导航角标

插件可以给自己的当前入口提供圆点或数字提示；设置的新版本提示由客户端检查结果产生。入口被收进头像菜单时，头像只汇总这些隐藏内置项的数字与圆点，菜单内仍保留各项提示，移回导航时不重复汇总。数字提示与圆点合并时以数字后加`+`表示另有提示；单纯超过显示上限也用`+`，辅助语义保留原始计数。点击或隐藏角标不会清除插件的业务未读状态。

```json
{
  "name": "Blue badges",
  "badges": {
    "visible": true,
    "showCount": true,
    "countFormat": "exact",
    "maxCount": 999,
    "background": "#287F9B",
    "foreground": "#FFFFFF",
    "size": 16,
    "maxWidth": 40,
    "dotSize": 7,
    "icon": "refresh",
    "iconSize": 10,
    "fontSize": 10,
    "offsetX": 6,
    "offsetY": -4
  }
}
```

字段均可省略，空值使用默认。`visible:false`隐藏全部角标，`showCount:false`将数字改用非数字提示样式。默认`countFormat:"exact"`，1–999显示具体值，超过999显示`999+`。汇总时，圆点或图标提示只保留提醒语义，计数后缀仅表示超出上限。也可选`"compact"`，1000以下显示具体值，较大的数字以`k`（千）、`w`（万）或`m`（百万）显示，最多保留一位小数，例如`1k`或`1.1w`。`maxCount`可显式设置为9–99999，超过时按所选格式加`+`。例如`{"countFormat":"compact","maxCount":1000}`显示`1k+`，上限改为10000即显示`1w+`。辅助功能仍读取原始数值。

数字角标按内容收缩。`size`为高度及最小宽度（12–24），`maxWidth`为最大宽度（24–56，默认40），`dotSize`为圆点直径（4–10，默认7），`fontSize`为字号（8–14）。数字超出可用区域会按比例缩小。水平偏移−8..10、垂直偏移−8..8，尺寸均为逻辑像素。颜色使用不透明`#RRGGBB`，默认沿主题主色和对应文字色。插件管理页可单独隐藏插件角标，偏好独立保存。

普通角标无数字时可用 `icon` 选择 `refresh`、`restart`、`download`、`bell`、`warning` 或 `dot`。宿主确认的插件包不匹配使用感叹号，可用更新使用刷新图标。多个状态同时存在时，按插件清单的 `badgeOrder` 显示优先项，完整状态保留在悬停和辅助功能文案中。`iconSize` 允许 6–16，实际尺寸受胶囊留白限制。`showCount:false` 会隐藏数字。角标点击沿用原导航操作。

主题只控制外观；不能添加、隐藏、改名或重排内置按钮，不能替换语言／权限文案、执行插件动作或命令、批准权限、改变插件准入／服务器或运行时；不加载URL、脚本、HTML、SVG或任意控件。实际平台范围见[进度](../../../docs/clients/platforms.md#客户端目标矩阵)。

键盘快捷键独立保存在应用偏好中。设置方法见[客户端说明](../README.md#键盘快捷键)。
