//! Intel XeSS-FG 3.0 swap chain. Only an explicitly selected Intel presenter
//! owns one of these contexts. The other generators retain their own paths.
pub(crate) mod capture_log;
mod stats;
mod timing;
use crate::dlssfg::ForStreamline;
use crate::xell::{Module, Session};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3};
use windows::core::{GUID, HRESULT, Interface};

type Handle = *mut c_void;

pub(crate) fn record_native_present(result: HRESULT) {
    SHOWN.store(0, Relaxed);
    if result.0 == 0 {
        stats::record_with_reason(stats::Outcome::Passthrough, "native_swapchain");
    } else {
        stats::record_with_reason(stats::Outcome::Unverified, "dxgi_present_not_s_ok");
    }
}

pub(crate) fn record_no_present(reason: &'static str) {
    SHOWN.store(0, Relaxed);
    stats::record_with_reason(stats::Outcome::NoPresent, reason);
}

pub fn log_xess_session_end() {
    stats::report("end");
}

// xefg_swapchain.h and xefg_swapchain_d3d12.h use the C ABI, packing 8.
#[repr(C)]
struct Init {
    application_swap_chain: Handle,
    flags: u32,
    max_interpolated: u32,
    creation_mask: u32,
    visible_mask: u32,
    buffer_heap: Handle,
    buffer_offset: u64,
    texture_heap: Handle,
    texture_offset: u64,
    pipeline_library: Handle,
    ui_mode: i32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    descriptors: u32,
    buffer_bytes: u64,
    texture_bytes: u64,
    constant_bytes: u64,
    max_interpolated: u32,
}

#[repr(C)]
struct Resource {
    kind: i32,
    validity: i32,
    base: [u32; 2],
    extent: [u32; 2],
    resource: Handle,
    state: D3D12_RESOURCE_STATES,
}

#[repr(C)]
pub(crate) struct Constants {
    pub view: [[f32; 4]; 4],
    pub projection: [[f32; 4]; 4],
    pub jitter: [f32; 2],
    pub mv_scale: [f32; 2],
    pub reset: u32,
    pub frame_ms: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames: u32,
    result: i32,
    enabled: u32,
}

const _: () = {
    assert!(size_of::<Init>() == 72);
    assert!(size_of::<Properties>() == 40);
    assert!(size_of::<Resource>() == 40);
    assert!(size_of::<Constants>() == 152);
    assert!(size_of::<PresentStatus>() == 12);
};

struct Api {
    _module: Module,
    create: unsafe extern "C" fn(Handle, *mut Handle) -> i32,
    destroy: unsafe extern "C" fn(Handle) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init: unsafe extern "C" fn(
        Handle,
        Handle,
        *const DXGI_SWAP_CHAIN_DESC1,
        Handle,
        Handle,
        Handle,
        *const Init,
    ) -> i32,
    proxy: unsafe extern "C" fn(Handle, *const GUID, *mut Handle) -> i32,
    enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    ui_composition: unsafe extern "C" fn(Handle, i32) -> i32,
    count: unsafe extern "C" fn(Handle, u32) -> i32,
    resource: unsafe extern "C" fn(Handle, Handle, u32, *const Resource) -> i32,
    constants: unsafe extern "C" fn(Handle, u32, *const Constants) -> i32,
    present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
}

impl Api {
    fn load() -> Result<Self, String> {
        let module = Module::load("libxess_fg.dll")?;
        macro_rules! sym {
            ($name:literal) => {{
                let address = module.symbol($name)?;
                // SAFETY: fresh symbol from Intel's library, field type from its public header.
                unsafe { std::mem::transmute(address) }
            }};
        }
        Ok(Self {
            create: sym!(c"xefgSwapChainD3D12CreateContext"),
            destroy: sym!(c"xefgSwapChainDestroy"),
            properties: sym!(c"xefgSwapChainGetProperties"),
            latency: sym!(c"xefgSwapChainSetLatencyReduction"),
            init: sym!(c"xefgSwapChainD3D12InitFromSwapChainDesc"),
            proxy: sym!(c"xefgSwapChainD3D12GetSwapChainPtr"),
            enabled: sym!(c"xefgSwapChainSetEnabled"),
            ui_composition: sym!(c"xefgSwapChainSetUiCompositionState"),
            count: sym!(c"xefgSwapChainSetNumInterpolatedFrames"),
            resource: sym!(c"xefgSwapChainD3D12TagFrameResource"),
            constants: sym!(c"xefgSwapChainTagFrameConstants"),
            present_id: sym!(c"xefgSwapChainSetPresentId"),
            status: sym!(c"xefgSwapChainGetLastPresentStatus"),
            _module: module,
        })
    }
}

fn checked(call: &str, result: i32) -> Result<(), String> {
    if result == 0 {
        Ok(())
    } else {
        Err(format!("XeSS-FG {call} returned {result}"))
    }
}

// The SDK can still supply usable outputs when warning about the installed driver.
fn initialized(call: &str, result: i32) -> Result<(), String> {
    if result == 2 {
        tracing::warn!(call, result, "Intel XeSS-FG reports an old driver");
        Ok(())
    } else {
        checked(call, result)
    }
}

static READY: AtomicBool = AtomicBool::new(false);
static SHOWN: AtomicU32 = AtomicU32::new(0);
static FAILURE: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn ready() -> bool {
    READY.load(Relaxed)
}
pub(crate) fn shown() -> u32 {
    SHOWN.load(Relaxed)
}

pub(crate) fn failure(reason: Option<String>) {
    let mut last = FAILURE.lock().unwrap_or_else(|e| e.into_inner());
    if *last != reason {
        if let Some(why) = &reason {
            tracing::warn!(%why, "XeSS-FG");
        }
        *last = reason;
    }
}

pub(crate) fn capacity() -> Result<u32, String> {
    if let Some(why) = FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Err(why);
    }
    if ready() {
        Ok(1)
    } else {
        Err("XeSS-FG requires its swap chain and a captured upscaler dispatch; select XeSS-FG and restart LARP".into())
    }
}

// Describes only the upcoming Present. Last successful IDs alone cannot
// distinguish a newly tagged frame from a repeated presentation of that ID.
#[derive(Clone, Copy)]
enum Prepared {
    Skipped(&'static str),
    Tagged {
        id: u32,
        previous_id: Option<u32>,
        history: Option<&'static str>,
        reset: bool,
        reset_source: &'static str,
    },
}

fn rejected(reason: &'static str, detail: String) -> &'static str {
    failure(Some(detail));
    reason
}

pub(crate) struct Context {
    api: Api,
    handle: Handle,
    latency: Session,
    flags: u32,
    enabled: bool,
    first_success: bool,
    last_tagged: Option<u32>,
    prepared: Prepared,
    // The SDK exposes a bounded set of status codes. Report each distinct
    // gap once; per-frame counts are recorded separately by reason.
    reported_gaps: std::collections::BTreeSet<(i32, i32, u32, u32, &'static str, Option<&'static str>, bool, &'static str)>,
    reported_local_resets: std::collections::BTreeSet<&'static str>,
    reported_skips: std::collections::BTreeSet<(&'static str, bool)>,
}

// SAFETY: all access to this SDK context is serialized by Host::presenter's mutex.
unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        self.latency.unpublish();
        READY.store(false, Relaxed);
        SHOWN.store(0, Relaxed);
        // Presenter releases its COM proxy and back-buffer resources before this field.
        // XeLL and both loaded modules still live while the SDK tears down.
        if let Some(host) = crate::host::host()
            && let Err(why) = host.wait_for_xess_queues()
        {
            tracing::warn!(%why, "XeSS-FG queue drain before destruction failed");
        }
        timing::collect();
        let code = unsafe { (self.api.destroy)(self.handle) };
        if code != 0 {
            tracing::warn!(code, "XeSS-FG context destruction failed");
        }
    }
}

impl Context {
    pub(crate) fn make(
        device: &ID3D12Device,
        queue: &ID3D12CommandQueue,
        factory: &IDXGIFactory2,
        window: HWND,
        desc: &DXGI_SWAP_CHAIN_DESC1,
        flags: u32,
    ) -> Result<(IDXGISwapChain3, Self), String> {
        let latency = Session::new(device)?;
        let api = Api::load()?;
        let mut handle = null_mut();
        // SAFETY: the device, queue, factory and window are the same ones used for normal DXGI.
        unsafe {
            initialized("CreateContext", (api.create)(device.as_raw(), &mut handle))?;
            if handle.is_null() {
                return Err("XeSS-FG returned a null context".into());
            }
            let context = Self {
                api,
                handle,
                latency,
                flags,
                enabled: false,
                first_success: false,
                last_tagged: None,
                prepared: Prepared::Skipped("no_frame_prepared"),
                reported_gaps: Default::default(),
                reported_local_resets: Default::default(),
                reported_skips: Default::default(),
            };
            let api = &context.api;
            let mut props = Properties::default();
            initialized("GetProperties", (api.properties)(handle, &mut props))?;
            if props.max_interpolated < 1 {
                return Err("XeSS-FG offers no interpolated frames on this adapter".into());
            }
            initialized(
                "SetLatencyReduction",
                (api.latency)(handle, context.latency.raw()),
            )?;
            // Internal heaps and pipelines. Extract overlays from the final backbuffer by
            // comparing with the primary scene tagged before the overlay draws.
            let init = Init {
                flags,
                max_interpolated: 1,
                ui_mode: 4,
                ..std::mem::zeroed()
            };
            initialized(
                "InitFromSwapChainDesc",
                (api.init)(
                    handle,
                    window.0,
                    desc,
                    null_mut(),
                    queue.as_raw(),
                    factory.as_raw(),
                    &init,
                ),
            )?;
            initialized("SetNumInterpolatedFrames", (api.count)(handle, 1))?;
            checked("SetUiCompositionState", (api.ui_composition)(handle, 1))?;
            checked("SetEnabled(false)", (api.enabled)(handle, 0))?;
            let mut proxy = null_mut();
            initialized(
                "GetSwapChainPtr",
                (api.proxy)(handle, &IDXGISwapChain3::IID, &mut proxy),
            )?;
            if proxy.is_null() {
                return Err("XeSS-FG returned a null swap chain".into());
            }
            let proxy = IDXGISwapChain3::from_raw(proxy);
            context.latency.publish()?;
            READY.store(true, Relaxed);
            failure(None);
            tracing::info!(
                flags,
                adapter_limit = props.max_interpolated,
                "XeSS-FG proxy swap chain ready for 2x"
            );
            Ok((proxy, context))
        }
    }

    fn set_interpolation(&mut self, enable: bool) -> Result<(), String> {
        if self.enabled != enable {
            checked("SetEnabled", unsafe { (self.api.enabled)(self.handle, u32::from(enable)) })?;
            self.enabled = enable;
        }
        Ok(())
    }

    /// Missing inputs require a real pass-through. Keep XeLL armed so the
    /// next simulation/submit can provide valid markers without another mode transition.
    pub(crate) fn skip(&mut self, reason: &'static str) {
        self.prepared = Prepared::Skipped(reason);
        SHOWN.store(0, Relaxed);
        if let Err(why) = self.set_interpolation(false) {
            failure(Some(why));
        }
    }

    /// An explicit mode switch or resize releases both interpolation and low latency.
    pub(crate) fn pause(&mut self) {
        self.skip("mode_change");
        if !self.enabled && let Err(why) = self.latency.set_enabled(false) {
            failure(Some(why));
        }
    }

    /// Record Intel's immediate copies into the host present list, after its primary
    /// plane and before overlays. No tagged input can be overwritten by the next frame.
    pub(crate) fn tag(
        &mut self,
        list: &crate::host::HostList,
        back: &ID3D12Resource,
        state: D3D12_RESOURCE_STATES,
        size: [u32; 2],
        id: u32,
        inputs: &ForStreamline,
    ) -> Result<(), &'static str> {
        if self.flags != inputs.xess_flags() {
            return Err(rejected("input_conventions", format!(
                "XeSS-FG paused: the scene depth/motion conventions ({:#x}) differ from this proxy ({:#x}); \
                 interpolation resumes when they match, or select MVFG in F10",
                inputs.xess_flags(), self.flags
            )));
        }
        if inputs.render != inputs.vectors_size {
            return Err(rejected("depth_motion_extent_mismatch", "XeSS-FG requires matching depth and motion-vector extents".into()));
        }
        let resources = [
            (0, back, size, state),
            (
                1,
                &inputs.depth,
                inputs.render,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
            (
                2,
                &inputs.vectors,
                inputs.vectors_size,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
        ];
        for (_, texture, extent, _) in &resources {
            let desc = unsafe { texture.GetDesc() };
            if extent.contains(&0) || u64::from(extent[0]) > desc.Width || extent[1] > desc.Height {
                return Err(rejected("invalid_resource_extent", "XeSS-FG input extent exceeds its resource".into()));
            }
        }
        // Start XeLL on genuine scene inputs, even if this frame began with
        // low latency off. Only a later frame carrying its actual XeLL ID can tag.
        self.latency.set_enabled(true).map_err(|why| rejected("xell_mode_failed", why))?;
        if id == 0 { return Err("no_valid_xell_id"); }
        let previous_id = self.last_tagged;
        if let Some(previous) = previous_id {
            let advance = id.wrapping_sub(previous);
            if advance == 0 { return Err("repeated_xell_id"); }
            if advance > i32::MAX as u32 { return Err("out_of_order_xell_id"); }
        }
        // Disabling XeSS-FG already invalidates its history on re-enable.
        // Forward actual input resets (e.g. a camera cut); don't request a
        // second reason to skip interpolation solely for a mode change.
        let constants = inputs.xess_constants();
        let reset = constants.reset != 0;
        let reset_source = inputs.xess_reset_source();
        let history = if !self.enabled {
            Some(if previous_id.is_some() { "after_reenable" } else { "initial_enable" })
        } else if reset {
            Some("input_history_reset")
        } else if previous_id.is_some_and(|last| id != last.wrapping_add(1).max(1)) {
            Some("nonconsecutive_present_ids")
        } else {
            None
        };
        self.set_interpolation(true).map_err(|why| rejected("fg_enable_failed", why))?;
        for (kind, texture, extent, state) in resources {
            let data = Resource {
                kind,
                validity: 1,
                base: [0; 2],
                extent,
                resource: texture.as_raw(),
                state,
            };
            checked("TagFrameResource", unsafe {
                (self.api.resource)(self.handle, list.list.as_raw(), id, &data)
            }).map_err(|why| rejected(match kind {
                0 => "tag_scene_failed",
                1 => "tag_depth_failed",
                _ => "tag_motion_failed",
            }, why))?;
        }
        checked("TagFrameConstants", unsafe {
            (self.api.constants)(self.handle, id, &constants)
        }).map_err(|why| rejected("tag_constants_failed", why))?;
        checked("SetPresentId", unsafe {
            (self.api.present_id)(self.handle, id)
        }).map_err(|why| rejected("set_present_id_failed", why))?;
        self.last_tagged = Some(id);
        self.prepared = Prepared::Tagged { id, previous_id, history, reset, reset_source };
        Ok(())
    }

    pub(crate) fn present(
        &mut self,
        host: &crate::host::Host,
        queue: &ID3D12CommandQueue,
        swap_chain: &IDXGISwapChain3,
        frame: u64,
        id: u32,
        requested: bool,
    ) -> HRESULT {
        let eligible = requested && self.enabled && matches!(self.prepared, Prepared::Tagged { id: tagged, .. } if tagged == id);
        let mut sample = timing::begin(host, queue, eligible, frame);
        self.present_start(id);
        let started = crate::cardzones::stage_times().then(std::time::Instant::now);
        // SAFETY: the live proxy belongs to this presenter and context.
        let result = unsafe { swap_chain.Present(0, crate::host::present_flags()) };
        let elapsed = started.map(|start| start.elapsed());
        if let Some(probe) = sample.as_mut() { probe.end(); }
        let confirmed = self.present_end(id, result, requested);
        if let Some(probe) = sample.as_mut() { probe.confirm(confirmed); }
        if let Some(elapsed) = elapsed {
            // Use the same observation clock as the submission and relay peaks.
            crate::host::waits::xess_present(crate::frame::current(), elapsed.as_micros() as u64, confirmed);
        }
        result
    }

    fn present_start(&self, id: u32) {
        if id != 0 {
            self.latency.present_start(id);
        }
    }
    fn present_end(&mut self, id: u32, result: HRESULT, requested: bool) -> bool {
        if id != 0 {
            self.latency.present_end(id);
        }
        let prepared = std::mem::replace(&mut self.prepared, Prepared::Skipped("no_frame_prepared"));
        if !self.enabled {
            if requested {
                let reason = match prepared {
                    Prepared::Skipped(reason) => reason,
                    Prepared::Tagged { .. } => "disabled_after_tag",
                };
                if result.0 == 0 {
                    stats::record_with_reason(stats::Outcome::Passthrough, reason);
                    if self.first_success && self.reported_skips.insert((reason, id != 0)) {
                        tracing::info!(id, reason, has_xell_id = id != 0, "XeSS-FG: a rendered frame passed through after 2x");
                    }
                } else {
                    stats::record_with_reason(stats::Outcome::Unverified, "dxgi_present_not_s_ok");
                }
            }
            return false;
        }
        let mut status = PresentStatus::default();
        let code = unsafe { (self.api.status)(self.handle, &mut status) };
        let (current, previous_id, history, reset, reset_source) = match prepared {
            Prepared::Tagged { id: tagged, previous_id, history, reset, reset_source } => {
                (tagged == id && id != 0, previous_id, history, reset, reset_source)
            }
            Prepared::Skipped(_) => (false, None, None, false, "none"),
        };
        let verified = current && result.0 == 0 && code == 0 && status.enabled != 0;
        let success = verified && status.result == 0 && status.frames == 2;
        if requested {
            let (outcome, reason) = if success {
                (stats::Outcome::Confirmed2x, "confirmed_2x")
            } else if verified && status.result >= 0 && status.frames == 1 {
                let reason = match status.result {
                    0 => history.unwrap_or("intel_single"),
                    3 => match (history, reset_source) {
                        (Some("initial_enable"), _) => "intel_too_few_frames_initial_enable",
                        (Some("after_reenable"), _) => "intel_too_few_frames_after_reenable",
                        (Some("input_history_reset"), "title") => "intel_too_few_frames_title_reset",
                        (Some("input_history_reset"), "inherited_title") => "intel_too_few_frames_inherited_title_reset",
                        (Some("input_history_reset"), _) => "intel_too_few_frames_input_reset",
                        (Some("nonconsecutive_present_ids"), _) => "intel_too_few_frames_nonconsecutive_ids",
                        _ => "intel_too_few_frames_unexplained",
                    },
                    4 => "intel_frame_id_mismatch",
                    6 => "intel_resource_size_change",
                    _ => "intel_single_warning",
                };
                (stats::Outcome::Single, reason)
            } else {
                let reason = if result.0 != 0 { "dxgi_present_not_s_ok" }
                    else if !current { "no_current_tags" }
                    else if code != 0 { "intel_status_unavailable" }
                    else if status.result < 0 { "intel_frame_error" }
                    else if status.enabled == 0 { "intel_reports_disabled" }
                    else { "intel_unverified_frame_count" };
                (stats::Outcome::Unverified, reason)
            };
            stats::record_with_reason(outcome, reason);
            if !success && self.reported_gaps.insert((code, status.result, status.enabled, status.frames, reason, history, reset, reset_source)) {
                tracing::info!(id, ?previous_id, reason, reset, reset_source, dxgi = result.0, status_code = code, frame_result = status.result,
                    enabled = status.enabled, frames_presented = status.frames, history = ?history,
                    "XeSS-FG: Intel present status for a gap");
            }
            if success && !reset && matches!(reset_source, "sr_history" | "view_history")
                && self.reported_local_resets.insert(reset_source)
            {
                tracing::info!(id, ?previous_id, reset_source, frames_presented = status.frames,
                    "XeSS-FG: Intel confirmed 2x across another backend's history reset");
            }
        }
        // The SDK can disable itself on a fullscreen transition or an error.
        // A subsequent fully tagged frame must actually re-enable Intel FG.
        if current && result.0 == 0 && code == 0 && status.enabled == 0 {
            self.enabled = false;
        }
        SHOWN.store(if success { 2 } else { 0 }, Relaxed);
        if success {
            failure(None);
            if !self.first_success {
                self.first_success = true;
                tracing::info!(
                    id,
                    frames_presented = status.frames,
                    "XeSS-FG: proxy Present S_OK and Intel reports 2 frames presented"
                );
            }
        } else if code < 0 || status.result < 0 {
            failure(Some(format!(
                "XeSS-FG GetLastPresentStatus={code}, frameGenResult={}, framesPresented={}",
                status.result, status.frames
            )));
        }
        success
    }
}
