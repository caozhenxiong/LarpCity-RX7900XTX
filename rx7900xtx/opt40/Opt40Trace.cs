// .NET Framework / Windows PowerShell 5.1. Local Opt40 traces only.
// One query per second. English PDH paths work with localized counter names.
// GPU values are per process, max over engines of each type. Other counters
// (including page-ins and logical CPU use) describe the whole machine.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.IO;

namespace Opt40Trace {
    public sealed class Probe : IDisposable {
        const uint DoubleFmt = 0x200;
        const double MiB = 1048576.0;
        static readonly CultureInfo inv = CultureInfo.InvariantCulture;
        [DllImport("pdh.dll", CharSet=CharSet.Unicode)]
        static extern uint PdhOpenQueryW(string file, IntPtr token, out IntPtr q);
        [DllImport("pdh.dll", CharSet=CharSet.Unicode)]
        static extern uint PdhAddEnglishCounterW(IntPtr q, string path, IntPtr token, out IntPtr c);
        [DllImport("pdh.dll")] static extern uint PdhCollectQueryData(IntPtr q);
        [DllImport("pdh.dll")] static extern uint PdhCloseQuery(IntPtr q);
        [StructLayout(LayoutKind.Sequential)]
        struct Value { public uint status; public double value; }
        [DllImport("pdh.dll")] static extern uint PdhGetFormattedCounterValue(IntPtr c, uint fmt, IntPtr type, out Value v);
        [DllImport("pdh.dll", CharSet=CharSet.Unicode)]
        static extern uint PdhGetFormattedCounterArrayW(IntPtr c, uint fmt, ref uint bytes, out uint count, IntPtr data);
        [StructLayout(LayoutKind.Sequential)]
        struct Row { public IntPtr name; public Value data; }
        [StructLayout(LayoutKind.Sequential)]
        struct IO { public ulong reads, writes, other, readBytes, writeBytes, otherBytes; }
        [DllImport("kernel32.dll")] static extern bool GetProcessIoCounters(IntPtr proc, out IO io);

        IntPtr query, gpu, dedicated, shared;
        readonly IntPtr[] mem, cpus;
        readonly Process game;
        readonly string prefix;
        readonly Stopwatch clock = Stopwatch.StartNew();
        double last, cpuLast, ioLast;
        public const string Header = "utc,intervalSec,processPrivateMiB,processWorkingSetMiB,processCpuCores,processReadMiBps,commitMiB,limitMiB,marginMiB,availMiB,systemPagesInputSec,systemPagesOutputSec,systemDiskReadMiBps,systemDiskWriteMiBps,systemReadyThreads,systemLP0to11AvgPct,systemLP0to11PeakPct,systemLP12to19AvgPct,game3DPeakPct,gameCopyPeakPct,gameComputePeakPct,gameDedicatedMiB,gameSharedMiB";

        IntPtr Add(string path) {
            IntPtr c;
            return PdhAddEnglishCounterW(query, path, IntPtr.Zero, out c) == 0 ? c : IntPtr.Zero;
        }
        static double Number(IntPtr c) {
            Value v;
            if (c == IntPtr.Zero || PdhGetFormattedCounterValue(c,DoubleFmt,IntPtr.Zero,out v)!=0 || v.status>1) return Double.NaN;
            return v.value;
        }
        static string Fmt(double d) { return Double.IsNaN(d) ? "" : d.ToString("0.###",inv); }
        static double Max(double a, double b) { return Double.IsNaN(a) ? b : Math.Max(a,b); }
        double ReadMiB() {
            IO io;
            return GetProcessIoCounters(game.Handle, out io) ? io.readBytes / MiB : Double.NaN;
        }
        public Probe(Process p) {
            game=p;
            prefix="pid_"+p.Id.ToString(inv)+"_";
            cpuLast=game.TotalProcessorTime.TotalSeconds;
            ioLast=ReadMiB();
            if (PdhOpenQueryW(null,IntPtr.Zero,out query)!=0) throw new InvalidOperationException("PDH not available");
            try {
                mem=new IntPtr[] {
                    Add(@"\Memory\Committed Bytes"),Add(@"\Memory\Commit Limit"),Add(@"\Memory\Available MBytes"),
                    Add(@"\Memory\Pages Input/sec"),Add(@"\Memory\Pages Output/sec"),
                    Add(@"\PhysicalDisk(_Total)\Disk Read Bytes/sec"),Add(@"\PhysicalDisk(_Total)\Disk Write Bytes/sec"),
                    Add(@"\System\Processor Queue Length") };
                cpus=new IntPtr[Math.Min(Environment.ProcessorCount,20)];
                for(int i=0;i<cpus.Length;i++) cpus[i]=Add(@"\Processor Information(0,"+i+@")\% Processor Time");
                dedicated=Add(@"\GPU Process Memory(*)\Dedicated Usage");
                shared=Add(@"\GPU Process Memory(*)\Shared Usage");
                gpu=Add(@"\GPU Engine(*)\Utilization Percentage");
                PdhCollectQueryData(query);
                last=clock.Elapsed.TotalSeconds;
                cpuLast=game.TotalProcessorTime.TotalSeconds;
                ioLast=ReadMiB();
            } catch { Dispose(); throw; }
        }
        void Engines(ref double gfx,ref double copy,ref double compute) {
            if(gpu==IntPtr.Zero) return;
            uint size=0, count;
            PdhGetFormattedCounterArrayW(gpu,DoubleFmt,ref size,out count,IntPtr.Zero);
            if(size==0 || size>16777216) return;
            int stride=Marshal.SizeOf(typeof(Row));
            IntPtr data=Marshal.AllocHGlobal((int)size);
            try {
                if(PdhGetFormattedCounterArrayW(gpu,DoubleFmt,ref size,out count,data)!=0 || count>size/stride) return;
                for(int i=0;i<count;i++) {
                    Row row=(Row)Marshal.PtrToStructure(IntPtr.Add(data,i*stride),typeof(Row));
                    if(row.data.status>1 || row.name==IntPtr.Zero) continue;
                    string n=Marshal.PtrToStringUni(row.name);
                    if(!n.StartsWith(prefix,StringComparison.OrdinalIgnoreCase)) continue;
                    if(n.EndsWith("_engtype_3D",StringComparison.OrdinalIgnoreCase)) gfx=Max(gfx,row.data.value);
                    else if(n.EndsWith("_engtype_Copy",StringComparison.OrdinalIgnoreCase)) copy=Max(copy,row.data.value);
                    else if(n.IndexOf("_engtype_Compute",StringComparison.OrdinalIgnoreCase)>=0) compute=Max(compute,row.data.value);
                }
            } finally { Marshal.FreeHGlobal(data); }
        }
        // WDDM per-process memory summed across matching adapters.
        // An absent or invalid instance remains blank, never a false zero.
        double Usage(IntPtr counter) {
            if(counter==IntPtr.Zero) return Double.NaN;
            uint size=0, count;
            PdhGetFormattedCounterArrayW(counter, DoubleFmt, ref size, out count, IntPtr.Zero);
            if(size==0 || size>16777216) return Double.NaN;
            int stride=Marshal.SizeOf(typeof(Row));
            IntPtr data=Marshal.AllocHGlobal((int)size);
            double sum=0;
            bool found=false;
            try {
                if(PdhGetFormattedCounterArrayW(counter, DoubleFmt, ref size, out count, data)!=0 || count>size/stride) return Double.NaN;
                for(int i=0;i<count;i++) {
                    Row row=(Row)Marshal.PtrToStructure(IntPtr.Add(data,i*stride),typeof(Row));
                    if(row.data.status>1 || row.name==IntPtr.Zero || row.data.value<0) continue;
                    if(!Marshal.PtrToStringUni(row.name).StartsWith(prefix,StringComparison.OrdinalIgnoreCase)) continue;
                    sum+=row.data.value;
                    found=true;
                }
                return found ? sum/MiB : Double.NaN;
            } finally { Marshal.FreeHGlobal(data); }
        }
        public string Sample() {
            if(PdhCollectQueryData(query)!=0) return null;
            string utc=DateTime.UtcNow.ToString("yyyy-MM-ddTHH:mm:ss.fffZ",inv);
            double now=clock.Elapsed.TotalSeconds, dt=now-last;
            if(dt<=0) return null;
            game.Refresh();
            if(game.HasExited) return null;
            double cpu=game.TotalProcessorTime.TotalSeconds, io=ReadMiB();
            double commit=Number(mem[0])/MiB, limit=Number(mem[1])/MiB;
            double p=0,e=0, peak=Double.NaN, gfx=Double.NaN, copy=Double.NaN, compute=Double.NaN;
            int pc=0,ec=0;
            for(int i=0;i<cpus.Length;i++) {
                double v=Number(cpus[i]);
                if(Double.IsNaN(v)) continue;
                if(i<12) { p+=v; pc++; peak=Max(peak,v); } else { e+=v; ec++; }
            }
            Engines(ref gfx,ref copy,ref compute);
            double[] vals={dt,game.PrivateMemorySize64/MiB,game.WorkingSet64/MiB,(cpu-cpuLast)/dt,(io-ioLast)/dt,
                commit,limit,limit-commit,Number(mem[2]),Number(mem[3]),Number(mem[4]),Number(mem[5])/MiB,
                Number(mem[6])/MiB,Number(mem[7]),p/pc,peak,e/ec,gfx,copy,compute,Usage(dedicated),Usage(shared)};
            last=now; cpuLast=cpu; ioLast=io;
            return utc+","+String.Join(",",Array.ConvertAll(vals,Fmt));
        }
        public void Dispose() { if(query!=IntPtr.Zero) { PdhCloseQuery(query); query=IntPtr.Zero; } }
    }
}
