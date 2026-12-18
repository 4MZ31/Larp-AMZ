use anyhow::Result;
use eframe::egui::{self, Key};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
use windows::{
    Gaming::Input::*,
    Win32::{
        Foundation::*,
        System::{Com::*, Diagnostics::ToolHelp::*, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PWSTR, w},
};

pub fn error(text: &str) {
    let text = windows::core::HSTRING::from(text);
    unsafe {
        let _ = MessageBoxW(None, &text, w!("LARP AMZ"), MB_ICONERROR);
    }
}

pub fn choose(folder: bool) -> Result<Option<PathBuf>> {
    // Run on a fresh STA, so the file dialog never changes the UI apartment.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| -> Result<Option<PathBuf>> {
            let picker: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut options = picker.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
            if folder {
                options |= FOS_PICKFOLDERS;
                picker.SetTitle(w!("Choose the folder containing game_scarlett_master.exe"))?;
            } else {
                picker.SetTitle(w!("Import a LARP AMZ profile"))?;
            }
            picker.SetOptions(options)?;
            if let Err(e) = picker.Show(None) {
                if e.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(e.into());
            }
            let name = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            use std::os::windows::ffi::OsStringExt;
            let path = PathBuf::from(std::ffi::OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.as_ptr().cast()));
            Ok(Some(path))
        })();
        CoUninitialize();
        result
    }
}

// The game can hand off to another process on a restart. Compare the full
// path, not just its name, before editing settings or running another child.
pub fn running(root: &Path) -> Result<bool> {
    let exe = root.join("bin/larp.exe").canonicalize()?;
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(list, &mut entry);
        let mut found = false;
        while next.is_ok() {
            let name = String::from_utf16_lossy(
                entry
                    .szExeFile
                    .split(|c| *c == 0)
                    .next()
                    .unwrap_or_default(),
            );
            if name.eq_ignore_ascii_case("larp.exe")
                && let Ok(process) = OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    entry.th32ProcessID,
                )
            {
                let mut buf = vec![0u16; 32768];
                let mut size = buf.len() as u32;
                let query = QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut size,
                );
                let _ = CloseHandle(process);
                if query.is_ok() {
                    use std::os::windows::ffi::OsStringExt;
                    let file = PathBuf::from(std::ffi::OsString::from_wide(&buf[..size as usize]));
                    if file.canonicalize().is_ok_and(|p| p == exe) {
                        found = true;
                        break;
                    }
                }
            }
            next = Process32NextW(list, &mut entry);
        }
        let _ = CloseHandle(list);
        Ok(found)
    }
}

fn keys(b: GamepadButtons) -> impl Iterator<Item = Key> {
    use GamepadButtons as B;
    [
        (B::DPadUp, Key::ArrowUp),
        (B::DPadDown, Key::ArrowDown),
        (B::DPadLeft, Key::ArrowLeft),
        (B::DPadRight, Key::ArrowRight),
        (B::LeftShoulder, Key::PageUp),
        (B::RightShoulder, Key::PageDown),
        (B::A, Key::Enter),
        (B::B, Key::Escape),
    ]
    .into_iter()
    .filter_map(move |(button, key)| b.contains(button).then_some(key))
}

fn read_pad() -> (GamepadButtons, bool) {
    use GamepadButtons as B;
    let mut bits = B::None;
    let mut connected = false;
    if let Ok(pads) = Gamepad::Gamepads() {
        for p in &pads {
            if let Ok(r) = p.GetCurrentReading() {
                connected = true;
                bits |= r.Buttons;
                if r.LeftThumbstickY > 0.65 {
                    bits |= B::DPadUp;
                }
                if r.LeftThumbstickY < -0.65 {
                    bits |= B::DPadDown;
                }
                if r.LeftThumbstickX > 0.65 {
                    bits |= B::DPadRight;
                }
                if r.LeftThumbstickX < -0.65 {
                    bits |= B::DPadLeft;
                }
            }
        }
    }
    // Standard HID layout exposed for unmapped DS4 / DualSense controllers.
    if let Ok(pads) = RawGameController::RawGameControllers() {
        for p in &pads {
            if p.HardwareVendorId() != Ok(0x54c)
                || !matches!(p.HardwareProductId(), Ok(0x05c4 | 0x09cc | 0x0ce6 | 0x0df2))
                || Gamepad::FromGameController(&p).is_ok()
            {
                continue;
            }
            let mut buttons = vec![false; p.ButtonCount().unwrap_or(0).clamp(0, 128) as usize];
            let mut hats = vec![
                GameControllerSwitchPosition::Center;
                p.SwitchCount().unwrap_or(0).clamp(0, 8) as usize
            ];
            let mut axes = vec![0.0; p.AxisCount().unwrap_or(0).clamp(0, 32) as usize];
            if buttons.len() < 6
                || p.GetCurrentReading(&mut buttons, &mut hats, &mut axes)
                    .is_err()
            {
                continue;
            }
            connected = true;
            for (index, flag) in [
                (1, B::A),
                (2, B::B),
                (4, B::LeftShoulder),
                (5, B::RightShoulder),
            ] {
                if buttons[index] {
                    bits |= flag;
                }
            }
            if let Some(hat) = hats.first() {
                bits |= match hat.0 {
                    1 => B::DPadUp,
                    3 => B::DPadRight,
                    5 => B::DPadDown,
                    7 => B::DPadLeft,
                    _ => B::None,
                };
            }
        }
    }
    (bits, connected)
}

pub fn pad(ctx: egui::Context) -> mpsc::Receiver<Key> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
        let mut last = GamepadButtons::None;
        let mut connected = false;
        loop {
            let foreground = unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
                pid == std::process::id()
            };
            if foreground {
                let (now, present) = read_pad();
                connected = present;
                for key in keys(GamepadButtons(now.0 & !last.0)) {
                    if tx.send(key).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
                last = now;
            }
            std::thread::sleep(Duration::from_millis(if !foreground {
                500
            } else if connected {
                16
            } else {
                400
            }));
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    #[test]
    fn controller_confirm_back_and_pages() {
        use super::*;
        use GamepadButtons as B;
        assert_eq!(
            keys(B::A | B::B | B::RightShoulder).collect::<Vec<_>>(),
            [Key::PageDown, Key::Enter, Key::Escape]
        );
    }
}
