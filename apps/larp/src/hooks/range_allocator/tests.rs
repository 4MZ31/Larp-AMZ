use super::*;
use std::sync::Barrier;
use std::sync::atomic::Ordering::SeqCst;
use windows_sys::Win32::System::Threading::{
    CRITICAL_SECTION, DeleteCriticalSection, EnterCriticalSection, InitializeCriticalSection,
    LeaveCriticalSection,
};

#[test]
fn unknown_images_are_never_dereferenced() {
    assert!(edits(&RETAIL_BUILD[..16], |_, _| unreachable!()).is_none());
    assert!(edits(RETAIL_BUILD, |_, n| &[0; 0x576][..n]).is_none());
}

#[test]
fn predicate_preserves_every_valid_index_and_rejects_bad_links() {
    let (watermark, capacity) = (2800u16, 5603u16);
    let first = capacity - 2;
    for link in 0..=u16::MAX {
        // Unsigned flags for cmp first, link. Branching returns false.
        let (diff, carry) = first.overflowing_sub(link);
        let reject = match JBE {
            0x76 => carry || diff == 0,
            other => panic!("unexpected short branch {other:x}"),
        };
        let free = link >= watermark && !reject && link != capacity - 1;
        assert_eq!(free, (watermark..first).contains(&link));
    }
}

#[test]
fn two_workers_resize_the_same_slot_once_and_keep_the_pointer_result() {
    static ENTERED: AtomicUsize = AtomicUsize::new(0);
    static LEFT: AtomicUsize = AtomicUsize::new(0);
    static REPLACED: AtomicUsize = AtomicUsize::new(0);
    static SLOT: AtomicUsize = AtomicUsize::new(0);
    const REQUEST: u32 = 4096;
    const OWNER: usize = 0x4567_0111_0abc_1234;

    unsafe extern "system" fn enter(lock: usize) {
        ENTERED.fetch_add(1, SeqCst);
        // SAFETY: the test keeps the critical section at this address until both joins.
        unsafe { EnterCriticalSection(lock as *mut CRITICAL_SECTION) };
    }
    unsafe extern "system" fn leave(lock: usize) {
        LEFT.fetch_add(1, SeqCst);
        // SAFETY: releases this thread's outer acquisition.
        unsafe { LeaveCriticalSection(lock as *mut CRITICAL_SECTION) };
    }
    unsafe extern "system" fn resize(owner: usize, size: u32, slot: usize) -> usize {
        let needed = SLOT.load(SeqCst) < size as usize;
        // Hold the first lock through a real competing request. Bound the
        // wait so bypassing the callbacks fails the test without hanging it.
        let start = std::time::Instant::now();
        while ENTERED.load(SeqCst) < 2 && start.elapsed().as_secs() == 0 {
            std::thread::yield_now();
        }
        if needed {
            // SAFETY: same recursive lock as the outer wrapper and live throughout.
            unsafe { EnterCriticalSection(slot as *mut CRITICAL_SECTION) };
            REPLACED.fetch_add(1, SeqCst);
            SLOT.store(size as usize, SeqCst);
            // SAFETY: pairs with the nested enter above.
            unsafe { LeaveCriticalSection(slot as *mut CRITICAL_SECTION) };
        }
        owner
    }

    let mut section = std::mem::MaybeUninit::uninit();
    let lock = section.as_mut_ptr();
    // SAFETY: initialized exactly once and never moved or freed during contention.
    unsafe { InitializeCriticalSection(lock) };
    let allocator = Allocator {
        lock: lock as usize,
        enter,
        leave,
        ensure: resize,
    };
    let start = Barrier::new(2);
    let results = std::thread::scope(|s| {
        let workers = [OWNER, OWNER + 1].map(|owner| {
            let allocator = &allocator;
            let start = &start;
            s.spawn(move || {
                start.wait();
                // SAFETY: same test lock and slot for both workers.
                unsafe { allocator.update(owner, REQUEST, allocator.lock) }
            })
        });
        workers.map(|worker| worker.join().unwrap())
    });
    // SAFETY: both workers have left the critical section.
    unsafe { DeleteCriticalSection(lock) };
    assert_eq!(results, [OWNER, OWNER + 1]);
    assert_eq!(ENTERED.load(SeqCst), 2);
    assert_eq!(LEFT.load(SeqCst), 2);
    assert_eq!(SLOT.load(SeqCst), REQUEST as usize);
    assert_eq!(REPLACED.load(SeqCst), 1);
}

#[test]
#[ignore = "read-only check of the user's local retail PE via LARP_TEST_IMAGE"]
fn retail_range_allocator() {
    let file = std::fs::read(std::env::var_os("LARP_TEST_IMAGE").unwrap()).unwrap();
    let image = larp_pe::ImageInfo::parse(&file).unwrap();
    let hash = blake3::hash(&file).to_hex();
    let offset = |rva: usize| image.rva_to_file_offset(rva as u32).unwrap() as usize;
    let read = |rva, n| &file[offset(rva)..][..n];
    let plan = edits(&hash, read).expect("unsupported build or mismatched sites");
    assert_eq!(plan.prologue, read(ENSURE, 15));
    assert_eq!(plan.before, [JE, 10]);
    assert_eq!(plan.after, [JBE, 10]);
    assert!(RANGE_LOCK + 32 <= image.size_of_image as usize);
    for (site, n) in SITES {
        let mut changed = read(site, n).to_vec();
        changed[n - 1] ^= 1;
        let tampered = edits(&hash, |rva, size| {
            if rva == site {
                &changed
            } else {
                read(rva, size)
            }
        });
        assert!(tampered.is_none(), "accepted modified site {site:#x}");
    }

    // Exercise placement, including the actual loader, without loading a
    // module or calling the title. Only the five checked spans are backed.
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    // SAFETY: all addresses below belong to this isolated reservation.
    // No thread can jump into it. The on-disk input stays read-only.
    unsafe {
        let memory = VirtualAlloc(
            std::ptr::null(),
            image.size_of_image as usize,
            MEM_RESERVE,
            PAGE_READWRITE,
        );
        assert!(!memory.is_null());
        let base = memory as usize;
        for (rva, n) in SITES {
            assert!(rva + n <= image.size_of_image as usize);
            let at = (base + rva) as *mut u8;
            assert!(!VirtualAlloc(at.cast(), n, MEM_COMMIT, PAGE_READWRITE).is_null());
            at.copy_from_nonoverlapping(read(rva, n).as_ptr(), n);
        }
        install(&hash, base);
        assert_eq!(((base + ENSURE) as *const u8).read(), 0xe9);
        assert_eq!(
            ((base + IS_FREE + REJECT) as *const [u8; 2]).read(),
            plan.after
        );
        let original = ORIGINAL.swap(0, SeqCst);
        assert_ne!(original, 0);
        assert_eq!((original as *const [u8; 15]).read(), plan.prologue);
        assert_eq!(BASE.swap(0, SeqCst), base);
        assert_ne!(VirtualFree(memory, 0, MEM_RELEASE), 0);
    }
}
