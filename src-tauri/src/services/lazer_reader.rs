//! Pure native Rust osu!lazer (64-bit .NET CoreCLR) memory reader.
//!
//! Detects 64-bit `osu!.exe` processes, automatically fetches version-matched
//! field offsets from `tosu.app/offsets/<version>.json` (with `osuck.net` and
//! GitHub master fallbacks + local disk cache), reads live beatmap, state,
//! gameplay, results screen, and calculates live PP via `rosu-pp` in lazer mode.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rosu_pp::any::DifficultyAttributes;
use rosu_pp::{Beatmap as RosuBeatmap, Difficulty, Performance};
use rtosu_dataprovider::beatmap::{
    BeatmapMode, BeatmapSnapshot, BeatmapStatus, ObjectCounts, StatValue,
};
use rtosu_dataprovider::client::{mod_acronyms, ModEntry};
use rtosu_dataprovider::pp::{DetailedPp, LivePpResult, PpBreakdown};
use rtosu_dataprovider::v2::{
    ComboState, DirectPathState, FilesState, FoldersState, GameState, HealthBarState, HitsState,
    KeyOverlay, KeyOverlayButton, ModsState, OsuStatusState, PerformanceAccuracy, PerformanceState,
    PlayState, RankState, ResultsHitsState, ResultsScreenPp, ResultsScreenState, TosuV2Packet,
};
use serde_json::Value;

const ANCHOR_PATTERN: [u8; 12] = [
    0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x80, 0x44, 0x00, 0x00, 0x40, 0x44,
];
const FALLBACK_GAME_BASE_VTABLE: u64 = 7730957910016;

// LazerHitResults enum values (from osu.Game.Rulesets.Scoring.HitResult)
const HIT_MISS: i32 = 1;
const HIT_MEH: i32 = 2;
const HIT_OK: i32 = 3;
const HIT_GOOD: i32 = 4;
const HIT_GREAT: i32 = 5;
const HIT_PERFECT: i32 = 6;
const HIT_SMALL_TICK_HIT: i32 = 8;
const HIT_LARGE_TICK_HIT: i32 = 10;
const HIT_SLIDER_TAIL_HIT: i32 = 16;

#[derive(Debug, Clone)]
pub struct LazerProcessInfo {
    pub pid: u32,
    pub exe_path: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone, Default)]
pub struct CustomModOverrides {
    pub ar: Option<f32>,
    pub cs: Option<f32>,
    pub od: Option<f32>,
    pub hp: Option<f32>,
    pub is_classic: bool,
}

pub struct LazerPollResult {
    pub packet: TosuV2Packet,
    pub play_mods_array: Vec<Value>,
    pub results_mods_array: Vec<Value>,
}

#[derive(Debug, Clone)]
pub enum DetectedOsuProcess {
    Lazer(LazerProcessInfo),
    Stable,
}

#[cfg(target_os = "windows")]
mod win64 {
    use super::{DetectedOsuProcess, LazerProcessInfo};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    const TH32CS_SNAPPROCESS: u32 = 0x00000002;
    const PROCESS_VM_READ: u32 = 0x0010;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const STILL_ACTIVE: u32 = 259;
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_EXECUTE_READWRITE: u32 = 0x40;
    const PAGE_GUARD: u32 = 0x100;
    const PAGE_NOACCESS: u32 = 0x01;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[repr(C)]
    struct MemoryBasicInformation {
        base_address: usize,
        allocation_base: usize,
        allocation_protect: u32,
        partition_id: u16,
        _pad: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        r#type: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> *mut c_void;
        fn Process32FirstW(hSnapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(hSnapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> *mut c_void;
        fn CloseHandle(hObject: *mut c_void) -> i32;
        fn IsWow64Process(hProcess: *mut c_void, Wow64Process: *mut i32) -> i32;
        fn QueryFullProcessImageNameW(
            hProcess: *mut c_void,
            dwFlags: u32,
            lpExeName: *mut u16,
            lpdwSize: *mut u32,
        ) -> i32;
        fn ReadProcessMemory(
            hProcess: *mut c_void,
            lpBaseAddress: *const c_void,
            lpBuffer: *mut c_void,
            nSize: usize,
            lpNumberOfBytesRead: *mut usize,
        ) -> i32;
        fn VirtualQueryEx(
            hProcess: *mut c_void,
            lpAddress: *const c_void,
            lpBuffer: *mut MemoryBasicInformation,
            dwLength: usize,
        ) -> usize;
        fn GetExitCodeProcess(hProcess: *mut c_void, lpExitCode: *mut u32) -> i32;
    }

    #[link(name = "version")]
    extern "system" {
        fn GetFileVersionInfoSizeW(lptstrFilename: *const u16, lpdwHandle: *mut u32) -> u32;
        fn GetFileVersionInfoW(
            lptstrFilename: *const u16,
            dwHandle: u32,
            dwLen: u32,
            lpData: *mut c_void,
        ) -> i32;
        fn VerQueryValueW(
            pBlock: *const c_void,
            lpSubBlock: *const u16,
            lplpBuffer: *mut *const c_void,
            puLen: *mut u32,
        ) -> i32;
    }

    #[repr(C)]
    struct VsFixedFileInfo {
        dw_signature: u32,
        dw_struc_version: u32,
        dw_file_version_ms: u32,
        dw_file_version_ls: u32,
        dw_product_version_ms: u32,
        dw_product_version_ls: u32,
        dw_file_flags_mask: u32,
        dw_file_flags: u32,
        dw_file_os: u32,
        dw_file_type: u32,
        dw_file_subtype: u32,
        dw_file_date_ms: u32,
        dw_file_date_ls: u32,
    }

    pub struct Win64Process {
        handle: *mut c_void,
    }

    unsafe impl Send for Win64Process {}

    impl Drop for Win64Process {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
            }
        }
    }

    impl Win64Process {
        pub fn open(pid: u32) -> Option<Self> {
            let handle = unsafe {
                OpenProcess(
                    PROCESS_VM_READ | PROCESS_QUERY_INFORMATION,
                    0,
                    pid,
                )
            };
            if handle.is_null() {
                None
            } else {
                Some(Self { handle })
            }
        }

        pub fn is_alive(&self) -> bool {
            let mut code: u32 = 0;
            let ok = unsafe { GetExitCodeProcess(self.handle, &mut code) };
            ok != 0 && code == STILL_ACTIVE
        }

        pub fn read_bytes(&self, addr: u64, buf: &mut [u8]) -> bool {
            if addr < 0x10000 || buf.is_empty() {
                return false;
            }
            let mut read: usize = 0;
            let ok = unsafe {
                ReadProcessMemory(
                    self.handle,
                    addr as usize as *const c_void,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len(),
                    &mut read,
                )
            };
            ok != 0 && read == buf.len()
        }

        pub fn read_u8(&self, addr: u64) -> Option<u8> {
            let mut b = [0u8; 1];
            self.read_bytes(addr, &mut b).then_some(b[0])
        }

        pub fn read_i32(&self, addr: u64) -> Option<i32> {
            let mut b = [0u8; 4];
            self.read_bytes(addr, &mut b).then(|| i32::from_le_bytes(b))
        }

        pub fn read_i64(&self, addr: u64) -> Option<i64> {
            let mut b = [0u8; 8];
            self.read_bytes(addr, &mut b).then(|| i64::from_le_bytes(b))
        }

        pub fn read_u64(&self, addr: u64) -> Option<u64> {
            let mut b = [0u8; 8];
            self.read_bytes(addr, &mut b).then(|| u64::from_le_bytes(b))
        }

        pub fn read_f32(&self, addr: u64) -> Option<f32> {
            let mut b = [0u8; 4];
            self.read_bytes(addr, &mut b).then(|| f32::from_le_bytes(b))
        }

        pub fn read_f64(&self, addr: u64) -> Option<f64> {
            let mut b = [0u8; 8];
            self.read_bytes(addr, &mut b).then(|| f64::from_le_bytes(b))
        }

        /// Reads a .NET CoreCLR x64 `System.String` given a pointer to the string object.
        /// Layout: +0x00 MethodTable*, +0x08 i32 length (UTF-16 units), +0x0C u16 chars[].
        pub fn read_sharp_string(&self, str_obj: u64) -> String {
            if str_obj < 0x10000 {
                return String::new();
            }
            let len = match self.read_i32(str_obj + 0x8) {
                Some(l) if l > 0 && l <= 8192 => l as usize,
                _ => return String::new(),
            };
            let mut raw = vec![0u8; len * 2];
            if !self.read_bytes(str_obj + 0xC, &mut raw) {
                return String::new();
            }
            let u16s: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&u16s)
        }

        pub fn read_sharp_string_ptr(&self, field_addr: u64) -> String {
            match self.read_u64(field_addr) {
                Some(ptr) => self.read_sharp_string(ptr),
                None => String::new(),
            }
        }

        /// Scans committed read-write memory regions for all exact occurrences of `pattern`.
        pub fn scan_all(&self, pattern: &[u8]) -> Vec<u64> {
            let mut matches = Vec::new();
            if pattern.is_empty() {
                return matches;
            }
            let mut addr: usize = 0x10000;
            let max_addr: usize = 0x0000_7FFF_FFFF_0000;
            let mut mbi: MemoryBasicInformation = unsafe { std::mem::zeroed() };
            let mbi_size = std::mem::size_of::<MemoryBasicInformation>();
            let mut buf: Vec<u8> = Vec::new();

            while addr < max_addr {
                let ret = unsafe {
                    VirtualQueryEx(self.handle, addr as *const c_void, &mut mbi, mbi_size)
                };
                if ret == 0 {
                    break;
                }
                let next = mbi.base_address.saturating_add(mbi.region_size);
                let readable = mbi.state == MEM_COMMIT
                    && (mbi.protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0
                    && (mbi.protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE)) != 0;

                if readable && mbi.region_size >= pattern.len() && mbi.region_size <= 64 * 1024 * 1024
                {
                    buf.resize(mbi.region_size, 0);
                    let mut bytes_read: usize = 0;
                    let ok = unsafe {
                        ReadProcessMemory(
                            self.handle,
                            mbi.base_address as *const c_void,
                            buf.as_mut_ptr() as *mut c_void,
                            mbi.region_size,
                            &mut bytes_read,
                        )
                    };
                    if ok != 0 && bytes_read >= pattern.len() {
                        let slice = &buf[..bytes_read];
                        let first = pattern[0];
                        let mut i = 0;
                        let end = slice.len() - pattern.len();
                        while i <= end {
                            if slice[i] == first && &slice[i..i + pattern.len()] == pattern {
                                matches.push((mbi.base_address + i) as u64);
                                i += pattern.len();
                            } else {
                                i += 1;
                            }
                        }
                    }
                }

                if next <= addr {
                    break;
                }
                addr = next;
            }

            matches
        }
    }

    fn read_pe_file_version(path: &Path) -> Option<String> {
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut dummy: u32 = 0;
        let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut dummy) };
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if unsafe {
            GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr() as *mut c_void)
        } == 0
        {
            return None;
        }
        let sub: Vec<u16> = "\\\0".encode_utf16().collect();
        let mut ptr: *const c_void = std::ptr::null();
        let mut len: u32 = 0;
        if unsafe { VerQueryValueW(data.as_ptr() as *const c_void, sub.as_ptr(), &mut ptr, &mut len) }
            == 0
            || ptr.is_null()
            || (len as usize) < std::mem::size_of::<VsFixedFileInfo>()
        {
            return None;
        }
        let info = unsafe { &*(ptr as *const VsFixedFileInfo) };
        let major = (info.dw_file_version_ms >> 16) & 0xFFFF;
        let minor = info.dw_file_version_ms & 0xFFFF;
        let build = (info.dw_file_version_ls >> 16) & 0xFFFF;
        if major >= 2020 {
            Some(format!("{}.{}.{}", major, minor, build))
        } else {
            None
        }
    }

    fn detect_lazer_version(exe_path: &Path) -> String {
        // 1) Try folder name like `app-2026.1223.1`
        if let Some(parent) = exe_path.parent() {
            if let Some(name) = parent.file_name().and_then(|s| s.to_str()) {
                if let Some(ver) = name.strip_prefix("app-") {
                    if ver.split('.').count() >= 3 {
                        return ver.to_string();
                    }
                }
            }
            // 2) Try PE version of osu.Game.dll next to osu!.exe
            let game_dll = parent.join("osu.Game.dll");
            if game_dll.exists() {
                if let Some(v) = read_pe_file_version(&game_dll) {
                    return v;
                }
            }
        }
        // 3) Try PE version of osu!.exe itself
        if let Some(v) = read_pe_file_version(exe_path) {
            return v;
        }
        String::new()
    }

    /// Detects any running `osu!.exe` process and distinguishes 64-bit osu!lazer
    /// (`IsWow64Process == 0`) from 32-bit osu!stable (`IsWow64Process != 0`).
    pub fn detect_osu_process() -> Option<DetectedOsuProcess> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap as isize == -1 {
            return None;
        }

        let mut entry: ProcessEntry32W = unsafe { std::mem::zeroed() };
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut found = None;

        if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
            loop {
                let end = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..end]);
                let lower = name.to_ascii_lowercase();
                if lower == "osu!.exe" || lower == "osu.exe" {
                    let h = unsafe {
                        OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION,
                            0,
                            entry.th32_process_id,
                        )
                    };
                    if !h.is_null() {
                        let mut is_wow64: i32 = 1;
                        let ok = unsafe { IsWow64Process(h, &mut is_wow64) };
                        // On 64-bit Windows: is_wow64 == 0 means native 64-bit process (osu!lazer)
                        if ok != 0 && is_wow64 == 0 {
                            let mut path_buf = [0u16; 1024];
                            let mut path_len = path_buf.len() as u32;
                            let exe_path = if unsafe {
                                QueryFullProcessImageNameW(
                                    h,
                                    0,
                                    path_buf.as_mut_ptr(),
                                    &mut path_len,
                                )
                            } != 0
                            {
                                PathBuf::from(String::from_utf16_lossy(
                                    &path_buf[..path_len as usize],
                                ))
                            } else {
                                PathBuf::new()
                            };
                            unsafe {
                                CloseHandle(h);
                            }
                            let version = detect_lazer_version(&exe_path);
                            found = Some(DetectedOsuProcess::Lazer(LazerProcessInfo {
                                pid: entry.th32_process_id,
                                exe_path,
                                version,
                            }));
                            break;
                        } else if ok != 0 {
                            found = Some(DetectedOsuProcess::Stable);
                        }
                        unsafe {
                            CloseHandle(h);
                        }
                    }
                }
                if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                    break;
                }
            }
        }

        unsafe {
            CloseHandle(snap);
        }
        found
    }
}

#[cfg(not(target_os = "windows"))]
mod win64 {
    use super::DetectedOsuProcess;
    pub struct Win64Process;
    impl Win64Process {
        pub fn open(_pid: u32) -> Option<Self> { None }
        pub fn is_alive(&self) -> bool { false }
        pub fn read_u8(&self, _addr: u64) -> Option<u8> { None }
        pub fn read_i32(&self, _addr: u64) -> Option<i32> { None }
        pub fn read_i64(&self, _addr: u64) -> Option<i64> { None }
        pub fn read_u64(&self, _addr: u64) -> Option<u64> { None }
        pub fn read_f32(&self, _addr: u64) -> Option<f32> { None }
        pub fn read_f64(&self, _addr: u64) -> Option<f64> { None }
        pub fn read_sharp_string(&self, _str_obj: u64) -> String { String::new() }
        pub fn read_sharp_string_ptr(&self, _field_addr: u64) -> String { String::new() }
        pub fn scan_all(&self, _pattern: &[u8]) -> Vec<u64> { Vec::new() }
    }
    pub fn detect_osu_process() -> Option<DetectedOsuProcess> { None }
}

pub use win64::detect_osu_process;

#[derive(Clone)]
struct CachedBeatmap {
    map: Arc<RosuBeatmap>,
    last_mods_key: String,
    full_attrs: Option<DifficultyAttributes>,
    acc_table: PerformanceAccuracy,
    max_combo: i32,
    objects: ObjectCounts,
    stars_total: f32,
    bpm_common: f32,
    bpm_min: f32,
    bpm_max: f32,
    timing_points: Vec<(f64, f32)>,
    ar_converted: f32,
    cs_converted: f32,
    od_converted: f32,
    hp_converted: f32,
}

pub struct LazerReader {
    proc: win64::Win64Process,
    version: String,
    exe_path: PathBuf,
    offsets: Value,
    game_base: u64,
    last_scan: Instant,
    last_checksum: String,
    cached_beatmap: Option<CachedBeatmap>,
    cached_snapshot: BeatmapSnapshot,
    cached_files_folder: String,
    cached_files_state: FilesState,
    cached_direct_path: DirectPathState,
    max_achieved_pp: f32,
    mod_mappings: HashMap<(i32, u64), &'static str>,
    mod_mapped_modes: HashSet<i32>,
    menu_mods: ModsState,
    menu_mods_array: Vec<Value>,
}

impl LazerReader {
    /// Connects to a detected osu!lazer process and loads/fetches matching offsets.
    pub fn attach(info: LazerProcessInfo, cache_dir: &Path) -> Result<Self, String> {
        let proc = win64::Win64Process::open(info.pid)
            .ok_or_else(|| format!("Failed to open osu!lazer process (PID {})", info.pid))?;
        let offsets = load_or_fetch_offsets(&info.version, cache_dir)?;
        let mut reader = Self {
            proc,
            version: info.version,
            exe_path: info.exe_path,
            offsets,
            game_base: 0,
            last_scan: Instant::now() - Duration::from_secs(10),
            last_checksum: String::new(),
            cached_beatmap: None,
            cached_snapshot: BeatmapSnapshot::default(),
            cached_files_folder: String::new(),
            cached_files_state: FilesState::default(),
            cached_direct_path: DirectPathState::default(),
            max_achieved_pp: 0.0,
            mod_mappings: HashMap::new(),
            mod_mapped_modes: HashSet::new(),
            menu_mods: ModsState {
                rate: 1.0,
                ..Default::default()
            },
            menu_mods_array: Vec::new(),
        };
        reader.resolve_game_base();
        Ok(reader)
    }

    pub fn is_alive(&self) -> bool {
        self.proc.is_alive()
    }

    fn off(&self, class: &str, field: &str) -> Option<u64> {
        self.offsets.get(class)?.get(field)?.as_u64()
    }

    fn check_game_base(&self, addr: u64) -> bool {
        if addr < 0x10000 {
            return false;
        }
        let Some(vtable) = self.proc.read_u64(addr) else {
            return false;
        };
        if vtable < 0x10000 {
            return false;
        }
        let expected = self
            .offsets
            .get("GameBaseVtable")
            .and_then(|v| v.as_u64())
            .unwrap_or(FALLBACK_GAME_BASE_VTABLE);
        self.proc.read_u64(vtable) == Some(expected)
    }

    fn resolve_game_base(&mut self) -> bool {
        if self.check_game_base(self.game_base) {
            return true;
        }
        if self.last_scan.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.last_scan = Instant::now();

        let Some(ext_api_off) = self.off(
            "osu.Game.Online.Chat.ExternalLinkOpener",
            "<api>k__BackingField",
        ) else {
            return false;
        };
        let Some(api_game_off) = self.off("osu.Game.Online.API.APIAccess", "game") else {
            return false;
        };

        let candidates = self.proc.scan_all(&ANCHOR_PATTERN);
        for anchor in candidates {
            for delta in [0x24u64, 0x28, 0x2c, 0x20, 0x30, 0x1c, 0x34] {
                let Some(ext_ptr) = self.proc.read_u64(anchor.saturating_sub(delta)) else {
                    continue;
                };
                let Some(api_ptr) = self.proc.read_u64(ext_ptr.saturating_add(ext_api_off)) else {
                    continue;
                };
                let Some(gb) = self.proc.read_u64(api_ptr.saturating_add(api_game_off)) else {
                    continue;
                };
                if self.check_game_base(gb) {
                    self.game_base = gb;
                    return true;
                }
            }
        }
        false
    }

    fn get_current_screen(&self) -> u64 {
        let (Some(ss_off), Some(stack_off)) = (
            self.off("osu.Game.OsuGame", "<ScreenStack>k__BackingField"),
            self.off("osu.Framework.Screens.ScreenStack", "stack"),
        ) else {
            return 0;
        };
        let Some(ss) = self.proc.read_u64(self.game_base + ss_off) else {
            return 0;
        };
        let Some(stack) = self.proc.read_u64(ss + stack_off) else {
            return 0;
        };
        let count = self.proc.read_i32(stack + 0x10).unwrap_or(0);
        if count <= 0 || count > 64 {
            return 0;
        }
        let Some(items) = self.proc.read_u64(stack + 0x8) else {
            return 0;
        };
        self.proc
            .read_u64(items + 0x10 + 0x8 * (count as u64 - 1))
            .unwrap_or(0)
    }

    fn api_ptr(&self) -> u64 {
        self.off("osu.Game.OsuGameBase", "<API>k__BackingField")
            .and_then(|o| self.proc.read_u64(self.game_base + o))
            .unwrap_or(0)
    }

    fn logo_ptr(&self) -> u64 {
        self.off("osu.Game.OsuGame", "osuLogo")
            .and_then(|o| self.proc.read_u64(self.game_base + o))
            .unwrap_or(0)
    }

    fn is_song_select(&self, screen: u64) -> bool {
        screen > 0
            && self
                .off("osu.Game.Screens.Select.SongSelect", "<game>k__BackingField")
                .and_then(|o| self.proc.read_u64(screen + o))
                == Some(self.game_base)
    }

    fn is_player(&self, screen: u64) -> bool {
        if screen == 0 {
            return false;
        }
        let api = self.api_ptr();
        if api == 0 {
            return false;
        }
        // SubmittingPlayer check
        if let (Some(p_api), Some(p_spec), Some(gb_spec)) = (
            self.off(
                "osu.Game.Screens.Play.SubmittingPlayer",
                "<api>k__BackingField",
            ),
            self.off(
                "osu.Game.Screens.Play.SubmittingPlayer",
                "<spectatorClient>k__BackingField",
            ),
            self.off("osu.Game.OsuGameBase", "<SpectatorClient>k__BackingField"),
        ) {
            if self.proc.read_u64(screen + p_api) == Some(api)
                && self.proc.read_u64(screen + p_spec) == self.proc.read_u64(self.game_base + gb_spec)
            {
                return true;
            }
        }
        // Replay / generic Player check
        if let (Some(p_api), Some(p_sm), Some(gb_sm)) = (
            self.off("osu.Game.Screens.Play.Player", "<api>k__BackingField"),
            self.off(
                "osu.Game.Screens.Play.Player",
                "<scoreManager>k__BackingField",
            ),
            self.off("osu.Game.OsuGameBase", "<ScoreManager>k__BackingField"),
        ) {
            if self.proc.read_u64(screen + p_api) == Some(api)
                && self.proc.read_u64(screen + p_sm) == self.proc.read_u64(self.game_base + gb_sm)
            {
                return true;
            }
        }
        false
    }

    fn is_result_screen(&self, screen: u64) -> bool {
        if screen == 0 {
            return false;
        }
        let logo = self.logo_ptr();
        let Some(logo_off) = self.off("osu.Game.Screens.OsuScreen", "<logo>k__BackingField")
        else {
            return false;
        };
        if logo == 0 || self.proc.read_u64(screen + logo_off) != Some(logo) {
            return false;
        }
        // SoloResultsScreen (v1)
        if let Some(r_api) = self.off(
            "osu.Game.Screens.Ranking.SoloResultsScreen",
            "<api>k__BackingField",
        ) {
            if self.proc.read_u64(screen + r_api) == Some(self.api_ptr()) {
                return true;
            }
        }
        // SoloResultsScreenV2
        if let (Some(r_dc), Some(gb_dc)) = (
            self.off(
                "osu.Game.Screens.RankingV2.SoloResultsScreenV2",
                "<difficultyCache>k__BackingField",
            ),
            self.off("osu.Game.OsuGameBase", "difficultyCache"),
        ) {
            if self.proc.read_u64(screen + r_dc) == self.proc.read_u64(self.game_base + gb_dc) {
                return true;
            }
        }
        false
    }

    fn is_editor(&self, screen: u64) -> bool {
        if screen == 0 {
            return false;
        }
        if let (Some(e_api), Some(e_realm), Some(gb_realm)) = (
            self.off("osu.Game.Screens.Edit.Editor", "<api>k__BackingField"),
            self.off("osu.Game.Screens.Edit.Editor", "<realm>k__BackingField"),
            self.off("osu.Game.OsuGameBase", "realm"),
        ) {
            return self.proc.read_u64(screen + e_api) == Some(self.api_ptr())
                && self.proc.read_u64(screen + e_realm)
                    == self.proc.read_u64(self.game_base + gb_realm);
        }
        false
    }

    fn read_gamemode(&self) -> i32 {
        let (Some(rs_off), Some(oid_off)) = (
            self.off("osu.Desktop.OsuGameDesktop", "Ruleset"),
            self.off("osu.Game.Rulesets.RulesetInfo", "<OnlineID>k__BackingField"),
        ) else {
            return 0;
        };
        let Some(bindable) = self.proc.read_u64(self.game_base + rs_off) else {
            return 0;
        };
        let Some(info) = self.proc.read_u64(bindable + 0x20) else {
            return 0;
        };
        self.proc.read_i32(info + oid_off).unwrap_or(0).clamp(0, 3)
    }

    fn read_current_time(&self) -> i32 {
        let (Some(bc_off), Some(fcs_off), Some(ct_off)) = (
            self.off("osu.Game.OsuGameBase", "beatmapClock"),
            self.off("osu.Game.Beatmaps.FramedBeatmapClock", "finalClockSource"),
            self.off("osu.Framework.Timing.FramedClock", "<CurrentTime>k__BackingField"),
        ) else {
            return 0;
        };
        let Some(bc) = self.proc.read_u64(self.game_base + bc_off) else {
            return 0;
        };
        let Some(fcs) = self.proc.read_u64(bc + fcs_off) else {
            return 0;
        };
        self.proc.read_f64(fcs + ct_off).unwrap_or(0.0).round() as i32
    }

    fn read_mp3_length(&self) -> i32 {
        let (Some(bc_off), Some(dt_off), Some(src_off), Some(len_off)) = (
            self.off("osu.Game.OsuGameBase", "beatmapClock"),
            self.off("osu.Game.Beatmaps.FramedBeatmapClock", "decoupledTrack"),
            self.off("osu.Framework.Timing.DecouplingFramedClock", "<Source>k__BackingField"),
            self.off("osu.Framework.Audio.Track.Track", "length"),
        ) else {
            return 0;
        };
        let Some(bc) = self.proc.read_u64(self.game_base + bc_off) else {
            return 0;
        };
        let Some(dt) = self.proc.read_u64(bc + dt_off) else {
            return 0;
        };
        let Some(src) = self.proc.read_u64(dt + src_off) else {
            return 0;
        };
        self.proc.read_f64(src + len_off).unwrap_or(0.0).round() as i32
    }

    fn read_base_path(&self) -> String {
        let (Some(st_off), Some(us_off), Some(bp_off)) = (
            self.off("osu.Game.OsuGameBase", "<Storage>k__BackingField"),
            self.off("osu.Game.IO.WrappedStorage", "<UnderlyingStorage>k__BackingField"),
            self.off("osu.Framework.Platform.Storage", "<BasePath>k__BackingField"),
        ) else {
            return String::new();
        };
        let Some(st) = self.proc.read_u64(self.game_base + st_off) else {
            return String::new();
        };
        let Some(us) = self.proc.read_u64(st + us_off) else {
            return String::new();
        };
        self.proc.read_sharp_string_ptr(us + bp_off)
    }

    fn read_beatmap_files(&self, set_info: u64) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Some(files) = self.proc.read_u64(set_info + 0x20) else {
            return map;
        };
        let size = self.proc.read_i32(files + 0x10).unwrap_or(0);
        if size <= 0 || size > 4096 {
            return map;
        }
        let Some(items) = self.proc.read_u64(files + 0x8) else {
            return map;
        };
        for i in 0..(size as u64) {
            let Some(curr) = self.proc.read_u64(items + 0x10 + 0x8 * i) else {
                continue;
            };
            let Some(realm_file) = self.proc.read_u64(curr + 0x18) else {
                continue;
            };
            let hash = self.proc.read_sharp_string_ptr(realm_file + 0x18);
            let fname = self.proc.read_sharp_string_ptr(curr + 0x20);
            if !fname.is_empty() && !hash.is_empty() {
                map.insert(fname, hash);
            }
        }
        map
    }

    fn read_statistics_dict(&self, dict_ptr: u64) -> HitsState {
        let mut hits = HitsState::default();
        if dict_ptr < 0x10000 {
            return hits;
        }
        let count = self.proc.read_i32(dict_ptr + 0x38).unwrap_or(0);
        if count <= 0 || count > 64 {
            return hits;
        }
        let Some(entries) = self.proc.read_u64(dict_ptr + 0x10) else {
            return hits;
        };
        for i in 0..(count as u64) {
            let item = entries + 0x10 + 0x10 * i;
            let key = self.proc.read_i32(item + 0x8).unwrap_or(0);
            let val = self.proc.read_i32(item + 0xC).unwrap_or(0);
            match key {
                HIT_MISS => hits.n0 = val,
                HIT_MEH => hits.n50 = val,
                HIT_OK => hits.n100 = val,
                HIT_GOOD => hits.katu = val,
                HIT_GREAT => hits.n300 = val,
                HIT_PERFECT => hits.geki = val,
                HIT_SMALL_TICK_HIT => hits.small_tick_hits = val,
                HIT_LARGE_TICK_HIT => hits.large_tick_hits = val,
                HIT_SLIDER_TAIL_HIT => hits.slider_end_hits = val,
                _ => {}
            }
        }
        hits
    }

    fn read_score_mods(&self, score_info: u64) -> (ModsState, Vec<Value>) {
        let Some(mj_off) = self.off("osu.Game.Scoring.ScoreInfo", "<ModsJson>k__BackingField")
        else {
            return (ModsState::default(), Vec::new());
        };
        let json_str = self.proc.read_sharp_string_ptr(score_info + mj_off);
        if json_str.is_empty() {
            return (ModsState::default(), Vec::new());
        }
        parse_lazer_mods_json(&json_str)
    }

    fn read_array_ptrs(&self, array: u64) -> Vec<u64> {
        if array < 0x10000 {
            return Vec::new();
        }
        let size = self.proc.read_i32(array + 0x8).unwrap_or(0);
        if size <= 0 || size > 512 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(size as usize);
        for i in 0..(size as u64) {
            if let Some(p) = self.proc.read_u64(array + 0x10 + 0x8 * i) {
                out.push(p);
            }
        }
        out
    }

    fn read_list_ptrs(&self, list: u64) -> Vec<u64> {
        if list < 0x10000 {
            return Vec::new();
        }
        let is_array = self.proc.read_i32(list + 0x10).unwrap_or(0) > 10_000_000;
        let size = self
            .proc
            .read_i32(list + if is_array { 0x8 } else { 0x10 })
            .unwrap_or(0);
        if size <= 0 || size > 512 {
            return Vec::new();
        }
        let items = if is_array {
            list
        } else {
            match self.proc.read_u64(list + 0x8) {
                Some(p) if p >= 0x10000 => p,
                _ => return Vec::new(),
            }
        };
        let mut out = Vec::with_capacity(size as usize);
        for i in 0..(size as u64) {
            if let Some(p) = self.proc.read_u64(items + 0x10 + 0x8 * i) {
                out.push(p);
            }
        }
        out
    }

    fn is_multi_mod(&self, type_ptr: u64) -> bool {
        type_ptr >= 0x10000
            && self.proc.read_i32(type_ptr) == Some(0x1000000)
            && self.proc.read_i32(type_ptr + 0x3) == Some(8193)
    }

    fn read_mod_type_list(&self, list: u64) -> Vec<u64> {
        let items = self.read_list_ptrs(list);
        let mut types = Vec::new();
        for current in items {
            let Some(t) = self.proc.read_u64(current) else {
                continue;
            };
            if self.is_multi_mod(t) {
                if let Some(mods_arr) = self.proc.read_u64(current + 0x10) {
                    for sub in self.read_array_ptrs(mods_arr) {
                        if let Some(sub_t) = self.proc.read_u64(sub) {
                            types.push(sub_t);
                        }
                    }
                }
            } else {
                types.push(t);
            }
        }
        types
    }

    fn init_mod_mapping(&mut self, gamemode: i32) {
        let Some(avail_off) = self.off("osu.Desktop.OsuGameDesktop", "AvailableMods") else {
            return;
        };
        let Some(avail_bind) = self.proc.read_u64(self.game_base + avail_off) else {
            return;
        };
        let Some(avail_dict) = self.proc.read_u64(avail_bind + 0x20) else {
            return;
        };
        let Some(entries) = self.proc.read_u64(avail_dict + 0x10) else {
            return;
        };
        let count = self.proc.read_i32(avail_dict + 0x38).unwrap_or(0);
        if count < 6 || count > 32 {
            return;
        }
        let mut cat_ptrs = Vec::with_capacity(6);
        for i in 0..6u64 {
            cat_ptrs.push(self.proc.read_u64(entries + 0x10 + 0x18 * i).unwrap_or(0));
        }

        let mut categories: [Vec<&'static str>; 6] = match gamemode {
            0 => [
                vec!["EZ", "NF", "HT", "DC"],
                vec!["HR", "SD", "PF", "DT", "NC", "HD", "TC", "FL", "BL", "ST", "AC"],
                vec!["TP", "DA", "CL", "RD", "MR", "AL", "SG"],
                vec!["AT", "CN", "RX", "AP", "SO"],
                vec![
                    "TR", "WG", "SI", "GR", "DF", "WU", "WD", "BR", "AD", "MU", "NS",
                    "MG", "RP", "AS", "FR", "BU", "SY", "DP", "BM",
                ],
                vec!["TD", "SV2"],
            ],
            1 => [
                vec!["EZ", "NF", "HT", "DC", "SR"],
                vec!["HR", "SD", "PF", "DT", "NC", "HD", "FL", "AC"],
                vec!["RD", "DA", "CL", "SW", "SG", "CS"],
                vec!["AT", "CN", "RX"],
                vec!["WU", "WD", "MU", "AS"],
                vec!["TD", "SV2"],
            ],
            2 => [
                vec!["EZ", "NF", "HT", "DC"],
                vec!["HR", "SD", "PF", "DT", "NC", "HD", "FL", "AC"],
                vec!["DA", "CL", "MR", "RF"],
                vec!["AT", "CN", "RX"],
                vec!["WU", "WD", "FF", "MU", "NS", "MF", "SY"],
                vec!["TD", "SV2"],
            ],
            3 => [
                vec!["EZ", "NF", "HT", "DC", "NR"],
                vec!["HR", "SD", "PF", "DT", "NC", "FI", "HD", "CO", "FL", "AC"],
                vec![
                    "RD", "DS", "MR", "DA", "CL", "IN", "CS", "HO", "1K", "2K", "3K",
                    "4K", "5K", "6K", "7K", "8K", "9K", "10K",
                ],
                vec!["AT", "CN"],
                vec!["WU", "WD", "MU", "AS"],
                vec!["TD", "SV2"],
            ],
            _ => return,
        };

        // Match tosu's version order fix for osu! <= 2026.119.0 (TC moved from fun -> diffIncreasing)
        if gamemode == 0 {
            let digits: String = self.version.chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(ver_num) = digits.parse::<u64>() {
                if ver_num <= 20261190 {
                    if categories[1].len() > 6 && categories[1][6] == "TC" {
                        categories[1].remove(6);
                        categories[4].insert(7.min(categories[4].len()), "TC");
                    }
                }
            }
        }

        let mut mapped_any = false;
        for (cat_idx, acronyms) in categories.iter().enumerate() {
            let type_list = self.read_mod_type_list(cat_ptrs[cat_idx]);
            for (i, &acro) in acronyms.iter().enumerate() {
                if let Some(&tptr) = type_list.get(i) {
                    if tptr >= 0x10000 {
                        self.mod_mappings.insert((gamemode, tptr), acro);
                        mapped_any = true;
                    }
                }
            }
        }
        if mapped_any {
            self.mod_mapped_modes.insert(gamemode);
        }
    }

    fn read_bindable_f64(&self, mod_obj: u64, off: u64) -> Option<f64> {
        let bind = self.proc.read_u64(mod_obj + off)?;
        let val = self.proc.read_f64(bind + 0x40)?;
        val.is_finite().then_some(round2_f64(val))
    }

    fn read_bindable_f32(&self, mod_obj: u64, off: u64) -> Option<f64> {
        let bind = self.proc.read_u64(mod_obj + off)?;
        let val = self.proc.read_f32(bind + 0x40)? as f64;
        val.is_finite().then_some(round2_f64(val))
    }

    fn read_bindable_current_f32(&self, mod_obj: u64, off: u64) -> Option<f64> {
        let bind = self.proc.read_u64(mod_obj + off)?;
        let current = self.proc.read_u64(bind + 0x60)?;
        let val = self.proc.read_f32(current + 0x40)? as f64;
        val.is_finite().then_some(round2_f64(val))
    }

    fn read_bindable_bool(&self, mod_obj: u64, off: u64) -> Option<bool> {
        let bind = self.proc.read_u64(mod_obj + off)?;
        self.proc.read_u8(bind + 0x40).map(|v| v == 1)
    }

    fn read_bindable_i32(&self, mod_obj: u64, off: u64) -> Option<i32> {
        let bind = self.proc.read_u64(mod_obj + off)?;
        self.proc.read_i32(bind + 0x40)
    }

    fn read_nullable_i32_bindable(&self, mod_obj: u64, off: u64) -> Option<i32> {
        let bind = self.proc.read_u64(mod_obj + off)?;
        self.proc.read_i32(bind + 0x44 + 0x4)
    }

    fn read_mod_settings(
        &self,
        gamemode: i32,
        acronym: &str,
        mod_obj: u64,
    ) -> Option<serde_json::Map<String, Value>> {
        let mut s = serde_json::Map::new();
        match acronym {
            "EZ" => {
                if gamemode != 1 {
                    if let Some(v) = self.proc.read_i32(mod_obj + 0x20) {
                        s.insert("retries".to_string(), serde_json::json!(v));
                    }
                }
            }
            "HT" | "DT" => {
                if let Some(rate) = self.read_bindable_f64(mod_obj, 0x10) {
                    if rate > 0.1 && rate < 5.0 {
                        s.insert("speed_change".to_string(), serde_json::json!(rate));
                    }
                }
                if let Some(pitch) = self.read_bindable_bool(mod_obj, 0x18) {
                    s.insert("adjust_pitch".to_string(), Value::Bool(pitch));
                }
            }
            "DC" | "NC" => {
                if let Some(rate) = self.read_bindable_f64(mod_obj, 0x10) {
                    if rate > 0.1 && rate < 5.0 {
                        s.insert("speed_change".to_string(), serde_json::json!(rate));
                    }
                }
            }
            "SD" => {
                if gamemode == 0 {
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                        s.insert("fail_on_slider_tail".to_string(), Value::Bool(v));
                    }
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x10) {
                    s.insert("restart".to_string(), Value::Bool(v));
                }
            }
            "PF" => {
                if gamemode == 3 {
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                        s.insert("require_perfect_hits".to_string(), Value::Bool(v));
                    }
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x10) {
                    s.insert("restart".to_string(), Value::Bool(v));
                }
            }
            "HD" => {
                if gamemode == 0 {
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                        s.insert("only_fade_approach_circles".to_string(), Value::Bool(v));
                    }
                }
            }
            "FL" => {
                if gamemode == 0 {
                    if let Some(v) = self.read_bindable_f64(mod_obj, 0x18) {
                        s.insert("follow_delay".to_string(), serde_json::json!(v));
                    }
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x28) {
                        s.insert("combo_based_size".to_string(), Value::Bool(v));
                    }
                    if let Some(v) = self.read_bindable_f32(mod_obj, 0x20) {
                        s.insert("size_multiplier".to_string(), serde_json::json!(v));
                    }
                } else if matches!(gamemode, 1 | 2 | 3) {
                    if let Some(v) = self.read_bindable_f32(mod_obj, 0x18) {
                        s.insert("size_multiplier".to_string(), serde_json::json!(v));
                    }
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                        s.insert("combo_based_size".to_string(), Value::Bool(v));
                    }
                }
            }
            "AC" => {
                if let Some(v) = self.read_bindable_f64(mod_obj, 0x20) {
                    s.insert("minimum_accuracy".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_i32(mod_obj, 0x28) {
                    s.insert("accuracy_judge_mode".to_string(), Value::String(v.to_string()));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x10) {
                    s.insert("restart".to_string(), Value::Bool(v));
                }
            }
            "TP" => {
                if let Some(v) = self.read_nullable_i32_bindable(mod_obj, 0x20) {
                    s.insert("seed".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x28) {
                    s.insert("metronome".to_string(), Value::Bool(v));
                }
            }
            "DA" => {
                let od_off = if gamemode == 3 { 0x28 } else { 0x18 };
                if gamemode == 0 || gamemode == 2 {
                    if let Some(v) = self.read_bindable_current_f32(mod_obj, 0x30) {
                        s.insert("approach_rate".to_string(), serde_json::json!(v));
                    }
                    if let Some(v) = self.read_bindable_current_f32(mod_obj, 0x28) {
                        s.insert("circle_size".to_string(), serde_json::json!(v));
                    }
                    if gamemode == 2 {
                        if let Some(v) = self.read_bindable_bool(mod_obj, 0x38) {
                            s.insert("hard_rock_offsets".to_string(), Value::Bool(v));
                        }
                    }
                } else if gamemode == 1 {
                    if let Some(v) = self.read_bindable_current_f32(mod_obj, 0x28) {
                        s.insert("scroll_speed".to_string(), serde_json::json!(v));
                    }
                }
                if let Some(v) = self.read_bindable_current_f32(mod_obj, 0x10) {
                    s.insert("drain_rate".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_current_f32(mod_obj, od_off) {
                    s.insert("overall_difficulty".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                    s.insert("extended_limits".to_string(), Value::Bool(v));
                }
            }
            "CL" => {
                if gamemode == 0 {
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x10) {
                        s.insert("no_slider_head_accuracy".to_string(), Value::Bool(v));
                    }
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x18) {
                        s.insert("classic_note_lock".to_string(), Value::Bool(v));
                    }
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                        s.insert("always_play_tail_sample".to_string(), Value::Bool(v));
                    }
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x28) {
                        s.insert("fade_hit_circle_early".to_string(), Value::Bool(v));
                    }
                    if let Some(v) = self.read_bindable_bool(mod_obj, 0x30) {
                        s.insert("classic_health".to_string(), Value::Bool(v));
                    }
                }
            }
            "RD" => {
                if !matches!(gamemode, 1 | 3) {
                    if let Some(v) = self.read_bindable_f32(mod_obj, 0x18) {
                        s.insert("angle_sharpness".to_string(), serde_json::json!(v));
                    }
                }
                if let Some(v) = self.read_nullable_i32_bindable(mod_obj, 0x10) {
                    s.insert("seed".to_string(), serde_json::json!(v));
                }
            }
            "MR" => {
                if !matches!(gamemode, 2 | 3) {
                    if let Some(v) = self.read_bindable_i32(mod_obj, 0x10) {
                        s.insert("reflection".to_string(), Value::String(v.to_string()));
                    }
                }
            }
            "WG" => {
                if let Some(v) = self.read_bindable_f64(mod_obj, 0x20) {
                    s.insert("strength".to_string(), serde_json::json!(v));
                }
            }
            "GR" | "DF" => {
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x20) {
                    s.insert("start_scale".to_string(), serde_json::json!(v));
                }
            }
            "WU" | "WD" => {
                if let Some(v) = self.read_bindable_f64(mod_obj, 0x30) {
                    s.insert("initial_rate".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_f64(mod_obj, 0x38) {
                    s.insert("final_rate".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x40) {
                    s.insert("adjust_pitch".to_string(), Value::Bool(v));
                }
            }
            "BR" => {
                if let Some(v) = self.read_bindable_f64(mod_obj, 0x10) {
                    s.insert("spin_speed".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_i32(mod_obj, 0x18) {
                    s.insert("direction".to_string(), Value::String(v.to_string()));
                }
            }
            "AD" => {
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x10) {
                    s.insert("scale".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_i32(mod_obj, 0x18) {
                    s.insert("style".to_string(), Value::String(v.to_string()));
                }
            }
            "MU" => {
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x28) {
                    s.insert("inverse_muting".to_string(), Value::Bool(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x30) {
                    s.insert("enable_metronome".to_string(), Value::Bool(v));
                }
                if let Some(v) = self.read_bindable_i32(mod_obj, 0x38) {
                    s.insert("mute_combo_count".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x40) {
                    s.insert("affects_hit_sounds".to_string(), Value::Bool(v));
                }
            }
            "NS" => {
                let off = if gamemode == 2 { 0x28 } else { 0x30 };
                if let Some(v) = self.read_bindable_i32(mod_obj, off) {
                    s.insert("hidden_combo_count".to_string(), serde_json::json!(v));
                }
            }
            "MG" => {
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x10) {
                    s.insert("attraction_strength".to_string(), serde_json::json!(v));
                }
            }
            "RP" => {
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x10) {
                    s.insert("repulsion_strength".to_string(), serde_json::json!(v));
                }
            }
            "AS" => {
                if let Some(v) = self.read_bindable_f64(mod_obj, 0x10) {
                    s.insert("initial_rate".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x18) {
                    s.insert("adjust_pitch".to_string(), Value::Bool(v));
                }
            }
            "DP" => {
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x20) {
                    s.insert("max_depth".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x28) {
                    s.insert("show_approach_circles".to_string(), Value::Bool(v));
                }
            }
            "CO" => {
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x20) {
                    s.insert("coverage".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_i32(mod_obj, 0x28) {
                    s.insert("direction".to_string(), Value::String(v.to_string()));
                }
            }
            "BM" => {
                if let Some(v) = self.read_bindable_i32(mod_obj, 0x20) {
                    s.insert("max_size_combo_count".to_string(), serde_json::json!(v));
                }
                if let Some(v) = self.read_bindable_f32(mod_obj, 0x28) {
                    s.insert("max_cursor_size".to_string(), serde_json::json!(v));
                }
            }
            "SR" => {
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x10) {
                    s.insert("one_third_conversion".to_string(), Value::Bool(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x18) {
                    s.insert("one_sixth_conversion".to_string(), Value::Bool(v));
                }
                if let Some(v) = self.read_bindable_bool(mod_obj, 0x20) {
                    s.insert("one_eighth_conversion".to_string(), Value::Bool(v));
                }
            }
            _ => {}
        }
        (!s.is_empty()).then_some(s)
    }

    fn update_menu_mods(&mut self, gamemode: i32) {
        if !self.mod_mapped_modes.contains(&gamemode) {
            self.init_mod_mapping(gamemode);
        }
        let Some(sel_off) = self.off("osu.Desktop.OsuGameDesktop", "SelectedMods") else {
            return;
        };
        let Some(sel_bind) = self.proc.read_u64(self.game_base + sel_off) else {
            return;
        };
        if self.proc.read_u8(sel_bind + 0x50) == Some(1) {
            return;
        }
        let Some(sel_list) = self.proc.read_u64(sel_bind + 0x20) else {
            return;
        };
        let items = self.read_list_ptrs(sel_list);
        let mut json_mods = Vec::new();
        for item in items {
            let Some(tptr) = self.proc.read_u64(item) else {
                continue;
            };
            let Some(&acronym) = self.mod_mappings.get(&(gamemode, tptr)) else {
                continue;
            };
            let mut entry = serde_json::Map::new();
            entry.insert("acronym".to_string(), Value::String(acronym.to_string()));
            if let Some(settings) = self.read_mod_settings(gamemode, acronym, item) {
                entry.insert("settings".to_string(), Value::Object(settings));
            }
            json_mods.push(Value::Object(entry));
        }
        let json_str = Value::Array(json_mods).to_string();
        let (mods_state, mods_array) = parse_lazer_mods_json(&json_str);
        self.menu_mods = mods_state;
        self.menu_mods_array = mods_array;
    }

    fn refresh_beatmap_if_needed(&mut self, gamemode: i32) {
        let (Some(bm_off), Some(bi_off), Some(bsi_off), Some(md5_off)) = (
            self.off("osu.Game.OsuGameBase", "<Beatmap>k__BackingField"),
            self.off(
                "osu.Game.Beatmaps.WorkingBeatmapCache+BeatmapManagerWorkingBeatmap",
                "BeatmapInfo",
            ),
            self.off(
                "osu.Game.Beatmaps.WorkingBeatmapCache+BeatmapManagerWorkingBeatmap",
                "BeatmapSetInfo",
            ),
            self.off("osu.Game.Beatmaps.BeatmapInfo", "<MD5Hash>k__BackingField"),
        ) else {
            return;
        };

        let Some(bindable) = self.proc.read_u64(self.game_base + bm_off) else {
            return;
        };
        let Some(working) = self.proc.read_u64(bindable + 0x20) else {
            return;
        };
        let Some(info) = self.proc.read_u64(working + bi_off) else {
            return;
        };
        let Some(set_info) = self.proc.read_u64(working + bsi_off) else {
            return;
        };

        let checksum = self.proc.read_sharp_string_ptr(info + md5_off);
        if checksum.is_empty() || checksum == self.last_checksum {
            return;
        }
        self.last_checksum = checksum.clone();
        self.max_achieved_pp = 0.0;

        if self.cached_files_folder.is_empty() {
            let bp = self.read_base_path();
            if !bp.is_empty() {
                self.cached_files_folder = Path::new(&bp)
                    .join("files")
                    .to_string_lossy()
                    .to_string();
            }
        }

        let status_raw = self
            .off("osu.Game.Beatmaps.BeatmapInfo", "<StatusInt>k__BackingField")
            .and_then(|o| self.proc.read_i32(info + o))
            .unwrap_or(0);
        let status_num = lazer_to_stable_status(status_raw);

        let meta = self
            .off("osu.Game.Beatmaps.BeatmapInfo", "<Metadata>k__BackingField")
            .and_then(|o| self.proc.read_u64(info + o))
            .unwrap_or(0);
        let diff = self
            .off(
                "osu.Game.Beatmaps.BeatmapInfo",
                "<Difficulty>k__BackingField",
            )
            .and_then(|o| self.proc.read_u64(info + o))
            .unwrap_or(0);
        let hash = self
            .off("osu.Game.Beatmaps.BeatmapInfo", "<Hash>k__BackingField")
            .map(|o| self.proc.read_sharp_string_ptr(info + o))
            .unwrap_or_default();
        let diff_name = self
            .off(
                "osu.Game.Beatmaps.BeatmapInfo",
                "<DifficultyName>k__BackingField",
            )
            .map(|o| self.proc.read_sharp_string_ptr(info + o))
            .unwrap_or_default();
        let map_id = self
            .off("osu.Game.Beatmaps.BeatmapInfo", "<OnlineID>k__BackingField")
            .and_then(|o| self.proc.read_i32(info + o))
            .unwrap_or(0);
        let set_id = self
            .off(
                "osu.Game.Beatmaps.BeatmapSetInfo",
                "<OnlineID>k__BackingField",
            )
            .and_then(|o| self.proc.read_i32(set_info + o))
            .unwrap_or(0);
        let obj_count = self
            .off(
                "osu.Game.Beatmaps.BeatmapInfo",
                "<TotalObjectCount>k__BackingField",
            )
            .and_then(|o| self.proc.read_i32(info + o))
            .unwrap_or(0);

        let mut snap = BeatmapSnapshot::default();
        snap.checksum = checksum.clone();
        snap.id = map_id;
        snap.set = set_id;
        snap.version = diff_name;
        snap.mode = BeatmapMode {
            number: gamemode,
            name: mode_name(gamemode).to_string(),
        };
        snap.current_ruleset = gamemode;
        snap.status = BeatmapStatus {
            number: status_num,
            name: status_name(status_num).to_string(),
        };
        snap.stats.objects.total = obj_count;

        let mut bg_rel = String::new();
        let mut audio_rel = String::new();

        if meta > 0 {
            let r_str = |f: &str| {
                self.off("osu.Game.Beatmaps.BeatmapMetadata", f)
                    .map(|o| self.proc.read_sharp_string_ptr(meta + o))
                    .unwrap_or_default()
            };
            snap.title = r_str("<Title>k__BackingField");
            snap.title_unicode = r_str("<TitleUnicode>k__BackingField");
            if snap.title_unicode.is_empty() {
                snap.title_unicode = snap.title.clone();
            }
            snap.artist = r_str("<Artist>k__BackingField");
            snap.artist_unicode = r_str("<ArtistUnicode>k__BackingField");
            if snap.artist_unicode.is_empty() {
                snap.artist_unicode = snap.artist.clone();
            }
            if let (Some(a_off), Some(u_off)) = (
                self.off("osu.Game.Beatmaps.BeatmapMetadata", "<Author>k__BackingField"),
                self.off("osu.Game.Models.RealmUser", "<Username>k__BackingField"),
            ) {
                if let Some(author) = self.proc.read_u64(meta + a_off) {
                    snap.mapper = self.proc.read_sharp_string_ptr(author + u_off);
                }
            }

            let files = self.read_beatmap_files(set_info);
            let bg_name = r_str("<BackgroundFile>k__BackingField");
            let audio_name = r_str("<AudioFile>k__BackingField");
            if let Some(h) = files.get(&bg_name) {
                bg_rel = to_lazer_rel_path(h);
            }
            if let Some(h) = files.get(&audio_name) {
                audio_rel = to_lazer_rel_path(h);
            }
        }

        if diff > 0 {
            let r_f32 = |f: &str| {
                self.off("osu.Game.Beatmaps.BeatmapDifficulty", f)
                    .and_then(|o| self.proc.read_f32(diff + o))
                    .unwrap_or(0.0)
            };
            let ar = r_f32("<ApproachRate>k__BackingField");
            let cs = r_f32("<CircleSize>k__BackingField");
            let od = r_f32("<OverallDifficulty>k__BackingField");
            let hp = r_f32("<DrainRate>k__BackingField");
            snap.stats.ar = StatValue {
                original: ar,
                converted: ar,
            };
            snap.stats.cs = StatValue {
                original: cs,
                converted: cs,
            };
            snap.stats.od = StatValue {
                original: od,
                converted: od,
            };
            snap.stats.hp = StatValue {
                original: hp,
                converted: hp,
            };
        }

        let bm_rel = to_lazer_rel_path(&hash);
        snap.filename = bm_rel.clone();
        snap.background_filename = bg_rel.clone();
        snap.audio_filename = audio_rel.clone();

        self.cached_files_state = FilesState {
            beatmap: bm_rel.clone(),
            background: bg_rel.clone(),
            audio: audio_rel.clone(),
        };
        self.cached_direct_path = DirectPathState {
            beatmap_file: bm_rel.clone(),
            beatmap_background: bg_rel,
            beatmap_audio: audio_rel,
            beatmap_folder: String::new(),
            skin_folder: String::new(),
        };

        // Parse .osu file from osu!lazer's hashed `files/` store for rosu-pp
        self.cached_beatmap = None;
        if !self.cached_files_folder.is_empty() && !bm_rel.is_empty() {
            let full_path = Path::new(&self.cached_files_folder).join(&bm_rel);
            if let Ok(bytes) = std::fs::read(&full_path) {
                if let Ok(map) = RosuBeatmap::from_bytes(&bytes) {
                    let mut circles = 0i32;
                    let mut sliders = 0i32;
                    let mut spinners = 0i32;
                    let mut holds = 0i32;
                    for obj in &map.hit_objects {
                        match obj.kind {
                            rosu_pp::model::hit_object::HitObjectKind::Circle => circles += 1,
                            rosu_pp::model::hit_object::HitObjectKind::Slider(_) => sliders += 1,
                            rosu_pp::model::hit_object::HitObjectKind::Spinner(_) => spinners += 1,
                            rosu_pp::model::hit_object::HitObjectKind::Hold(_) => holds += 1,
                        }
                    }
                    let first_obj = map
                        .hit_objects
                        .first()
                        .map(|o| o.start_time as i32)
                        .unwrap_or(0);
                    let last_obj = map
                        .hit_objects
                        .last()
                        .map(|o| o.start_time as i32)
                        .unwrap_or(0);
                    snap.time.first_object = first_obj;
                    snap.time.last_object = last_obj;
                    let objects = ObjectCounts {
                        circles,
                        sliders,
                        spinners,
                        holds,
                        total: map.hit_objects.len() as i32,
                    };
                    snap.stats.objects = objects.clone();
                    let mut timing_points: Vec<(f64, f32)> = Vec::new();
                    let mut bpm_min = f32::MAX;
                    let mut bpm_max = 0.0f32;
                    for tp in &map.timing_points {
                        if tp.beat_len > 0.0 && tp.beat_len.is_finite() {
                            let bpm = (60_000.0 / tp.beat_len) as f32;
                            if bpm.is_finite() && bpm > 0.0 {
                                timing_points.push((tp.time, bpm));
                                if bpm < bpm_min {
                                    bpm_min = bpm;
                                }
                                if bpm > bpm_max {
                                    bpm_max = bpm;
                                }
                            }
                        }
                    }
                    let bpm_common = map.bpm() as f32;
                    if bpm_min == f32::MAX {
                        bpm_min = bpm_common;
                        bpm_max = bpm_common;
                    }
                    snap.stats.bpm = rtosu_dataprovider::beatmap::BpmStats {
                        realtime: bpm_common,
                        common: bpm_common,
                        min: bpm_min,
                        max: bpm_max,
                    };
                    let ar_orig = snap.stats.ar.original;
                    let cs_orig = snap.stats.cs.original;
                    let od_orig = snap.stats.od.original;
                    let hp_orig = snap.stats.hp.original;
                    self.cached_beatmap = Some(CachedBeatmap {
                        map: Arc::new(map),
                        last_mods_key: String::new(),
                        full_attrs: None,
                        acc_table: PerformanceAccuracy::default(),
                        max_combo: 0,
                        objects,
                        stars_total: 0.0,
                        bpm_common,
                        bpm_min,
                        bpm_max,
                        timing_points,
                        ar_converted: ar_orig,
                        cs_converted: cs_orig,
                        od_converted: od_orig,
                        hp_converted: hp_orig,
                    });
                }
            }
        }

        self.cached_snapshot = snap;
    }

    fn update_difficulty_and_pp(
        &mut self,
        play: &mut PlayState,
        mods_bits: u32,
        clock_rate: f32,
        custom: &CustomModOverrides,
    ) -> PerformanceState {
        let mut perf_state = PerformanceState::default();
        let Some(cached) = self.cached_beatmap.as_mut() else {
            return perf_state;
        };

        let is_lazer_scoring = !custom.is_classic;
        let mods_key = format!(
            "{}:{:.2}:{:?}:{:?}:{:?}:{:?}:{}",
            mods_bits, clock_rate, custom.ar, custom.cs, custom.od, custom.hp, is_lazer_scoring
        );
        if cached.last_mods_key != mods_key || cached.full_attrs.is_none() {
            let mut diff_builder = Difficulty::new().mods(mods_bits).lazer(is_lazer_scoring);
            if (clock_rate - 1.0).abs() > 0.01 {
                diff_builder = diff_builder.clock_rate(clock_rate as f64);
            }
            if let Some(ar) = custom.ar {
                diff_builder = diff_builder.ar(ar, false);
            }
            if let Some(cs) = custom.cs {
                diff_builder = diff_builder.cs(cs, false);
            }
            if let Some(od) = custom.od {
                diff_builder = diff_builder.od(od, false);
            }
            if let Some(hp) = custom.hp {
                diff_builder = diff_builder.hp(hp, false);
            }
            let attrs = diff_builder.calculate(&cached.map);
            let stars = attrs.stars() as f32;
            let max_combo = attrs.max_combo() as i32;

            let calc_acc = |acc: f64| -> f32 {
                let mut p = Performance::new(attrs.clone())
                    .mods(mods_bits)
                    .lazer(is_lazer_scoring)
                    .accuracy(acc);
                if (clock_rate - 1.0).abs() > 0.01 {
                    p = p.clock_rate(clock_rate as f64);
                }
                if let Some(ar) = custom.ar {
                    p = p.ar(ar, false);
                }
                if let Some(cs) = custom.cs {
                    p = p.cs(cs, false);
                }
                if let Some(od) = custom.od {
                    p = p.od(od, false);
                }
                if let Some(hp) = custom.hp {
                    p = p.hp(hp, false);
                }
                p.calculate().pp() as f32
            };

            cached.acc_table = PerformanceAccuracy {
                n90: calc_acc(90.0),
                n91: calc_acc(91.0),
                n92: calc_acc(92.0),
                n93: calc_acc(93.0),
                n94: calc_acc(94.0),
                n95: calc_acc(95.0),
                n96: calc_acc(96.0),
                n97: calc_acc(97.0),
                n98: calc_acc(98.0),
                n99: calc_acc(99.0),
                n100: calc_acc(100.0),
            };
            cached.stars_total = stars;
            cached.max_combo = max_combo;
            cached.full_attrs = Some(attrs);

            let mut attr_builder = cached.map.attributes();
            attr_builder.mods(mods_bits);
            if (clock_rate - 1.0).abs() > 0.01 {
                attr_builder.clock_rate(clock_rate as f64);
            }
            if let Some(ar) = custom.ar {
                attr_builder.ar(ar, false);
            }
            if let Some(cs) = custom.cs {
                attr_builder.cs(cs, false);
            }
            if let Some(od) = custom.od {
                attr_builder.od(od, false);
            }
            if let Some(hp) = custom.hp {
                attr_builder.hp(hp, false);
            }
            let bm_attrs = attr_builder.build();
            cached.ar_converted = bm_attrs.ar() as f32;
            cached.cs_converted = bm_attrs.cs() as f32;
            cached.od_converted = bm_attrs.od() as f32;
            cached.hp_converted = bm_attrs.hp() as f32;
            cached.last_mods_key = mods_key;
        }

        self.cached_snapshot.stats.stars.total = cached.stars_total;
        self.cached_snapshot.stats.stars.live = cached.stars_total;
        self.cached_snapshot.stats.max_combo = cached.max_combo;
        self.cached_snapshot.stats.objects = cached.objects.clone();
        self.cached_snapshot.stats.ar.converted = cached.ar_converted;
        self.cached_snapshot.stats.cs.converted = cached.cs_converted;
        self.cached_snapshot.stats.od.converted = cached.od_converted;
        self.cached_snapshot.stats.hp.converted = cached.hp_converted;

        let live_ms = self.cached_snapshot.time.live as f64;
        let mut base_realtime_bpm = cached.bpm_common;
        for &(t, bpm) in &cached.timing_points {
            if t <= live_ms {
                base_realtime_bpm = bpm;
            } else {
                break;
            }
        }
        self.cached_snapshot.stats.bpm = rtosu_dataprovider::beatmap::BpmStats {
            realtime: (base_realtime_bpm * clock_rate).round(),
            common: (cached.bpm_common * clock_rate).round(),
            min: (cached.bpm_min * clock_rate).round(),
            max: (cached.bpm_max * clock_rate).round(),
        };
        perf_state.accuracy = cached.acc_table.clone();

        if let Some(attrs) = cached.full_attrs.as_ref() {
            let total_hits = (play.hits.n300
                + play.hits.n100
                + play.hits.n50
                + play.hits.n0
                + play.hits.geki
                + play.hits.katu)
                .max(0) as u32;
            if total_hits > 0 {
                let mut cur = Performance::new(attrs.clone())
                    .mods(mods_bits)
                    .lazer(is_lazer_scoring)
                    .n300(play.hits.n300.max(0) as u32)
                    .n100(play.hits.n100.max(0) as u32)
                    .n50(play.hits.n50.max(0) as u32)
                    .misses(play.hits.n0.max(0) as u32)
                    .n_geki(play.hits.geki.max(0) as u32)
                    .n_katu(play.hits.katu.max(0) as u32)
                    .combo(play.combo.max.max(0) as u32)
                    .passed_objects(total_hits);
                if (clock_rate - 1.0).abs() > 0.01 {
                    cur = cur.clock_rate(clock_rate as f64);
                }
                if let Some(ar) = custom.ar {
                    cur = cur.ar(ar, false);
                }
                if let Some(cs) = custom.cs {
                    cur = cur.cs(cs, false);
                }
                if let Some(od) = custom.od {
                    cur = cur.od(od, false);
                }
                if let Some(hp) = custom.hp {
                    cur = cur.hp(hp, false);
                }
                let cur_pp = cur.calculate().pp() as f32;

                let mut fc = Performance::new(attrs.clone())
                    .mods(mods_bits)
                    .lazer(is_lazer_scoring)
                    .n300(play.hits.n300.max(0) as u32)
                    .n100(play.hits.n100.max(0) as u32)
                    .n50(play.hits.n50.max(0) as u32)
                    .misses(0)
                    .n_geki(play.hits.geki.max(0) as u32)
                    .n_katu(play.hits.katu.max(0) as u32);
                if (clock_rate - 1.0).abs() > 0.01 {
                    fc = fc.clock_rate(clock_rate as f64);
                }
                if let Some(ar) = custom.ar {
                    fc = fc.ar(ar, false);
                }
                if let Some(cs) = custom.cs {
                    fc = fc.cs(cs, false);
                }
                if let Some(od) = custom.od {
                    fc = fc.od(od, false);
                }
                if let Some(hp) = custom.hp {
                    fc = fc.hp(hp, false);
                }
                let fc_pp = fc.calculate().pp() as f32;

                if cur_pp > self.max_achieved_pp {
                    self.max_achieved_pp = cur_pp;
                }
                play.pp = LivePpResult {
                    current: cur_pp,
                    fc: fc_pp,
                    max_achieved: self.max_achieved_pp,
                    max_achievable: cached.acc_table.n100,
                    detailed: DetailedPp {
                        current: PpBreakdown {
                            total: cur_pp,
                            ..Default::default()
                        },
                        fc: PpBreakdown {
                            total: fc_pp,
                            ..Default::default()
                        },
                    },
                };
            }
        }

        perf_state
    }

    /// Polls live osu!lazer memory and constructs a tosu v2 compatible packet.
    pub fn poll(&mut self) -> Option<LazerPollResult> {
        if !self.is_alive() {
            return None;
        }
        if !self.resolve_game_base() {
            return None;
        }

        let gamemode = self.read_gamemode();
        let screen = self.get_current_screen();
        self.refresh_beatmap_if_needed(gamemode);
        self.update_menu_mods(gamemode);

        let is_player = self.is_player(screen);
        let is_result = !is_player && self.is_result_screen(screen);
        let is_song_select = !is_player && !is_result && self.is_song_select(screen);
        let is_editor = !is_player && !is_result && !is_song_select && self.is_editor(screen);

        let state_num = if is_player {
            2 // play
        } else if is_song_select {
            5 // selectPlay
        } else if is_result {
            7 // resultScreen
        } else if is_editor {
            1 // edit
        } else {
            0 // menu
        };

        let live_time = self.read_current_time();
        let mp3_len = self.read_mp3_length();
        self.cached_snapshot.time.live = live_time;
        if mp3_len > 0 {
            self.cached_snapshot.time.mp3_length = mp3_len;
        }

        let mut play = PlayState::default();
        play.mode = OsuStatusState {
            number: gamemode,
            name: mode_name(gamemode).to_string(),
        };

        let mut results_screen = ResultsScreenState::default();
        let mut play_mods_array = Vec::new();
        let mut results_mods_array = Vec::new();

        if is_player {
            if let Some(score_off) = self.off("osu.Game.Screens.Play.Player", "<Score>k__BackingField") {
                if let Some(cur_score) = self.proc.read_u64(screen + score_off) {
                    if let Some(score_info) = self.proc.read_u64(cur_score + 0x8) {
                        let (p, m_arr) = self.read_play_state(screen, score_info, gamemode);
                        play = p;
                        play_mods_array = m_arr;
                    }
                }
            }
        } else {
            self.max_achieved_pp = 0.0;
            play.mods = self.menu_mods.clone();
            play_mods_array = self.menu_mods_array.clone();
            if is_result {
                let (r, r_arr) = self.read_results_screen(screen, gamemode);
                results_screen = r;
                results_mods_array = r_arr.clone();
                play.mods = results_screen.mods.clone();
                play_mods_array = r_arr;
            }
        }

        let mods_bits = play.mods.number;
        let clock_rate = if play.mods.rate > 0.0 { play.mods.rate } else { 1.0 };
        let custom = extract_custom_overrides(&play_mods_array);
        let performance = self.update_difficulty_and_pp(&mut play, mods_bits, clock_rate, &custom);

        let mut packet = TosuV2Packet::default();
        packet.client = "lazer".to_string();
        packet.server = "osu.ppy.sh".to_string();
        packet.game = GameState {
            focused: true,
            paused: false,
        };
        packet.state = OsuStatusState {
            number: state_num,
            name: state_name(state_num).to_string(),
        };
        packet.beatmap = self.cached_snapshot.clone();
        packet.play = play;
        packet.performance = performance;
        packet.results_screen = results_screen;
        packet.folders = FoldersState {
            game: self
                .exe_path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            skin: String::new(),
            songs: self.cached_files_folder.clone(),
            beatmap: String::new(),
        };
        packet.files = self.cached_files_state.clone();
        packet.direct_path = self.cached_direct_path.clone();

        Some(LazerPollResult {
            packet,
            play_mods_array,
            results_mods_array,
        })
    }

    fn read_hit_errors(&self, player: u64, score_info: u64, mode: i32) -> Vec<i16> {
        if mode == 2 {
            // osu!catch has no timing hit errors / UR.
            return Vec::new();
        }
        let hit_events_list = if player >= 0x10000 {
            self.off("osu.Game.Screens.Play.Player", "<ScoreProcessor>k__BackingField")
                .and_then(|o| self.proc.read_u64(player + o))
                .and_then(|sp| {
                    self.off("osu.Game.Rulesets.Scoring.ScoreProcessor", "hitEvents")
                        .and_then(|o| self.proc.read_u64(sp + o))
                })
        } else if score_info >= 0x10000 {
            self.off("osu.Game.Scoring.ScoreInfo", "<HitEvents>k__BackingField")
                .and_then(|o| self.proc.read_u64(score_info + o))
        } else {
            None
        };

        let Some(list) = hit_events_list.filter(|&p| p >= 0x10000) else {
            return Vec::new();
        };

        let is_array = self.proc.read_i32(list + 0x10).unwrap_or(0) > 10_000_000;
        let size = self
            .proc
            .read_i32(list + if is_array { 0x08 } else { 0x10 })
            .unwrap_or(0);
        let items = if is_array {
            Some(list)
        } else {
            self.proc.read_u64(list + 0x08)
        };
        let Some(items) = items.filter(|&p| p >= 0x10000) else {
            return Vec::new();
        };
        if size <= 0 || size > 65_536 {
            return Vec::new();
        }

        let mut out = Vec::with_capacity(size as usize);
        for i in 0..(size as u64) {
            let item = items + 0x10 + 0x40 * i;
            let Some(hit_object) = self.proc.read_u64(item).filter(|&p| p >= 0x10000) else {
                continue;
            };
            let Some(type_ptr) = self.proc.read_u64(hit_object).filter(|&p| p >= 0x10000) else {
                continue;
            };
            let Some(base_size) = self.proc.read_i32(type_ptr + 0x04) else {
                continue;
            };
            let Some(hit_result) = self.proc.read_i32(item + 0x18) else {
                continue;
            };

            let valid = match mode {
                0 => matches!(base_size, 0xe8 | 0xe0) && matches!(hit_result, 2 | 3 | 5 | 9),
                1 => matches!(base_size, 0x68 | 0x50) && matches!(hit_result, 2 | 3 | 5),
                3 => matches!(base_size, 0x58 | 0x88) && matches!(hit_result, 2 | 3 | 4 | 5 | 6),
                _ => false,
            };
            if !valid {
                continue;
            }

            let Some(time_offset) = self.proc.read_f64(item + 0x10) else {
                continue;
            };
            if !time_offset.is_finite() || !(-10_000.0..=10_000.0).contains(&time_offset) {
                break;
            }
            out.push(time_offset.round() as i16);
        }
        out
    }

    fn read_key_overlay(&self, player: u64) -> KeyOverlay {
        let mut ko = KeyOverlay::default();
        if player < 0x10000 {
            return ko;
        }
        let Some(hud_off) = self.off("osu.Game.Screens.Play.Player", "<HUDOverlay>k__BackingField")
        else {
            return ko;
        };
        let Some(ic_off) = self.off("osu.Game.Screens.Play.HUDOverlay", "InputCountController")
        else {
            return ko;
        };
        let Some(trig_off) = self.off(
            "osu.Game.Screens.Play.HUD.InputCountController",
            "triggers",
        ) else {
            return ko;
        };

        let Some(hud) = self.proc.read_u64(player + hud_off) else {
            return ko;
        };
        let Some(input_ctrl) = self.proc.read_u64(hud + ic_off) else {
            return ko;
        };
        let Some(triggers_bindable) = self.proc.read_u64(input_ctrl + trig_off) else {
            return ko;
        };
        let Some(trigger_collection) = self.proc.read_u64(triggers_bindable + 0x18) else {
            return ko;
        };
        let triggers = self.read_list_ptrs(trigger_collection);

        let read_btn = |idx: usize| -> KeyOverlayButton {
            let Some(&trig) = triggers.get(idx) else {
                return KeyOverlayButton::default();
            };
            let is_pressed = self.proc.read_u8(trig + 0x1f4) == Some(1);
            let count = self
                .proc
                .read_u64(trig + 0x208)
                .and_then(|bind| self.proc.read_i32(bind + 0x40))
                .unwrap_or(0)
                .max(0);
            KeyOverlayButton { is_pressed, count }
        };

        ko.k1 = read_btn(0);
        ko.k2 = read_btn(1);
        ko.m1 = read_btn(2);
        ko.m2 = read_btn(3);
        ko
    }

    fn read_play_state(
        &self,
        player: u64,
        score_info: u64,
        fallback_mode: i32,
    ) -> (PlayState, Vec<Value>) {
        let mut play = PlayState::default();
        let (mods, mods_array) = self.read_score_mods(score_info);
        let hits = self
            .off("osu.Game.Scoring.ScoreInfo", "statistics")
            .and_then(|o| self.proc.read_u64(score_info + o))
            .map(|d| self.read_statistics_dict(d))
            .unwrap_or_default();

        let mode = self
            .off("osu.Game.Scoring.ScoreInfo", "<Ruleset>k__BackingField")
            .and_then(|o| self.proc.read_u64(score_info + o))
            .and_then(|rs| {
                self.off("osu.Game.Rulesets.RulesetInfo", "<OnlineID>k__BackingField")
                    .and_then(|o| self.proc.read_i32(rs + o))
            })
            .unwrap_or(fallback_mode)
            .clamp(0, 3);

        let player_name = self
            .off("osu.Game.Scoring.ScoreInfo", "<RealmUser>k__BackingField")
            .and_then(|o| self.proc.read_u64(score_info + o))
            .and_then(|ru| {
                self.off("osu.Game.Models.RealmUser", "<Username>k__BackingField")
                    .map(|o| self.proc.read_sharp_string_ptr(ru + o))
            })
            .unwrap_or_default();

        let total_score = self
            .off("osu.Game.Scoring.ScoreInfo", "<TotalScore>k__BackingField")
            .and_then(|o| self.proc.read_i64(score_info + o))
            .unwrap_or(0);
        let accuracy = self
            .off("osu.Game.Scoring.ScoreInfo", "<Accuracy>k__BackingField")
            .and_then(|o| self.proc.read_f64(score_info + o))
            .unwrap_or(1.0)
            * 100.0;
        let max_combo = self
            .off("osu.Game.Scoring.ScoreInfo", "<MaxCombo>k__BackingField")
            .and_then(|o| self.proc.read_i32(score_info + o))
            .unwrap_or(0);

        let combo = self
            .off("osu.Game.Screens.Play.Player", "<ScoreProcessor>k__BackingField")
            .and_then(|o| self.proc.read_u64(player + o))
            .and_then(|sp| {
                self.off("osu.Game.Rulesets.Osu.Scoring.OsuScoreProcessor", "Combo")
                    .and_then(|o| self.proc.read_u64(sp + o))
            })
            .and_then(|b| self.proc.read_i32(b + 0x40))
            .unwrap_or(0);

        let health = self
            .off("osu.Game.Screens.Play.Player", "<HealthProcessor>k__BackingField")
            .and_then(|o| self.proc.read_u64(player + o))
            .and_then(|hp| {
                self.off("osu.Game.Rulesets.Osu.Scoring.OsuHealthProcessor", "Health")
                    .and_then(|o| self.proc.read_u64(hp + o))
            })
            .and_then(|b| self.proc.read_f64(b + 0x40))
            .unwrap_or(1.0)
            * 200.0;

        let rank_str = compute_rank(mode, &hits, accuracy, mods.number);

        play.failed = health <= 0.0;
        play.player_name = player_name;
        play.mode = OsuStatusState {
            number: mode,
            name: mode_name(mode).to_string(),
        };
        play.score = total_score.clamp(0, i32::MAX as i64) as i32;
        play.accuracy = accuracy;
        play.health_bar = HealthBarState {
            normal: health,
            smooth: health,
        };
        play.hits = hits;
        play.combo = ComboState {
            current: combo,
            max: max_combo,
        };
        let hit_errors = self.read_hit_errors(player, score_info, mode);
        let clock_rate = if mods.rate > 0.0 {
            mods.rate as f64
        } else {
            1.0
        };
        play.unstable_rate = compute_unstable_rate(&hit_errors, clock_rate);
        play.hit_error_array = std::sync::Arc::from(hit_errors);
        play.mods = mods;
        play.key_overlay = self.read_key_overlay(player);
        play.rank = RankState {
            current: rank_str.to_string(),
            max_this_play: rank_str.to_string(),
        };
        (play, mods_array)
    }

    fn read_results_screen(&self, screen: u64, fallback_mode: i32) -> (ResultsScreenState, Vec<Value>) {
        let mut res = ResultsScreenState::default();
        let score_off = self
            .off("osu.Game.Screens.RankingV2.SoloResultsScreenV2", "score")
            .filter(|_| {
                self.off(
                    "osu.Game.Screens.RankingV2.SoloResultsScreenV2",
                    "<difficultyCache>k__BackingField",
                )
                .zip(self.off("osu.Game.OsuGameBase", "difficultyCache"))
                .map(|(a, b)| self.proc.read_u64(screen + a) == self.proc.read_u64(self.game_base + b))
                .unwrap_or(false)
            })
            .or_else(|| self.off("osu.Game.Screens.Ranking.SoloResultsScreen", "SelectedScore"));

        let Some(off) = score_off else { return (res, Vec::new()); };
        let Some(bindable) = self.proc.read_u64(screen + off) else {
            return (res, Vec::new());
        };
        let Some(score_info) = self.proc.read_u64(bindable + 0x20) else {
            return (res, Vec::new());
        };

        let (play, mods_array) = self.read_play_state(0, score_info, fallback_mode);
        res.player_name = play.player_name;
        res.mode = play.mode;
        res.score = play.score;
        res.accuracy = play.accuracy;
        res.max_combo = play.combo.max;
        res.mods = play.mods;
        res.rank = play.rank.current;
        res.hits = ResultsHitsState {
            n0: play.hits.n0,
            n50: play.hits.n50,
            n100: play.hits.n100,
            n300: play.hits.n300,
            geki: play.hits.geki,
            katu: play.hits.katu,
            slider_end_hits: play.hits.slider_end_hits,
            small_tick_hits: play.hits.small_tick_hits,
            large_tick_hits: play.hits.large_tick_hits,
        };
        res.pp = ResultsScreenPp {
            current: play.pp.current,
            fc: play.pp.fc,
        };
        (res, mods_array)
    }
}

fn load_or_fetch_offsets(version: &str, cache_dir: &Path) -> Result<Value, String> {
    let _ = std::fs::create_dir_all(cache_dir);
    let cache_name = if version.is_empty() {
        "latest.json".to_string()
    } else {
        format!("{}.json", version)
    };
    let cache_file = cache_dir.join(&cache_name);

    if let Ok(text) = std::fs::read_to_string(&cache_file) {
        if let Ok(val) = serde_json::from_str::<Value>(&text) {
            return Ok(val);
        }
    }

    let mut urls = Vec::new();
    if !version.is_empty() {
        urls.push(format!("https://tosu.app/offsets/{}.json", version));
        urls.push(format!("https://osuck.net/offsets/{}.json", version));
    }
    urls.push(
        "https://raw.githubusercontent.com/tosuapp/tosu/master/packages/tosu/src/assets/offsets.json"
            .to_string(),
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Failed to build runtime for offset fetch: {}", e))?;

    rt.block_on(async move {
        let client = reqwest::Client::builder()
            .user_agent("SOSU-Overlay/3.0")
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("HTTP client error: {}", e))?;

        for url in urls {
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(text) = resp.text().await {
                        if let Ok(val) = serde_json::from_str::<Value>(&text) {
                            let _ = std::fs::write(&cache_file, &text);
                            return Ok(val);
                        }
                    }
                }
            }
        }
        Err(format!(
            "Could not fetch osu!lazer offsets for version '{}'",
            version
        ))
    })
}

fn round2_f64(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn normalize_mod_settings(settings: &serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for (k, v) in settings {
        let normalized = match v {
            Value::Number(n) => {
                if matches!(
                    k.as_str(),
                    "accuracy_judge_mode" | "reflection" | "direction" | "style"
                ) {
                    Value::String(n.to_string())
                } else if let Some(i) = n.as_i64() {
                    Value::Number(i.into())
                } else if let Some(f) = n.as_f64() {
                    if f.is_finite() {
                        serde_json::json!(round2_f64(f))
                    } else {
                        continue;
                    }
                } else {
                    v.clone()
                }
            }
            _ => v.clone(),
        };
        out.insert(k.clone(), normalized);
    }
    out
}

pub fn extract_custom_overrides(mods_array: &[Value]) -> CustomModOverrides {
    let mut overrides = CustomModOverrides::default();
    for item in mods_array {
        let Some(acr) = item.get("acronym").and_then(|v| v.as_str()) else {
            continue;
        };
        if acr.eq_ignore_ascii_case("CL") {
            overrides.is_classic = true;
        }
        if acr.eq_ignore_ascii_case("DA") {
            if let Some(settings) = item.get("settings").and_then(|v| v.as_object()) {
                let read_opt = |k: &str| -> Option<f32> {
                    let v = settings.get(k)?.as_f64()? as f32;
                    (v.is_finite() && v >= -20.0 && v <= 20.0).then_some(v)
                };
                overrides.ar = read_opt("approach_rate");
                overrides.cs = read_opt("circle_size");
                overrides.od = read_opt("overall_difficulty");
                overrides.hp = read_opt("drain_rate");
            }
        }
    }
    overrides
}

fn parse_lazer_mods_json(json_str: &str) -> (ModsState, Vec<Value>) {
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(json_str) else {
        return (ModsState::default(), Vec::new());
    };
    let mut bits: u32 = 0;
    let mut rate: f32 = 1.0;
    let mut entries = Vec::new();
    let mut full_entries = Vec::new();
    let mut names = String::new();

    for item in arr {
        let Some(acr) = item.get("acronym").and_then(|v| v.as_str()) else {
            continue;
        };
        let upper = acr.to_ascii_uppercase();
        bits |= acronym_to_bit(&upper);
        names.push_str(&upper);

        let normalized_settings = item
            .get("settings")
            .and_then(|s| s.as_object())
            .map(normalize_mod_settings)
            .filter(|m| !m.is_empty());

        if let Some(sc) = normalized_settings
            .as_ref()
            .and_then(|s| s.get("speed_change"))
            .and_then(|v| v.as_f64())
        {
            rate = sc as f32;
        } else if upper == "DT" || upper == "NC" {
            rate = 1.5;
        } else if upper == "HT" || upper == "DC" {
            rate = 0.75;
        }

        let mut mod_obj = serde_json::Map::new();
        mod_obj.insert("acronym".to_string(), Value::String(upper.clone()));
        if let Some(s) = normalized_settings {
            mod_obj.insert("settings".to_string(), Value::Object(s));
        }
        full_entries.push(Value::Object(mod_obj));
        entries.push(ModEntry { acronym: upper });
    }

    let checksum = if full_entries.is_empty() {
        mod_acronyms(bits)
            .into_iter()
            .map(|m| m.acronym)
            .collect::<Vec<_>>()
            .join("")
    } else {
        Value::Array(full_entries.clone()).to_string()
    };
    (
        ModsState {
            checksum,
            number: bits,
            name: names,
            array: entries,
            rate,
        },
        full_entries,
    )
}

fn acronym_to_bit(acr: &str) -> u32 {
    match acr {
        "NF" => 1 << 0,
        "EZ" => 1 << 1,
        "TD" => 1 << 2,
        "HD" => 1 << 3,
        "HR" => 1 << 4,
        "SD" => 1 << 5,
        "DT" => 1 << 6,
        "RX" => 1 << 7,
        "HT" => 1 << 8,
        "NC" => (1 << 6) | (1 << 9),
        "FL" => 1 << 10,
        "AT" => 1 << 11,
        "SO" => 1 << 12,
        "AP" => 1 << 13,
        "PF" => (1 << 5) | (1 << 14),
        "4K" => 1 << 15,
        "5K" => 1 << 16,
        "6K" => 1 << 17,
        "7K" => 1 << 18,
        "8K" => 1 << 19,
        "FI" => 1 << 20,
        "RD" => 1 << 21,
        "CN" => 1 << 22,
        "TP" => 1 << 23,
        "9K" => 1 << 24,
        "CO" => 1 << 25,
        "1K" => 1 << 26,
        "3K" => 1 << 27,
        "2K" => 1 << 28,
        "MR" => 1 << 30,
        _ => 0,
    }
}

fn to_lazer_rel_path(hash: &str) -> String {
    if hash.len() < 2 {
        return String::new();
    }
    format!("{}/{}/{}", &hash[0..1], &hash[0..2], hash)
}

fn lazer_to_stable_status(raw: i32) -> i32 {
    match raw {
        -4 | -3 => 1,
        -2 | -1 | 0 => 2,
        1 => 4,
        2 => 5,
        3 => 6,
        4 => 7,
        _ => 0,
    }
}

fn status_name(num: i32) -> &'static str {
    match num {
        1 => "notSubmitted",
        2 => "pending",
        4 => "ranked",
        5 => "approved",
        6 => "qualified",
        7 => "loved",
        _ => "unknown",
    }
}

fn mode_name(mode: i32) -> &'static str {
    match mode {
        0 => "osu",
        1 => "taiko",
        2 => "fruits",
        3 => "mania",
        _ => "osu",
    }
}

fn state_name(num: i32) -> &'static str {
    match num {
        0 => "menu",
        1 => "edit",
        2 => "play",
        5 => "selectPlay",
        7 => "resultScreen",
        11 => "selectMulti",
        12 => "lobby",
        _ => "menu",
    }
}

fn compute_unstable_rate(hit_errors: &[i16], clock_rate: f64) -> f64 {
    if hit_errors.is_empty() {
        return 0.0;
    }
    let count = hit_errors.len() as f64;
    let avg = hit_errors.iter().map(|&v| v as f64).sum::<f64>() / count;
    let variance = hit_errors
        .iter()
        .map(|&v| {
            let d = v as f64 - avg;
            d * d
        })
        .sum::<f64>()
        / count;
    let rate = if clock_rate > 0.0 { clock_rate } else { 1.0 };
    (variance.sqrt() * 10.0) / rate
}

fn compute_rank(mode: i32, hits: &HitsState, acc: f64, mods: u32) -> &'static str {
    let silver = (mods & ((1 << 3) | (1 << 10))) != 0; // HD or FL
    let total = hits.n300 + hits.n100 + hits.n50 + hits.n0;
    if total == 0 {
        return if silver { "XH" } else { "X" };
    }
    if acc >= 100.0 && hits.n0 == 0 {
        return if silver { "XH" } else { "X" };
    }
    if mode == 3 {
        return if acc >= 95.0 {
            if silver { "SH" } else { "S" }
        } else if acc >= 90.0 {
            "A"
        } else if acc >= 80.0 {
            "B"
        } else if acc >= 70.0 {
            "C"
        } else {
            "D"
        };
    }
    let r300 = hits.n300 as f64 / total as f64;
    let r50 = hits.n50 as f64 / total as f64;
    if r300 > 0.9 && r50 <= 0.01 && hits.n0 == 0 {
        if silver { "SH" } else { "S" }
    } else if (r300 > 0.8 && hits.n0 == 0) || r300 > 0.9 {
        "A"
    } else if (r300 > 0.7 && hits.n0 == 0) || r300 > 0.8 {
        "B"
    } else if r300 > 0.6 {
        "C"
    } else {
        "D"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lazer_custom_mod_settings_and_overrides() {
        let raw = r#"[
            {"acronym":"DT","settings":{"speed_change":1.2500001,"adjust_pitch":true}},
            {"acronym":"DA","settings":{"approach_rate":9.5000002,"circle_size":4.5000003,"overall_difficulty":8.7,"drain_rate":6.0,"extended_limits":true}},
            {"acronym":"HD","settings":{"only_fade_approach_circles":true}},
            {"acronym":"MR","settings":{"reflection":1}},
            {"acronym":"CL"}
        ]"#;

        let (state, arr) = parse_lazer_mods_json(raw);
        assert_eq!(state.name, "DTDAHDMRCL");
        assert!((state.rate - 1.25).abs() < 0.001);
        assert_eq!(arr.len(), 5);

        assert_eq!(arr[0]["acronym"], "DT");
        assert_eq!(arr[0]["settings"]["speed_change"], 1.25);
        assert_eq!(arr[0]["settings"]["adjust_pitch"], true);

        assert_eq!(arr[1]["acronym"], "DA");
        assert_eq!(arr[1]["settings"]["approach_rate"], 9.5);
        assert_eq!(arr[1]["settings"]["circle_size"], 4.5);
        assert_eq!(arr[1]["settings"]["extended_limits"], true);

        assert_eq!(arr[2]["settings"]["only_fade_approach_circles"], true);
        assert_eq!(arr[3]["settings"]["reflection"], "1");

        let overrides = extract_custom_overrides(&arr);
        assert_eq!(overrides.ar, Some(9.5));
        assert_eq!(overrides.cs, Some(4.5));
        assert_eq!(overrides.od, Some(8.7));
        assert_eq!(overrides.hp, Some(6.0));
        assert!(overrides.is_classic);
    }
}
