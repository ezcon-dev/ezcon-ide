//! Chạy extension trong sandbox WASM. Mỗi lần gọi là một máy ảo mới rồi bỏ đi:
//! không tốn RAM khi rảnh, và dữ liệu dự án này không lọt sang dự án khác.
//!
//! WASM chỉ thấy hai hàm: `esu.send(ptr, len) -> len` gửi một lời gọi JSON và
//! nhận độ dài câu trả lời, `esu.recv(ptr)` chép câu trả lời vào bộ nhớ của nó.
use crate::install::Loaded;
use crate::manifest::Permissions;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use wasmi::{Caller, Config, Engine, Extern, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

const MEMORY: usize = 64 << 20;
/// Khoảng vài giây tính toán liên tục.
const FUEL: u64 = 3_000_000_000;
const TIME: Duration = Duration::from_secs(60);
const BODY: u64 = 8 << 20;
const STORAGE: u64 = 1 << 20;

/// Việc gửi cho extension.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Request {
    /// `command`, `save` hoặc `open`.
    pub event: String,
    pub command: String,
    /// Đường dẫn tương đối trong dự án.
    pub file: Option<String>,
    pub language: String,
    /// Nội dung trong editor, kể cả phần chưa lưu. Chỉ có khi được quyền đọc.
    pub text: Option<String>,
    pub selection: Option<String>,
}

/// Việc extension nhờ IDE làm, theo thứ tự.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    Message { text: String, #[serde(default)] error: bool },
    /// Thay toàn bộ nội dung file đang mở. Hoàn tác được bằng ⌘Z.
    Edit { text: String },
    /// Chèn tại con trỏ.
    Insert { text: String },
    /// Mở một trang Markdown.
    Report { title: String, markdown: String },
    Open { path: String, #[serde(default)] line: u32 },
}

struct Host {
    root: PathBuf,
    data: PathBuf,
    allow: Permissions,
    pending: Vec<u8>,
    actions: Vec<Action>,
    log: Vec<String>,
    end: Instant,
    limits: StoreLimits,
}

pub struct Outcome {
    pub actions: Vec<Action>,
    pub log: Vec<String>,
}

/// Đường dẫn thật trong dự án, đã đi hết liên kết. `write` cho phép file chưa có.
fn resolve(root: &Path, rel: &str, write: bool) -> Result<PathBuf> {
    let p = Path::new(rel);
    ensure!(!rel.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)), "Đường dẫn phải nằm trong dự án: {rel}");
    let full = root.join(p);
    let real = if full.symlink_metadata().is_ok() {
        esu_core::os::canonical(&full)?
    } else {
        ensure!(write, "Không có file {rel}");
        // Tạo thư mục thiếu, nhưng chỉ sau khi chắc tổ tiên có thật nằm trong dự án.
        let mut up = full.parent().context("Đường dẫn trống")?;
        while up.symlink_metadata().is_err() {
            up = up.parent().context("Đường dẫn trống")?;
        }
        let base = esu_core::os::canonical(up)?;
        ensure!(base.starts_with(root), "Đường dẫn ra ngoài dự án: {rel}");
        base.join(full.strip_prefix(up)?)
    };
    ensure!(real.starts_with(root), "Đường dẫn ra ngoài dự án: {rel}");
    // Ghi vào `.git` là chạy được lệnh tuỳ ý qua hook hoặc config.
    let git = real.strip_prefix(root)?.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git"));
    ensure!(!(write && git), "Extension không được ghi vào .git");
    Ok(real)
}

impl Host {
    fn call(&mut self, v: Value) -> Result<Value> {
        let op = v["op"].as_str().unwrap_or("");
        let s = |k: &str| v[k].as_str().with_context(|| format!("{op} thiếu {k}"));
        let need = |ok: bool, what: &str| if ok { Ok(()) } else { Err(anyhow!("Extension chưa xin quyền {what}")) };
        match op {
            "read" => {
                need(self.allow.read, "read")?;
                let p = resolve(&self.root, s("path")?, false)?;
                ensure!(p.metadata()?.is_file() && p.metadata()?.len() <= BODY, "File quá lớn hoặc không phải file thường");
                Ok(json!(String::from_utf8(std::fs::read(p)?).ok().context("File không phải UTF-8")?))
            }
            "list" => {
                need(self.allow.read, "read")?;
                Ok(json!(esu_core::files::walk(&self.root, 50_000)))
            }
            "write" => {
                need(self.allow.write, "write")?;
                let p = resolve(&self.root, s("path")?, true)?;
                std::fs::create_dir_all(p.parent().unwrap())?;
                std::fs::write(p, s("text")?)?;
                Ok(Value::Null)
            }
            "run" => {
                let name = s("program")?;
                need(self.allow.run.contains(name), &format!("run {name}"))?;
                let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap_or_default();
                self.exec(name, &args, v["stdin"].as_str().unwrap_or("").as_bytes().to_vec())
            }
            "fetch" => self.fetch(&v, s("url")?),
            "log" => {
                if self.log.len() < 500 {
                    self.log.push(s("text")?.chars().take(2000).collect());
                }
                Ok(Value::Null)
            }
            "storage_get" => Ok(std::fs::read(self.data.join("storage.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map_or(Value::Null, |d| d[s("key").unwrap_or("")].clone())),
            "storage_set" => {
                let f = self.data.join("storage.json");
                let mut d: serde_json::Map<String, Value> = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                d.insert(s("key")?.into(), v["value"].clone());
                let b = serde_json::to_vec(&d)?;
                ensure!(b.len() as u64 <= STORAGE, "Dữ liệu lưu vượt 1 MB");
                std::fs::create_dir_all(&self.data)?;
                std::fs::write(f, b)?;
                Ok(Value::Null)
            }
            _ => {
                let a: Action = serde_json::from_value(v.clone()).map_err(|_| anyhow!("Lời gọi không hợp lệ: {op}"))?;
                if matches!(a, Action::Edit { .. } | Action::Insert { .. }) {
                    need(self.allow.write, "write")?;
                }
                ensure!(self.actions.len() < 100, "Quá nhiều yêu cầu");
                self.actions.push(a);
                Ok(Value::Null)
            }
        }
    }

    fn exec(&self, name: &str, args: &[String], input: Vec<u8>) -> Result<Value> {
        let bin = esu_core::rpc::which(name).with_context(|| format!("Máy chưa cài {name}"))?;
        // Không chuyển biến môi trường của IDE sang: trong đó có thể có token.
        let mut c = esu_core::os::command(bin);
        c.args(args).current_dir(&self.root).env_clear().env("PATH", esu_core::rpc::search_path()).env("LANG", "en_US.UTF-8")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for k in ["HOME", "TMPDIR", "USER", "USERPROFILE", "TEMP", "TMP", "SystemRoot", "PATHEXT", "LOCALAPPDATA", "APPDATA"] {
            c.envs(std::env::var_os(k).map(|v| (k, v)));
        }
        let mut p = esu_core::process::Managed::spawn(&mut c)?;
        let mut stdin = p.child.stdin.take().unwrap();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        fn all(r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut b = vec![];
                let mut r = r;
                let _ = r.by_ref().take(BODY).read_to_end(&mut b);
                let _ = std::io::copy(&mut r, &mut std::io::sink());
                b
            })
        }
        let (out, err) = (all(p.child.stdout.take().unwrap()), all(p.child.stderr.take().unwrap()));
        let code = loop {
            if let Some(s) = p.child.try_wait()? {
                break s.code();
            }
            if Instant::now() > self.end {
                p.stop(Duration::from_secs(1));
                bail!("{name} chạy quá lâu, đã dừng");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let text = |h: std::thread::JoinHandle<Vec<u8>>| String::from_utf8_lossy(&h.join().unwrap_or_default()).into_owned();
        Ok(json!({"code": code, "stdout": text(out), "stderr": text(err)}))
    }

    fn fetch(&self, v: &Value, url: &str) -> Result<Value> {
        let rest = url.strip_prefix("https://").context("Extension chỉ được gọi HTTPS")?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        // Không nhận `user@host` và cổng lạ: dễ đánh lừa phép so tên máy chủ.
        ensure!(!host.contains(['@', ':', '\\']) && self.allow.allows_host(&host.to_ascii_lowercase()), "Extension chưa xin quyền gọi {host}");
        let left = self.end.saturating_duration_since(Instant::now()).min(Duration::from_secs(30));
        // Không đi theo chuyển hướng: đích mới có thể nằm ngoài danh sách đã cho.
        let c = ureq::Agent::config_builder().https_only(true).max_redirects(0).http_status_as_error(false).timeout_global(Some(left)).user_agent("esu-ide-extension").build();
        let mut r = ureq::http::Request::builder().method(v["method"].as_str().unwrap_or("GET")).uri(url);
        for (k, x) in v["headers"].as_object().into_iter().flatten() {
            r = r.header(k, x.as_str().unwrap_or(""));
        }
        let a = ureq::Agent::new_with_config(c);
        let mut res = a.run(r.body(v["body"].as_str().unwrap_or("").to_string())?)?;
        let body = res.body_mut().with_config().limit(BODY).read_to_vec()?;
        Ok(json!({"status": res.status().as_u16(), "body": String::from_utf8_lossy(&body)}))
    }
}

fn memory(c: &Caller<Host>) -> Result<wasmi::Memory, wasmi::Error> {
    c.get_export("memory").and_then(Extern::into_memory).ok_or_else(|| wasmi::Error::new("Extension không xuất memory"))
}

pub fn call(ext: &Loaded, root: &Path, mut request: Request) -> Result<Outcome> {
    ensure!(ext.active(), "Extension đang tắt");
    let main = ext.manifest.main.as_ref().context("Extension này không có mã để chạy")?;
    let bytes = std::fs::read(ext.dir.join(main))?;
    let allow = ext.manifest.permissions.clone();
    if !allow.read {
        (request.text, request.selection) = (None, None);
    }
    let mut config = Config::default();
    config.consume_fuel(true).set_max_recursion_depth(2000);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, &bytes).map_err(|e| anyhow!("WASM không hợp lệ: {e}"))?;
    let host = Host {
        root: esu_core::os::canonical(root)?,
        data: ext.dir.parent().context("Thư mục extension sai")?.join("data"),
        allow,
        pending: vec![],
        actions: vec![],
        log: vec![],
        end: Instant::now() + TIME,
        limits: StoreLimitsBuilder::new().memory_size(MEMORY).table_elements(100_000).instances(1).memories(1).tables(4).build(),
    };
    let mut store = Store::new(&engine, host);
    store.limiter(|h| &mut h.limits);
    store.set_fuel(FUEL).map_err(|e| anyhow!("{e}"))?;
    let mut linker = Linker::<Host>::new(&engine);
    let mut first = Some(serde_json::to_value(&request)?);
    let first = std::sync::Mutex::new(first.take());
    linker.func_wrap("esu", "send", move |mut c: Caller<Host>, ptr: u32, len: u32| -> Result<u32, wasmi::Error> {
        let mem = memory(&c)?;
        let end = (ptr as usize).checked_add(len as usize).filter(|e| *e <= mem.data(&c).len()).ok_or_else(|| wasmi::Error::new("Con trỏ ngoài bộ nhớ"))?;
        if Instant::now() > c.data().end {
            return Err(wasmi::Error::new("Extension chạy quá lâu"));
        }
        let v = serde_json::from_slice::<Value>(&mem.data(&c)[ptr as usize..end]);
        let r = match v {
            Ok(v) if v["op"] == "start" => Ok(first.lock().unwrap().take().unwrap_or(Value::Null)),
            Ok(v) => c.data_mut().call(v),
            Err(e) => Err(anyhow!("JSON sai: {e}")),
        };
        let out = match r {
            Ok(v) => json!({"ok": v}),
            Err(e) => json!({"error": format!("{e:#}")}),
        };
        c.data_mut().pending = out.to_string().into_bytes();
        Ok(c.data().pending.len() as u32)
    }).map_err(|e| anyhow!("{e}"))?;
    linker.func_wrap("esu", "recv", |mut c: Caller<Host>, ptr: u32| -> Result<(), wasmi::Error> {
        let mem = memory(&c)?;
        let b = std::mem::take(&mut c.data_mut().pending);
        mem.write(&mut c, ptr as usize, &b).map_err(|_| wasmi::Error::new("Con trỏ ngoài bộ nhớ"))
    }).map_err(|e| anyhow!("{e}"))?;
    let run = || -> Result<(), wasmi::Error> {
        let i = linker.instantiate_and_start(&mut store, &module)?;
        i.get_typed_func::<(), ()>(&store, "esu_main")?.call(&mut store, ())
    };
    let mut run = run;
    let done = run();
    drop(run);
    let Host { actions, log, .. } = store.into_data();
    if let Err(e) = done {
        let t = e.to_string();
        let why = if t.contains("fuel") { "tính toán quá lâu, đã dừng".into() } else { t };
        let last = log.last().map(|l| format!(" ({l})")).unwrap_or_default();
        bail!("{}: {why}{last}", ext.manifest.name);
    }
    Ok(Outcome { actions, log })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::Extensions;
    use crate::registry::Registry;
    use crate::{package, sign};
    use std::collections::HashMap;

    /// Extension viết tay: gửi `start`, rồi gửi từng câu trong `calls`.
    fn wat(calls: &[&str], body: &str) -> Vec<u8> {
        let mut data = String::new();
        let mut code = String::new();
        let mut at = 16;
        for c in [r#"{"op":"start"}"#].iter().chain(calls) {
            data += &format!("(data (i32.const {at}) \"{}\")", c.replace('\\', "\\\\").replace('"', "\\\""));
            code += &format!("(drop (call $send (i32.const {at}) (i32.const {})))(call $recv (i32.const 40000))", c.len());
            at += c.len();
        }
        wat::parse_str(format!(
            r#"(module (import "esu" "send" (func $send (param i32 i32) (result i32))) (import "esu" "recv" (func $recv (param i32)))
            (memory (export "memory") 2) {data} (func (export "esu_main") {code} {body}))"#
        )).unwrap()
    }

    fn package_of(version: &str, permissions: &str, wasm: &[u8]) -> Vec<u8> {
        let d = crate::test_dir("ext");
        std::fs::write(d.join("extension.json"), format!(
            r#"{{"id":"thu.nghiem","name":"Thử","version":"{version}","api":1,"main":"m.wasm","permissions":{permissions},"contributes":{{"commands":[{{"id":"a","title":"A"}}]}}}}"#
        )).unwrap();
        std::fs::write(d.join("m.wasm"), wasm).unwrap();
        package::pack(&d).unwrap().1
    }

    fn installed(permissions: &str, wasm: &[u8]) -> Extensions {
        let mut e = Extensions::open(crate::test_dir("inst")).unwrap();
        let b = package_of("1.0.0", permissions, wasm);
        let need = package::inspect(&b).unwrap().needs();
        e.install(&b, "", &need).unwrap();
        e
    }

    fn go(permissions: &str, calls: &[&str], body: &str) -> (Result<Outcome>, PathBuf) {
        let root = crate::test_dir("proj");
        std::fs::write(root.join("a.txt"), "nội dung").unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", root.join("ngoai")).unwrap();
        let e = installed(permissions, &wat(calls, body));
        (call(e.get("thu.nghiem").unwrap(), &root, Request { event: "command".into(), command: "a".into(), ..Default::default() }), root)
    }

    #[test]
    fn writes_only_inside_the_project() {
        let (r, root) = go(r#"{"write":true}"#, &[
            r#"{"op":"write","path":"moi/b.txt","text":"xong"}"#,
            r#"{"op":"write","path":"../ra-ngoai.txt","text":"x"}"#,
            #[cfg(unix)]
            r#"{"op":"write","path":"ngoai/x","text":"x"}"#,
            r#"{"op":"write","path":".GIT/hooks/pre-commit","text":"x"}"#,
            r#"{"op":"message","text":"xin chào"}"#,
        ], "");
        assert_eq!(r.unwrap().actions, [Action::Message { text: "xin chào".into(), error: false }]);
        assert_eq!(std::fs::read_to_string(root.join("moi/b.txt")).unwrap(), "xong");
        assert!(!root.parent().unwrap().join("ra-ngoai.txt").exists() && !root.join(".git/hooks").exists() && !root.join(".GIT/hooks").exists());
    }

    #[test]
    fn permissions_are_enforced() {
        let (r, root) = go("{}", &[r#"{"op":"write","path":"b.txt","text":"x"}"#, r#"{"op":"edit","text":"x"}"#], "");
        assert!(r.unwrap().actions.is_empty() && !root.join("b.txt").exists());
        let mut h = Host {
            root: root.clone(), data: root.join("d"), allow: serde_json::from_str(r#"{"read":true,"run":["cat"],"net":["x.vn"]}"#).unwrap(),
            pending: vec![], actions: vec![], log: vec![], end: Instant::now() + Duration::from_secs(5), limits: StoreLimits::default(),
        };
        assert_eq!(h.call(json!({"op":"read","path":"a.txt"})).unwrap(), "nội dung");
        assert!(h.call(json!({"op":"read","path":"ngoai/hosts"})).is_err());
        #[cfg(unix)]
        assert_eq!(h.call(json!({"op":"run","program":"cat","stdin":"abc"})).unwrap()["stdout"], "abc");
        assert!(h.call(json!({"op":"run","program":"ls"})).is_err());
        for u in ["http://x.vn/", "https://y.vn/", "https://x.vn@y.vn/", "https://x.vn:8080/", "https://x.vn.y.vn/", "https://y.vn\\@x.vn/"] {
            let e = h.call(json!({"op":"fetch","url":u})).unwrap_err().to_string();
            assert!(e.contains("chưa xin quyền") || e.contains("HTTPS"), "{u}: {e}");
        }
        h.call(json!({"op":"storage_set","key":"k","value":[1]})).unwrap();
        assert_eq!(h.call(json!({"op":"storage_get","key":"k"})).unwrap(), json!([1]));
    }

    #[test]
    fn runaway_extensions_are_stopped() {
        let t = Instant::now();
        let e = go("{}", &[], "(loop $l (br $l))").0.err().unwrap().to_string();
        assert!(e.contains("quá lâu"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(40), "{:?}", t.elapsed());
        // Xin 256 MB: bị từ chối (-1) nên `unreachable` không chạy tới.
        go("{}", &[], "(if (i32.ne (memory.grow (i32.const 4096)) (i32.const -1)) (then unreachable))").0.unwrap();
        assert!(go("{}", &[], "(drop (call $send (i32.const -8) (i32.const 100)))").0.is_err());
    }

    /// Marketplace tối giản trên localhost.
    fn serve(files: HashMap<String, Vec<u8>>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut b = [0; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").split('?').next().unwrap_or("").to_string();
                let (code, body) = files.get(&path).map_or((404, &b""[..]), |b| (200, b));
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).and_then(|_| s.write_all(body));
            }
        });
        url
    }

    #[test]
    fn marketplace_end_to_end() {
        let key = sign::new_key().unwrap();
        let (v1, v2) = (package_of("1.0.0", "{}", &wat(&[], "")), package_of("1.1.0", r#"{"read":true}"#, &wat(&[], "")));
        let rel = |v: &str, b: &[u8], key: &str| {
            let h = sign::sha256(b);
            json!({"version": v, "api": 1, "url": format!("/f/{v}"), "size": b.len(), "sha256": h, "sig": sign::sign(key, sign::EXTENSION, &["thu.nghiem", v, &h]).unwrap()})
        };
        let other = sign::new_key().unwrap();
        let mut old = rel("1.0.0", &v1, &key);
        old["yanked"] = json!(true);
        let t = crate::engine::target();
        let bin = b"#!/bin/sh\necho '{\"engine\":\"9.1.0\",\"protocol\":1}'\n".to_vec();
        let h = sign::sha256(&bin);
        let engine = json!({"version":"9.1.0","protocol":1,"api":0,"url":"/f/engine","size":bin.len(),"sha256":h,
            "sig": sign::sign(&key, sign::ENGINE, &crate::engine::fields("esu-sec", &t, "9.1.0", "1", &h)).unwrap()});
        let url = serve(HashMap::from([
            ("/v1/registry.json".into(), json!({"api":1,"name":"Chợ thử","key":sign::public(&key).unwrap()}).to_string().into_bytes()),
            ("/v1/extensions".into(), json!({"items":[{"id":"thu.nghiem","name":"Thử","version":"1.1.0"},{"id":"../x","version":"1.0.0"}]}).to_string().into_bytes()),
            ("/v1/extensions/thu.nghiem".into(), json!({"id":"thu.nghiem","versions":[old.clone(), rel("1.1.0", &v2, &key), rel("2.0.0", &v2, &key), rel("3.0.0", &v2, &other)]}).to_string().into_bytes()),
            ("/f/1.0.0".into(), v1), ("/f/1.1.0".into(), v2.clone()), ("/f/2.0.0".into(), v2.clone()), ("/f/3.0.0".into(), v2),
            (format!("/v1/engine/esu-sec/{t}.json"), engine.to_string().into_bytes()), ("/f/engine".into(), bin),
        ]));
        let r = Registry::discover(&url).unwrap();
        assert_eq!(r.search("thử", 1).unwrap().items.len(), 1);
        let d = r.detail("thu.nghiem").unwrap();
        let get = |v: &str| d.versions.iter().find(|r| r.version == v).unwrap();
        // 2.0.0: gói bên trong là 1.1.0. 3.0.0: ký bằng khoá khác.
        assert!(r.fetch("thu.nghiem", get("2.0.0")).unwrap_err().to_string().contains("Nội dung gói"));
        assert!(r.fetch("thu.nghiem", get("3.0.0")).unwrap_err().to_string().contains("Chữ ký"));
        let dir = crate::test_dir("market");
        let mut e = Extensions::open(dir.clone()).unwrap();
        e.add_registry(r.clone()).unwrap();
        assert!(e.add_registry(Registry { key: sign::public(&other).unwrap(), ..r.clone() }).is_err());
        e.install(&r.fetch("thu.nghiem", get("1.0.0")).unwrap(), &r.url, &Permissions::default()).unwrap();
        let u = crate::install::check_updates(e.sources());
        assert!(matches!(&u[0], crate::install::Update::Revoked { .. }));
        let b = r.fetch("thu.nghiem", get("1.1.0")).unwrap();
        // Bản mới xin thêm quyền: không được tự cài.
        assert!(e.install(&b, &r.url, &Permissions::default()).is_err());
        e.install(&b, &r.url, &package::inspect(&b).unwrap().needs()).unwrap();
        assert!(e.install(&b, "https://khac.vn", &package::inspect(&b).unwrap().needs()).is_err());
        let e2 = Extensions::open(dir.clone()).unwrap();
        assert!(e2.get("thu.nghiem").unwrap().active() && !dir.join("thu.nghiem/1.0.0").exists());
        e.uninstall("thu.nghiem").unwrap();
        assert!(!dir.join("thu.nghiem").exists());

        let to = dir.join("engines/esu-sec");
        let o = crate::engine::check(&r, esu_core::security::CVE, "0.1.0").unwrap().unwrap();
        assert!(crate::engine::check(&r, esu_core::security::CVE, "9.1.0").unwrap().is_none());
        // Engine thử là một script `sh`, Windows không chạy được.
        #[cfg(unix)]
        {
            crate::engine::install(&r, esu_core::security::CVE, &o, &to).unwrap();
            assert_eq!(esu_core::security::CVE.version(&to).unwrap(), "9.1.0");
        }
        let mut bad = o.clone();
        bad.protocol = 2;
        assert!(crate::engine::install(&r, esu_core::security::CVE, &bad, &to).is_err());
    }
}
