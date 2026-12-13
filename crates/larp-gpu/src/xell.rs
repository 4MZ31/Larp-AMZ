//! Xe Low Latency for Intel's frame-generation swap chain. The title's existing
//! frame-token path carries the same identifier from simulation to Present.
use std::ffi::{CStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::Interface;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LoadLibraryExW,
};

pub(crate) struct Module(usize);

impl Module {
    pub(crate) fn load(file: &str) -> Result<Self, String> {
        let path = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("xess")
            .join(file);
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: absolute NUL-terminated name; dependencies resolve in the package or default DLL directories.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        };
        if module.is_null() {
            return Err(format!(
                "{}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self(module as usize))
    }

    pub(crate) fn symbol(
        &self,
        name: &CStr,
    ) -> Result<unsafe extern "system" fn() -> isize, String> {
        // SAFETY: this object owns the module and name is NUL-terminated.
        unsafe { GetProcAddress(self.0 as _, name.as_ptr().cast()) }
            .ok_or_else(|| format!("Intel SDK missing {}", name.to_string_lossy()))
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::FreeLibrary(self.0 as _) };
    }
}

type Handle = *mut c_void;
type Create = unsafe extern "C" fn(Handle, *mut Handle) -> i32;
type Destroy = unsafe extern "C" fn(Handle) -> i32;
type SetMode = unsafe extern "C" fn(Handle, *const SleepParams) -> i32;
type Sleep = unsafe extern "C" fn(Handle, u32) -> i32;
type Marker = unsafe extern "C" fn(Handle, u32, u32) -> i32;

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    flags: u32,
}

// The update, submit and present threads can be working on different frames.
// Keep recent sleeps and accepted phase markers on the context that saw them.
// An overwritten entry is stale; it must never be used to tag a new present.
const TRACKED_FRAMES: usize = 64;

#[derive(Clone, Copy, Default)]
struct FrameTiming {
    token: u64,
    id: u32,
    markers: u8,
}

pub(crate) struct Clock {
    _module: Module,
    handle: usize,
    destroy: Destroy,
    mode: SetMode,
    sleep: Sleep,
    marker: Marker,
    frames: Mutex<[FrameTiming; TRACKED_FRAMES]>,
    published: AtomicBool,
    // Odd while low latency is enabled. A sleep returning after a disable
    // and re-enable cannot seed the next interval with markers from the old one.
    mode_generation: AtomicU32,
    next_id: AtomicU32,
    reported: AtomicU32,
}

impl Clock {
    fn raw(&self) -> Handle {
        self.handle as Handle
    }

    fn report(&self, result: i32, token: u64, frame: u32, kind: Option<crate::reflex::Kind>, accepted: u8) {
        let bit = 1 << kind.map_or(6, |kind| kind as u32);
        if result != 0 && self.reported.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            tracing::warn!(result, token, frame, ?kind, accepted, context = self.handle,
                low_latency = self.mode_generation.load(Ordering::Acquire) & 1 != 0,
                operation = if kind.is_some() { "marker" } else { "sleep" },
                "XeLL: timing call failed");
        }
    }

    pub(crate) fn sleep(&self, token: u64) -> bool {
        let generation = self.mode_generation.load(Ordering::Acquire);
        if generation & 1 == 0 || !self.published.load(Ordering::Acquire) {
            return false;
        }
        // Only genuine simulation ticks consume Intel IDs. Loading presents
        // and frame-replay tokens use LARP's independent sequence.
        let id = self.next_id.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
            Some(id.wrapping_add(1).max(1))
        }).expect("XeLL's next frame ID is always defined");
        // Never hold the marker lock across sleep: the present thread may
        // need to finish an earlier frame for this sleep to complete.
        let start = crate::cardzones::stage_times().then(std::time::Instant::now);
        let code = unsafe { (self.sleep)(self.raw(), id) };
        if let Some(start) = start {
            crate::host::waits::xell_sleep(start.elapsed());
        }
        self.report(code, token, id, None, 0);
        let mut frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        if code != 0 || self.mode_generation.load(Ordering::Acquire) != generation
            || !self.published.load(Ordering::Acquire) {
            return false;
        }
        frames[token as usize % TRACKED_FRAMES] = FrameTiming { token, id, markers: 0 };
        true
    }

    pub(crate) fn present_id(&self, token: u64) -> Option<u32> {
        let frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        let entry = frames[token as usize % TRACKED_FRAMES];
        (self.published.load(Ordering::Acquire) && self.mode_generation.load(Ordering::Acquire) & 1 != 0
            && entry.token == token && entry.id != 0
            && entry.markers & (1 << crate::reflex::Kind::SubmitEnd as u32) != 0
            && entry.markers & (1 << crate::reflex::Kind::PresentStart as u32) == 0)
            .then_some(entry.id)
    }

    pub(crate) fn mark(&self, token: u64, kind: crate::reflex::Kind) -> bool {
        let mut frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        let entry = &mut frames[token as usize % TRACKED_FRAMES];
        entry.token == token && self.record(entry, kind)
    }

    fn mark_present(&self, id: u32, kind: crate::reflex::Kind) {
        let mut frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = frames.iter_mut().find(|f| f.id == id) {
            self.record(entry, kind);
        }
    }

    fn record(&self, entry: &mut FrameTiming, kind: crate::reflex::Kind) -> bool {
        use crate::reflex::Kind::*;
        if !self.published.load(Ordering::Acquire) || self.mode_generation.load(Ordering::Acquire) & 1 == 0
            || entry.id == 0 {
            return false;
        }
        // Intel allows simulation and submission to overlap. Require only
        // the first simulation marker, the matching starts, and real submit
        // completion before Present. Never send duplicates or invent a stage.
        let required = match kind {
            SimulationStart => 0,
            SimulationEnd | SubmitStart => 1 << SimulationStart as u32,
            SubmitEnd => 1 << SubmitStart as u32,
            PresentStart => 1 << SubmitEnd as u32,
            PresentEnd => 1 << PresentStart as u32,
        };
        let bit = 1 << kind as u32;
        if entry.markers & required != required || entry.markers & bit != 0 {
            return false;
        }
        let result = unsafe { (self.marker)(self.raw(), entry.id, kind as u32) };
        self.report(result, entry.token, entry.id, Some(kind), entry.markers);
        if result == 0 {
            entry.markers |= bit;
        }
        result == 0
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        // The proxy and any marker calls have released their references.
        unsafe { (self.destroy)(self.raw()) };
    }
}

// Keep the hot path free of locks when no Intel proxy exists. An in-flight
// sleep holds a strong reference, never the registry lock needed by Present.
static REGISTERED: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(false);
static CLOCK: Mutex<Weak<Clock>> = Mutex::new(Weak::new());

pub(crate) fn registered() -> bool {
    REGISTERED.load(Ordering::Acquire)
}
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub(crate) fn clock() -> Option<Arc<Clock>> {
    if registered() {
        CLOCK.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
            .filter(|clock| clock.published.load(Ordering::Acquire))
    } else {
        None
    }
}

pub(crate) struct Session(Arc<Clock>);

impl Session {
    pub(crate) fn new(device: &ID3D12Device) -> Result<Self, String> {
        let mut slot = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
        if slot.strong_count() != 0 {
            return Err("a XeLL session is already bound to this presenter".into());
        }
        let module = Module::load("libxell.dll")?;
        // SAFETY: signatures from Intel's xell.h / xell_d3d12.h; Clock owns the DLL.
        let (create, destroy, mode, sleep, marker) = unsafe {
            (
                std::mem::transmute::<_, Create>(module.symbol(c"xellD3D12CreateContext")?),
                std::mem::transmute::<_, Destroy>(module.symbol(c"xellDestroyContext")?),
                std::mem::transmute::<_, SetMode>(module.symbol(c"xellSetSleepMode")?),
                std::mem::transmute::<_, Sleep>(module.symbol(c"xellSleep")?),
                std::mem::transmute::<_, Marker>(module.symbol(c"xellAddMarkerData")?),
            )
        };
        let mut context = std::ptr::null_mut();
        let result = unsafe { create(device.as_raw(), &mut context) };
        if result != 0 || context.is_null() {
            return Err(format!("xellD3D12CreateContext returned {result}"));
        }
        let clock = Arc::new(Clock {
            _module: module,
            handle: context as usize,
            destroy,
            mode,
            sleep,
            marker,
            frames: Mutex::new([FrameTiming::default(); TRACKED_FRAMES]),
            published: AtomicBool::new(false),
            mode_generation: AtomicU32::new(0),
            next_id: AtomicU32::new(1),
            reported: AtomicU32::new(0),
        });
        *slot = Arc::downgrade(&clock);
        Ok(Self(clock))
    }

    /// The caller has bound XeLL to an initialized XeFG swap chain. Before
    /// that point a failed proxy attempt must never consume any frame IDs.
    pub(crate) fn publish(&self) -> Result<(), String> {
        crate::host::host_if_initialized().ok_or("XeLL has no host device")?.wait_for_xess_queues()?;
        let params = SleepParams { minimum_interval_us: 0, flags: 0 };
        let result = unsafe { (self.0.mode)(self.raw(), &params) };
        if result != 0 {
            return Err(format!("initial xellSetSleepMode(false) returned {result}"));
        }
        self.0.published.store(true, Ordering::Release);
        REGISTERED.store(true, Ordering::Release);
        Ok(())
    }

    /// Stop issuing markers before XeFG drains its queues and releases its
    /// context. Keep the reservation until Session drops, so another session
    /// cannot take over while the old low-latency mode is being disabled.
    pub(crate) fn unpublish(&self) {
        let slot = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ptr() == Arc::as_ptr(&self.0) {
            // Let any marker already in the driver return. Sleep never holds
            // this lock; it can complete on its own Arc during the teardown.
            let _frames = self.0.frames.lock().unwrap_or_else(|e| e.into_inner());
            self.0.published.store(false, Ordering::Release);
            REGISTERED.store(false, Ordering::Release);
        }
    }

    pub(crate) fn raw(&self) -> Handle {
        self.0.raw()
    }

    pub(crate) fn set_enabled(&self, on: bool) -> Result<(), String> {
        if (self.0.mode_generation.load(Ordering::Acquire) & 1 != 0) == on {
            return Ok(());
        }
        crate::host::host_if_initialized()
            .ok_or("XeLL has no host device")?
            .wait_for_xess_queues()?;
        if on {
            ENABLED.store(true, Ordering::Release);
            crate::reflex::yield_to_xell();
            crate::antilag::tick_start();
        }
        let params = SleepParams {
            minimum_interval_us: 0,
            flags: u32::from(on),
        };
        let mut frames = self.0.frames.lock().unwrap_or_else(|e| e.into_inner());
        if !on {
            // Stop admitting new sleeps before disabling the SDK feature.
            self.0.mode_generation.fetch_add(1, Ordering::Release);
        }
        let result = unsafe { (self.0.mode)(self.raw(), &params) };
        if result != 0 {
            if !on {
                self.0.mode_generation.fetch_add(1, Ordering::Release);
            }
            ENABLED.store(!on, Ordering::Release);
            return Err(format!("xellSetSleepMode({on}) returned {result}"));
        }
        frames.fill(FrameTiming::default());
        if on {
            self.0.mode_generation.fetch_add(1, Ordering::Release);
        }
        ENABLED.store(on, Ordering::Release);
        Ok(())
    }

    pub(crate) fn present_start(&self, id: u32) {
        self.0.mark_present(id, crate::reflex::Kind::PresentStart);
    }
    pub(crate) fn present_end(&self, id: u32) {
        self.0.mark_present(id, crate::reflex::Kind::PresentEnd);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.unpublish();
        let _ = self.set_enabled(false);
        let mut slot = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ptr() == Arc::as_ptr(&self.0) {
            ENABLED.store(false, Ordering::Release);
            *slot = Weak::new();
        }
    }
}
