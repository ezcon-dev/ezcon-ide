//! Bộ nhớ dùng chung mà emulator Android ghi hình vào (`-share-vid`).
use anyhow::{Result, bail};
use std::ptr::NonNull;

/// Đầu vùng nhớ: rộng, cao, fps, số khung, rồi giờ vẽ (µs).
pub const HEADER: usize = 24;

pub struct Shared {
    at: NonNull<u8>,
    len: usize,
}

// SAFETY: vùng nhớ chỉ đọc và tồn tại tới khi `Shared` bị bỏ.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    #[cfg(unix)]
    pub fn open(name: &str) -> Result<Self> {
        let c = std::ffi::CString::new(name)?;
        // SAFETY: các lời gọi hệ thống với tham số hợp lệ; lỗi được kiểm ngay sau mỗi lời gọi.
        unsafe {
            let f = libc::shm_open(c.as_ptr(), libc::O_RDONLY, 0);
            if f < 0 { bail!("Máy ảo chưa đưa hình ra") }
            let mut st: libc::stat = std::mem::zeroed();
            let ok = libc::fstat(f, &mut st) == 0 && st.st_size as usize > HEADER;
            let p = if ok { libc::mmap(std::ptr::null_mut(), st.st_size as usize, libc::PROT_READ, libc::MAP_SHARED, f, 0) } else { libc::MAP_FAILED };
            libc::close(f);
            match NonNull::new(p.cast::<u8>()) {
                Some(at) if p != libc::MAP_FAILED => Ok(Self { at, len: st.st_size as usize }),
                _ => bail!("Không đọc được hình của máy ảo"),
            }
        }
    }

    #[cfg(windows)]
    pub fn open(name: &str) -> Result<Self> {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Memory::*};
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: tên kết thúc bằng 0; vùng nhớ được hỏi kích thước trước khi dùng.
        unsafe {
            let f = OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr());
            if f.is_null() { bail!("Máy ảo chưa đưa hình ra") }
            let p = MapViewOfFile(f, FILE_MAP_READ, 0, 0, 0);
            CloseHandle(f);
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            let n = if p.Value.is_null() { 0 } else { VirtualQuery(p.Value, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
            match NonNull::new(p.Value.cast::<u8>()) {
                Some(at) if n > 0 && info.RegionSize > HEADER => Ok(Self { at, len: info.RegionSize }),
                _ => bail!("Không đọc được hình của máy ảo"),
            }
        }
    }

    fn word(&self, i: usize) -> u32 {
        // SAFETY: vùng nhớ dài hơn HEADER; emulator ghi đè liên tục nên phải đọc volatile.
        unsafe { self.at.cast::<u32>().add(i).read_volatile() }
    }

    pub fn number(&self) -> u32 {
        self.word(3)
    }

    /// Khung hình hiện tại: BGRA, các hàng sát nhau.
    pub fn picture(&self) -> Option<(&[u8], u32, u32)> {
        let (w, h) = (self.word(0), self.word(1));
        let n = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if n == 0 || n > self.len - HEADER { return None }
        // SAFETY: đã kiểm độ dài. Emulator có thể đang ghi: tệ nhất là một khung bị xé, khung sau đúng lại.
        Some((unsafe { std::slice::from_raw_parts(self.at.as_ptr().add(HEADER), n) }, w, h))
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: đúng vùng đã ánh xạ ở `open`.
        #[cfg(unix)]
        unsafe { libc::munmap(self.at.as_ptr().cast(), self.len); }
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::*;
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.at.as_ptr().cast() });
        }
    }
}
