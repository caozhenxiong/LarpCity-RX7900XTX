# Opt38 离线计算着色器验证

运行时沿用 Opt24 的 Windows RX 7900 XTX 适配器检查。设置 `LARP_OPT38_DXIL=1` 后，程序读取 `bin/shader-replace/opt38/<key>.compute.dxil`。禁用用 `LARP_OPT38_DXIL=0`，保留 Opt24，自定义替换和 `LARP_NATIVE_SHADERS` 优先。重新启动后生效。

只有原始 DXIL 和候选 DXIL 的完整 BLAKE3、计算阶段、硬件、堆上限 999999 和游戏视图上限 606782 全部匹配时才替换字节码。保留翻译器的原始元数据、着色器缓存和游戏资源。管线预热清单会识别启用中的变体集合。

- `Opt38 validated=56 expected=56` 表示通过载入校验，尚不能证明实际命中。
- `Opt38 active hash=... metadata=preserved` 表示该程序已换用变体。预热时也可能打印，评估效果需结合游玩窗口的 GPU 记录。
- `Opt38 original retained` 表示检查未通过，继续用原始程序。

## 本机结果

Opt25 和 Opt30 的稳定采样窗口合并得到 109 个计算程序。排除 21 个已有替换或受保护的程序后，从 Opt30 的 `cache/pipelines/created-shaders.bin` 重译 88 个程序。原始翻译与 Opt19 独立导出记录一致。AMD RGA 2.15 对 gfx1100 逐对生成 ISA，27 个缩减不足 1%，5 个寄存器指标变差，保留其原始代码。其余 56 个通过第二次独立重译及 Windows SDK 10.0.26100.0 DXIL 验证。

56 个程序合计去掉 3061 处已证明恒等的无符号地址限幅。静态 ISA 从 2360080 降到 2328528 字节，缩减 1.337%。Opt30 中这批程序的上榜计算区间合计每帧 1.9756 ms，占上榜计算时间 28.86%。这是优化前的采样覆盖范围。实际每帧节省时间、平均帧率和 1% Low 需另行测量。

## 离线复核

仓库根目录下运行。需要本机的 Opt30、Opt19 导出记录、已安装的 AMD RGA、Windows SDK 和 Rust 工具链。已有结果可直接执行第一组命令。不要开启 Python 的 `-O`。

```powershell
$tool = "rx7900xtx/opt40/shader"
python -B "$tool/test_verify.py"
python -B "$tool/summary.py"
```

重建需要全新私有工作目录 `rx7900xtx/local/opt40/shader`。工具保留旧产物，发现已存在的翻译器副本将中止准备步骤。每一步成功后再继续。最后的 generate.py 仅根据已验证记录写入源代码中的 opt38/pairs.rs，需随后编译。二进制产物保留在私人工作目录，安装时仅使用 approved 目录下的文件。

```powershell
python -B "$tool/prepare.py"
& "$tool/compare.ps1" -Variant address
python -B "$tool/analyse.py"
python -B "$tool/verify.py"
python -B "$tool/interface.py"
python -B "$tool/generate.py"
python -B "$tool/summary.py"
```

1. `rank.csv` 按观测窗口帧数加权，缺失的排名按零计入。只统计无丢样的非过渡计算区间。
2. `pairs.csv` 记录两侧 SHA256、GPU 目标、波前宽度、寄存器和 ISA 统计。候选只在隔离副本运行一次原有 Opt09 地址变换和死代码消除。
3. `selection.csv` 记录每个候选的判定。验证器独立证明原始地址上界不超过 0x7fffffc0，再消除该恒等限幅并重新编号。其余 DXIL 文本、控制流和非代码容器块必须一致。拒绝波前宽度或 LDS 改变、寄存器用量或临时存储指标上升。
4. `runtime.csv` 记录两侧完整摘要。interface.py 在去掉字节码后逐对比较翻译器元数据，任意不同都会终止。表中 same_slots 只指原始视图与假设所有表项都使用的稠密布局是否相同，与变体间比较无关。
