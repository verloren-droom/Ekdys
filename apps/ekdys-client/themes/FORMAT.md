# 主题文件格式

[在客户端编辑](README.md) · [潮汐示例](tidal.json) · [控件字段](#控件样式) · [图片资源包](#图片资源包)

将主题保存为 UTF-8 `.json` 文件，文件名自定，大小不超过 16 KiB。只需填写 `name`（1–60 个可见字符）。颜色使用 `#RRGGBB`，尺寸使用逻辑像素。未知字段、类型错误或数值越界会导致导入失败。

```json
{"name": "海岸", "seedColor": "#176C73"}
```

## 生效顺序

每个窗口依次应用根对象、窄窗 `compact`（宽度小于 760）和系统高对比度 `highContrast`。每层先读取公共字段，再应用 `light` 或 `dark`。对象按字段合并，列表整体替换。省略可选字段即可继承上一层的值。`name`、`images`、`builtInIcons`、`styles` 只在根对象声明。

下例中，窄窗使用较小边距。开启高对比度时还会关闭渐变。

```json
{
  "name": "海岸",
  "seedColor": "#176C73",
  "light": {"backdrop": {"gradient": ["#EFFAF6", "#F4F6FC"], "angle": 30}},
  "dark": {"background": "#101E22", "primary": "#95E3DF"},
  "compact": {"layout": {"pageInset": 12, "sectionGap": 10}},
  "highContrast": {"backdrop": {"gradient": false}}
}
```

## 变量与样式

`tokens` 用名称保存颜色或数值，`"{名称}"` 引用整个值。各层先合并变量，再解析引用。`styles` 声明可复用的控件样式。控件的 `use` 接受名称或有序数组，后面的样式优先，控件自身的字段最后生效。编辑器保留未改动的引用，直接改字段会覆盖该处的引用。

```json
{
  "name": "松青",
  "tokens": {"brand.ink": "#16604A", "corner": 12},
  "styles": {"rounded": {"radius": "{corner}"}},
  "seedColor": "{brand.ink}",
  "controls": {"buttons": {"use": "rounded"}, "inputs": {"use": "rounded", "borderWidth": 2}}
}
```

变量最多 128 个，名称最长 64 字符。样式最多 32 个，名称最长 48 字符，每组控件可引用 8 个样式。名称以英文字母开头，后续可用字母、数字、`_` 和 `-`。变量名可用 `.` 分隔多段，各段都以字母开头。引用须存在、无环且适用于目标字段。

## 样式字段

### 配色

`seedColor` 生成基础配色。用 `light` 和 `dark` 分别覆盖浅色与深色模式。

| 用途 | 模式内的字段 |
| --- | --- |
| 页面与导航 | `background`、`surface`、`navigation`、`highlight`、`border` |
| 文字 | `text`、`mutedText` |
| 功能色 | `primary`、`secondary`、`tertiary`、`error`。每组可分别指定前景和容器色，如 `onPrimary`、`primaryContainer`、`onPrimaryContainer`。 |
| 面板与阴影 | `surfaceContainer`、`surfaceContainerHigh`、`surfaceContainerHighest`、`inverseSurface`、`onInverseSurface`、`shadow` |

### 文字与布局

- `fontFamily` 指定本机字体，名称最多 80 个字符。`fontScale` 调整整体字号（0.85–1.4），与系统字号叠加。
- `typography` 可分别设置 `display`、`headline`、`title`、`body`、`label`。每组支持 `fontFamily`、`scale`（0.8–1.6）、`weight`（100–900 的整百值）、`height`（1–2）和 `letterSpacing`（−1 至 4）。
- `layout` 控制页边距 `pageInset`（0–48，默认自适应）、卡片内边距 `sectionInset`（0–36）、分组间距 `sectionGap`（0–32）和设置行最小高度 `rowHeight`（48–80）。窄窗空间不足时自动缩减水平留白。

### 背景与动效

| 对象 | 字段 |
| --- | --- |
| `backdrop` 渐变 | `gradient` 使用 2–8 个颜色，设为 `false` 可关闭。`angle` 为 −360 至 360 度，0 度向右，90 度向下。 |
| `backdrop` [背景图](#图片资源包) | `imageOpacity` 为 0–1。`imageFit` 可选 `cover`、`contain`、`fitWidth`、`fitHeight`。`alignX` 和 `alignY` 均为 −1 至 1，0 居中。 |
| `pageMotion` 起始状态 | `opacity`（0–1）、`offsetX` 和 `offsetY`（−48 至 48）、`scale`（0.9–1.1）可叠加。 |
| `pageMotion` 过渡 | `durationMs` 为 0–300 毫秒，默认淡入 160 毫秒。`curve` 为四个 0–1 的三次贝塞尔曲线控制坐标。 |

将时长设为 0 或开启系统「减少动画」即可立即切换。

### 导航

公共 `navigation` 对象设置导航尺寸。`light.navigation` 和 `dark.navigation` 指定背景色，交互状态见 [`controls.navigation`](#控件样式)。

| 字段 | 取值 |
| --- | --- |
| `radius`、`iconSize` | 圆角 0–24，图标 16–28 |
| `itemWidth` | 底栏按钮宽度 64–104 |
| `sidebarWidth`、`compactSidebarWidth` | 展开宽度 168–320，图标栏宽度 56–104 |
| `labelSize`、`bottomLabelSize` | 侧栏字号 12–20，底栏字号 11–16 |
| `animationMs` | 侧栏动画 0–300 毫秒 |
| `edgeHighlight`、`edgeHighlightWidth` | 侧栏边缘悬停颜色和线宽（1–4）。默认使用当前高亮色，线宽为 2。 |

`builtInIcons` 可替换 `plugins`、`settings`、`account` 的图标。可选 `widgets`、`tune`、`person`、`settings`、`extension`、`folder`、`grid`、`cloud`、`chat`、`star`、`home`、`palette`。

## 控件样式

`controls` 按控件分组。按钮先应用 `buttons`，再按类型覆盖。下拉列表沿用 `menus`。退出登录的文字和图标共用 `accountProfile.signOutColor`。

| 控件组 | 可覆盖的字段 |
| --- | --- |
| `buttons`、`filledButtons`、`outlinedButtons`、`textButtons` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`fontSize`、`height`、`paddingHorizontal`、`paddingVertical`、`hoverBackground`、`focusBackground`、`pressedBackground`、`hoverForeground`、`focusForeground`、`pressedForeground`、`disabledBackground`、`disabledForeground` |
| `navigation` | `background`、`foreground`、`selectedBackground`、`selectedForeground`，以及与按钮相同的悬停、焦点、按下前景色和背景色 |
| `header` | `background`、`foreground`、`border`、`borderWidth`、`titleSize`、`paddingHorizontal`、`paddingVertical` |
| `statusBar` | `background`、`foreground`、`border`、`borderWidth`、`fontSize` |
| `inputs` | `cursorColor`、`selectionColor`、`errorBorder`、`hoverBackground`、`radius`、`background`、`border`、`borderWidth`、`focusedBorder`、`labelColor`、`hintColor`、`labelSize`、`paddingHorizontal`、`paddingVertical` |
| `cards` | `radius`、`background`、`border`、`borderWidth`、`elevation` |
| `menus` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`fontSize`、`paddingHorizontal`、`paddingVertical` |
| `dialogs` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`titleSize`、`bodySize` |
| `chips` | `radius`、`background`、`foreground`、`border`、`borderWidth`、`elevation`、`selectedBackground`、`fontSize`、`paddingHorizontal`、`paddingVertical` |
| `switches` | `activeTrack`、`activeThumb`、`inactiveTrack`、`inactiveThumb`、`border` |
| `tooltips` | `radius`、`background`、`foreground`、`fontSize`、`paddingHorizontal`、`paddingVertical` |
| `scrollbars` | `radius`、`thickness`、`thumbColor`、`trackColor`、`border` |
| `pluginList` | 已安装插件条目的 `background`、`foreground`、`border`、`activeBorder`、`borderWidth`、`radius`、`paddingHorizontal`、`paddingVertical`、`spacing` |
| `accountProfile` | 资料卡的 `background`、`foreground`、`border`、`borderWidth`、`radius`、`paddingHorizontal`、`paddingVertical`，管理员标识 `administratorColor` 及退出按钮文字 `signOutColor` |
| `conversation` | 对话区的 `background`、收发气泡的 `incomingBackground`、`incomingForeground`、`outgoingBackground`、`outgoingForeground`、气泡 `radius` 及引用的 `quoteBackground`、`quoteForeground`、`quoteAccent` |
| `announcementDialog` | 弹窗与公告详情的 `background`、`foreground`、`border`、`borderWidth`、`radius`、`elevation`、`paddingHorizontal`、`paddingVertical`、`titleSize`、`bodySize` |
| `announcementToast` | 顶部消息条的 `background`、`foreground`、`fontSize`、`paddingHorizontal`、`paddingVertical` |

| 数值字段 | 范围 |
| --- | --- |
| `radius`、`borderWidth`、`elevation` | 0–32、0–4、0–8 |
| `fontSize`、`labelSize`、`bodySize` | 10–24 |
| `titleSize`、`height` | 14–32、44–64 |
| `paddingHorizontal`、`paddingVertical`、`spacing` | 0–32、0–24、0–24 |
| `thickness` | 2–12 |

## 导航角标

`badges` 控制角标显示。隐藏角标保留未读状态，辅助功能仍可读取原始计数。

| 字段 | 取值 |
| --- | --- |
| `visible`、`showCount` | 默认均为 `true`。分别控制角标和数字。 |
| `countFormat`、`maxCount` | 默认 `exact` 显示至 999，超过上限加 `+`。`compact` 使用 `k`、`w`、`m` 缩写。自定义上限为 9–99999。 |
| `background`、`foreground` | 背景和文字颜色 |
| `size`、`maxWidth`、`dotSize`、`fontSize` | 12–24、24–56、4–10、8–14 |
| `offsetX`、`offsetY` | −8 至 10、−8 至 8 |
| `icon`、`iconSize` | `refresh`、`restart`、`download`、`bell`、`warning` 或 `dot`。尺寸 6–16。 |

## 图片资源包

使用 ZIP，根目录放一份 `theme.json`。`images` 可设置 `background`、`plugins`、`settings` 和 `account`。多个字段可以共用同一张图片。

```json
{"name": "Paper", "images": {"background": "assets/paper.png"}}
```

- 图片放在 `assets/` 内，文件名主体为 1–80 个英文字母、数字、`_` 或 `-`，扩展名为 `.png`、`.jpg` 或 `.jpeg`。仅支持静态 PNG 和 JPEG。
- ZIP 压缩前后各不超过 4 MiB。最多 4 张图。单图限制为 2 MiB，宽高各不超过 4096 像素，总像素数不超过 4,194,304。
- 仅打包实际引用的图片。重复路径、缺失或多余文件、链接、越界路径和加密条目均会被拒绝。
- 渐变和图片默认透过聊天区显示。指定 `controls.conversation.background` 后优先使用该底色。授权页、菜单和对话框使用独立背景。

宿主的[导入与存储预算](../../../docs/contracts/host/client-ui.md#外观主题)独立于主题文件。
