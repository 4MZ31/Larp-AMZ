use crate::settings::Values;
use std::{collections::BTreeSet, path::Path};
use windows::Win32::{
    Graphics::{
        Direct3D::D3D_FEATURE_LEVEL_12_0,
        Direct3D12::*,
        Dxgi::{Common::*, *},
        Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW},
    },
    Storage::FileSystem::*,
    System::{Registry::*, SystemInformation::*},
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

#[derive(Default)]
pub struct Screen {
    pub id: String,
    pub current: String,
    pub hdr: Option<bool>,
    pub modes: BTreeSet<(u32, u32, u32)>,
}
#[derive(Default)]
pub struct Hardware {
    pub gpu: String,
    pub vendor: u32,
    pub vram: usize,
    pub budget: Option<u64>,
    pub driver: String,
    pub dxr: Option<i32>,
    pub cpu: String,
    pub ram: u64,
    pub os: String,
    pub screens: Vec<Screen>,
    pub installed: Vec<(&'static str, Option<String>)>,
    pub problem: Option<String>,
}

fn read_string(key: PCWSTR, name: PCWSTR) -> String {
    let mut buf = [0u16; 256];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: RegGetValue receives the buffer length in bytes, including the NUL.
    if unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    }
    .is_ok()
    {
        wide(&buf).trim().to_owned()
    } else {
        "—".into()
    }
}
fn wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(buf.split(|c| *c == 0).next().unwrap_or_default())
}
fn version(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: query reads from this owned version block while it remains alive.
    unsafe {
        let n = GetFileVersionInfoSizeW(&file, None);
        if n > 0 && n < 16 * 1024 * 1024 {
            let mut data = vec![0u8; n as usize];
            let mut ptr = std::ptr::null_mut();
            let mut size = 0;
            if GetFileVersionInfoW(&file, Some(0), n, data.as_mut_ptr().cast()).is_ok()
                && VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut ptr, &mut size).as_bool()
                && !ptr.is_null()
                && size as usize >= size_of::<VS_FIXEDFILEINFO>()
            {
                let info = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
                return Some(dotted(
                    ((info.dwFileVersionMS as u64) << 32) | info.dwFileVersionLS as u64,
                ));
            }
        }
    }
    Some("Présent".into())
}
fn dotted(bits: u64) -> String {
    format!(
        "{}.{}.{}.{}",
        bits >> 48,
        (bits >> 32) & 65535,
        (bits >> 16) & 65535,
        bits & 65535
    )
}

fn screen(output: &IDXGIOutput) -> Option<Screen> {
    // SAFETY: all DXGI interfaces are owned on this thread. Count is bounded
    // and passed back to DXGI as the capacity, in elements.
    unsafe {
        let desc = output.GetDesc().ok()?;
        if !desc.AttachedToDesktop.as_bool() {
            return None;
        }
        let id = wide(&desc.DeviceName)
            .strip_prefix(r"\\.\DISPLAY")?
            .to_owned();
        let hdr = output
            .cast::<IDXGIOutput6>()
            .and_then(|o| o.GetDesc1())
            .ok()
            .map(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let current = if EnumDisplaySettingsW(
            PCWSTR(desc.DeviceName.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode,
        )
        .as_bool()
        {
            format!(
                "{} × {} · {} Hz",
                mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency
            )
        } else {
            "Fréquence Windows".into()
        };
        let mut modes = BTreeSet::new();
        let mut n = 0;
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        if output
            .GetDisplayModeList(format, DXGI_ENUM_MODES(0), &mut n, None)
            .is_ok()
            && (1..=16384).contains(&n)
        {
            let mut buf = vec![DXGI_MODE_DESC::default(); n as usize];
            if output
                .GetDisplayModeList(format, DXGI_ENUM_MODES(0), &mut n, Some(buf.as_mut_ptr()))
                .is_ok()
            {
                for m in buf.into_iter().take(n as usize) {
                    if m.RefreshRate.Denominator != 0 {
                        modes.insert((
                            m.Width,
                            m.Height,
                            (m.RefreshRate.Numerator as f64 / m.RefreshRate.Denominator as f64)
                                .round() as u32,
                        ));
                    }
                }
            }
        }
        Some(Screen {
            id,
            current,
            hdr,
            modes,
        })
    }
}

fn suitable(adapter: Option<&IDXGIAdapter1>) -> windows::core::Result<ID3D12Device> {
    // Same device and barrier requirement as larp_gpu::host::create_host_device.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        match adapter {
            Some(a) => D3D12CreateDevice(a, D3D_FEATURE_LEVEL_12_0, &mut device)?,
            None => D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)?,
        }
        let device = device.ok_or_else(windows::core::Error::empty)?;
        let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS12,
            (&raw mut opts).cast(),
            size_of_val(&opts) as u32,
        )?;
        if !opts.EnhancedBarriersSupported.as_bool() {
            return Err(windows::core::Error::empty());
        }
        Ok(device)
    }
}

impl Hardware {
    pub fn detect(root: &Path) -> Self {
        let nt = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GlobalMemoryStatusEx(&mut mem) };
        let mut h = Self {
            cpu: read_string(
                w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
                w!("ProcessorNameString"),
            ),
            os: format!(
                "Windows {} · build {}",
                read_string(nt, w!("DisplayVersion")),
                read_string(nt, w!("CurrentBuildNumber"))
            ),
            ram: mem.ullTotalPhys >> 20,
            ..Default::default()
        };
        if let Err(e) = h.probe() {
            h.problem = Some(format!(
                "DirectX 12 et barrières avancées indisponibles ({})",
                e.code()
            ));
        }
        let bin = root.join("bin");
        for (name, file) in [
            ("FSR API", "fsr/amd_fidelityfx_loader_dx12.dll"),
            ("FSR", "fsr/amd_fidelityfx_upscaler_dx12.dll"),
            ("FSR FG", "fsr/amd_fidelityfx_framegeneration_dx12.dll"),
            ("XeSS FG", "xess/libxess_fg.dll"),
            ("XeLL", "xess/libxell.dll"),
            ("DLSS", "dlss/nvngx_dlss.dll"),
            ("DLSS FG", "dlss/nvngx_dlssg.dll"),
            ("Streamline", "streamline/sl.interposer.dll"),
            ("DittoSR", "dittosr/amd_fidelityfx_dx12.dll"),
            ("Neural", "dlss5nr/dlss5nr_runtime.dll"),
            ("Modèle NR", "dlss5nr/nvngx_dlssnr.dll"),
            ("Agility SDK", "D3D12/D3D12Core.dll"),
        ] {
            let mut found = version(&bin.join(file));
            if found.is_none() {
                let dll = Path::new(file).file_name().unwrap();
                found = match name {
                    "DLSS" | "DLSS FG" => version(&bin.join(dll)),
                    "Streamline" => version(&bin.join("dlss").join(dll)),
                    _ => None,
                };
            }
            h.installed.push((name, found));
        }
        let shim = [
            "d4r-native/larp-d4r-sr.dll",
            "d4r-native/nvngx.dll",
            "d4r/_nvngx.dll",
        ]
        .into_iter()
        .find_map(|f| version(&bin.join(f)));
        h.installed.push(("d4r", shim));
        let ngx = ["nvngx.dll", "_nvngx.dll", "dlss/_nvngx.dll"]
            .into_iter()
            .find_map(|f| version(&bin.join(f)));
        h.installed.push(("NGX local", ngx));
        h
    }

    fn probe(&mut self) -> windows::core::Result<()> {
        // SAFETY: local COM owners, device and descriptors never cross the UI boundary.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let mut idx = 0;
            while let Ok(a) = factory.EnumAdapters1(idx) {
                idx += 1;
                let mut n = 0;
                while let Ok(out) = a.EnumOutputs(n) {
                    n += 1;
                    if let Some(s) = screen(&out) {
                        self.screens.push(s);
                    }
                }
            }
            let mut selected = None;
            if let Ok(f) = factory.cast::<IDXGIFactory6>() {
                let mut n = 0;
                while let Ok(a) = f.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                    n,
                    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                ) {
                    n += 1;
                    if a.GetDesc1()
                        .is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0)
                    {
                        continue;
                    }
                    if let Ok(dev) = suitable(Some(&a)) {
                        selected = Some(dev);
                        break;
                    }
                }
            }
            let device = match selected {
                Some(d) => d,
                None => suitable(None)?,
            };
            let a: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid())?;
            let d = a.GetDesc1()?;
            self.gpu = wide(&d.Description);
            self.vendor = d.VendorId;
            self.vram = d.DedicatedVideoMemory >> 20;
            self.driver = a
                .CheckInterfaceSupport(&IDXGIDevice::IID)
                .map(|v| dotted(v as u64))
                .unwrap_or_else(|_| "—".into());
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if let Ok(a3) = a.cast::<IDXGIAdapter3>()
                && a3
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
                    .is_ok()
            {
                self.budget = Some(info.Budget.saturating_sub(info.CurrentUsage) >> 20);
            }
            let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
            if device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS5,
                    (&raw mut opts).cast(),
                    size_of_val(&opts) as u32,
                )
                .is_ok()
            {
                self.dxr = Some(opts.RaytracingTier.0);
                if self.dxr == Some(0) {
                    self.problem =
                        Some("Ce GPU ne prend pas en charge le ray tracing DXR requis".into());
                }
            }
        }
        Ok(())
    }

    pub fn has(&self, name: &str) -> bool {
        self.installed
            .iter()
            .any(|(n, v)| *n == name && v.is_some())
    }
    pub fn reason(&self, key: &str, v: &str, vals: &Values) -> Option<&'static str> {
        if matches!(v, "off" | "default") {
            return None;
        }
        let amd = self.vendor == 0x1002;
        let nvidia = self.vendor == 0x10de;
        let fg = vals
            .get("frame_generator")
            .map(String::as_str)
            .unwrap_or("default");
        let up = vals
            .get("upscaler")
            .map(String::as_str)
            .unwrap_or("default");
        match (key, v) {
            ("frame_generation", _) if up == "off" => {
                Some("Sélectionnez un upscaler pour fournir profondeur et mouvements")
            }
            ("fg_backend", "streamline") if !self.has("Streamline") => Some("Streamline absent"),
            ("frame_generator", "fsr" | "mvfg" | "ditto")
                if vals.get("fg_backend").is_some_and(|b| b == "streamline") =>
            {
                Some("Streamline utilise uniquement DLSS FG")
            }
            ("dlss_preset", _) if !matches!(up, "default" | "dlss") => {
                Some("Sélectionnez DLSS pour modifier cette préférence")
            }
            ("fsr_version", _) if !matches!(up, "default" | "fsr") => {
                Some("Sélectionnez FSR pour modifier cette préférence")
            }
            ("display_monitor", id) if !self.screens.iter().any(|s| s.id == id) => {
                Some("Écran déconnecté")
            }
            ("hdr", "on")
                if !self.screens.is_empty()
                    && self
                        .screens
                        .iter()
                        .filter(|s| {
                            vals["display_monitor"] == "default" || vals["display_monitor"] == s.id
                        })
                        .all(|s| s.hdr == Some(false)) =>
            {
                Some("Activez le HDR dans Windows sur cet écran")
            }
            ("upscaler", "dlss")
                if !self.has("d4r") && !self.has("DLSS") && !self.has("NGX local") =>
            {
                Some(if amd {
                    "Préparez d4r dans Diagnostics"
                } else {
                    "Module DLSS absent"
                })
            }
            ("upscaler", "fsr") if !self.has("FSR API") || !self.has("FSR") => {
                Some("Modules FSR absents")
            }
            ("upscaler", "dittosr") | ("frame_generator", "ditto") if !self.has("DittoSR") => {
                Some("Module DittoSR absent")
            }
            ("frame_generator", "fsr") if !self.has("FSR API") || !self.has("FSR FG") => {
                Some("Modules FSR FG absents")
            }
            ("frame_generator", "dlss") if !self.has("DLSS FG") => {
                Some("DLSS FG absent, d4r ne fournit que la super-résolution")
            }
            ("frame_generator", "xess") if !self.has("XeSS FG") || !self.has("XeLL") => {
                Some("Modules XeSS FG et XeLL nécessaires")
            }
            ("frame_generation", "3x" | "4x" | "5x" | "6x")
                if matches!(fg, "fsr" | "xess" | "ditto")
                    || (fg == "default" && !nvidia && self.has("FSR FG")) =>
            {
                Some("Ce générateur est limité à 2×")
            }
            ("neural_rendering", "on")
                if (self.vendor != 0 && !amd) || !self.has("Neural") || !self.has("Modèle NR") =>
            {
                Some("Runtime et modèle neuronaux Radeon nécessaires")
            }
            ("antilag2", _) if !amd => Some("Anti-Lag 2 nécessite une Radeon"),
            ("nvapi_cvv" | "reflex", _) if !nvidia => Some("Fonction du pilote NVIDIA"),
            ("keep_graphics_pipelines", "on") if self.ram < 60 * 1024 => {
                Some("64 Go de mémoire système recommandés par le moteur")
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translation_layer_is_independent_from_native_frame_generation() {
        let mut gpu = Hardware {
            vendor: 0x1002,
            ..Default::default()
        };
        let v = Values::new();
        assert!(gpu.reason("upscaler", "dlss", &v).is_some());
        gpu.installed.push(("d4r", Some("Présent".into())));
        assert_eq!(gpu.reason("upscaler", "dlss", &v), None);
        assert!(gpu.reason("frame_generator", "dlss", &v).is_some());
    }
}
