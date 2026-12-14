# LarpCity RX 7900 XTX · Opt60

[实施回顾与 Opt61–67 计划](PLAN.md) · [Opt56 与 Opt60 实测对比](results-2026-12-14.md) · [分组汇总](summary-2026-12-14.csv) · [复算脚本](verify_results.py)

Opt59 和 Opt60 集成在同一独立目录。本机首次测试请双击 **Diagnose-Opt60.cmd**，原来玩的存档、路线和画质都可以沿用。正常游玩约 6–8 分钟，尽量经过快速移动和原来会持续掉帧的区域，后半程再经过一次。正常退出后等待采集窗口自行结束。日志在 `logs/play-Opt60-Diagnose.*`，重跑时原日志自动加时间戳归档。

**Play-Opt60.cmd** 供日常游玩或独立计分。它保留轻量监控，关闭详细 GPU 时间戳和参数回读。**Recover-Opt60.cmd** 可在程序退出后恢复中断的日志。渲染沿用 3840×2160、HDR、FSR 4.1.2 质量档、帧率上限 60、内置插帧关闭。两个入口均不启动小黄鸭。新版本独立写入 data 和 cache，两个版本后续存档不会自动同步。

## 独立开关

可修改 `opt60.ini` 的 0 或 1，也可在 PowerShell 用命令行临时切换。

| 开关 | 默认 | 临时参数 | 用途 |
|---|---|---|---|
| learnpso | 1 | -BaselineHints | 使用 Opt56 诊断和最近三份 Opt60 游玩日志学习图形管线。关闭后沿用 Opt56 之前的固定参考名单 |
| mip59 | 1 | -NoPrepare | 提前准备有明确上传需求的 Mip 纹理，关闭后在提交时按需创建 |
| sample60 | 1 | -LegacySampling | 仅诊断时生效，关闭后使用 Opt56 采样计划 |
| mirror59 | 0 | -MirrorLookup | 单独试验描述符堆范围查找复用，保留所有描述符写入。默认关闭以便隔离纹理创建的影响 |

`.\Diagnose-Opt60.cmd -NoReadback` 只做时间戳诊断。单独的 `.\Play-Opt60.cmd -Rgp` 用于短时 AMD 分析，不能与诊断同时使用。原 `-Retain` 仅供单独复核旧候选，会自动关闭两个新纹理开关。

## 本版改变

- 图形管线按实测等待时间挑选最多 24 条。保留原生驱动、适配器和 PIX 缓存隔离。预热时是否驻留、实际第一次请求是否就绪由日志确认。已缓存的驱动二进制仍可能需要现场创建对象。
- Mip 预备在 detile 之后和重新进入锁之前执行。提前资源随上传项私有持有，首次使用才接入原路径。失败回退，不提前发布视图。上限 128 项、合计 64 MiB、每项 4 MiB，显存和系统提交预算不足时回退。保留 1 GiB 纹理缓存上限。
- 诊断最多四段、每段两窗。按实际完整重载和三个程序的有效参数配对补采，后两段最早在第 24 和 42 个有效窗口后触发，保留后半程持续慢帧的采样机会。着色器、分段和资源同步条件沿用原版。
- 报告区分帧内实际提交与其他线程跨帧未提交间隔。主报告见 `.diagnosis.md`，纹理预备、管线驻留、触发状态和逐窗分类见 `.prepare59.csv`、`.priority60.csv`、`.sampling60.csv` 和 `.focus60.csv`。兼容的旧字段保留原编号。准备和采用可能跨窗，不能用同一窗的次数直接算命中率。

## 对照与复现

先用 `.\Diagnose-Opt60.cmd -CheckOnly` 验证配置。仅跑离线管线目录可用 `.\Play-Opt60.cmd -WarmOnly`。正式对照使用同一构建、相同存档起点和路线，A 为 Play 加 `-NoPrepare`，B 为默认 Play。按 A–B–B–A 运行，`checks/Compare-ABBA.py` 接收四个日志路径前缀，拒绝采样、未正常退出、不同预热名单和设置不一致的结果。诊断不作正式成绩。实验用 LARP_OPT59_PREPARE、LARP_OPT59_MIRROR 和 LARP_OPT60_SAMPLE 仅由独立启动器在本进程设置。验证后保留有稳定收益的选项，未证实的候选保持可关闭或撤回。

源码安装复用 `rx7900xtx/opt56/Install-Opt56Reports.ps1 -Package <独立 Opt60 目录> -Opt60`。需要 Opt55 的本地参考和 Opt56 的诊断日志，旧版目录只读。先将原版 data、cache、tools、bin 和配置独立复制，用 `cargo build --release --locked -p larp` 生成的程序替换新目录的 bin/larp-base.exe，并基于原版 checks/manifest.csv 只更新该项哈希。没有游戏资源或运行时二进制随源码分发。
