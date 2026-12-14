//! Opt23 and Opt25. Never move work across Barrier calls, commands or queues.
//! The title entries have already populated the list's state and dependencies.

use super::{ACCESS_NO_ACCESS, LAYOUT_UNDEFINED, Read, SYNC_NONE, Texture, WHOLE};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, ID3D12Resource,
};
use windows::core::Interface;

static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

fn enabled() -> [bool; 2] {
    static FLAGS: OnceLock<[bool; 2]> = OnceLock::new();
    *FLAGS.get_or_init(|| {
        let flags = ["LARP_OPT23_RANGES", "LARP_OPT25_TWINS"]
            .map(|key| std::env::var(key).is_ok_and(|v| v.trim() == "1"));
        if flags.contains(&true) && crate::host::host().is_some_and(|h| h.is_amd()) {
            flags
        } else {
            [false; 2]
        }
    })
}

pub(crate) fn opt25_report(report: u64) {
    let [ranges, twins] = enabled();
    let [tex, saved, copies, joined, whole, direct, staged] =
        COUNTS.each_ref().map(|v| v.swap(0, Relaxed));
    let tag = crate::cardzones::sample::tag();
    tracing::info!(
        "{tag} ranges report={report} texture_entries={tex} texture_saved={saved} \
         twin_entries={copies} twin_saved={joined} twin_whole={whole} alias_direct={direct} \
         alias_staged={staged} ranges_on={ranges} twins_on={twins}"
    );
}

// Convert a single subresource index or a positive, bounded rectangle
// to first mip, mip count, first slice, slice count, plane, plane count.
// Whole, multi-plane, invalid and ambiguous inputs stay as originally given.
fn rectangle(sub: [u32; 6], [mips, slices, planes]: [u32; 3]) -> Option<[u32; 6]> {
    if planes != 1 || mips == 0 || slices == 0 || sub[0] == u32::MAX {
        return None;
    }
    let [m, n, s, k, p, q] = sub;
    if n == 0 {
        return (m / mips < slices).then_some([m % mips, 1, m / mips, 1, 0, 1]);
    }
    (p == 0 && q == 1 && k > 0 && m.checked_add(n)? <= mips && s.checked_add(k)? <= slices)
        .then_some(sub)
}

// A union only along one axis. No gaps, overlap, reordering or wrap-around.
fn join(a: [u32; 6], b: [u32; 6], shape: [u32; 3]) -> Option<[u32; 6]> {
    let [m, n, s, k, _, _] = rectangle(a, shape)?;
    let [u, v, w, x, _, _] = rectangle(b, shape)?;
    if (s, k) == (w, x) && m + n == u {
        Some([m, n + v, s, k, 0, 1])
    } else if (m, n) == (u, v) && s + k == w {
        Some([m, n, s, k + x, 0, 1])
    } else {
        None
    }
}

fn both(a:[u32;6],b:[u32;6],shape:[u32;3],extended:bool)->Option<[u32;6]> {
    join(a,b,shape).or_else(|| {
        if !extended {return None;}
        let rect=join(b,a,shape)?;
        crate::opt40::tally(19,1);
        Some(rect)
    })
}

fn matching(a: &Texture, b: &Texture) -> bool {
    const SPLIT: u32 = 0x8000_0000;
    a.resource == b.resource
        && !a.resource.is_null()
        && a.flags == 0
        && b.flags == 0
        && a.sync == b.sync
        && a.layout == b.layout
        && a.access == b.access
        && !a.layout.contains(&LAYOUT_UNDEFINED)
        && !a.access.contains(&ACCESS_NO_ACCESS)
        && a.sync.iter().all(|&s| s != SYNC_NONE && s & SPLIT == 0)
}

// CopyResource requires identical dimensions and a compatible type group.
// The only cross-family exception here is the documented 1:1 R32_UINT to
// R9G9B9E5_SHAREDEXP reinterpret copy (the title's packed lighting alias).
fn compatible(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC, lighting: bool) -> bool {
    if a.Dimension != b.Dimension
        || !matches!(
            a.Dimension,
            D3D12_RESOURCE_DIMENSION_TEXTURE2D | D3D12_RESOURCE_DIMENSION_TEXTURE3D
        )
        || a.Width != b.Width
        || a.Height != b.Height
        || a.DepthOrArraySize != b.DepthOrArraySize
        || a.MipLevels == 0
        || a.MipLevels != b.MipLevels
        || a.SampleDesc.Count != 1
        || b.SampleDesc.Count != 1
        || a.SampleDesc.Quality != b.SampleDesc.Quality
    {
        return false;
    }
    let pair = (a.Format.0 as u32, b.Format.0 as u32);
    if lighting {
        pair == (42, 67)
            && (a.Flags.0 | b.Flags.0) & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 == 0
            && u32::from(a.MipLevels)
                * (if a.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
                    1
                } else {
                    u32::from(a.DepthOrArraySize)
                })
                <= crate::texture::ALIAS_PARTS
    } else {
        matches!(pair, (39 | 40, 39) | (53 | 55, 53))
    }
}

fn can_copy(from: &ID3D12Resource, to: &ID3D12Resource, lighting: bool) -> bool {
    if from.as_raw() == to.as_raw() {
        return false;
    }
    // SAFETY: both resources are held by the caller throughout the queries.
    let (a, b) = unsafe { (from.GetDesc(), to.GetDesc()) };
    compatible(&a, &b, lighting)
}

pub(crate) fn direct_alias(from: &ID3D12Resource, to: &ID3D12Resource) -> bool {
    enabled()[1] && can_copy(from, to, true)
}

pub(crate) fn note_alias(direct: bool) {
    if enabled()[1] {
        COUNTS[if direct { 5 } else { 6 }].fetch_add(1, Relaxed);
    }
}

pub(super) fn compact(read: &mut Read) {
    if read.textures.len() < 2 && read.twins.is_empty() {
        return;
    }
    let [ranges, twins] = enabled();
    if ranges && read.textures.len() >= 2 {
        let count = read.textures.len();
        let extended=crate::opt40::batch();
        let mut out = 1;
        for i in 1..count {
            let (a, b) = (&read.textures[out - 1], &read.textures[i]);
            if matching(a, b)
                && let Some(sub) = both(a.sub, b.sub, read.copies[read.says[i].0].shape(),extended)
            {
                read.textures[out - 1].sub = sub;
                // Adjacent complete rows can now form a single rectangle.
                // All successful joins retain the resource of original entry i.
                while extended && out>=2 {
                    let (x,y)=(&read.textures[out-2],&read.textures[out-1]);
                    if !matching(x,y) {break;}
                    let Some(rect)=both(x.sub,y.sub,read.copies[read.says[i].0].shape(),true)
                        else {break;};
                    out-=1;
                    read.textures[out-1].sub=rect;
                    crate::opt40::tally(18,1);
                }
            } else {
                if out != i {
                    read.textures[out] = *b;
                }
                out += 1;
            }
        }
        read.textures.truncate(out);
        COUNTS[0].fetch_add(count as u64, Relaxed);
        if count > out {
            COUNTS[1].fetch_add((count - out) as u64, Relaxed);
        }
    }
    if twins && !read.twins.is_empty() {
        let count = read.twins.len();
        // Twin lists are emitted either wholly before or wholly after this
        // call. Never fuse stencil transfers or the special depth draw.
        read.twins
            .dedup_by(|(dir, i, twin, sub), (previous, j, prior, kept)| {
                if dir != previous
                    || i != j
                    || !Arc::ptr_eq(twin, prior)
                    || twin.through.is_some()
                    || twin.plane.is_some()
                {
                    return false;
                }
                let shape = read.copies[*i].shape();
                if shape != twin.colour.shape() || shape[2] != 1 {
                    return false;
                }
                // Exactly repeated transfer with no intervening command.
                if kept == sub && (*sub == WHOLE || rectangle(*sub, shape).is_some()) {
                    return true;
                }
                let Some(range) = join(*kept, *sub, shape) else {
                    return false;
                };
                *kept = range;
                true
            });
        let mut whole = 0u64;
        for (_, at, twin, sub) in &mut read.twins {
            let depth = &read.copies[*at];
            let [m, s, p] = depth.shape();
            if p == 1
                && (m > 1 || s > 1)
                && *sub == [0, m, 0, s, 0, 1]
                && twin.through.is_none()
                && twin.plane.is_none()
                && twin.colour.shape() == [m, s, 1]
                && can_copy(&depth.texture, &twin.colour.texture, false)
            {
                *sub = WHOLE;
                whole += 1;
            }
        }
        COUNTS[2].fetch_add(count as u64, Relaxed);
        if count > read.twins.len() {
            COUNTS[3].fetch_add((count - read.twins.len()) as u64, Relaxed);
        }
        if whole > 0 {
            COUNTS[4].fetch_add(whole, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    #[test]
    fn opt39_only_adjacent_rows_coalesce_in_reverse() {
        let s=[2,2,1];
        let f=|i| [i,0,0,0,0,0];
        assert!(both(f(1),f(0),s,false).is_none());
        let a=both(f(3),f(2),s,true).unwrap();
        let b=both(f(1),f(0),s,true).unwrap();
        assert_eq!(both(a,b,s,true),Some([0,2,0,2,0,1]));
        assert!(both(a,a,s,true).is_none());
        assert!(both(f(1),f(2),s,true).is_none());
        assert!(both(f(1),f(0),[2,2,2],true).is_none());
    }

    #[test]
    fn opt23_union_preserves_each_subresource_even_across_indexed_slices() {
        let shape = [4, 3, 1];
        let mut all = Vec::new();
        for slice in 0..3 {
            for mip in 0..4 {
                all.push([slice * 4 + mip, 0, 0, 0, 0, 0]);
                for m in 1..=4 - mip {
                    for s in 1..=3 - slice {
                        all.push([mip, m, slice, s, 0, 1]);
                    }
                }
            }
        }
        let mask = |sub| {
            let [m, n, s, k, _, _] = rectangle(sub, shape).unwrap();
            let mut bits = 0u32;
            for layer in s..s + k {
                for level in m..m + n {
                    bits |= 1 << (layer * 4 + level);
                }
            }
            bits
        };
        let mut accepted = 0;
        for &a in &all {
            for &b in &all {
                if let Some(merged) = join(a, b, shape) {
                    assert_eq!(mask(a) & mask(b), 0);
                    assert_eq!(mask(merged), mask(a) | mask(b));
                    accepted += 1;
                }
            }
        }
        assert!(accepted > 0);
        let index = |n| [n, 0, 0, 0, 0, 0];
        assert_eq!(join(index(0), index(1), shape), Some([0, 2, 0, 1, 0, 1]));
        assert_eq!(join(index(3), index(4), shape), None);
        assert_eq!(join(index(0), index(4), shape), Some([0, 1, 0, 2, 0, 1]));
        for invalid in [
            WHOLE,
            index(12),
            [1, u32::MAX, 0, 1, 0, 1],
            [0, 1, 1, 0, 0, 1],
        ] {
            assert_eq!(rectangle(invalid, shape), None);
        }
        assert_eq!(join(index(0), index(1), [4, 3, 2]), None);
    }

    #[test]
    fn opt23_barrier_identity_and_scopes_are_mandatory() {
        let a = Texture {
            sync: [1, 1],
            access: [8, 128],
            layout: [2, 1],
            resource: std::ptr::dangling_mut(),
            sub: [0; 6],
            flags: 0,
        };
        assert!(matching(&a, &a));
        for b in [
            Texture { flags: 1, ..a },
            Texture {
                access: [8, 0],
                ..a
            },
            Texture {
                sync: [1, 128],
                ..a
            },
            Texture {
                layout: [2, 3],
                ..a
            },
            Texture {
                resource: std::ptr::null_mut(),
                ..a
            },
        ] {
            assert!(!matching(&a, &b));
        }
        for b in [
            Texture {
                sync: [1, 0x8000_0000],
                ..a
            },
            Texture {
                layout: [LAYOUT_UNDEFINED, 3],
                ..a
            },
            Texture {
                access: [8, ACCESS_NO_ACCESS],
                ..a
            },
        ] {
            assert!(!matching(&b, &b));
        }
    }

    #[test]
    fn opt25_only_documented_format_pairs_with_matching_sizes() {
        let desc = |format| {
            let mut d = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Format: DXGI_FORMAT(format),
                MipLevels: 4,
                Width: 256,
                Height: 128,
                DepthOrArraySize: 6,
                ..Default::default()
            };
            d.SampleDesc.Count = 1;
            d
        };
        let (a, b) = (desc(42), desc(67));
        assert!(compatible(&a, &b, true));
        assert!(!compatible(&a, &b, false));
        assert!(!compatible(&b, &a, true));
        assert!(!compatible(&desc(41), &b, true));
        assert!(compatible(&desc(40), &desc(39), false));
        assert!(compatible(&desc(55), &desc(53), false));
        assert!(!compatible(&desc(40), &desc(53), false));
        for other in [
            D3D12_RESOURCE_DESC { Width: 128, ..b },
            D3D12_RESOURCE_DESC {
                DepthOrArraySize: 5,
                ..b
            },
            D3D12_RESOURCE_DESC { MipLevels: 1, ..b },
            D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                ..b
            },
            D3D12_RESOURCE_DESC {
                Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                ..b
            },
        ] {
            assert!(!compatible(&a, &other, true));
        }
        let mut multi = b;
        multi.SampleDesc.Count = 2;
        assert!(!compatible(&a, &multi, true));
    }
}
