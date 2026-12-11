//! Optional DLSS 5 Neural Rendering on Windows Radeon, using the public D3D12
//! C interface in RedDukeDev/dlss5-nr-amd-custom 1.4.1 (runtime/include/dlss5nr.h).
//! Linear queue mode processes the title's primary plane before frame generation,
//! the separately presented UI planes and LARP's menu.
use crate::{barriers, host::Host, resource::HostTexture};
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

type Ptr = *mut c_void;
#[repr(C)]
struct Create {
    size: u32,
    device: Ptr,
    runtime_dir: *const u16,
    snippet_path: *const u16,
    data_dir: *const u16,
    log: Option<unsafe extern "C" fn(Ptr, i32, *const i8)>,
    user: Ptr,
}

#[derive(Clone, Copy, PartialEq)]
#[repr(C)]
struct Settings {
    size: u32,
    enabled: i32,
    scale: f32,
    style: i32,
    intensity: f32,
    local_tone: f32,
    local_structure: f32,
    skin_structure: f32,
    detail: f32,
    max_ratio: f32,
    max_age: i32,
    encoding: i32,
    colour: f32,
    exposure_mode: i32,
    exposure: f32,
    composition: i32,
    follow_motion: i32,
    network_history: i32,
    show_tracking: i32,
    passes: i32,
    keep_local_tone: i32,
    blend_frames: i32,
    network_preset: i32,
}

// SDK 1.4.1 defaults, with a half-resolution network for a Radeon display
// plane (1920x1080 inference when the output is 3840x2160).
const DEFAULT: Settings = Settings {
    size: size_of::<Settings>() as u32,
    enabled: 1,
    scale: 0.5,
    style: 0,
    intensity: 1.0,
    local_tone: 1.0,
    local_structure: 1.0,
    skin_structure: -1.0,
    detail: 1.0,
    max_ratio: 2.0,
    max_age: 8,
    encoding: 0,
    colour: 1.0,
    exposure_mode: 0,
    exposure: 1.0,
    composition: 0,
    follow_motion: 1,
    network_history: 0,
    show_tracking: 0,
    passes: 1,
    keep_local_tone: 1,
    blend_frames: 4,
    network_preset: 0,
};
static OPTIONS: Mutex<Settings> = Mutex::new(DEFAULT);
static ENABLED: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicBool = AtomicBool::new(false);
static MESSAGE: Mutex<String> = Mutex::new(String::new());

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Release);
}

pub fn set_strength(value: f32) {
    OPTIONS.lock().unwrap().detail = value.clamp(0.0, 2.0);
}
pub fn set_color_strength(value: f32) {
    OPTIONS.lock().unwrap().colour = value.clamp(0.0, 4.0);
}
pub fn set_scale(value: f32) {
    OPTIONS.lock().unwrap().scale = value.clamp(0.25, 1.0);
}
pub fn set_passes(value: u32) {
    OPTIONS.lock().unwrap().passes = value.clamp(1, 8) as i32;
}

/// Advanced values follow the names and ranges of the public linear-mode SDK.
pub fn set_advanced(key: &str, value: Option<f32>) {
    let v = value.filter(|x| x.is_finite());
    let mut s = OPTIONS.lock().unwrap();
    match key {
        "style" => s.style = v.unwrap_or(DEFAULT.style as f32).clamp(0.0, 2.0) as i32,
        "intensity" => s.intensity = v.unwrap_or(DEFAULT.intensity).clamp(0.0, 1.0),
        "local_tone" => s.local_tone = v.unwrap_or(DEFAULT.local_tone).clamp(0.0, 1.0),
        "local_structure" => {
            s.local_structure = v.unwrap_or(DEFAULT.local_structure).clamp(0.0, 1.0)
        }
        "skin_structure" => s.skin_structure = v.unwrap_or(DEFAULT.skin_structure).clamp(-1.0, 1.0),
        "composition" => {
            s.composition = v.unwrap_or(DEFAULT.composition as f32).clamp(0.0, 1.0) as i32
        }
        "max_ratio" => s.max_ratio = v.unwrap_or(DEFAULT.max_ratio).clamp(1.0, 8.0),
        "exposure_mode" => {
            s.exposure_mode = v.unwrap_or(DEFAULT.exposure_mode as f32).clamp(0.0, 2.0) as i32
        }
        "exposure" => s.exposure = v.unwrap_or(DEFAULT.exposure).max(0.0),
        "encoding" => s.encoding = v.unwrap_or(DEFAULT.encoding as f32).clamp(0.0, 2.0) as i32,
        "network_preset" => {
            s.network_preset = v.unwrap_or(DEFAULT.network_preset as f32).clamp(0.0, 2.0) as i32
        }
        "keep_local_tone" => {
            s.keep_local_tone = i32::from(v.unwrap_or(DEFAULT.keep_local_tone as f32) != 0.0)
        }
        _ => {}
    }
}

pub fn status() -> String {
    if !ENABLED.load(Ordering::Acquire) {
        return "DLSS 5 NR: off".into();
    }
    let text = MESSAGE.lock().unwrap();
    if text.is_empty() {
        "DLSS 5 NR: waiting for a frame".into()
    } else {
        text.clone()
    }
}

#[repr(C)]
#[derive(Default)]
struct Frame {
    size: u32,
    list: Ptr,
    input: Ptr,
    input_state: u32,
    output: Ptr,
    output_state: u32,
    width: u32,
    height: u32,
    depth: Ptr,
    depth_state: u32,
    motion: Ptr,
    motion_state: u32,
    depth_width: u32,
    depth_height: u32,
    motion_width: u32,
    motion_height: u32,
    motion_scale_x: f32,
    motion_scale_y: f32,
    depth_inverted: i32,
    exposure: Ptr,
    exposure_state: u32,
    pre_exposure: f32,
    hdr: i32,
    reset: i32,
}

#[repr(C)]
struct Status {
    size: u32,
    state: i32,
    message: [u8; 256],
    width: u32,
    height: u32,
    evaluation_ms: f32,
    rate: f32,
    age: u32,
    kernels: u32,
    results: u32,
    latency: u32,
}

// Sizes of the public v1.4.1 x64 C structs, checked against the upstream header.
const _: () = {
    assert!(size_of::<Create>() == 56 && size_of::<Settings>() == 92);
    assert!(size_of::<Frame>() == 136 && size_of::<Status>() == 296);
    assert!(
        std::mem::offset_of!(Frame, exposure) == 112 && std::mem::offset_of!(Frame, hdr) == 128
    );
};

struct Api {
    create: unsafe extern "C" fn(*const Create, *mut Ptr) -> i32,
    destroy: unsafe extern "C" fn(Ptr),
    configure: unsafe extern "C" fn(Ptr, *const Settings),
    process: unsafe extern "C" fn(Ptr, Ptr, *const Frame) -> i32,
    present: unsafe extern "C" fn(Ptr, Ptr),
    status: unsafe extern "C" fn(Ptr, *mut Status),
}

impl Api {
    fn load() -> Result<&'static Self, String> {
        use windows_sys::Win32::Foundation::FreeLibrary;
        use windows_sys::Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        };
        static LIBRARY: OnceLock<Api> = OnceLock::new();
        if let Some(api) = LIBRARY.get() {
            return Ok(api);
        }
        let dir = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("dlss5nr");
        let path = dir.join("dlss5nr_runtime.dll");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: absolute nul-terminated path, search only the package and system directory.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(format!(
                "{}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        macro_rules! function {
            ($name:literal,$ty:ty) => {{
                // SAFETY: an export of the pinned SDK with the header's exact prototype.
                match unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) } {
                    Some(p) => unsafe {
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(p)
                    },
                    None => {
                        unsafe { FreeLibrary(module) };
                        return Err(format!("{}: missing {}", path.display(), $name));
                    }
                }
            }};
        }
        let api = Api {
            create: function!(
                "dlss5nr_create",
                unsafe extern "C" fn(*const Create, *mut Ptr) -> i32
            ),
            destroy: function!("dlss5nr_destroy", unsafe extern "C" fn(Ptr)),
            configure: function!(
                "dlss5nr_set_settings",
                unsafe extern "C" fn(Ptr, *const Settings)
            ),
            process: function!(
                "dlss5nr_process_queue",
                unsafe extern "C" fn(Ptr, Ptr, *const Frame) -> i32
            ),
            present: function!("dlss5nr_present", unsafe extern "C" fn(Ptr, Ptr)),
            status: function!("dlss5nr_get_status", unsafe extern "C" fn(Ptr, *mut Status)),
        };
        Ok(LIBRARY.get_or_init(|| api))
    }
}

struct Pictures {
    size: (u64, u32, DXGI_FORMAT),
    input: ID3D12Resource,
    output: Arc<HostTexture>,
}

impl Pictures {
    fn new(host: &Host, source: D3D12_RESOURCE_DESC, format: DXGI_FORMAT) -> Result<Self, String> {
        let mut desc = D3D12_RESOURCE_DESC {
            Format: format,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            Alignment: 0,
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            ..source
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let create = |desc: &D3D12_RESOURCE_DESC| -> Result<ID3D12Resource, String> {
            let mut resource = None;
            // SAFETY: single-sample, typed 2D color texture, resident on this device.
            unsafe {
                host.device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                )
            }
            .map_err(|e| {
                format!(
                    "NR color texture {}x{} format {}: {e}",
                    desc.Width, desc.Height, desc.Format.0
                )
            })?;
            let resource = resource.ok_or("NR color texture was null")?;
            crate::hostmem::committed(crate::hostmem::Pool::Textures, &heap, &resource);
            Ok(resource)
        };
        let input = create(&desc)?;
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let output = Arc::new(HostTexture::own(
            create(&desc)?,
            D3D12_RESOURCE_STATE_COMMON.0 as u32,
        ));
        Ok(Self {
            size: (desc.Width, desc.Height, format),
            input,
            output,
        })
    }
}

struct Session {
    api: &'static Api,
    context: usize,
    pictures: Option<Pictures>,
    settings: Option<Settings>,
    last_frame: Option<u64>,
    last_results: u32,
    owner: std::thread::ThreadId,
}

impl Session {
    fn start(host: &Host) -> Result<Self, String> {
        if !host.is_amd() || crate::host::on_wine() {
            return Err("this provider requires native Windows on Radeon".into());
        }
        // The SDK's OptiScaler front end sets DeclaredGpu for each feature separately.
        // Our direct host must also configure the private NVAPI before starting NGX:
        // the 310.9.16 NR model refuses the default Ada ABI (0x190).
        const ARCH_SETTING: &str = "DLSS5NR_ARCH_NEURAL";
        if std::env::var_os(ARCH_SETTING).is_none() {
            // SAFETY: modifying the process environment is thread-safe on Windows.
            unsafe { std::env::set_var(ARCH_SETTING, "0x1B0") };
        }
        let arch = std::env::var(ARCH_SETTING).map_err(|e| format!("{ARCH_SETTING}: {e}"))?;
        let value = arch.trim();
        let declared = match value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
        {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => value.parse::<u32>(),
        };
        if !matches!(declared, Ok(n) if n >= 0x1b0) {
            return Err(format!(
                "{ARCH_SETTING}={arch}: the NR model requires 0x1B0 or newer"
            ));
        }
        tracing::info!("DLSS 5 NR: configured SDK neural architecture {arch}");
        let api = Api::load()?;
        let info = Create {
            size: size_of::<Create>() as u32,
            device: host.device.as_raw(),
            runtime_dir: null(),
            snippet_path: null(),
            data_dir: null(),
            log: None,
            user: null_mut(),
        };
        let mut context = null_mut();
        // SAFETY: correct v1 header, the live host device is retained by the provider.
        let result = unsafe { (api.create)(&info, &mut context) };
        if result != 0 || context.is_null() {
            return Err(format!("dlss5nr_create returned {result}"));
        }
        Ok(Self {
            api,
            context: context as usize,
            pictures: None,
            settings: None,
            last_frame: None,
            last_results: 0,
            owner: std::thread::current().id(),
        })
    }

    fn image(
        &mut self,
        host: &Host,
        queue: &ID3D12CommandQueue,
        shown: &HostTexture,
        frame_id: u64,
    ) -> Result<Option<Arc<HostTexture>>, String> {
        let context = self.context as Ptr;
        // SAFETY: a retained primary-plane resource.
        let desc = unsafe { shown.texture.GetDesc() };
        let Some(format) = crate::host::swap_format(desc.Format) else {
            return Ok(None);
        };
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || desc.DepthOrArraySize != 1
            || desc.MipLevels != 1
            || desc.SampleDesc.Count != 1
        {
            return Ok(None);
        }
        let size = (desc.Width, desc.Height, format);
        let resized = self.pictures.as_ref().is_none_or(|p| p.size != size);
        let copy = host.new_list().map_err(|e| e.to_string())?;
        let mut previous = None;
        if resized {
            previous = self.pictures.replace(Pictures::new(host, desc, format)?);
        }
        let p = self.pictures.as_ref().unwrap();
        let (before, after) = barriers::bracket(shown, barriers::ACCESS_COPY_SOURCE);
        barriers::record_textures(&copy.list, &before);
        // SAFETY: compatible typed/typeless formats and identical texture shape; the bracket
        // protects the title's tracked enhanced layouts. The SDK sees only private textures.
        unsafe {
            copy.list.ResourceBarrier(&[crate::host::transition(
                &p.input,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
            copy.list.CopyResource(&p.input, &shown.texture);
            copy.list.ResourceBarrier(&[crate::host::transition(
                &p.input,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COMMON,
            )]);
        }
        barriers::record_textures(&copy.list, &after);
        copy.close();
        // The previous output can still be referenced by frame generation or an ahead present.
        // Our direct queue has now consumed that output and the title's input copy has landed.
        host.execute(&[&copy]);
        drop(previous);

        let settings = *OPTIONS.lock().unwrap();
        let changed = self.settings != Some(settings);
        if changed {
            // SAFETY: called on the runtime's render thread; the SDK copies Settings.
            unsafe {
                (self.api.configure)(context, &settings);
            }
            self.settings = Some(settings);
        }
        let frame = Frame {
            size: size_of::<Frame>() as u32,
            input: p.input.as_raw(),
            output: p.output.texture.as_raw(),
            width: desc.Width as u32,
            height: desc.Height,
            pre_exposure: 1.0,
            // A presentable display plane, already tone-mapped. HDR10 output conversion
            // and the title's additional planes are applied later by the host.
            hdr: 0,
            reset: i32::from(changed || resized || self.last_frame != frame_id.checked_sub(1)),
            ..Default::default()
        };
        // SAFETY: both resources are COMMON on entry and exit. The linear API records
        // its own lists on this direct queue and orders its result before further submissions.
        let result = unsafe { (self.api.process)(context, queue.as_raw(), &frame) };
        if result != 0 {
            return Err(format!(
                "dlss5nr_process_queue returned {result} ({}x{}, format {})",
                desc.Width, desc.Height, format.0
            ));
        }
        self.last_frame = Some(frame_id);
        // SAFETY: all the provider's command lists for this frame have been submitted.
        unsafe {
            (self.api.present)(context, queue.as_raw());
        }
        // SAFETY: integer, byte and float output fields all have a valid zero value.
        let mut status: Status = unsafe { std::mem::zeroed() };
        status.size = size_of::<Status>() as u32;
        unsafe {
            (self.api.status)(context, &mut status);
        }
        let len = status
            .message
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(status.message.len());
        let message = String::from_utf8_lossy(&status.message[..len]);
        if status.state == 2 {
            return Err(message.into_owned());
        }
        // The SDK may return success for a copy while its network starts or rebuilds.
        // Only a new composed result counts as an enhanced image.
        let enhanced = status.results != self.last_results;
        if self.last_results == 0 || frame_id.is_multiple_of(60) || changed || resized {
            let line = if enhanced {
                format!(
                    "DLSS 5 NR: {}x{}, {:.1} ms, {} results",
                    status.width, status.height, status.evaluation_ms, status.results
                )
            } else {
                format!("DLSS 5 NR: {message} ({} results)", status.results)
            };
            let mut current = MESSAGE.lock().unwrap();
            if *current != line {
                tracing::info!("{line}");
                *current = line;
            }
        }
        self.last_results = status.results;
        Ok(enhanced.then(|| Arc::clone(&p.output)))
    }

    fn stop(&mut self, host: &Host) -> Result<(), String> {
        let fence_list = host.new_list().map_err(|e| e.to_string())?;
        fence_list.close();
        host.execute(&[&fence_list]);
        // SAFETY: the direct queue has completed the last SDK and host frame. The SDK
        // joins its own worker, then releases the context on the creating thread.
        unsafe {
            (self.api.destroy)(self.context as Ptr);
        }
        Ok(())
    }
}

pub(crate) fn process(
    host: &Host,
    queue: &ID3D12CommandQueue,
    shown: &HostTexture,
    frame: u64,
) -> Option<Arc<HostTexture>> {
    let enabled = ENABLED.load(Ordering::Acquire);
    if !enabled && !LIVE.load(Ordering::Acquire) {
        return None;
    }
    struct State {
        session: Option<Session>,
        failed: bool,
    }
    static STATE: Mutex<State> = Mutex::new(State {
        session: None,
        failed: false,
    });
    let mut state = STATE.lock().unwrap();
    if let Some(session) = &state.session
        && session.owner != std::thread::current().id()
    {
        return None;
    }
    if !enabled {
        if let Some(session) = &mut state.session
            && let Err(error) = session.stop(host)
        {
            tracing::warn!("DLSS 5 NR: waiting to release runtime: {error}");
            return None;
        }
        state.session = None;
        state.failed = false;
        MESSAGE.lock().unwrap().clear();
        LIVE.store(false, Ordering::Release);
        return None;
    }
    if state.failed {
        return None;
    }
    LIVE.store(true, Ordering::Release);
    let result = (|| {
        if state.session.is_none() {
            state.session = Some(Session::start(host)?);
        }
        state
            .session
            .as_mut()
            .unwrap()
            .image(host, queue, shown, frame)
    })();
    match result {
        Ok(image) => image,
        Err(error) => {
            let line = format!("DLSS 5 NR: {error}");
            tracing::warn!("{line}");
            *MESSAGE.lock().unwrap() = line;
            state.failed = true;
            None
        }
    }
}
