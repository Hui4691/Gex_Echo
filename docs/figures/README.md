# Gex Echo 插图 / Illustrations

[中文说明](../../README.md) · [English guide](../../README.en.md) · [绘图程序 / Source](draw.cjs)

首页总图与五项能力使用相同的编号。The numbers in the overview match the five close-ups.

| 图 | 中文 | English |
| --- | --- | --- |
| G0 | [需求分流](routing.zh.png) | [Request routing](routing.en.png) |
| 总图 | [产品设计与决策框架](system.zh.png) | [Framework overview](system.en.png) |
| 1 | [渐进式披露](context.zh.png) | [Progressive disclosure](context.en.png) |
| 2 | [独立验收](sequence.zh.png) | [Independent review](sequence.en.png) |
| 3 | [跨关产物复用](reuse.zh.png) | [Reuse across gates](reuse.en.png) |
| 4 | [业务决策记忆](memory.zh.png) | [Decision memory](memory.en.png) |
| 5 | [方法自进化](learning.zh.png) | [Method evolution](learning.en.png) |

## [本人决定](../../README.md#本人决定) / [Owner decisions](../../README.en.md#owner-decisions)

| 中文 | English |
| --- | --- |
| [协作与退回](cycle.zh.png) | [Review cycle](cycle.en.png) |
| [确认安排](reviews.zh.png) | [Owner checkpoints](reviews.en.png) |
| [逐关确认时序](checkpoint.zh.png) | [Review and sign-off sequence](checkpoint.en.png) |
| [异常恢复](recovery.zh.png) | [Recovery](recovery.en.png) |

## 重建 / Rebuild

总图参考 [Agent Autoloop 的架构图](https://github.com/KKKKhazix/agent-autoloop/blob/main/docs/architecture.svg) 将主流程置于中心的构图。图标、路径与文案按 Gex Echo 的运行逻辑绘制。[draw.cjs](draw.cjs) 统一维护两种语言的布局和标签，用 [Rough.js](https://github.com/rough-stuff/rough)（MIT）绘制手绘线条。阅读和运行项目无需安装绘图工具。

The overview borrows the central workflow layout from Agent Autoloop. The icons, connections and labels illustrate Gex Echo's own behavior. Both languages share one drawing source and seeded Rough.js strokes. The committed PNGs render independently of Node and local fonts.

从仓库根目录执行以下命令重建中英文各十一张插图。依赖只安装到临时目录。字体使用本机 LXGW Bright Code GB 和 Comic Sans MS，其他机器会回退到已安装的楷体、Noto Sans CJK 或 DejaVu Sans。字体变化后请复核换行、箭头和边缘。字体文件不随仓库分发。

Run from the repository root. Dependencies are installed in a temporary directory. Use LXGW Bright Code GB and Comic Sans MS or installed fallbacks. With different fonts, inspect both languages for clipping and arrow clearance at reading width. No fonts are bundled.

```bash
tools_dir="$(mktemp -d)"
npm install --prefix "$tools_dir" --ignore-scripts --no-audit --no-fund roughjs@4.6.6 @resvg/resvg-js@2.6.2
NODE_PATH="$tools_dir/node_modules" node docs/figures/draw.cjs
git diff --stat -- docs/figures
```
