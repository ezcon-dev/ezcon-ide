//! Đo RAM và dọn tiến trình con. Dùng "physical footprint" của macOS chứ không
//! dùng RSS: RSS bỏ sót phần đã nén hoặc đẩy ra swap.
use std::collections::HashMap;
use std::io;
use std::os::unix::process::CommandExt;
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
        Ok(Self { child: cmd.process_group(0).spawn()? })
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
        let signal = |sig| unsafe {
            libc::kill(-self.child.id().cast_signed(), sig);
            for pid in &pids[1..] {
                libc::kill(*pid, sig);
            }
        };
        signal(libc::SIGTERM);
        let end = Instant::now() + grace;
        let alive = |pid: &i32| unsafe { libc::kill(*pid, 0) == 0 };
        while Instant::now() < end {
            let done = !matches!(self.child.try_wait(), Ok(None));
            if done && !pids[1..].iter().any(alive) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        unsafe {
            for pid in pids.iter().filter(|p| alive(p)) {
                libc::kill(*pid, libc::SIGKILL);
            }
        }
        let _ = self.child.wait();
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.stop(Duration::from_millis(500));
    }
}

#[cfg(test)]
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
