//! Offline packaging only. Never run this directory scan in the runtime.
use super::*;
use std::io::{BufWriter, Write};

fn row(file: File, name: &str) -> Option<[u8; ROW]> {
    let m = file.metadata().ok()?;
    if !m.is_file() || m.len() > (ROW - 40) as u64 || name.len() != 32 || !hex(name.as_bytes()) {
        return None;
    }
    let mut r = [0; ROW];
    r[..32].copy_from_slice(name.as_bytes());
    r[32..40].copy_from_slice(&stamp(&m)?.to_le_bytes());
    let bytes = &mut r[40..40 + m.len() as usize];
    let mut file = file;
    file.read_exact(bytes).ok()?;
    valid_entry(bytes).then_some(r)
}

pub(in crate::pipeline::blobs) fn build(dir: &Path) -> usize {
    let mut hash =
        digest(dir).expect("expected an adapter- and driver-scoped native Windows plain directory");
    let path = dir.join(FILE);
    assert!(!path.exists(), "build only on a fresh copy without a pack");
    const WORKERS: usize = 8;
    let parts = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..WORKERS)
            .map(|i| {
                s.spawn(move || {
                    let mut rows = Vec::new();
                    for bucket in (i..256).step_by(WORKERS) {
                        let prefix = format!("{bucket:02x}");
                        let Ok(entries) = std::fs::read_dir(dir.join(&prefix)) else {
                            continue;
                        };
                        for entry in entries.flatten() {
                            if rows.len() == MAX_ROWS / WORKERS {
                                return rows;
                            }
                            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                            if name.len() == 32
                                && hex(name.as_bytes())
                                && entry.file_type().is_ok_and(|t| t.is_file())
                                && let Ok(f) = File::open(entry.path())
                                && let Some(record) = row(f, &name)
                            {
                                rows.push(record);
                            }
                        }
                    }
                    rows
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    let n: usize = parts.iter().map(Vec::len).sum();
    assert!(n > 0);
    for r in parts.iter().flatten() {
        hash.update(r);
    }
    let mut output = BufWriter::with_capacity(256 << 10, File::create_new(&path).unwrap());
    output.write_all(MAGIC).unwrap();
    output.write_all(hash.finalize().as_bytes()).unwrap();
    for r in parts.iter().flatten() {
        output.write_all(r).unwrap();
    }
    output.flush().unwrap();
    drop(output);
    drop(parts);
    let table = load(dir).unwrap();
    assert_eq!(table.spans.len(), n);
    // Check every reconstructed byte against the just-validated disk rows.
    let mut stream = BufReader::new(File::open(&path).unwrap());
    stream.read_exact(&mut [0; PREFIX]).unwrap();
    let mut row = [0; ROW];
    for _ in 0..n {
        stream.read_exact(&mut row).unwrap();
        let span = table.spans.get(&row[..32]).unwrap();
        let data = table.payloads.decode(span);
        assert_eq!(&*data, &row[40 + HEADER..40 + HEADER + data.len()]);
    }
    eprintln!(
        "Verified {n} reconstructions, reserved={}",
        table.reserved()
    );
    n
}

#[test]
#[ignore = "offline only: LARP_BLOB_PACK_DIR must be a fresh private copy of blobs-windows-v1-*-plain"]
fn build_small_blob_pack() {
    let path = std::env::var_os("LARP_BLOB_PACK_DIR").unwrap();
    let dir = Path::new(&path).canonicalize().unwrap();
    let began = Instant::now();
    let count = build(&dir);
    eprintln!(
        "Verified {count} small blobs, {} bytes in {:?}",
        PREFIX + ROW * count,
        began.elapsed()
    );
}

#[test]
#[ignore = "read-only A/B on LARP_BLOB_PACK_DIR, individual files and prepared pack, no driver calls"]
fn measure_small_blob_pack() {
    use super::super::{Found, Scope, Store, WindowsIdentity, read};
    let path = std::env::var_os("LARP_BLOB_PACK_DIR").unwrap();
    let dir = Path::new(&path).canonicalize().unwrap();
    let scope = dir.file_name().unwrap().to_str().unwrap();
    let (a, d) = scope
        .strip_prefix("blobs-windows-v1-")
        .unwrap()
        .strip_suffix("-plain")
        .unwrap()
        .split_once('-')
        .unwrap();
    let identity = WindowsIdentity {
        adapter: *blake3::Hash::from_hex(a).unwrap().as_bytes(),
        driver: u64::from_str_radix(d, 16).unwrap(),
        pix: false,
    };
    let store = Store::new(
        dir.parent().unwrap(),
        Scope::NativeWindows(Some(identity)),
        0,
    );
    assert_eq!(store.entries.as_ref(), Some(&dir));
    let start = Instant::now();
    store.small.load(&dir);
    let elapsed = start.elapsed();
    let (reserved, changes) = {
        let lock = store.small.0.get().unwrap().lock().unwrap();
        let table = lock.as_ref().unwrap();
        (table.reserved(), table.payloads.changes.len())
    };
    eprintln!("reserved={reserved} changes={changes}");
    store.small.trim(false);
    let mut keys: Vec<_> = store
        .small
        .0
        .get()
        .unwrap()
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .spans
        .keys()
        .copied()
        .collect();
    keys.sort_unstable();
    eprintln!("{} entries loaded in {elapsed:?}", keys.len());
    let mut sample: Vec<_> = keys
        .iter()
        .step_by(keys.len().div_ceil(256))
        .map(|k| std::str::from_utf8(k).unwrap().to_owned())
        .collect();
    if let Ok(names) = std::env::var("LARP_BLOB_PACK_SAMPLE") {
        sample.extend(names.split(',').map(str::to_owned));
    }
    let mut times = [Vec::new(), Vec::new()];
    for (i, name) in sample.iter().enumerate() {
        assert!(store.small.get(name).is_some());
        assert!(store.on_disk(name));
        assert!(store.small.get(name).unwrap().span.confirmed);
        let run = |packed| {
            let start = Instant::now();
            let Found::Blob(b) = read(&store, name, packed) else {
                panic!("missing entry")
            };
            (b, start.elapsed().as_nanos())
        };
        let first = i % 2 == 0;
        let (a, ta) = run(first);
        let (b, tb) = run(!first);
        assert_eq!(a, b);
        times[usize::from(first)].push(ta);
        times[usize::from(!first)].push(tb);
    }
    for (i, mut t) in times.into_iter().enumerate() {
        t.sort_unstable();
        let n = t.len();
        eprintln!(
            "packed={i} n={n} total_ns={} p50_ns={} p99_ns={} max_ns={}",
            t.iter().sum::<u128>(),
            t[n / 2],
            t[(n * 99).div_ceil(100) - 1],
            t[n - 1]
        );
    }
}
