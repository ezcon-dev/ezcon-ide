//! Đo RAM và dọn tiến trình con. Không dùng RSS: RSS bỏ sót phần đã nén hoặc đẩy ra swap,
//! và đếm lặp phần dùng chung. macOS có "physical footprint", Linux có PSS, Windows có private bytes.
use std::collections::HashMap;
use std::io;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// Footprint tính bằng byte, `None` nếu tiến trình không còn hoặc không có quyền đọc.
#[cfg(target_os = "macos")]
pub fn footprint(pid: i32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: `info` đủ chỗ cho RUSAGE_INFO_V4 và chỉ được đọc khi lời gọi thành công.
    unsafe {
        let ret = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast());
        (ret == 0).then(|| info.assume_init().ri_phys_footprint)
    }
}

#[cfg(target_os = "macos")]
fn parents() -> HashMap<i32, i32> {
    // SAFETY: truyền kích thước vùng nhớ đúng bằng byte; kết quả được cắt theo số trả về.
    let pids = unsafe {
        let n = libc::proc_listallpids(std::ptr::null_mut(), 0).max(0) as usize + 64;
        let mut pids = vec![0i32; n];
        let got = libc::proc_listallpids(pids.as_mut_ptr().cast(), (n * 4) as i32).max(0);
        pids.truncate(got as usize);
        pids
    };
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    pids.into_iter()
        .filter_map(|pid| unsafe {
            let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
            let got = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            );
            (got == size).then(|| (pid, info.assume_init().pbi_ppid as i32))
        })
        .collect()
}

#[cfg(target_os = "linux")]
pub fn footprint(pid: i32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let kb: u64 = s.lines().filter(|l| l.starts_with("Pss:") || l.starts_with("SwapPss:")).filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).sum();
    (kb > 0).then_some(kb << 10)
}

/// (trạng thái, cha). Tên chương trình có thể chứa dấu cách và ngoặc, nên đọc từ dấu `)` cuối.
#[cfg(target_os = "linux")]
fn stat(pid: i32) -> Option<(char, i32)> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut f = s[s.rfind(')')? + 1..].split_whitespace();
    Some((f.next()?.chars().next()?, f.next()?.parse().ok()?))
}

#[cfg(target_os = "linux")]
fn parents() -> HashMap<i32, i32> {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| {
        let pid = e.file_name().to_str()?.parse().ok()?;
        Some((pid, stat(pid)?.1))
    }).collect()
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::ProcessStatus::*;
    use windows_sys::Win32::System::Threading::*;

    /// Mở tiến trình, chạy `f`, rồi luôn đóng lại.
    pub fn with<T>(pid: i32, access: u32, f: impl FnOnce(HANDLE) -> T) -> Option<T> {
        if pid <= 0 { return None }
        // SAFETY: tay cầm hợp lệ khi khác null và được đóng đúng một lần.
        unsafe {
            let h = OpenProcess(access, 0, pid as u32);
            if h.is_null() { return None }
            let r = f(h);
            CloseHandle(h);
            Some(r)
        }
    }

    pub fn footprint(pid: i32) -> Option<u64> {
        if !alive(pid) { return None }
        with(pid, PROCESS_QUERY_LIMITED_INFORMATION, |h| unsafe {
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            m.cb = size_of_val(&m) as u32;
            (K32GetProcessMemoryInfo(h, (&raw mut m).cast(), m.cb) != 0).then_some(m.PrivateUsage as u64)
        })?
    }

    pub fn alive(pid: i32) -> bool {
        with(pid, PROCESS_SYNCHRONIZE, |h| unsafe { WaitForSingleObject(h, 0) == WAIT_TIMEOUT }).unwrap_or(false)
    }

    pub fn kill(pid: i32) {
        with(pid, PROCESS_TERMINATE, |h| unsafe { TerminateProcess(h, 1) });
    }

    pub fn parents() -> std::collections::HashMap<i32, i32> {
        let mut out = std::collections::HashMap::new();
        // SAFETY: `dwSize` được đặt đúng trước lời gọi đầu.
        unsafe {
            let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if h == INVALID_HANDLE_VALUE { return out }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = size_of_val(&e) as u32;
            let mut more = Process32FirstW(h, &mut e);
            while more != 0 {
                out.insert(e.th32ProcessID as i32, e.th32ParentProcessID as i32);
                more = Process32NextW(h, &mut e);
            }
            CloseHandle(h);
        }
        out
    }
}
#[cfg(windows)]
pub use win::{alive, footprint};
#[cfg(windows)]
use win::parents;

/// Tiến trình còn chạy. Trên Linux, tiến trình đã chết mà cha chưa dọn không tính là còn.
#[cfg(unix)]
pub fn alive(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    return stat(pid).is_some_and(|s| !matches!(s.0, 'Z' | 'X'));
    #[cfg(not(target_os = "linux"))]
    // SAFETY: tín hiệu 0 chỉ hỏi, không gửi gì.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Xin dừng: chương trình được dọn dẹp trước.
    Stop,
    /// Terminal đã đóng.
    Hangup,
    Kill,
}

/// Windows không có cách xin dừng chung cho mọi chương trình, nên lần nào cũng là tắt hẳn.
pub fn signal(pid: i32, s: Signal) {
    #[cfg(unix)]
    // SAFETY: chỉ gửi tín hiệu; pid sai thì hệ điều hành báo lỗi và bị bỏ qua.
    unsafe {
        libc::kill(pid, match s { Signal::Stop => libc::SIGTERM, Signal::Hangup => libc::SIGHUP, Signal::Kill => libc::SIGKILL });
    }
    #[cfg(windows)]
    { let _ = s; win::kill(pid) }
}

/// `root` và mọi hậu duệ, từ gốc xuống.
pub fn tree(root: i32) -> Vec<i32> {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for (pid, parent) in parents() {
        children.entry(parent).or_default().push(pid);
    }
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        for pid in children.remove(&out[i]).unwrap_or_default() {
            if !out.contains(&pid) {
                out.push(pid);
            }
        }
        i += 1;
    }
    out
}

pub fn tree_footprint(root: i32) -> u64 {
    tree(root).into_iter().filter_map(footprint).sum()
}

/// Tiến trình con trong process group riêng, để khi đóng dự án dọn được cả cây
/// (kể cả MCP server do Claude Code mở).
pub struct Managed {
    pub child: Child,
}

impl Managed {
    pub fn spawn(cmd: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(cmd, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(cmd, windows_sys::Win32::System::Threading::CREATE_NO_WINDOW | windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
        Ok(Self { child: cmd.spawn()? })
    }

    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    pub fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// SIGTERM cả cây, chờ tối đa `grace`, còn sót thì SIGKILL.
    pub fn stop(&mut self, grace: Duration) {
        if !self.running() {
            return;
        }
        // Chụp cây trước khi gửi tín hiệu: con cháu có thể đã tự lập group khác.
        let pids = tree(self.pid());
        #[cfg(unix)]
        signal(-self.pid(), Signal::Stop);
        #[cfg(windows)]
        signal(self.pid(), Signal::Stop);
        pids[1..].iter().for_each(|p| signal(*p, Signal::Stop));
        let end = Instant::now() + grace;
        while Instant::now() < end {
            let done = !matches!(self.child.try_wait(), Ok(None));
            if done && !pids[1..].iter().any(|p| alive(*p)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        pids.iter().filter(|p| alive(**p)).for_each(|p| signal(*p, Signal::Kill));
        let _ = self.child.wait();
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.stop(Duration::from_millis(500));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn measures_own_footprint() {
        assert!(footprint(std::process::id() as i32).unwrap() > 100_000);
        assert_eq!(footprint(-5), None);
    }

    #[test]
    fn stop_kills_grandchildren() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 60 & sleep 60 & wait"]);
        let mut m = Managed::spawn(&mut cmd).unwrap();
        let mut pids = vec![];
        for _ in 0..100 {
            pids = tree(m.pid());
            if pids.len() == 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pids.len(), 3, "{pids:?}");
        m.stop(Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(50));
        assert!(pids.iter().all(|p| footprint(*p).is_none()));
    }
}
