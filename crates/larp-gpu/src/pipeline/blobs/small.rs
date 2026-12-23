//! A disposable, process-local read cache for tiny Windows driver blobs.
//! Populate it with one sequential read, never by opening thousands of
//! loose files during play. The ordinary files remain authoritative.
use super::{HEADER, path_of, valid_entry};
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, UNIX_EPOCH};

pub(super) const FILE: &str = "small-blobs-v1.bin";
const MAGIC: &[u8; 8] = b"LARPPS01";
const PREFIX: usize = MAGIC.len() + 32;
const MAX_ROWS: usize = 96 * 1024;
// Full lowercase name, write stamp in ns, unmodified VICBLOB1 entry, zero padding.
const ROW: usize = 32 + 8 + 1024;

fn hex(s: &[u8]) -> bool {
    s.iter()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn digest(dir: &Path) -> Option<blake3::Hasher> {
    let scope = dir.file_name()?.to_str()?;
    let (adapter, driver) = scope
        .strip_prefix("blobs-windows-v1-")?
        .strip_suffix("-plain")?
        .split_once('-')?;
    if adapter.len() != 64
        || driver.len() != 16
        || !hex(adapter.as_bytes())
        || !hex(driver.as_bytes())
    {
        return None;
    }
    let mut h = blake3::Hasher::new();
    h.update(MAGIC).update(scope.as_bytes());
    Some(h)
}

fn stamp(meta: &Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .try_into()
        .ok()
}

// The bytes are opaque. Use the first validated payload as a dictionary,
// never assume a driver layout. Each other row stores the exact middle
// slice needed to reconstruct it, or the whole value for another size.
#[derive(Default)]
struct Payloads {
    base: Vec<u8>,
    changes: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Span {
    stamp: u64,
    offset: u32,
    start: u16,
    size: u16,
    len: u16,
    confirmed: bool,
}

impl Payloads {
    fn push(&mut self, data: &[u8], stamp: u64) -> Option<Span> {
        if self.base.is_empty() {
            self.base.extend_from_slice(data);
        }
        let (start, end) = if self.base.len() == data.len() {
            let first = data.iter().zip(&self.base).position(|(a, b)| a != b);
            match first {
                Some(i) => {
                    let last = data.iter().zip(&self.base).rposition(|(a, b)| a != b)?;
                    (i, last + 1)
                }
                None => (0, 0),
            }
        } else {
            (0, data.len())
        };
        let change = &data[start..end];
        self.changes.try_reserve(change.len()).ok()?;
        // At most MAX_ROWS * ROW bytes in total, each row shorter than 1 KiB.
        let span = Span {
            stamp,
            offset: self.changes.len() as u32,
            start: start as u16,
            size: change.len() as u16,
            len: data.len() as u16,
            confirmed: false,
        };
        self.changes.extend_from_slice(change);
        Some(span)
    }

    fn decode(&self, span: &Span) -> Arc<[u8]> {
        let start = span.start as usize;
        let size = span.size as usize;
        let off = span.offset as usize;
        let bytes = &self.changes[off..off + size];
        if size == span.len as usize {
            return Arc::from(bytes);
        }
        let mut copy = [0; ROW - 40 - HEADER];
        let value = &mut copy[..self.base.len()];
        value.copy_from_slice(&self.base);
        value[start..start + size].copy_from_slice(bytes);
        Arc::from(&*value)
    }
}

impl Span {
    fn matches(&self, meta: &Metadata) -> bool {
        meta.is_file()
            && meta.len() == (self.len as usize + HEADER) as u64
            && stamp(meta) == Some(self.stamp)
    }
}

pub(super) struct Entry {
    span: Span,
    payloads: Arc<Payloads>,
}

impl Entry {
    // Warmup already asked for the loose file's metadata before passing
    // over a recipe. A resident PSO can reach us without that check.
    pub(super) fn checked(self, dir: &Path, name: &str) -> Option<Arc<[u8]>> {
        (self.span.confirmed
            || std::fs::metadata(path_of(dir, name)).is_ok_and(|m| self.span.matches(&m)))
        .then(|| self.payloads.decode(&self.span))
    }
}

struct Table {
    spans: HashMap<[u8; 32], Span>,
    payloads: Arc<Payloads>,
}

impl Table {
    // Conservative bucket estimate, including controls and alignment.
    // Count allocated capacity, not just the bytes still in use.
    fn reserved(&self) -> usize {
        self.spans.capacity().next_power_of_two() * (std::mem::size_of::<([u8; 32], Span)>() + 2)
            + self.payloads.base.capacity()
            + self.payloads.changes.capacity()
            + 4096
    }
}

fn load(dir: &Path) -> Option<Table> {
    let mut hash = digest(dir)?;
    let file = File::open(dir.join(FILE)).ok()?;
    let size = usize::try_from(file.metadata().ok()?.len())
        .ok()?
        .checked_sub(PREFIX)?;
    if !size.is_multiple_of(ROW) || !(1..=MAX_ROWS).contains(&(size / ROW)) {
        return None;
    }
    let mut stream = BufReader::with_capacity(256 << 10, file);
    let mut prefix = [0; PREFIX];
    stream.read_exact(&mut prefix).ok()?;
    if &prefix[..8] != MAGIC {
        return None;
    }
    let mut entries = HashMap::new();
    entries.try_reserve(size / ROW).ok()?;
    let mut payloads = Payloads::default();
    payloads.changes.try_reserve_exact((size / ROW) * 64).ok()?;
    let mut row = [0; ROW];
    for _ in 0..size / ROW {
        stream.read_exact(&mut row).ok()?;
        hash.update(&row);
        let name: [u8; 32] = row[..32].try_into().ok()?;
        let stamp = u64::from_le_bytes(row[32..40].try_into().ok()?);
        let len = u64::from_le_bytes(row[48..56].try_into().ok()?);
        if !hex(&name) || len > (ROW - 40 - HEADER) as u64 {
            return None;
        }
        let bytes = &row[40..40 + HEADER + len as usize];
        if !valid_entry(bytes) {
            return None;
        }
        let entry = payloads.push(&bytes[HEADER..], stamp)?;
        if entries.insert(name, entry).is_some() {
            return None;
        }
    }
    (hash.finalize().as_bytes() == &prefix[8..]).then(|| Table {
        spans: entries,
        payloads: Arc::new(payloads),
    })
}

#[derive(Default)]
pub(super) struct Pool(OnceLock<Mutex<Option<Table>>>);

impl Pool {
    pub(super) fn load(&self, dir: &Path) {
        let start = Instant::now();
        if let Some(table) = load(dir) {
            let count = table.spans.len();
            let reserved_bytes = table.reserved();
            let changed_bytes = table.payloads.changes.len();
            if self.0.set(Mutex::new(Some(table))).is_ok() {
                tracing::info!(
                    count,
                    reserved_bytes,
                    changed_bytes,
                    ms = start.elapsed().as_millis() as u64,
                    "pipeline blobs: small entries loaded"
                );
            }
        }
    }

    pub(super) fn get(&self, name: &str) -> Option<Entry> {
        let lock = self.0.get()?.lock().ok()?;
        let table = lock.as_ref()?;
        Some(Entry {
            span: *table.spans.get(name.as_bytes())?,
            payloads: table.payloads.clone(),
        })
    }

    pub(super) fn observe(&self, name: &str, meta: Option<&Metadata>) {
        let Some(pool) = self.0.get() else { return };
        let mut lock = pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(table) = lock.as_mut()
            && let Some(entry) = table.spans.get_mut(name.as_bytes())
        {
            if meta.is_some_and(|m| entry.matches(m)) {
                entry.confirmed = true;
            } else {
                table.spans.remove(name.as_bytes());
            }
        }
    }

    // Also revoke a concurrent load. Free all payloads outside the lock.
    pub(super) fn trim(&self, critical: bool) {
        let pool = self.0.get_or_init(|| Mutex::new(None));
        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        let Some(table) = guard.as_ref() else { return };
        let reserved_bytes = table.reserved();
        // Keep only a small index while heavy driver PSOs stop being
        // retained. Under severe pressure relinquish even that index.
        let keep = !critical && reserved_bytes <= 16 << 20;
        let old = if keep { None } else { guard.take() };
        drop(guard);
        tracing::info!(
            reserved_bytes,
            critical,
            keep,
            "pipeline blobs: small index under pressure"
        );
        drop(old);
    }
}

#[test]
fn small_blob_pack_decodes_each_patch_shape_and_sheds_large_indices() {
    let mut payloads = Payloads::default();
    let base = [5u8; 954];
    let mut saved = Vec::new();
    for (first, last) in [(0, 0), (0, 1), (953, 954), (832, 888), (0, 954)] {
        let mut bytes = base;
        bytes[first..last].fill(42);
        let span = payloads.push(&bytes, 123).unwrap();
        assert_eq!(span.size as usize, last - first);
        saved.push((span, bytes));
    }
    // The stored slice includes unchanged bytes between the two edits.
    let mut scattered = base;
    scattered[3] = 9;
    scattered[100] = 7;
    let span = payloads.push(&scattered, 124).unwrap();
    assert_eq!((span.start, span.size), (3, 98));
    saved.push((span, scattered));
    for (span, expected) in &saved {
        assert_eq!(&*payloads.decode(span), expected);
    }
    payloads.changes.reserve(16 << 20);
    let pool = Pool::default();
    let table = Table {
        spans: HashMap::from([([b'0'; 32], saved[0].0)]),
        payloads: Arc::new(payloads),
    };
    assert!(pool.0.set(Mutex::new(Some(table))).is_ok());
    let name = "0".repeat(32);
    assert!(pool.get(&name).is_some());
    pool.trim(false);
    assert!(pool.get(&name).is_none());
}

#[cfg(test)]
pub(super) mod prepare;
