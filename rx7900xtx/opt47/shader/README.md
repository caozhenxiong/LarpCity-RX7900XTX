# Opt47 计算着色器

本版保留 Opt24 和 Opt38 两组变体。新增 11 个进入 Opt40 高负载 GPU 采样排名的计算程序。Opt38 曾因静态 ISA 缩减不足 1% 而搁置这批程序。Opt47 对这些程序增加了精确的指令种类统计，并以实际重负载采样挑选目标。

## 离线证据

2026-12-14 在本机用 AMD RGA 2.15 对 gfx1100 重新编译 11 对程序，并使用 Windows SDK 10.0.26100.0 校验 DXIL。每个程序均满足下列条件。

- DXIL 只消除已证明输入地址不超过 0x7fffffc0 的无符号取最小值操作。其余控制流、数据访问、浮点操作、非代码容器块和翻译元数据一致。
- 两侧均为 wave64，VGPR、SGPR、LDS 和 scratch 用量相同。原程序和变体的机器码摘要分别与先前 RGA 独立产物一致。
- 逐程序比较指令计数，唯一减少的指令种类为 `s_min_u32`、`s_delay_alu`、`s_nop`，其他助记符计数未变。汇总减少 244、72、19 条。所有程序合计消除 246 处 DXIL 限幅，静态 ISA 从 337,748 缩至 335,432 字节，降幅为 0.686%。
- 保留现有自定义替换优先级。原始 DXIL 与替换文件需分别匹配完整 BLAKE3，同时要求计算阶段、Windows RX 7900 XTX、堆上限 999999 和游戏视图上限 606782。任一条件不满足就沿用原程序。

Opt40 的 505 帧重负载采样中，这 11 项进入排名的计算区间合计每帧 0.8732 ms。该值表示被覆盖的采样用时，实际节省量仍须测量。按帧数加权时每个窗口只计一次，多个队列的上榜区间都会计入。未上榜的执行时间不可见。

## 查看实测

开关由公共实验掩码中的数值 64（从零开始编号的第 6 位）控制。打开时从 `bin/shader-replace/opt47/` 加载变体。运行时 `Opt47 validated=11 expected=11` 表示文件校验通过。`Opt47 active hash=` 表示具体程序被选中，可能发生在预热阶段。预热和正常启动需采用相同开关。关闭时不把本组变体加入预热清单标识。

在安装目录可单独运行下列命令，生成每个程序一行的结果表。若未开启 GPU 采样，保留程序选择状态，用时留空。

```powershell
& .\checks\Measure-Opt47Shaders.ps1 -Stem (Join-Path $PWD 'logs\play-Opt47')
```

`*.shader47.csv` 中的 `selection=active` 和 `ranked=True` 同时出现，说明已选中且在重负载采样中上榜。过渡窗口和任意队列有丢样的窗口已排除。路况、相机和绘制量变化均会影响前后比较，不能把排名时长变化直接换算成平均帧率。

## 复核

在仓库根目录执行。测试只依赖 Python。完整审计需要本地 Opt38 的隔离翻译器、导出文件、AMD 工具、Opt40 缓存与原始 GPU 记录。输出放入新的私有目录。脚本不修改游戏安装或现有缓存。

```powershell
python -B rx7900xtx/opt47/shader/test_audit.py
python -B rx7900xtx/opt47/shader/audit.py --out rx7900xtx/local/opt47/recheck
Get-FileHash rx7900xtx/local/opt47/recheck/pairs47.rs, crates/larp-gpu/src/shader_replace/opt38/pairs47.rs
```

两个文件摘要应一致。只把校验通过的输出目录里的 approved 文件用于本机安装，代码仓库中只记录程序标识和摘要。
