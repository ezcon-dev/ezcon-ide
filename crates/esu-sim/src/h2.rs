//! Đủ HTTP/2 và protobuf để nói chuyện với cổng gRPC của emulator Android trên chính máy này.
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SERVICE: &str = "/android.emulation.control.EmulatorController/";
/// Ảnh màn hình lớn nhất có thể nhận.
const MOST: usize = 64 << 20;

#[derive(Default)]
struct Waiting {
    calls: HashMap<u32, (Vec<u8>, Sender<Vec<u8>>)>,
    /// Luồng gửi mà máy chủ đã đóng.
    ended: Vec<u32>,
    closed: bool,
}

pub struct Client {
    out: Arc<Mutex<TcpStream>>,
    next: Mutex<u32>,
    waiting: Arc<Mutex<Waiting>>,
    token: String,
    port: u16,
}

fn frame(kind: u8, flags: u8, stream: u32, body: &[u8]) -> Vec<u8> {
    let mut v = (body.len() as u32).to_be_bytes()[1..].to_vec();
    v.extend([kind, flags]);
    v.extend(stream.to_be_bytes());
    v.extend(body);
    v
}

/// Chuỗi HPACK không nén.
fn string(v: &mut Vec<u8>, s: &str) {
    let mut n = s.len();
    if n < 127 {
        v.push(n as u8);
    } else {
        v.push(127);
        n -= 127;
        while n >= 128 { v.push((n % 128 + 128) as u8); n /= 128 }
        v.push(n as u8);
    }
    v.extend(s.as_bytes());
}

fn message(body: &[u8]) -> Vec<u8> {
    let mut v = vec![0];
    v.extend((body.len() as u32).to_be_bytes());
    v.extend(body);
    v
}

impl Client {
    pub fn connect(port: u16, token: &str) -> Result<Self> {
        let s = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(3)).context("Không nối được vào máy ảo Android")?;
        s.set_nodelay(true)?;
        s.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut hello = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        let mut set = vec![0, 4];
        set.extend((i32::MAX as u32).to_be_bytes());
        hello.extend(frame(4, 0, 0, &set));
        hello.extend(frame(8, 0, 0, &(i32::MAX as u32 - 65535).to_be_bytes()));
        (&s).write_all(&hello)?;
        let (mut read, out, waiting) = (s.try_clone()?, Arc::new(Mutex::new(s)), Arc::new(Mutex::new(Waiting::default())));
        let (back, wait) = (out.clone(), waiting.clone());
        std::thread::spawn(move || {
            let _ = listen(&mut read, &back, &wait);
            let mut w = wait.lock().unwrap();
            w.closed = true;
            w.calls.clear();
        });
        Ok(Self { out, next: Mutex::new(1), waiting, token: token.into(), port })
    }

    pub fn closed(&self) -> bool {
        self.waiting.lock().unwrap().closed
    }

    /// Mở một luồng gửi. Số luồng phải tăng dần trên dây, nên cấp số và gửi trong cùng một khoá.
    fn open(&self, method: &str, answer: Option<Sender<Vec<u8>>>, body: Option<&[u8]>) -> Result<u32> {
        let mut h = vec![0x83, 0x86, 0x04];
        string(&mut h, &format!("{SERVICE}{method}"));
        h.push(0x01);
        string(&mut h, &format!("127.0.0.1:{}", self.port));
        for (k, v) in [("content-type", "application/grpc"), ("te", "trailers"), ("authorization", &format!("Bearer {}", self.token))] {
            h.push(0);
            string(&mut h, k);
            string(&mut h, v);
        }
        let mut next = self.next.lock().unwrap();
        let id = *next;
        *next += 2;
        if let Some(a) = answer { self.waiting.lock().unwrap().calls.insert(id, (vec![], a)); }
        let mut v = frame(1, 4, id, &h);
        if let Some(b) = body { v.extend(frame(0, 1, id, &message(b))) }
        self.out.lock().unwrap().write_all(&v)?;
        Ok(id)
    }

    /// Một lời gọi thường: gửi rồi đợi câu trả lời.
    pub fn call(&self, method: &str, body: &[u8]) -> Result<Vec<u8>> {
        ensure!(!self.closed(), "Máy ảo Android đã đóng kết nối");
        let (tx, rx) = channel();
        self.open(method, Some(tx), Some(body))?;
        let v = rx.recv_timeout(Duration::from_secs(10)).context("Máy ảo Android không trả lời")?;
        // Lỗi thì máy chủ chỉ gửi phần đuôi, không có thân.
        ensure!(v.len() >= 5 && v[0] == 0, "Máy ảo Android từ chối {method}");
        Ok(v[5..].to_vec())
    }

    /// Một luồng gửi liên tục, giữ đúng thứ tự: dùng cho thao tác chạm.
    pub fn stream(&self, method: &str) -> Result<u32> {
        self.open(method, None, None)
    }

    pub fn send(&self, stream: u32, body: &[u8]) -> Result<()> {
        let ok = { let w = self.waiting.lock().unwrap(); !w.closed && !w.ended.contains(&stream) };
        ensure!(ok, "Máy ảo Android không nhận thao tác. Tắt rồi mở lại máy ảo.");
        Ok(self.out.lock().unwrap().write_all(&frame(0, 0, stream, &message(body)))?)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.out.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }
}

fn listen(r: &mut TcpStream, out: &Mutex<TcpStream>, waiting: &Mutex<Waiting>) -> Result<()> {
    loop {
        let mut h = [0; 9];
        r.read_exact(&mut h)?;
        let n = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        ensure!(n <= 1 << 20, "Khung quá lớn");
        let mut b = vec![0; n];
        r.read_exact(&mut b)?;
        let id = u32::from_be_bytes([h[5], h[6], h[7], h[8]]) & 0x7fff_ffff;
        let reply = |v: Vec<u8>| out.lock().unwrap().write_all(&v);
        match h[3] {
            0 => {
                if n > 0 { reply(frame(8, 0, 0, &(n as u32).to_be_bytes()))? }
                let pad = if h[4] & 8 != 0 { 1 + *b.first().context("Khung hỏng")? as usize } else { 0 };
                let from = usize::from(pad > 0);
                if let Some((v, _)) = waiting.lock().unwrap().calls.get_mut(&id) {
                    ensure!(v.len() + n <= MOST && pad <= n, "Câu trả lời quá lớn");
                    v.extend(&b[from..n - pad + from]);
                }
            }
            4 if h[4] & 1 == 0 => reply(frame(4, 1, 0, &[]))?,
            6 if h[4] & 1 == 0 => reply(frame(6, 1, 0, &b))?,
            7 => return Ok(()),
            _ => {}
        }
        // Hết luồng, hoặc luồng bị huỷ.
        if h[3] <= 1 && h[4] & 1 != 0 || h[3] == 3 {
            let mut w = waiting.lock().unwrap();
            match w.calls.remove(&id) { Some((v, tx)) => { let _ = tx.send(v); } None => w.ended.push(id) }
        }
    }
}

// ---- protobuf ----

pub fn varint(v: &mut Vec<u8>, mut n: u64) {
    while n >= 128 { v.push((n % 128 + 128) as u8); n /= 128 }
    v.push(n as u8);
}

pub fn number(v: &mut Vec<u8>, field: u8, n: u64) {
    if n != 0 { v.push(field << 3); varint(v, n) }
}

pub fn bytes(v: &mut Vec<u8>, field: u8, b: &[u8]) {
    v.push(field << 3 | 2);
    varint(v, b.len() as u64);
    v.extend(b);
}

/// Các trường của một thông điệp: (số trường, giá trị số, dữ liệu).
pub fn fields(mut b: &[u8]) -> Vec<(u8, u64, &[u8])> {
    fn read(b: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for i in 0..10 {
            let (first, rest) = b.split_first()?;
            *b = rest;
            n |= u64::from(first & 127) << (7 * i);
            if first & 128 == 0 { return Some(n) }
        }
        None
    }
    let mut out = vec![];
    while let Some(tag) = read(&mut b) {
        let (field, n) = ((tag >> 3) as u8, match tag & 7 { 0 => None, 1 => Some(8), 2 => read(&mut b).map(|n| n as usize), 5 => Some(4), _ => return out });
        match n {
            None => match read(&mut b) { Some(n) => out.push((field, n, &b[..0])), None => return out },
            Some(n) if n <= b.len() => { out.push((field, 0, &b[..n])); b = &b[n..] }
            Some(_) => return out,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_it_reads() {
        let mut v = vec![];
        number(&mut v, 1, 300);
        number(&mut v, 2, 0);
        bytes(&mut v, 3, b"xin");
        assert_eq!(fields(&v), [(1, 300, &b""[..]), (3, 0, &b"xin"[..])]);
        assert!(fields(&[0x1a, 200, 1]).is_empty());
        let mut s = vec![];
        string(&mut s, &"a".repeat(300));
        assert_eq!((s[0], s[1], s[2], s.len()), (127, 173, 1, 303));
        assert_eq!(frame(0, 1, 3, b"ab"), [0, 0, 2, 0, 1, 0, 0, 0, 3, b'a', b'b']);
    }
}
