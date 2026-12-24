//! Client LSP tối thiểu: mỗi dự án một server cho mỗi ngôn ngữ, chỉ bật khi mở
//! file của ngôn ngữ đó.
use crate::rpc::{Peer, which};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ngôn ngữ (tên của `files::language`), chương trình, tham số, cách cài.
const SERVERS: [(&[&str], &str, &[&str], &str); 24] = [
    (&["rust"], "rust-analyzer", &[], "rustup component add rust-analyzer"),
    (&["go"], "gopls", &[], "go install golang.org/x/tools/gopls@latest"),
    (&["typescript", "tsx", "javascript"], "typescript-language-server", &["--stdio"], "npm i -g typescript typescript-language-server"),
    (&["python"], "pyright-langserver", &["--stdio"], "npm i -g pyright"),
    (&["c", "cpp"], "clangd", &[], "xcode-select --install"),
    (&["swift"], "sourcekit-lsp", &[], "xcode-select --install"),
    (&["php"], "intelephense", &["--stdio"], "npm i -g intelephense"),
    (&["java"], "jdtls", &[], "brew install jdtls"),
    (&["kotlin"], "kotlin-language-server", &[], "brew install kotlin-language-server"),
    (&["json"], "vscode-json-language-server", &["--stdio"], "npm i -g vscode-langservers-extracted"),
    (&["html"], "vscode-html-language-server", &["--stdio"], "npm i -g vscode-langservers-extracted"),
    (&["css"], "vscode-css-language-server", &["--stdio"], "npm i -g vscode-langservers-extracted"),
    (&["dart"], "dart", &["language-server"], "brew install dart-sdk"),
    (&["csharp"], "csharp-ls", &[], "dotnet tool install --global csharp-ls"),
    (&["ruby"], "solargraph", &["stdio"], "gem install solargraph"),
    (&["lua"], "lua-language-server", &[], "brew install lua-language-server"),
    (&["svelte"], "svelteserver", &["--stdio"], "npm i -g svelte-language-server"),
    (&["bash"], "bash-language-server", &["start"], "npm i -g bash-language-server"),
    (&["yaml"], "yaml-language-server", &["--stdio"], "npm i -g yaml-language-server"),
    (&["toml"], "taplo", &["lsp", "stdio"], "brew install taplo"),
    (&["zig"], "zls", &[], "brew install zls"),
    (&["elixir"], "elixir-ls", &[], "brew install elixir-ls"),
    (&["haskell"], "haskell-language-server-wrapper", &["--lsp"], "brew install haskell-language-server"),
    (&["scala"], "metals", &[], "brew install metals"),
];

struct Spec {
    program: &'static str,
    args: &'static [&'static str],
    install: &'static str,
}

/// Language server do extension thêm. Tên dùng làm khoá suốt đời chương trình nên
/// được giữ mãi; cùng một chuỗi chỉ giữ một lần.
#[derive(Clone, Copy)]
struct Extra {
    language: &'static str,
    suffixes: &'static [&'static str],
    program: &'static str,
    args: &'static [&'static str],
    install: &'static str,
}

static EXTRA: std::sync::RwLock<Vec<Extra>> = std::sync::RwLock::new(vec![]);

fn keep(s: &str) -> &'static str {
    static ALL: Mutex<std::collections::BTreeSet<&'static str>> = Mutex::new(std::collections::BTreeSet::new());
    let mut all = ALL.lock().unwrap();
    all.get(s).copied().unwrap_or_else(|| {
        let s: &'static str = Box::leak(s.to_string().into_boxed_str());
        all.insert(s);
        s
    })
}

/// (ngôn ngữ, đuôi file, chương trình, tham số, câu lệnh cài).
pub type ExtraServer = (String, Vec<String>, String, Vec<String>, String);

pub fn set_extra(v: &[ExtraServer]) {
    let list = |v: &[String]| -> &'static [&'static str] { Box::leak(v.iter().map(|s| keep(s)).collect::<Vec<_>>().into_boxed_slice()) };
    *EXTRA.write().unwrap() = v.iter().map(|(l, s, p, a, i)| Extra { language: keep(l), suffixes: list(s), program: keep(p), args: list(a), install: keep(i) }).collect();
}

/// Ngôn ngữ của đuôi file mà IDE chưa biết, theo extension đã cài.
pub fn extra_language(suffix: &str) -> Option<&'static str> {
    EXTRA.read().unwrap().iter().find(|e| e.suffixes.contains(&suffix)).map(|e| e.language)
}

/// Server có sẵn được ưu tiên: extension thêm ngôn ngữ mới, không thay cái đang chạy.
fn spec(language: &str) -> Option<Spec> {
    SERVERS.iter().find(|s| s.0.contains(&language)).map(|s| Spec { program: s.1, args: s.2, install: if s.1 == "clangd" && cfg!(windows) { "winget install LLVM.LLVM" } else if s.1 == "clangd" && cfg!(target_os = "linux") { "sudo apt install clangd" } else { s.3 } }).or_else(|| {
        EXTRA.read().unwrap().iter().find(|e| e.language == language).map(|e| Spec { program: e.program, args: e.args, install: e.install })
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Availability {
    Ready { program: &'static str },
    /// Có hỗ trợ nhưng máy chưa cài: IDE hiện lệnh cài, không tự cài.
    Missing { program: &'static str, install: &'static str },
    Unsupported,
}

pub fn availability(language: &str) -> Availability {
    match spec(language) {
        None => Availability::Unsupported,
        Some(s) if which(s.program).is_some() => Availability::Ready { program: s.program },
        Some(s) => Availability::Missing { program: s.program, install: s.install },
    }
}

#[derive(Debug)]
pub enum Event {
    /// `publishDiagnostics` nguyên dạng LSP.
    Diagnostics { path: PathBuf, items: Value },
    Ready { program: &'static str },
    Exited { program: &'static str },
}

type Waiting = Arc<Mutex<HashMap<i64, Box<dyn FnOnce(Result<Value>) + Send>>>>;

pub struct Client {
    pub program: &'static str,
    peer: Arc<Peer>,
    waiting: Waiting,
    next: std::sync::atomic::AtomicI64,
    /// Tin gửi trước khi `initialize` xong phải chờ.
    queue: Arc<Mutex<Option<Vec<Value>>>>,
}

pub fn uri(path: &Path) -> String {
    let mut out = String::from(if cfg!(windows) { "file:///" } else { "file://" });
    for b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'\\' if cfg!(windows) => out.push('/'),
            b':' if cfg!(windows) => out.push(':'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn from_uri(uri: &str) -> Option<PathBuf> {
    let s = uri.strip_prefix(if cfg!(windows) { "file:///" } else { "file://" })?.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < s.len() {
        let hex = (s[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(s[i]);
                i += 1;
            }
        }
    }
    #[cfg(unix)]
    return Some(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out)));
    #[cfg(not(unix))]
    String::from_utf8(out).ok().map(|s| {
        // Máy chủ ngôn ngữ hay viết thường chữ ổ đĩa; IDE so đường dẫn theo từng ký tự.
        let mut s = s.replace('/', "\\");
        if s.as_bytes().get(1) == Some(&b':') { s[..1].make_ascii_uppercase() }
        s.into()
    })
}

impl Client {
    pub fn start(language: &str, root: &Path, tx: Sender<Event>) -> Result<Self> {
        let Some(s) = spec(language) else { bail!("Chưa hỗ trợ {language}") };
        let program = s.program;
        let waiting: Waiting = Arc::default();
        let queue = Arc::new(Mutex::new(Some(vec![])));
        let slot: Arc<Mutex<Option<Arc<Peer>>>> = Arc::default();
        let (w, reply_to, tx2) = (waiting.clone(), slot.clone(), tx.clone());
        let peer = Arc::new(Peer::start(program, s.args, root, move |v| {
            let Some(v) = v else {
                // Không để ai chờ mãi một server đã chết.
                for (_, f) in w.lock().unwrap().drain() {
                    f(Err(anyhow::anyhow!("{program} đã dừng")));
                }
                reply_to.lock().unwrap().take();
                let _ = tx2.send(Event::Exited { program });
                return;
            };
            match (v["method"].as_str(), v["id"].is_null()) {
                (Some("textDocument/publishDiagnostics"), _) => {
                    if let Some(path) = v["params"]["uri"].as_str().and_then(from_uri) {
                        let _ = tx2.send(Event::Diagnostics { path, items: v["params"]["diagnostics"].clone() });
                    }
                }
                (Some(m), false) => {
                    // Server hỏi: trả lời tối thiểu để nó không treo.
                    let result = match m {
                        "workspace/configuration" => {
                            Value::Array(vec![Value::Null; v["params"]["items"].as_array().map_or(0, Vec::len)])
                        }
                        // Không nhận lệnh sửa file từ xa ngoài luồng người dùng thấy.
                        "workspace/applyEdit" => json!({"applied": false}),
                        _ => Value::Null,
                    };
                    if let Some(p) = &*reply_to.lock().unwrap() {
                        p.send(json!({"jsonrpc":"2.0","id":v["id"],"result":result}));
                    }
                }
                (None, false) => {
                    let f = v["id"].as_i64().and_then(|id| w.lock().unwrap().remove(&id));
                    if let Some(f) = f {
                        f(match v["error"]["message"].as_str() {
                            Some(e) => Err(anyhow::anyhow!("{e}")),
                            None => Ok(v["result"].clone()),
                        });
                    }
                }
                _ => {}
            }
        })?);
        *slot.lock().unwrap() = Some(peer.clone());
        let c = Self { program, peer: peer.clone(), waiting, next: 1.into(), queue: queue.clone() };
        // Gợi ý cả những tên chưa import, kèm dòng import.
        let options = if program == "typescript-language-server" { json!({"preferences": {"includeCompletionsForModuleExports": true, "includeCompletionsForImportStatements": true, "includeCompletionsWithInsertText": true}}) } else { json!({}) };
        let init = json!({
            "initializationOptions": options,
            "processId": std::process::id(),
            "rootUri": uri(root),
            "workspaceFolders": [{"uri": uri(root), "name": root.file_name().map(|n| n.to_string_lossy())}],
            "capabilities": {
                "textDocument": {
                    "synchronization": {"didSave": true},
                    "completion": {"contextSupport": true, "completionItem": {
                        "snippetSupport": false, "documentationFormat": ["markdown", "plaintext"], "labelDetailsSupport": true,
                        "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]}
                    }},
                    "hover": {"contentFormat": ["markdown", "plaintext"]},
                    "definition": {"linkSupport": true},
                    "references": {}, "formatting": {}, "documentSymbol": {}, "rename": {},
                    "publishDiagnostics": {"relatedInformation": false}
                },
                "workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}, "configuration": true, "workspaceFolders": true},
                "general": {"positionEncodings": ["utf-16"]}
            }
        });
        c.call("initialize", init, true, move |r| {
            // Mở hàng đợi dù `initialize` lỗi, để người gọi nhận lỗi thay vì chờ mãi.
            peer.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
            for v in queue.lock().unwrap().take().into_iter().flatten() {
                peer.send(v);
            }
            if r.is_ok() {
                let _ = tx.send(Event::Ready { program });
            }
        });
        Ok(c)
    }

    fn post(&self, v: Value, now: bool) {
        match (&mut *self.queue.lock().unwrap(), now) {
            (Some(q), false) => q.push(v),
            _ => self.peer.send(v),
        }
    }

    fn call(&self, method: &str, params: Value, now: bool, f: impl FnOnce(Result<Value>) + Send + 'static) {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.waiting.lock().unwrap().insert(id, Box::new(f));
        self.post(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}), now);
    }

    pub fn request(&self, method: &str, params: Value, f: impl FnOnce(Result<Value>) + Send + 'static) {
        self.call(method, params, false, f);
    }

    /// Chờ trên luồng gọi; chỉ dùng ngoài luồng giao diện.
    pub fn wait(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.request(method, params, move |r| drop(tx.send(r)));
        rx.recv_timeout(timeout)?
    }

    fn notify(&self, method: &str, params: Value) {
        self.post(json!({"jsonrpc":"2.0","method":method,"params":params}), false);
    }

    pub fn open(&self, path: &Path, language: &str, text: &str) {
        let id = match language {
            "tsx" => "typescriptreact",
            "bash" => "shellscript",
            l => l,
        };
        self.notify("textDocument/didOpen", json!({"textDocument":{"uri":uri(path),"languageId":id,"version":0,"text":text}}));
    }

    pub fn change(&self, path: &Path, version: i64, text: &str) {
        self.notify("textDocument/didChange", json!({"textDocument":{"uri":uri(path),"version":version},"contentChanges":[{"text":text}]}));
    }

    pub fn saved(&self, path: &Path) {
        self.notify("textDocument/didSave", json!({"textDocument":{"uri":uri(path)}}));
    }

    /// File đổi ngoài editor (Claude, git…): không báo thì server vẫn nghĩ theo bản cũ.
    pub fn watched(&self, changed: &[(PathBuf, u8)]) {
        if changed.is_empty() { return }
        let v: Vec<_> = changed.iter().take(2000).map(|(p, k)| json!({"uri": uri(p), "type": k})).collect();
        self.notify("workspace/didChangeWatchedFiles", json!({"changes": v}));
    }

    pub fn close(&self, path: &Path) {
        self.notify("textDocument/didClose", json!({"textDocument":{"uri":uri(path)}}));
    }

    pub fn pid(&self) -> i32 {
        self.peer.pid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip() {
        let (p, start) = if cfg!(windows) { (r"C:\a b\suối nguồn\x#1.rs", "file:///C:/a%20b/su%E1%BB%91i") } else { ("/a b/suối nguồn/x#1.rs", "file:///a%20b/su%E1%BB%91i") };
        let p = Path::new(p);
        assert!(uri(p).starts_with(start));
        assert_eq!(from_uri(&uri(p)).unwrap(), p);
        assert_eq!(from_uri("http://x"), None);
    }

    /// Chạy với server thật có sẵn trên macOS.
    #[test]
    fn clangd_reports_errors_and_hovers() {
        if availability("c") != (Availability::Ready { program: "clangd" }) {
            return;
        }
        let d = std::env::temp_dir().join(format!("esu-lsp-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let d = crate::os::canonical(&d).unwrap();
        let f = d.join("a.c");
        std::fs::write(&f, "").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let c = Client::start("c", &d, tx).unwrap();
        c.open(&f, "c", "int add(int a){return a;}\nint main(){return ad(1);}\n");
        let end = std::time::Instant::now() + Duration::from_secs(40);
        let mut found = false;
        while !found && std::time::Instant::now() < end {
            if let Ok(Event::Diagnostics { path, items }) = rx.recv_timeout(Duration::from_secs(20)) {
                assert_eq!(path, f);
                found = items.as_array().is_some_and(|a| !a.is_empty());
            }
        }
        assert!(found, "clangd không báo lỗi gọi hàm chưa khai báo");
        let h = c.wait("textDocument/hover", json!({"textDocument":{"uri":uri(&f)},"position":{"line":0,"character":5}}), Duration::from_secs(20)).unwrap();
        assert!(h["contents"].to_string().contains("add"), "{h}");
        drop(c);
        // Windows giữ thư mục tới khi server thoát hẳn.
        let _ = std::fs::remove_dir_all(d);
    }
}
