# RX 7900 XTX shader comparisons

These experiments run independently of the installed game. The profiling launcher does not apply shader edits. Keep generated DXIL, assembly, SDKs, traces, and executables outside the tracked tree.

## Reproduce a paired compilation

From the repository root in PowerShell, supply directories containing the same shader names with both .dxil and .ll extensions. These local snapshots came from the Opt10 A/B work. The inferred root signatures must agree. The synthetic graphics pipelines allow controlled comparisons, but actual in-game bindings and driver optimizations can differ.

```powershell
$work = 'rx7900xtx/local/opt13/amd'
$tools = 'rx7900xtx/opt13/amd'
$inputs = 'rx7900xtx/local/opt10'
$names = @('39f0e9aeb156a61c.Cs','2dc364df5d3278b8.Cs','8bbcbda6008eaa37.Cs',
    '6318f669e4f17d65.Ps','60aa3af524b8e3d4.Ps','59b1ba494f18c894.Ps')
$out = Join-Path $work ('repeat-' + (Get-Date -Format yyyyMMdd-HHmmss))
& "$tools/Compare-Isa.ps1" -Rga "$work/rga-2.15/rga.exe" -Baseline "$inputs/base" -Changed "$inputs/changed" -Output $out -Shaders $names
python "$tools/Report-Isa.py" $out | Set-Content -Encoding ascii "$out/summary.csv"
```

Tested using [AMD RGA 2.15](https://github.com/GPUOpen-Tools/radeon_gpu_analyzer/releases/tag/2.15), DX12, the installed driver 32.0.32015.7029 and target gfx1100. The script compiles a common root signature with DXC. The report summarizes static ISA and compiler resource counts. Neither instruction count nor VGPR count is an elapsed time or a measurement of actual occupancy.

All six programs had smaller ISA sizes after the Opt10 changes. None requested fewer VGPRs. The largest compute program, 39f0, went from 484872 to 453576 bytes at 256 VGPRs, with scratch increasing from 2512 to 2528 bytes. This motivates measuring where the running shader spends its time before rewriting large regions.

## Offline candidates

Reduce-RawMasks.py narrows read-only raw loads used only through extracts, preserving component numbering. Loop-Hints.py checks dominance and attaches LLVM loop metadata to selected backedges. Use alternative paths for every generated input. Assemble-Dxil.cpp needs a Windows C++17 build with the DXC headers. Pass a local DXC library, the generated .ll and an output .dxil to the executable. It also runs the DXIL validator. Compare to a reassembled unmodified input to control for assembler differences.

```powershell
$shader = '39f0e9aeb156a61c.Cs'
python "$tools/Reduce-RawMasks.py" "$inputs/changed/$shader.ll" "$out/narrowed.ll"
python "$tools/Loop-Hints.py" "$inputs/changed/$shader.ll" "$out/hinted.ll" --header 425 --header 414
```

The mask change left the machine instruction hash unchanged for 39f0, 6318 and 8bbc. The two loop hints also gave identical machine instructions for 39f0. Neither experiment is shipped as a runtime change. The three CSV files installed under checks/amd report the previous A/B pair, the load-mask experiment and the loop experiment.
