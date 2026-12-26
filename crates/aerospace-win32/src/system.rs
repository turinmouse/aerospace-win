use aerospace_core::command::VolumeAction;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Console::{
    AttachConsole, SetConsoleCtrlHandler, ATTACH_PARENT_PROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

const RUN_KEY_PATH: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE_NAME: PCWSTR = w!("AeroSpaceWin");

pub fn set_start_at_login(enabled: bool) -> Result<(), String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
    let exe_quoted = format!("\"{}\"", exe_path.display());

    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY_PATH,
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err(format!("Failed to open HKCU Run registry key: {status:?}"));
        }

        let result = if enabled {
            let wide: Vec<u16> = exe_quoted.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, RUN_VALUE_NAME, 0, REG_SZ, Some(bytes))
        } else {
            let del = RegDeleteValueW(hkey, RUN_VALUE_NAME);
            // Ignore ERROR_FILE_NOT_FOUND when removing an already absent entry.
            if del.0 == 2 {
                windows::Win32::Foundation::ERROR_SUCCESS
            } else {
                del
            }
        };
        let _ = RegCloseKey(hkey);
        if result.is_err() {
            return Err(format!("Failed to update start-at-login registry value: {result:?}"));
        }
    }
    Ok(())
}

pub fn execute_volume(action: VolumeAction) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let res = (|| -> Result<(), String> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("CoCreateInstance MMDeviceEnumerator failed: {e}"))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .map_err(|e| format!("GetDefaultAudioEndpoint failed: {e}"))?;
            let endpoint: IAudioEndpointVolume = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Activate IAudioEndpointVolume failed: {e}"))?;

            match action {
                VolumeAction::Up => {
                    let cur = endpoint
                        .GetMasterVolumeLevelScalar()
                        .map_err(|e| e.to_string())?;
                    endpoint
                        .SetMasterVolumeLevelScalar((cur + 0.0625).min(1.0), std::ptr::null())
                        .map_err(|e| e.to_string())?;
                }
                VolumeAction::Down => {
                    let cur = endpoint
                        .GetMasterVolumeLevelScalar()
                        .map_err(|e| e.to_string())?;
                    endpoint
                        .SetMasterVolumeLevelScalar((cur - 0.0625).max(0.0), std::ptr::null())
                        .map_err(|e| e.to_string())?;
                }
                VolumeAction::MuteOn => {
                    endpoint
                        .SetMute(true, std::ptr::null())
                        .map_err(|e| e.to_string())?;
                }
                VolumeAction::MuteOff => {
                    endpoint
                        .SetMute(false, std::ptr::null())
                        .map_err(|e| e.to_string())?;
                }
                VolumeAction::MuteToggle => {
                    let muted = endpoint.GetMute().map_err(|e| e.to_string())?.as_bool();
                    endpoint
                        .SetMute(!muted, std::ptr::null())
                        .map_err(|e| e.to_string())?;
                }
                VolumeAction::Set(pct) => {
                    let scalar = (pct.min(100) as f32) / 100.0;
                    endpoint
                        .SetMasterVolumeLevelScalar(scalar, std::ptr::null())
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        })();
        CoUninitialize();
        res
    }
}

pub fn spawn_shell_detached(script: &str, env: &indexmap::IndexMap<String, String>) {
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/C", script]);
    cmd.env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
    if let Err(e) = cmd.spawn() {
        tracing::warn!("exec-and-forget failed for '{script}': {e}");
    }
}

pub fn spawn_process_detached(
    program: &str,
    args: &[String],
    env: &indexmap::IndexMap<String, String>,
) {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
    if let Err(e) = cmd.spawn() {
        tracing::warn!("exec process failed for '{program}': {e}");
    }
}

pub struct ConfigWatcher {
    stop: Arc<AtomicBool>,
}

impl ConfigWatcher {
    pub fn watch(config_path: &Path, tx: Sender<()>) -> Result<Self, String> {
        let path = config_path.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        thread::spawn(move || {
            let mut last_mtime: Option<SystemTime> =
                std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let mut last_content: Option<Vec<u8>> = std::fs::read(&path).ok();

            while !stop_flag.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(250));
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                let cur_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                if cur_mtime != last_mtime {
                    let cur_content = std::fs::read(&path).ok();
                    if cur_content.is_some() && cur_content != last_content {
                        last_mtime = cur_mtime;
                        last_content = cur_content;
                        let _ = tx.send(());
                    } else {
                        last_mtime = cur_mtime;
                    }
                }
            }
        });

        Ok(Self { stop })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

static CTRL_C_TX: OnceLock<Mutex<Option<Sender<()>>>> = OnceLock::new();

pub fn install_ctrl_c_handler(tx: Sender<()>) {
    let slot = CTRL_C_TX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(tx);
    }
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}

unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> BOOL {
    if let Some(slot) = CTRL_C_TX.get() {
        if let Ok(guard) = slot.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.send(());
                return BOOL(1);
            }
        }
    }
    BOOL(0)
}

pub fn attach_parent_console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn enable_per_monitor_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    pub fn acquire(name: &str) -> Result<Self, String> {
        let sanitized: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let mutex_name = format!("Local\\AeroSpaceWin-{sanitized}");
        let wide: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(wide.as_ptr()))
                .map_err(|e| format!("Failed to create single-instance mutex: {e}"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Err(format!(
                    "Another aerospace-win instance is already running for '{name}'"
                ));
            }
            Ok(Self { handle })
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn hidden_windows_state_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(PathBuf::from))?;
    Some(base.join("aerospace-win").join("hidden-windows.json"))
}

pub fn layout_state_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(PathBuf::from))?;
    Some(base.join("aerospace-win").join("layout-state.json"))
}

pub fn persist_hidden_windows(ids: &[u64]) {
    let Some(path) = hidden_windows_state_path() else {
        return;
    };
    if ids.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = format!(
        "[{}]",
        ids.iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    let _ = std::fs::write(&path, body);
}

pub fn load_and_clear_crashed_hidden_windows() -> Vec<u64> {
    let Some(path) = hidden_windows_state_path() else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let _ = std::fs::remove_file(&path);
    raw.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect()
}
