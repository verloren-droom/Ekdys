# 客户端测试数据

此目录只存放客户端测试用的合成资源，不登记在Flutter产品assets中。`swatch.png`为8×8纯色PNG，用于主题导入、摘要去重和清理回归；跨Rust／SDK／Dart的视图向量统一见上一级`widgets.json`。运行结果与测试构建保存在仓库`.cache/client-checks/`，测试入口仅位于客户端`test/`；正常打包检查拒绝测试源码、夹具路径或测试入口标记。
