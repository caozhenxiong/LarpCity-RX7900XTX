//! Opportunistic raw read-ahead for sequential levels archive submissions.
//! The normal file is open read-only with FILE_SHARE_READ. Reopen that exact
//! object, never a name, and scope the published bytes to its owning File.
use super::{QueuedRequest, ZLIB, store};
use larp_gpu::cardzones::latency::opt36_stream;
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const WINDOW: usize = 128 << 10;
const GAP: u64 = 4096;
const INTERVAL: Duration = Duration::from_millis(8);
static LIVE: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        LIVE.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct History {
    end: Option<u64>,
    adjacent: bool,
    requested: Option<u64>,
}

impl History {
    // Require three successive ranges with two forward gaps <=4 KiB.
    // Suppress duplicate windows even if the channel was busy.
    fn observe(&mut self, at: u64, size: usize) -> Option<u64> {
        let end = at
            .checked_add(size as u64)
            .filter(|_| (1..=WINDOW).contains(&size));
        let adjacent = self.end.is_some_and(|prev| at >= prev && at - prev <= GAP);
        let run = self.adjacent && adjacent;
        self.end = end;
        self.adjacent = adjacent && end.is_some();
        let next = end?;
        if !run
            || self
                .requested
                .is_some_and(|start| next.wrapping_sub(start) < WINDOW as u64)
        {
            return None;
        }
        self.requested = Some(next);
        Some(next)
    }
}

#[derive(Default)]
struct Chunk {
    start: u64,
    bytes: Vec<u8>,
}

impl Chunk {
    fn fill(&mut self, file: &File, start: u64, len: u64) -> bool {
        let n = len.saturating_sub(start).min(WINDOW as u64) as usize;
        self.bytes.resize(n, 0);
        if n == 0 || file.seek_read(&mut self.bytes, start).ok() != Some(n) {
            self.bytes.clear();
            return false;
        }
        self.start = start;
        true
    }

    fn range(&self, at: u64, n: usize) -> Option<&[u8]> {
        let offset = usize::try_from(at.checked_sub(self.start)?).ok()?;
        self.bytes.get(offset..offset.checked_add(n)?)
    }
}

pub(super) struct Stream {
    history: Mutex<History>,
    send: SyncSender<u64>,
    published: Arc<Mutex<Chunk>>,
}

impl Stream {
    pub(super) fn copy(&self, at: u64, out: &mut [u8]) -> bool {
        if out.is_empty() || out.len() > WINDOW || larp_gpu::stream_pressure() {
            return false;
        }
        let Ok(chunk) = self.published.try_lock() else {
            return false;
        };
        let Some(bytes) = chunk.range(at, out.len()) else {
            return false;
        };
        out.copy_from_slice(bytes);
        drop(chunk);
        opt36_stream(0, 0, out.len() as u64, 0, 0);
        true
    }
}

// Called under the storage scheduler lock in submission order. No waiting
// on the worker, no file I/O, allocations, clocks or OS memory queries.
pub(super) fn submitted(r: &QueuedRequest) {
    if r.options != ZLIB {
        return;
    }
    let Some(file) = r.file_source() else { return };
    // SAFETY: QueuedRequest holds its file reference until completion.
    let Some(stream) = &unsafe { &*file }.state.ahead else {
        return;
    };
    let Ok(mut history) = stream.history.try_lock() else {
        return;
    };
    let Some(next) = history.observe(r.offset, r.source_size as usize) else {
        return;
    };
    if larp_gpu::stream_pressure() || stream.send.try_send(next).is_err() {
        opt36_stream(0, 0, 0, 1, 0);
    } else {
        opt36_stream(1, 0, 0, 0, 0);
    }
}

fn reopen(file: &File) -> Option<File> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile,
    };
    // SAFETY: source is live. The background handle must not keep blocking
    // writes or removal if the title releases the original during a read.
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            0x8000_0000,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            0,
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: the new handle is ours alone.
    Some(unsafe { File::from_raw_handle(handle) })
}

pub(super) fn open(
    file: &File,
    seeks: Option<bool>,
    id: Option<&store::FileId>,
) -> Option<Box<Stream>> {
    static ON: OnceLock<bool> = OnceLock::new();
    if seeks != Some(false)
        || !*ON.get_or_init(|| std::env::var("LARP_OPT36_STREAM").as_deref() == Ok("1"))
        || id?.asset_path().rsplit(['/', '\\']).next() != Some("levels.rpf")
        || LIVE.swap(true, Ordering::AcqRel)
    {
        return None;
    }
    let permit = Permit;
    let source = file.try_clone().ok()?;
    let (send, receive) = sync_channel(1);
    let published = Arc::new(Mutex::new(Chunk::default()));
    let target = published.clone();
    std::thread::Builder::new()
        .name("levels read-ahead".into())
        .spawn(move || {
            let _permit = permit;
            let file = reopen(&source);
            drop(source);
            let Some((len, file)) = file.and_then(|f| Some((f.metadata().ok()?.len(), f))) else {
                opt36_stream(0, 0, 0, 0, 1);
                return;
            };
            use windows_sys::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
            };
            // SAFETY: pseudo-handle of the current background thread.
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
            }
            let mut spare = Chunk::default();
            while let Ok(at) = receive.recv() {
                if Arc::strong_count(&target) == 1 {
                    break;
                }
                if at >= len || larp_gpu::stream_pressure() {
                    opt36_stream(0, 0, 0, 1, 0);
                } else if spare.fill(&file, at, len) {
                    let n = spare.bytes.len();
                    if let Ok(mut slot) = target.lock() {
                        std::mem::swap(&mut *slot, &mut spare);
                        opt36_stream(0, n as u64, 0, 0, 0);
                    }
                } else {
                    opt36_stream(0, 0, 0, 0, 1);
                }
                std::thread::sleep(INTERVAL);
            }
        })
        .ok()?;
    Some(Box::new(Stream {
        history: Mutex::default(),
        send,
        published,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt36_only_predict_forward_runs_and_deduplicate() {
        let mut h = History::default();
        assert_eq!(h.observe(0, 100), None);
        assert_eq!(h.observe(100, 100), None);
        assert_eq!(h.observe(200 + GAP, 100), Some(300 + GAP));
        assert_eq!(h.observe(300 + GAP, 100), None);
        assert_eq!(h.observe(10, 200), None);
        assert_eq!(h.observe(210, 200), None);
        assert_eq!(h.observe(410 + GAP + 1, 10), None);
        assert_eq!(h.observe(u64::MAX, 1), None);
        assert_eq!(h.observe(0, WINDOW + 1), None);
    }

    #[test]
    fn opt36_exact_ranges_only() {
        let c = Chunk {
            start: 50,
            bytes: vec![2, 3, 5],
        };
        assert_eq!(c.range(51, 2), Some(&[3, 5][..]));
        assert_eq!(c.range(49, 2), None);
        assert_eq!(c.range(52, 2), None);
        assert_eq!(c.range(u64::MAX, 64), None);
    }

    // Replay verified physical archive order, with each prediction allowed
    // to finish. This checks byte identity, not live overlap or hit rate.
    #[test]
    #[ignore = "requires local archive and Probe-Levels.py index"]
    fn opt36_real_levels_windows() {
        let file = File::open(std::env::var_os("OPT30_LEVELS_FILE").unwrap()).unwrap();
        let reader = reopen(&file).unwrap();
        let len = file.metadata().unwrap().len();
        let index =
            std::fs::read_to_string(std::env::var_os("OPT30_LEVELS_INDEX").unwrap()).unwrap();
        let mut h = History::default();
        let mut c = Chunk::default();
        let (mut windows, mut hits, mut bytes) = (0, 0, 0);
        for line in index.lines() {
            let mut cols = line.split_whitespace();
            let at = cols.next().unwrap().parse::<u64>().unwrap();
            let n = cols.next().unwrap().parse::<usize>().unwrap();
            if let Some(raw) = c.range(at, n) {
                let mut expected = vec![0; n];
                assert_eq!(file.seek_read(&mut expected, at).unwrap(), n);
                assert!(raw == expected);
                hits += 1;
                bytes += n;
            }
            if let Some(next) = h.observe(at, n) {
                assert!(c.fill(&reader, next, len));
                windows += 1;
            }
        }
        assert!(hits > 0);
        eprintln!("Opt36 physical-order windows={windows} verified_ranges={hits} bytes={bytes}");
    }
}
