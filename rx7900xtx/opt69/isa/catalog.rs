//! Copy only the requested guest containers from a VICPSHD1 catalog.
//! Compile with rustc against the workspace's existing blake3 dependency.
use std::collections::BTreeMap;
use std::io::Write;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let data = std::fs::read(args.next().expect("input")).expect("read catalog");
    let dest = args.next().expect("output");
    let mut requested = BTreeMap::new();
    for arg in args {
        let key = arg.into_string().unwrap();
        assert_eq!(key.len(), 16);
        assert!(requested.insert(key, None).is_none(), "duplicate request");
    }
    assert!(!requested.is_empty() && data.starts_with(b"VICPSHD1"));
    let mut records = &data[8..];
    while !records.is_empty() {
        let size = u32::from_le_bytes(records[..4].try_into().unwrap()) as usize;
        let full = blake3::hash(&records[4..4 + size]).to_hex();
        if let Some(slot) = requested.get_mut(&full[..16]) {
            let value = (full, &records[..4 + size]);
            if let Some(existing) = slot.replace(value.clone()) {
                assert_eq!(existing, value, "ambiguous guest hash");
            }
        }
        records = &records[4 + size..];
    }
    let mut out = std::fs::File::create_new(dest).expect("new private output");
    out.write_all(&data[..8]).unwrap();
    for (key, entry) in requested {
        let (full, record) = entry.unwrap_or_else(|| panic!("missing guest {key}"));
        out.write_all(record).unwrap();
        println!("{full}");
    }
}
