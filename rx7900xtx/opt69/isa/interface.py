"""Compute root layout for the sampled Opt67 VSH1 subset. Fail closed on unknowns."""
import io
import re
import struct

from capture import check


def static_sampler(index, words):
    kind, x, y, z, bias, aniso, compare, border, minlod, maxlod = words
    check((bias, aniso, border, minlod, maxlod) == (0, 1, 0, 0, 0x41400000), "unknown sampler settings")
    address = {1: "WRAP", 3: "CLAMP", 4: "BORDER"}
    filt = {0: "MIN_MAG_MIP_POINT", 20: "MIN_MAG_LINEAR_MIP_POINT",
            21: "MIN_MAG_MIP_LINEAR", 149: "COMPARISON_MIN_MAG_MIP_LINEAR"}[kind]
    test = {1: "NEVER", 4: "LESS_EQUAL"}[compare]
    return (f"StaticSampler(s{index}, filter=FILTER_{filt}, addressU=TEXTURE_ADDRESS_{address[x]}, "
            f"addressV=TEXTURE_ADDRESS_{address[y]}, addressW=TEXTURE_ADDRESS_{address[z]}, "
            f"mipLODBias=0, maxAnisotropy=1, comparisonFunc=COMPARISON_{test}, "
            "borderColor=STATIC_BORDER_COLOR_TRANSPARENT_BLACK, minLOD=0, maxLOD=12)")


def root_signature(metadata, views):
    # shader_cache::encode and HostShader::user_data_dwords. The rest of the
    # metadata is already covered by byte-for-byte comparison of the VSH1 entry.
    s = io.BytesIO(metadata)

    def word():
        return struct.unpack("<I", s.read(4))[0]

    def records(width):
        return [struct.unpack("<" + "I"*width, s.read(width*4)) for _ in range(word())]

    user, samplers, static = records(4), records(4), records(10)
    check(len(static) == len(samplers), "unexpected sampler layout")
    cbvs, srvs, uavs = [[s.read(1)[0] for _ in range(word())] for _ in range(3)]
    # shader_replace::with_views. View k is SRV 248+k. Positions add three UAVs.
    for fields in views:
        check(len(fields) == 3 or (len(fields) == 4 and fields[3] == "positions"), "invalid structure view")
        k, slot, dword = map(int, fields[:3])
        check(0 <= k < 4, "unsupported structure view index")
        root = 6 + 0x105 + k
        matches = [(v[1], v[3]) for v in user if v[2] == root]
        if matches:
            check(matches == [(slot, dword)], "incompatible structure view")
        else:
            user.append((1 + max(u[0] for u in user), slot, root, dword))
        if 248 + k not in srvs:
            srvs.append(248 + k)
        if len(fields) == 4:
            for reg in [248 + k, 254, 252]:
                if reg not in uavs:
                    uavs.append(reg)
    # pipeline/host.rs: CS has no IA flag. t252 (SLOT_TABLES) is a
    # bounded table. Preserve the converter's slot order, not DXC's sort order.
    dwords = ((max(u[0] for u in user) + 4) // 4) * 4
    parts = ["RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED | SAMPLER_HEAP_DIRECTLY_INDEXED)",
             f"RootConstants(num32BitConstants={dwords}, b0)"]
    for kind, prefix, registers in [("CBV", "b", cbvs), ("SRV", "t", srvs), ("UAV", "u", uavs)]:
        for slot in registers:
            binding = f"{prefix}{slot}, space=1"
            if (prefix == "t" and slot == 252) or (prefix == "u" and slot not in range(248, 255)):
                parts.append(f"DescriptorTable({kind}({binding}, numDescriptors=1, offset=0, "
                             "flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE))")
            else:
                parts.append(f"{kind}({binding}, flags=DATA_VOLATILE)")
    parts.extend(static_sampler(i, v) for i, v in enumerate(static))
    return '#define ROOT_SIG "' + ", ".join(parts) + '"\n'


def contract(text):
    check("; Compute Shader" in text, "not a compute shader")
    thread, = re.findall(r"^; NumThreads=\((\d+,\d+,\d+)\)$", text, re.M)
    if "; MinimumExpectedWaveLaneCount: 0\n; MaximumExpectedWaveLaneCount: 4294967295" in text:
        wave = "unconstrained"
    else:
        wave, = re.findall(r"^; WaveSize=(32|64)$", text, re.M)
    model, = re.findall(r'!\{!"cs", i32 (\d+), i32 (\d+)\}', text)
    preamble, table = text.split("; Resource Bindings:\n")
    binding = table.split("\ntarget datalayout", 1)[0]
    check("HLSL Bind" in binding and "cb0" in binding, "missing DXIL resources")
    # Shader hash may differ. Preserve the rest of the reflected contract.
    layout = re.sub(r"^; shader hash: .*$", "", preamble, flags=re.M) + binding
    return thread.replace(",", "x"), wave, model, layout


def noncode(blob):
    check(blob[:4] == b"DXBC", "bad container magic")
    size, count = struct.unpack_from("<II", blob, 24)
    check(size == len(blob) and 0 < count <= 32, "bad container size")
    parts = {}
    for at in struct.unpack_from("<" + "I" * count, blob, 32):
        tag, n = struct.unpack_from("<4sI", blob, at)
        check(tag not in parts and at + 8 + n <= size and at >= 32 + 4 * count, "bad DXBC part")
        parts[tag] = blob[at + 8:at + 8 + n]
    check(parts.pop(b"DXIL", None) and b"PSV0" in parts, "expected DXIL and PSV0")
    return parts
